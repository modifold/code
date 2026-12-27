use crate::{
	clients::clickhouse::ClickHouseClient,
	error::AppError,
	utils::{
		async_jobs::{enqueue_job_tx, AsyncJob},
		storage_cleanup::queue_storage_prefix_delete_tx,
	},
};
use chrono::Utc;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::{MySql, Transaction};

pub const PROJECT_ANALYTICS_DELETE_JOB: &str = "analytics.project.delete";

pub async fn delete_projects_tx(
	tx: &mut Transaction<'_, MySql>,
	has_clickhouse: bool,
	projects: &[(String, String)],
) -> Result<(), AppError> {
	if projects.is_empty() {
		return Ok(());
	}

	let ids: Vec<&str> = projects.iter().map(|(id, _)| id.as_str()).collect();
	let slugs: Vec<&str> = projects
		.iter()
		.map(|(_, s)| s.as_str())
		.filter(|s| !s.is_empty())
		.collect();

	for id in &ids {
		queue_storage_prefix_delete_tx(tx, &format!("projects/{id}"), "public").await?;
		queue_storage_prefix_delete_tx(tx, &format!("quarantine/projects/{id}"), "private").await?;
	}

	let ph = ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");

	for table in ["project_versions", "project_gallery", "project_likes"] {
		let sql = format!("DELETE FROM {table} WHERE project_id IN ({ph})");
		let mut q = sqlx::query(&sql);
		for id in &ids {
			q = q.bind(*id);
		}
		q.execute(&mut **tx).await?;
	}

	let ad_sql = format!("DELETE FROM project_ad_impressions WHERE project_id IN ({ph})");
	let mut ad_q = sqlx::query(&ad_sql);
	for id in &ids {
		ad_q = ad_q.bind(*id);
	}
	if let Err(err) = ad_q.execute(&mut **tx).await {
		if !err.to_string().contains("doesn't exist") {
			return Err(err.into());
		}
	}

	let notif_sql = format!(
		"DELETE FROM notification_events \
		 WHERE event_type = 'project_collaboration_invite' AND object_type = 'project' AND object_id IN ({ph})"
	);
	let mut nq = sqlx::query(&notif_sql);
	for id in &ids {
		nq = nq.bind(*id);
	}
	nq.execute(&mut **tx).await?;

	let proj_sql = format!("DELETE FROM projects WHERE id IN ({ph})");
	let mut pq = sqlx::query(&proj_sql);
	for id in &ids {
		pq = pq.bind(*id);
	}
	pq.execute(&mut **tx).await?;

	if has_clickhouse && !slugs.is_empty() {
		let cutoff = Utc::now().timestamp();
		let mut hasher = Sha256::new();
		hasher.update(json!([ids, cutoff]).to_string().as_bytes());
		let sig = hex::encode(hasher.finalize());
		enqueue_job_tx(
			tx,
			PROJECT_ANALYTICS_DELETE_JOB,
			&format!("analytics:delete:{sig}"),
			&json!({ "slugs": slugs, "cutoff": cutoff }),
			10,
			None,
		)
		.await?;
	}

	Ok(())
}

pub async fn delete_project_analytics(
	clickhouse: Option<&ClickHouseClient>,
	job: &AsyncJob,
) -> Result<(), AppError> {
	let Some(ch) = clickhouse else {
		return Err(AppError::internal("ClickHouse is required to clean up project analytics"));
	};
	let slugs: Vec<String> = job
		.payload
		.get("slugs")
		.and_then(|v| v.as_array())
		.map(|arr| {
			arr.iter()
				.filter_map(|v| v.as_str().map(str::to_string))
				.collect()
		})
		.unwrap_or_default();
	let cutoff = job
		.payload
		.get("cutoff")
		.and_then(|v| v.as_i64())
		.unwrap_or(0);
	if slugs.is_empty() {
		return Ok(());
	}

	let escaped_slugs = slugs
		.iter()
		.map(|s| format!("'{}'", s.replace('\'', "''")))
		.collect::<Vec<_>>()
		.join(", ");

	let sql = format!(
		"ALTER TABLE project_events DELETE WHERE project_slug IN ({escaped_slugs}) \
		 AND created_at <= toDateTime({cutoff}) SETTINGS mutations_sync = 1"
	);
	ch.command(&sql).await.map_err(AppError::internal)
}