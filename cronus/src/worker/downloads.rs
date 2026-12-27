use crate::{
	clients::db::{row_i64, row_json, row_opt_str, row_str},
	error::AppError,
	state::AppState,
	utils::{
		achievements::award_project_download_achievements,
		async_jobs::{complete_jobs, AsyncJob, ACTIVE_LEASE},
		project_cache::bump_project_cache_version,
	},
};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::collections::HashMap;

async fn apply_download_counters(state: &AppState, jobs: &[AsyncJob]) -> Result<(), AppError> {
	let job_ids: Vec<String> = jobs.iter().map(|j| j.id.clone()).collect();
	if job_ids.is_empty() {
		return Ok(());
	}
	let lease_id = &jobs[0].lease_id;
	let ph = job_ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
	let check_sql = format!(
		"SELECT id FROM async_jobs \
		 WHERE id IN ({ph}) AND counters_applied_at IS NULL AND {ACTIVE_LEASE}"
	);
	let mut cq = sqlx::query(&check_sql);
	for id in &job_ids {
		cq = cq.bind(id);
	}
	cq = cq.bind(lease_id);
	let pending_rows = cq.fetch_all(&state.db).await?;
	if pending_rows.is_empty() {
		return Ok(());
	}

	let pending_set: std::collections::HashSet<String> =
		pending_rows.iter().map(|r| row_str(r, "id")).collect();
	let pending_jobs: Vec<&AsyncJob> = jobs
		.iter()
		.filter(|j| pending_set.contains(&j.id))
		.collect();

	let mut by_project: HashMap<String, Vec<&AsyncJob>> = HashMap::new();
	for j in &pending_jobs {
		let pid = j
			.payload
			.get("projectId")
			.and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())))
			.unwrap_or_default();
		if !pid.is_empty() {
			by_project.entry(pid).or_default().push(j);
		}
	}

	let mut tx = state.db.begin().await?;
	for (pid, pjobs) in &by_project {
		let proj = sqlx::query("SELECT downloads FROM projects WHERE id = ? FOR UPDATE")
			.bind(pid)
			.fetch_optional(&mut *tx)
			.await?;
		let prev_downloads = proj.as_ref().map(|r| row_i64(r, "downloads")).unwrap_or(0);
		let mut by_version: HashMap<String, i64> = HashMap::new();
		for j in pjobs {
			let vid = j
				.payload
				.get("versionId")
				.and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())))
				.unwrap_or_default();
			if !vid.is_empty() {
				*by_version.entry(vid).or_insert(0) += 1;
			}
		}

		for (vid, cnt) in &by_version {
			sqlx::query("UPDATE project_versions SET downloads = downloads + ? WHERE id = ?")
				.bind(*cnt)
				.bind(vid)
				.execute(&mut *tx)
				.await?;
		}

		let total_add = pjobs.len() as i64;
		sqlx::query("UPDATE projects SET downloads = downloads + ? WHERE id = ?")
			.bind(total_add)
			.bind(pid)
			.execute(&mut *tx)
			.await?;

		let total_downloads = prev_downloads + total_add;
		let result_str = json!({
			"previousDownloads": prev_downloads,
			"totalDownloads": total_downloads,
		})
		.to_string();

		let p_ids: Vec<&str> = pjobs.iter().map(|j| j.id.as_str()).collect();
		let p_ph = p_ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
		let upd_sql = format!(
			"UPDATE async_jobs SET counters_applied_at = UTC_TIMESTAMP(3), result = ? \
			 WHERE id IN ({p_ph}) AND {ACTIVE_LEASE}"
		);
		let mut uq = sqlx::query(&upd_sql).bind(&result_str);
		for id in &p_ids {
			uq = uq.bind(*id);
		}
		uq = uq.bind(lease_id);
		uq.execute(&mut *tx).await?;
	}
	tx.commit().await?;
	Ok(())
}

async fn apply_download_analytics(state: &AppState, jobs: &[AsyncJob]) -> Result<(), AppError> {
	let job_ids: Vec<String> = jobs.iter().map(|j| j.id.clone()).collect();
	if job_ids.is_empty() {
		return Ok(());
	}
	let lease_id = &jobs[0].lease_id;
	let ph = job_ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
	let sql = format!(
		"SELECT id, payload, DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%sZ') AS created_at_str \
		 FROM async_jobs \
		 WHERE id IN ({ph}) AND counters_applied_at IS NOT NULL AND analytics_applied_at IS NULL \
		 AND {ACTIVE_LEASE}"
	);
	let mut q = sqlx::query(&sql);
	for id in &job_ids {
		q = q.bind(id);
	}
	q = q.bind(lease_id);
	let rows = q.fetch_all(&state.db).await?;
	if rows.is_empty() {
		return Ok(());
	}

	let Some(ref ch) = state.clickhouse else {
		return Err(AppError::internal(
			"ClickHouse is required for durable download analytics",
		));
	};

	let mut ch_rows: Vec<Value> = Vec::with_capacity(rows.len());
	let mut row_ids: Vec<String> = Vec::with_capacity(rows.len());

	for r in &rows {
		let jid = row_str(r, "id");
		row_ids.push(jid.clone());
		let payload = row_json(r, "payload").unwrap_or_else(|| json!({}));
		let occurred_raw = payload
			.get("occurredAt")
			.and_then(|v| v.as_str())
			.map(str::to_string)
			.or_else(|| row_opt_str(r, "created_at_str"));
		let created_ts = occurred_raw
			.as_deref()
			.and_then(|s| DateTime::parse_from_rfc3339(s).ok())
			.map(|d| d.timestamp())
			.unwrap_or_else(|| Utc::now().timestamp());

		let version_id = payload
			.get("versionId")
			.and_then(|v| {
				v.as_str()
					.map(str::to_string)
					.or_else(|| v.as_i64().map(|n| n.to_string()))
			})
			.unwrap_or_default();

		ch_rows.push(json!({
			"event_id": jid,
			"created_at": created_ts,
			"project_slug": payload.get("projectSlug").and_then(|v| v.as_str()).unwrap_or(""),
			"version_id": version_id,
			"event_type": "download",
			"ip_address": payload.get("ipAddress").and_then(|v| v.as_str()),
			"country_code": payload.get("countryCode").and_then(|v| v.as_str()),
		}));
	}

	ch.insert_json_each_row("project_events", &ch_rows)
		.await
		.map_err(AppError::internal)?;

	let r_ph = row_ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
	let upd_sql = format!(
		"UPDATE async_jobs SET analytics_applied_at = UTC_TIMESTAMP(3) \
		 WHERE id IN ({r_ph}) AND {ACTIVE_LEASE}"
	);
	let mut uq = sqlx::query(&upd_sql);
	for id in &row_ids {
		uq = uq.bind(id);
	}
	uq = uq.bind(lease_id);
	uq.execute(&state.db).await?;
	Ok(())
}

async fn apply_download_side_effects(state: &AppState, jobs: &[AsyncJob]) -> Result<(), AppError> {
	let job_ids: Vec<String> = jobs.iter().map(|j| j.id.clone()).collect();
	if job_ids.is_empty() {
		return Ok(());
	}
	let lease_id = &jobs[0].lease_id;
	let ph = job_ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
	let sql = format!(
		"SELECT id, payload, result FROM async_jobs \
		 WHERE id IN ({ph}) AND counters_applied_at IS NOT NULL AND side_effects_applied_at IS NULL \
		 AND {ACTIVE_LEASE}"
	);
	let mut q = sqlx::query(&sql);
	for id in &job_ids {
		q = q.bind(id);
	}
	q = q.bind(lease_id);
	let rows = q.fetch_all(&state.db).await?;
	if rows.is_empty() {
		return Ok(());
	}

	let mut by_project: HashMap<String, (String, i64, i64, i64)> = HashMap::new();
	let mut row_ids: Vec<String> = Vec::with_capacity(rows.len());

	for r in &rows {
		row_ids.push(row_str(r, "id"));
		let payload = row_json(r, "payload").unwrap_or_else(|| json!({}));
		let result = row_json(r, "result").unwrap_or_else(|| json!({}));
		let pid_str = payload
			.get("projectId")
			.and_then(|v| {
				v.as_str()
					.map(str::to_string)
					.or_else(|| v.as_i64().map(|n| n.to_string()))
			})
			.unwrap_or_default();
		let pid_num = pid_str.parse::<i64>().unwrap_or(0);
		let pslug = payload
			.get("projectSlug")
			.and_then(|v| v.as_str())
			.unwrap_or("")
			.to_string();
		let uid = payload
			.get("projectUserId")
			.and_then(|v| {
				v.as_i64()
					.or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
			})
			.unwrap_or(0);
		let prev_dl = result
			.get("previousDownloads")
			.and_then(|v| v.as_i64())
			.unwrap_or(0);
		let total_dl = result
			.get("totalDownloads")
			.and_then(|v| v.as_i64())
			.unwrap_or(0);

		by_project
			.entry(pid_str)
			.or_insert((pslug, pid_num, uid, prev_dl.min(total_dl)));
		if let Some(entry) = by_project.get_mut(&pid_num.to_string()) {
			entry.3 = entry.3.max(total_dl);
		}
	}

	for (_pid_str, (pslug, pid_num, uid, total_dl)) in by_project {
		bump_project_cache_version(&state.redis, &pslug).await;
		if pid_num > 0 && uid > 0 {
			let _ = award_project_download_achievements(
				&state.db,
				pid_num,
				uid,
				total_dl.saturating_sub(1),
				total_dl,
			)
			.await;
		}
	}

	let r_ph = row_ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
	let upd_sql = format!(
		"UPDATE async_jobs SET side_effects_applied_at = UTC_TIMESTAMP(3) \
		 WHERE id IN ({r_ph}) AND {ACTIVE_LEASE}"
	);
	let mut uq = sqlx::query(&upd_sql);
	for id in &row_ids {
		uq = uq.bind(id);
	}
	uq = uq.bind(lease_id);
	uq.execute(&state.db).await?;
	Ok(())
}

pub async fn process_download_jobs(state: &AppState, jobs: &[AsyncJob]) -> Result<(), AppError> {
	if jobs.is_empty() {
		return Ok(());
	}
	apply_download_counters(state, jobs).await?;
	apply_download_analytics(state, jobs).await?;
	apply_download_side_effects(state, jobs).await?;

	let job_ids: Vec<String> = jobs.iter().map(|j| j.id.clone()).collect();
	let lease_id = &jobs[0].lease_id;
	let ph = job_ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
	let sql = format!(
		"SELECT id FROM async_jobs WHERE id IN ({ph}) \
		 AND counters_applied_at IS NOT NULL \
		 AND analytics_applied_at IS NOT NULL \
		 AND side_effects_applied_at IS NOT NULL \
		 AND {ACTIVE_LEASE}"
	);
	let mut q = sqlx::query(&sql);
	for id in &job_ids {
		q = q.bind(id);
	}
	q = q.bind(lease_id);
	let done_rows = q.fetch_all(&state.db).await?;
	let done_ids: Vec<String> = done_rows.iter().map(|r| row_str(r, "id")).collect();
	complete_jobs(&state.db, &done_ids, lease_id).await
}