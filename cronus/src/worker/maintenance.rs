use crate::{
	clients::db::row_i64,
	error::AppError,
	state::AppState,
	utils::{
		argus::recover_argus_scans,
		experience::refresh_settled_experience,
		project_search::sync_project_search_index,
		recommendations::refresh_base_signals,
	},
};
use std::sync::{
	atomic::{AtomicBool, Ordering},
	Arc,
};
use std::time::{Duration, Instant};

const CLEANUP_BATCH_SIZE: i64 = 1000;
const COMPLETED_JOB_RETENTION_DAYS: i64 = 14;
const CLEANUP_INTERVAL: Duration = Duration::from_secs(10 * 60);
const ARGUS_RECOVERY_INTERVAL: Duration = Duration::from_secs(60);
const SEARCH_SYNC_INTERVAL: Duration = Duration::from_secs(5 * 60);
const SEARCH_SYNC_RETRY_DELAY: Duration = Duration::from_secs(30);
const XP_SETTLE_INTERVAL: Duration = Duration::from_secs(10 * 60);
const RECOMMENDATIONS_REFRESH_INTERVAL: Duration = Duration::from_secs(3 * 60);

pub async fn cleanup_notifications(state: &AppState) -> Result<(), AppError> {
	let mut conn = state.db.acquire().await?;
	let lock_row = sqlx::query("SELECT GET_LOCK('modifold:async-worker:cleanup', 0) AS acquired")
		.fetch_optional(&mut *conn)
		.await?;
	if lock_row.map(|r| row_i64(&r, "acquired") == 1) != Some(true) {
		return Ok(());
	}

	let res = async {
		sqlx::query(
			"DELETE FROM notification_events WHERE id IN ( \
				SELECT id FROM ( \
					SELECT ne.id FROM notification_events ne \
					LEFT JOIN project_versions pv ON BINARY pv.id = BINARY ne.object_id \
					WHERE ne.event_type IN ('project_version_release', 'project_version_approved', 'project_version_rejected') \
					AND ne.object_type = 'project_version' AND pv.id IS NULL \
					ORDER BY ne.id ASC LIMIT ? \
				) stale_versions \
			)",
		)
		.bind(CLEANUP_BATCH_SIZE)
		.execute(&mut *conn)
		.await?;

		sqlx::query(
			"DELETE FROM notification_events WHERE id IN ( \
				SELECT id FROM ( \
					SELECT ne.id FROM notification_events ne \
					LEFT JOIN project_members pm \
					ON BINARY pm.project_id = BINARY ne.object_id \
					AND BINARY pm.user_id = BINARY ne.recipient_user_id \
					AND pm.status = 'pending' \
					WHERE ne.event_type = 'project_collaboration_invite' \
					AND ne.object_type = 'project' AND pm.id IS NULL \
					ORDER BY ne.id ASC LIMIT ? \
				) stale_invites \
			)",
		)
		.bind(CLEANUP_BATCH_SIZE)
		.execute(&mut *conn)
		.await?;

		sqlx::query(
			"DELETE FROM download_dedupe WHERE expires_at < UTC_TIMESTAMP(3) ORDER BY expires_at ASC LIMIT ?",
		)
		.bind(CLEANUP_BATCH_SIZE)
		.execute(&mut *conn)
		.await?;

		sqlx::query(
			"DELETE FROM async_jobs \
			 WHERE status = 'completed' \
			 AND completed_at < DATE_SUB(UTC_TIMESTAMP(3), INTERVAL ? DAY) \
			 ORDER BY completed_at ASC LIMIT ?",
		)
		.bind(COMPLETED_JOB_RETENTION_DAYS)
		.bind(CLEANUP_BATCH_SIZE)
		.execute(&mut *conn)
		.await?;

		Ok::<(), AppError>(())
	}
	.await;

	let _ = sqlx::query("SELECT RELEASE_LOCK('modifold:async-worker:cleanup')")
		.execute(&mut *conn)
		.await;
	res
}

pub async fn run_maintenance(state: Arc<AppState>, stopping: Arc<AtomicBool>) {
	let mut last_argus = Instant::now() - ARGUS_RECOVERY_INTERVAL;
	let mut next_search_sync = Instant::now();
	let mut last_cleanup = Instant::now() - CLEANUP_INTERVAL;
	let mut last_recommendations_refresh = Instant::now() - RECOMMENDATIONS_REFRESH_INTERVAL;
	let mut last_xp_settle = Instant::now() - XP_SETTLE_INTERVAL;

	while !stopping.load(Ordering::Relaxed) {
		if last_argus.elapsed() >= ARGUS_RECOVERY_INTERVAL {
			last_argus = Instant::now();
			recover_argus_scans(&state.db, &state.storage, &state.http, &state.config).await;
		}

		if Instant::now() >= next_search_sync {
			next_search_sync = Instant::now() + SEARCH_SYNC_INTERVAL;
			if let Err(err) = sync_project_search_index(
				&state.db,
				&state.typesense,
				&state.http,
				state.config.typesense_url.as_deref(),
				state.config.typesense_api_key.as_ref().map(secrecy::ExposeSecret::expose_secret),
			)
			.await
			{
				if !stopping.load(Ordering::Relaxed) {
					next_search_sync = Instant::now() + SEARCH_SYNC_RETRY_DELAY;
					tracing::error!(error = %err, "[async-worker] project search sync failed");
				}
			}
		}

		if last_cleanup.elapsed() >= CLEANUP_INTERVAL {
			last_cleanup = Instant::now();
			if let Err(err) = cleanup_notifications(&state).await {
				tracing::error!(error = %err, "[async-worker] notification cleanup failed");
			}
		}

		if last_recommendations_refresh.elapsed() >= RECOMMENDATIONS_REFRESH_INTERVAL {
			last_recommendations_refresh = Instant::now();
			if let Err(err) = refresh_base_signals(&state).await {
				tracing::error!(error = %err, "[async-worker] recommendations base signals refresh failed");
			}
		}

		if last_xp_settle.elapsed() >= XP_SETTLE_INTERVAL {
			last_xp_settle = Instant::now();
			if let Err(err) = refresh_settled_experience(&state).await {
				tracing::error!(error = %err, "[async-worker] author xp settle failed");
			}
		}

		tokio::time::sleep(Duration::from_millis(250)).await;
	}
}