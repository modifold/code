use crate::{
	clients::db::{row_i64, row_opt_str, row_str},
	error::AppError,
	state::AppState,
	utils::async_jobs::{complete_jobs, AsyncJob, ACTIVE_LEASE},
};
use sha2::{Digest, Sha256};

const FANOUT_BATCH_SIZE: i64 = 500;

fn delivery_key(job_id: &str, recipient_uid: &str, event_type: &str, object_id: &str) -> String {
	let mut h = Sha256::new();
	h.update(format!("{job_id}:{recipient_uid}:{event_type}:{object_id}").as_bytes());
	hex::encode(h.finalize())
}

pub async fn process_fanout_job(state: &AppState, job: &AsyncJob) -> Result<(), AppError> {
	let cursor = sqlx::query("SELECT cursor_value FROM async_jobs WHERE id = ? LIMIT 1")
		.bind(&job.id)
		.fetch_optional(&state.db)
		.await?
		.and_then(|r| row_opt_str(&r, "cursor_value"))
		.unwrap_or_else(|| "0".to_string());

	let actor_uid = job
		.payload
		.get("actorUserId")
		.and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())))
		.unwrap_or_default();
	let created_at = job
		.payload
		.get("createdAt")
		.and_then(|v| v.as_i64())
		.unwrap_or(0);

	let (recipients, next_cursor, event_type, object_type, object_id): (
		Vec<String>,
		String,
		&'static str,
		&'static str,
		String,
	) = if job.job_type == "notification.version_release" {
		let pid = job
			.payload
			.get("projectId")
			.and_then(|v| v.as_str())
			.unwrap_or("");
		let vid = job
			.payload
			.get("versionId")
			.and_then(|v| v.as_str())
			.unwrap_or("")
			.to_string();
		let rows = sqlx::query(
			"SELECT user_id AS recipient_user_id FROM project_likes \
			 WHERE project_id = ? AND user_id <> ? AND user_id > ? \
			 ORDER BY user_id ASC LIMIT ?",
		)
		.bind(pid)
		.bind(&actor_uid)
		.bind(if cursor.is_empty() { "0" } else { cursor.as_str() })
		.bind(FANOUT_BATCH_SIZE)
		.fetch_all(&state.db)
		.await?;
		let recips: Vec<String> = rows
			.iter()
			.map(|r| row_i64(r, "recipient_user_id").to_string())
			.collect();
		let next_c = recips.last().cloned().unwrap_or(cursor);
		(
			recips,
			next_c,
			"project_version_release",
			"project_version",
			vid,
		)
	} else {
		let owner_uid = job
			.payload
			.get("projectOwnerUserId")
			.and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())))
			.unwrap_or_default();
		let pid = job
			.payload
			.get("projectId")
			.and_then(|v| v.as_str())
			.unwrap_or("")
			.to_string();
		let rows = sqlx::query(
			"SELECT id, author_id AS recipient_user_id FROM subs \
			 WHERE userid = ? AND author_id <> ? AND id > ? \
			 ORDER BY id ASC LIMIT ?",
		)
		.bind(&owner_uid)
		.bind(&actor_uid)
		.bind(if cursor.is_empty() { "0" } else { cursor.as_str() })
		.bind(FANOUT_BATCH_SIZE)
		.fetch_all(&state.db)
		.await?;
		let recips: Vec<String> = rows
			.iter()
			.map(|r| row_i64(r, "recipient_user_id").to_string())
			.collect();
		let next_c = rows
			.last()
			.map(|r| row_i64(r, "id").to_string())
			.unwrap_or(cursor);
		(recips, next_c, "project_release", "project", pid)
	};

	if recipients.is_empty() {
		complete_jobs(&state.db, &[job.id.clone()], &job.lease_id).await?;
		return Ok(());
	}

	let mut tx = state.db.begin().await?;
	let check_sql = format!("SELECT id FROM async_jobs WHERE id = ? AND {ACTIVE_LEASE} FOR UPDATE");
	let locked = sqlx::query(&check_sql)
		.bind(&job.id)
		.bind(&job.lease_id)
		.fetch_optional(&mut *tx)
		.await?;
	if locked.is_none() {
		return Ok(());
	}

	let ph = recipients
		.iter()
		.map(|_| "(?, ?, ?, ?, ?, ?, ?)")
		.collect::<Vec<_>>()
		.join(", ");
	let ins_sql = format!(
		"INSERT INTO notification_events \
		 (recipient_user_id, actor_user_id, event_type, object_type, object_id, delivery_key, created_at) \
		 VALUES {ph} \
		 ON DUPLICATE KEY UPDATE \
		 read_at = IF(created_at < VALUES(created_at), NULL, read_at), \
		 created_at = GREATEST(created_at, VALUES(created_at))"
	);
	let mut iq = sqlx::query(&ins_sql);
	for r_uid in &recipients {
		let dkey = delivery_key(&job.id, r_uid, event_type, &object_id);
		iq = iq
			.bind(r_uid)
			.bind(&actor_uid)
			.bind(event_type)
			.bind(object_type)
			.bind(&object_id)
			.bind(dkey)
			.bind(created_at);
	}
	iq.execute(&mut *tx).await?;

	sqlx::query(
		"UPDATE async_jobs SET status = 'pending', attempts = 0, cursor_value = ?, \
		 locked_at = NULL, locked_until = NULL, locked_by = NULL, last_error = NULL WHERE id = ?",
	)
	.bind(&next_cursor)
	.bind(&job.id)
	.execute(&mut *tx)
	.await?;

	tx.commit().await?;
	let _ = row_str;
	Ok(())
}