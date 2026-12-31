pub mod downloads;
pub mod maintenance;
pub mod notifications;

use crate::{
	state::AppState,
	utils::{
		async_jobs::{
			claim_jobs, complete_jobs, release_job_lease, renew_job_lease,
			retry_or_dead_letter_job, AsyncJob,
		},
		curseforge::{process_import_job, IMPORT_JOB_TYPE, LEGACY_IMPORT_JOB_TYPE},
		project_deletion::{delete_project_analytics, PROJECT_ANALYTICS_DELETE_JOB},
		storage_cleanup::{delete_queued_storage_object, STORAGE_DELETE_JOB},
	},
};
use std::future::Future;
use std::sync::{
	atomic::{AtomicBool, Ordering},
	Arc,
};
use std::time::Duration;

const BATCH_SIZE: usize = 25;
const FANOUT_JOB_BATCH_SIZE: usize = 10;
const LEASE_SECONDS: i64 = 60;
const IDLE_DELAY: Duration = Duration::from_millis(250);

async fn run_lane<F, Fut>(
	state: Arc<AppState>,
	stopping: Arc<AtomicBool>,
	job_types: &'static [&'static str],
	limit: usize,
	process: F,
) where
	F: Fn(Arc<AppState>, Vec<AsyncJob>) -> Fut + Send + Sync,
	Fut: Future<Output = Result<(), String>> + Send,
{
	while !stopping.load(Ordering::Relaxed) {
		let jobs = match claim_jobs(&state.db, job_types, limit, LEASE_SECONDS).await {
			Ok(j) => j,
			Err(err) => {
				if !stopping.load(Ordering::Relaxed) {
					tracing::error!(error = %err, ?job_types, "Failed to claim async jobs");
				}
				tokio::time::sleep(IDLE_DELAY).await;
				continue;
			}
		};

		if jobs.is_empty() {
			tokio::time::sleep(IDLE_DELAY).await;
			continue;
		}

		let lease_id = jobs[0].lease_id.clone();
		let hb_state = Arc::clone(&state);
		let hb_stop = Arc::new(AtomicBool::new(false));
		let hb_stop_clone = Arc::clone(&hb_stop);
		let hb_lease = lease_id.clone();

		let heartbeat = tokio::spawn(async move {
			let interval = Duration::from_secs((LEASE_SECONDS / 3).max(5) as u64);
			while !hb_stop_clone.load(Ordering::Relaxed) {
				tokio::time::sleep(interval).await;
				if hb_stop_clone.load(Ordering::Relaxed) {
					break;
				}
				let _ = renew_job_lease(&hb_state.db, &hb_lease, LEASE_SECONDS).await;
			}
		});

		let res = process(Arc::clone(&state), jobs.clone()).await;
		hb_stop.store(true, Ordering::Relaxed);
		heartbeat.abort();

		if stopping.load(Ordering::Relaxed) {
			release_job_lease(&state.db, &lease_id).await;
			break;
		}

		if let Err(err_msg) = res {
			tracing::error!(error = %err_msg, ?job_types, "Worker lane failed");
			for job in &jobs {
				retry_or_dead_letter_job(&state.db, job, &err_msg).await;
			}
		}
	}
}

pub async fn run_worker(state: Arc<AppState>, stopping: Arc<AtomicBool>) {
	let dl_lane = run_lane(
		Arc::clone(&state),
		Arc::clone(&stopping),
		&["download.account"],
		BATCH_SIZE,
		|st, jobs| async move {
			downloads::process_download_jobs(&st, &jobs)
				.await
				.map_err(|e| e.to_string())
		},
	);

	let fanout_lane = run_lane(
		Arc::clone(&state),
		Arc::clone(&stopping),
		&["notification.version_release", "notification.project_release"],
		FANOUT_JOB_BATCH_SIZE,
		|st, jobs| async move {
			for job in &jobs {
				if let Err(err) = notifications::process_fanout_job(&st, job).await {
					let msg = err.to_string();
					tracing::error!(job_id = %job.id, error = %msg, "Unable to deliver notifications");
					retry_or_dead_letter_job(&st.db, job, &msg).await;
				}
			}
			Ok(())
		},
	);

	let import_lane = run_lane(
		Arc::clone(&state),
		Arc::clone(&stopping),
		&[IMPORT_JOB_TYPE, LEGACY_IMPORT_JOB_TYPE],
		1,
		|st, jobs| async move {
			if let Some(job) = jobs.first() {
				process_import_job(&st, job)
					.await
					.map_err(|e| e.to_string())?;
				complete_jobs(&st.db, &[job.id.clone()], &job.lease_id)
					.await
					.map_err(|e| e.to_string())?;
			}
			Ok(())
		},
	);

	let storage_lane = run_lane(
		Arc::clone(&state),
		Arc::clone(&stopping),
		&[STORAGE_DELETE_JOB],
		1,
		|st, jobs| async move {
			if let Some(job) = jobs.first() {
				delete_queued_storage_object(&st.db, &st.storage, job)
					.await
					.map_err(|e| e.to_string())?;
				complete_jobs(&st.db, &[job.id.clone()], &job.lease_id)
					.await
					.map_err(|e| e.to_string())?;
			}
			Ok(())
		},
	);

	let analytics_del_lane = run_lane(
		Arc::clone(&state),
		Arc::clone(&stopping),
		&[PROJECT_ANALYTICS_DELETE_JOB],
		1,
		|st, jobs| async move {
			if let Some(job) = jobs.first() {
				delete_project_analytics(st.clickhouse.as_ref(), job)
					.await
					.map_err(|e| e.to_string())?;
				complete_jobs(&st.db, &[job.id.clone()], &job.lease_id)
					.await
					.map_err(|e| e.to_string())?;
			}
			Ok(())
		},
	);

	let maint = maintenance::run_maintenance(Arc::clone(&state), Arc::clone(&stopping));

	tokio::join!(
		dl_lane,
		fanout_lane,
		import_lane,
		storage_lane,
		analytics_del_lane,
		maint
	);
}