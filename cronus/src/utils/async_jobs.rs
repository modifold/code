use crate::{clients::db::{row_i64, row_json, row_opt_str, row_str}, error::AppError};
use rand::Rng;
use serde_json::Value;
use sqlx::{MySql, MySqlPool, Transaction};
use uuid::Uuid;

pub const ACTIVE_LEASE: &str = "locked_by = ? AND status = 'processing' AND locked_until > UTC_TIMESTAMP(3)";

#[derive(Clone, Debug)]
pub struct AsyncJob {
	pub id: String,
	pub job_type: String,
	pub idempotency_key: String,
	pub payload: Value,
	pub result: Option<Value>,
	pub attempts: i64,
	pub max_attempts: i64,
	pub counters_applied_at: Option<String>,
	pub lease_id: String,
}

#[derive(Clone, Debug)]
pub struct EnqueueResult {
	pub created: bool,
	pub job_id: Option<String>,
	pub status: Option<String>,
}

pub async fn enqueue_job_tx(
	tx: &mut Transaction<'_, MySql>,
	job_type: &str,
	idempotency_key: &str,
	payload: &Value,
	max_attempts: i64,
	available_at_delay_secs: Option<i64>,
) -> Result<EnqueueResult, AppError> {
	let job_id = Uuid::new_v4().to_string();
	let payload_str = payload.to_string();
	let max_att = max_attempts.max(1);

	let res = if let Some(delay_secs) = available_at_delay_secs {
		sqlx::query(
			"INSERT IGNORE INTO async_jobs \
			 (id, job_type, idempotency_key, payload, max_attempts, available_at) \
			 VALUES (?, ?, ?, ?, ?, DATE_ADD(UTC_TIMESTAMP(3), INTERVAL ? SECOND))",
		)
		.bind(&job_id)
		.bind(job_type)
		.bind(idempotency_key)
		.bind(&payload_str)
		.bind(max_att)
		.bind(delay_secs)
		.execute(&mut **tx)
		.await?
	} else {
		sqlx::query(
			"INSERT IGNORE INTO async_jobs \
			 (id, job_type, idempotency_key, payload, max_attempts, available_at) \
			 VALUES (?, ?, ?, ?, ?, UTC_TIMESTAMP(3))",
		)
		.bind(&job_id)
		.bind(job_type)
		.bind(idempotency_key)
		.bind(&payload_str)
		.bind(max_att)
		.execute(&mut **tx)
		.await?
	};

	if res.rows_affected() == 1 {
		return Ok(EnqueueResult {
			created: true,
			job_id: Some(job_id),
			status: None,
		});
	}

	let existing = sqlx::query("SELECT id, status FROM async_jobs WHERE idempotency_key = ? LIMIT 1")
		.bind(idempotency_key)
		.fetch_optional(&mut **tx)
		.await?;

	Ok(EnqueueResult {
		created: false,
		job_id: existing.as_ref().map(|r| row_str(r, "id")),
		status: existing.as_ref().map(|r| row_str(r, "status")),
	})
}

pub async fn enqueue_job(
	db: &MySqlPool,
	job_type: &str,
	idempotency_key: &str,
	payload: &Value,
	max_attempts: i64,
	available_at_delay_secs: Option<i64>,
) -> Result<EnqueueResult, AppError> {
	let mut tx = db.begin().await?;
	let res = enqueue_job_tx(&mut tx, job_type, idempotency_key, payload, max_attempts, available_at_delay_secs).await?;
	tx.commit().await?;
	Ok(res)
}

pub async fn claim_jobs(
	db: &MySqlPool,
	job_types: &[&str],
	limit: usize,
	lease_seconds: i64,
) -> Result<Vec<AsyncJob>, AppError> {
	if job_types.is_empty() {
		return Ok(Vec::new());
	}
	let mut tx = db.begin().await?;
	let placeholders = job_types.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
	let sql = format!(
		"SELECT * FROM async_jobs \
		 WHERE job_type IN ({placeholders}) \
		 AND status IN ('pending', 'processing') \
		 AND available_at <= UTC_TIMESTAMP(3) \
		 AND (locked_until IS NULL OR locked_until < UTC_TIMESTAMP(3)) \
		 ORDER BY created_at ASC LIMIT ? FOR UPDATE SKIP LOCKED"
	);
	let mut q = sqlx::query(&sql);
	for jt in job_types {
		q = q.bind(*jt);
	}
	q = q.bind(limit.max(1) as i64);
	let rows = q.fetch_all(&mut *tx).await?;

	if rows.is_empty() {
		tx.commit().await?;
		return Ok(Vec::new());
	}

	let lease_id = Uuid::new_v4().to_string();
	let ids: Vec<String> = rows.iter().map(|r| row_str(r, "id")).collect();
	let id_ph = ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
	let upd_sql = format!(
		"UPDATE async_jobs SET status = 'processing', locked_at = UTC_TIMESTAMP(3), \
		 locked_until = DATE_ADD(UTC_TIMESTAMP(3), INTERVAL ? SECOND), locked_by = ? \
		 WHERE id IN ({id_ph})"
	);
	let mut uq = sqlx::query(&upd_sql)
		.bind(lease_seconds.max(10))
		.bind(&lease_id);
	for id in &ids {
		uq = uq.bind(id);
	}
	uq.execute(&mut *tx).await?;
	tx.commit().await?;

	let jobs = rows
		.iter()
		.map(|r| AsyncJob {
			id: row_str(r, "id"),
			job_type: row_str(r, "job_type"),
			idempotency_key: row_str(r, "idempotency_key"),
			payload: row_json(r, "payload").unwrap_or_else(|| serde_json::json!({})),
			result: row_json(r, "result"),
			attempts: row_i64(r, "attempts"),
			max_attempts: row_i64(r, "max_attempts").max(1),
			counters_applied_at: row_opt_str(r, "counters_applied_at"),
			lease_id: lease_id.clone(),
		})
		.collect();

	Ok(jobs)
}

pub async fn renew_job_lease(db: &MySqlPool, lease_id: &str, lease_seconds: i64) -> bool {
	let sql = format!(
		"UPDATE async_jobs SET locked_until = DATE_ADD(UTC_TIMESTAMP(3), INTERVAL ? SECOND) WHERE {ACTIVE_LEASE}"
	);
	sqlx::query(&sql)
		.bind(lease_seconds)
		.bind(lease_id)
		.execute(db)
		.await
		.map(|r| r.rows_affected() > 0)
		.unwrap_or(false)
}

pub async fn release_job_lease(db: &MySqlPool, lease_id: &str) {
	let sql = format!(
		"UPDATE async_jobs SET status = 'pending', locked_at = NULL, locked_until = NULL, locked_by = NULL WHERE {ACTIVE_LEASE}"
	);
	let _ = sqlx::query(&sql).bind(lease_id).execute(db).await;
}

pub async fn complete_jobs(db: &MySqlPool, job_ids: &[String], lease_id: &str) -> Result<(), AppError> {
	if job_ids.is_empty() {
		return Ok(());
	}
	let ph = job_ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
	let sql = format!(
		"UPDATE async_jobs SET status = 'completed', completed_at = UTC_TIMESTAMP(3), \
		 locked_at = NULL, locked_until = NULL, locked_by = NULL, last_error = NULL \
		 WHERE id IN ({ph}) AND {ACTIVE_LEASE}"
	);
	let mut q = sqlx::query(&sql);
	for id in job_ids {
		q = q.bind(id);
	}
	q = q.bind(lease_id);
	q.execute(db).await?;
	Ok(())
}

pub async fn retry_or_dead_letter_job(db: &MySqlPool, job: &AsyncJob, err_msg: &str) -> bool {
	let attempts = job.attempts + 1;
	let dead = attempts >= job.max_attempts;
	let base_delay = (1i64 << attempts.min(10) as u32).min(1800).max(1);
	let jitter: f64 = 0.5 + rand::thread_rng().gen::<f64>();
	let delay_secs = ((base_delay as f64) * jitter).floor().max(1.0) as i64;
	let next_status = if dead { "dead" } else { "pending" };
	let truncated_err: String = err_msg.chars().take(1000).collect();

	let sql = format!(
		"UPDATE async_jobs SET status = ?, attempts = ?, \
		 available_at = IF(? = 'dead', available_at, DATE_ADD(UTC_TIMESTAMP(3), INTERVAL ? SECOND)), \
		 locked_at = NULL, locked_until = NULL, locked_by = NULL, last_error = ? \
		 WHERE id = ? AND {ACTIVE_LEASE}"
	);

	let res = sqlx::query(&sql)
		.bind(next_status)
		.bind(attempts)
		.bind(next_status)
		.bind(delay_secs)
		.bind(&truncated_err)
		.bind(&job.id)
		.bind(&job.lease_id)
		.execute(db)
		.await;

	let moved = dead && res.map(|r| r.rows_affected() > 0).unwrap_or(false);
	if moved {
		tracing::error!(job_id = %job.id, attempts, "async-worker job moved to DLQ");
	}
	moved
}