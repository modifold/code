use crate::{
	clients::db::{row_i64, row_opt_str, row_str},
	clients::storage::{normalize_object_key, public_cdn_url, StorageScope},
	error::AppError,
	middleware::{auth::AuthUser, project_access::require_moderator},
	state::AppState,
	utils::{
		argus::{
			argus_moderation_status, can_approve_scanned_version, matches_artifact_bytes,
			matches_artifact_identity,
		},
		game_version_branches::normalize_game_version_branches,
		pagination::{normalize_enum, normalize_search, parse_pagination},
		project_cache::bump_project_cache_version,
		sanitize::sanitize_plain_text,
		storage_cleanup::{queue_storage_delete_tx, queue_unclaimed_version_object},
		version_notifications::{
			fanout_version_release_notifications_tx, insert_notification_row,
		},
	},
};
use actix_web::{get, http::StatusCode, post, web, HttpRequest, HttpResponse};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

const DEFAULT_ICON: &str = "https://modifold.com/images/no-project-icon.svg";

fn ensure_argus(req: &HttpRequest, state: &AppState) -> Result<(), AppError> {
	let header = req
		.headers()
		.get("authorization")
		.and_then(|v| v.to_str().ok())
		.unwrap_or("");
	let token = header.strip_prefix("Bearer ").unwrap_or("");
	let secret = secrecy::ExposeSecret::expose_secret(&state.config.argus_shared_secret);
	if secret.is_empty() || !crate::utils::security::constant_time_eq(token, secret) {
		return Err(AppError::forbidden("Forbidden"));
	}
	Ok(())
}

fn parse_json_array(raw: Option<&str>) -> Vec<String> {
	let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
		return Vec::new();
	};
	serde_json::from_str::<Vec<Value>>(s)
		.unwrap_or_default()
		.into_iter()
		.filter_map(|v| v.as_str().map(str::to_string))
		.collect()
}

fn parse_json_value(raw: Option<&str>) -> Option<Value> {
	let s = raw.map(str::trim).filter(|s| !s.is_empty())?;
	serde_json::from_str::<Value>(s).ok()
}

#[post("/argus/versions/{versionId}/report")]
pub async fn argus_version_report(
	path: web::Path<String>,
	body: web::Json<Value>,
	req: HttpRequest,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	ensure_argus(&req, &state)?;
	let version_id = path.into_inner();
	let verdict = body
		.get("verdict")
		.and_then(|v| v.as_str())
		.map(str::trim)
		.unwrap_or("");
	if !matches!(verdict, "approved" | "needs_review" | "blocked" | "error") {
		return Err(AppError::bad_request("Invalid Argus verdict"));
	}

	let reason = body
		.get("reason")
		.and_then(|v| v.as_str())
		.map(|s| sanitize_plain_text(s, true))
		.filter(|s| !s.is_empty());
	let raw_report = body.get("report");
	let report_str = raw_report.and_then(|r| {
		if r.is_null() {
			None
		} else if let Some(s) = r.as_str() {
			Some(s.to_string())
		} else {
			serde_json::to_string(r).ok()
		}
	});
	let parsed_report = raw_report.and_then(|r| {
		if r.is_null() {
			None
		} else if let Some(s) = r.as_str() {
			serde_json::from_str::<Value>(s).ok()
		} else {
			Some(r.clone())
		}
	});

	let report_err = parsed_report
		.as_ref()
		.and_then(|r| r.get("error"))
		.and_then(|v| v.as_str());
	let raw_report_str = raw_report.and_then(|v| v.as_str());
	let combined = [reason.as_deref(), raw_report_str, report_err]
		.into_iter()
		.flatten()
		.collect::<Vec<_>>()
		.join(" ");
	let notification_failure =
		verdict == "error" && combined.to_lowercase().contains("telegram notification failed");
	let status = argus_moderation_status(verdict, notification_failure);
	let moderation_reason = if notification_failure {
		Some("Argus notification failed after scan. Manual review is required.".to_string())
	} else {
		reason
	};

	let ver = sqlx::query(
		"SELECT id, quarantine_key, file_url, file_sha256, file_size \
		 FROM project_versions WHERE id = ? LIMIT 1",
	)
	.bind(&version_id)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Version not found"))?;

	let q_key = row_opt_str(&ver, "quarantine_key");
	let f_url = row_opt_str(&ver, "file_url");
	let f_sha = row_opt_str(&ver, "file_sha256");
	let f_size = row_i64(&ver, "file_size");

	if !matches_artifact_identity(parsed_report.as_ref(), q_key.as_deref(), f_url.as_deref()) {
		return Ok(HttpResponse::Ok().json(json!({ "success": true, "ignored": true })));
	}

	let content_mismatch = status != "error"
		&& !matches_artifact_bytes(parsed_report.as_ref(), f_sha.as_deref(), f_size);

	let final_status = if content_mismatch { "error" } else { status };
	let final_reason = if content_mismatch {
		Some("Argus content does not match the uploaded archive".to_string())
	} else {
		moderation_reason
	};

	sqlx::query(
		"UPDATE project_versions \
		 SET moderation_status = ?, moderation_reason = ?, argus_report = ?, scanned_at = NOW() \
		 WHERE id = ? AND moderation_status IN ('pending', 'scanning') \
		 AND quarantine_key <=> ? AND file_url <=> ? AND file_sha256 <=> ?",
	)
	.bind(final_status)
	.bind(&final_reason)
	.bind(&report_str)
	.bind(&version_id)
	.bind(&q_key)
	.bind(&f_url)
	.bind(&f_sha)
	.execute(&state.db)
	.await?;

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[derive(Deserialize)]
pub struct TechnicalReviewQuery {
	pub search: Option<String>,
	pub status: Option<String>,
	pub sort: Option<String>,
	pub page: Option<String>,
	pub limit: Option<String>,
}

#[get("/technical-review")]
pub async fn list_technical_review(
	query: web::Query<TechnicalReviewQuery>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	require_moderator(&state, auth.0.id).await?;

	let search = normalize_search(query.search.as_deref(), 80);
	let status = normalize_enum(
		query.status.as_deref(),
		&["needs_review", "pending", "scanning", "blocked", "error", "all"],
		"needs_review",
		"status",
		true,
	)?;
	let sort = normalize_enum(
		query.sort.as_deref(),
		&["oldest", "newest"],
		"oldest",
		"sort option",
		true,
	)?;
	let pag = parse_pagination(
		query.limit.as_deref(),
		query.page.as_deref(),
		None,
		None,
		20,
		100,
		false,
	)?;

	let mut where_parts: Vec<String> = Vec::new();
	let mut binds: Vec<String> = Vec::new();
	if status != "all" {
		where_parts.push("v.moderation_status = ?".to_string());
		binds.push(status);
	} else {
		where_parts.push(
			"v.moderation_status IN ('pending', 'scanning', 'needs_review', 'blocked', 'error')"
				.to_string(),
		);
	}
	if !search.is_empty() {
		let q = format!("%{search}%");
		where_parts
			.push("(p.title LIKE ? OR p.slug LIKE ? OR v.version_number LIKE ? OR v.id LIKE ?)".to_string());
		binds.push(q.clone());
		binds.push(q.clone());
		binds.push(q.clone());
		binds.push(q);
	}

	let where_sql = if where_parts.is_empty() {
		String::new()
	} else {
		format!("WHERE {}", where_parts.join(" AND "))
	};
	let dir = if sort == "newest" { "DESC" } else { "ASC" };

	let list_sql = format!(
		"SELECT v.id, v.project_id, v.version_number, v.changelog, v.release_channel, \
		 v.file_url, v.quarantine_key, v.file_size, v.downloads, \
		 DATE_FORMAT(v.created_at, '%Y-%m-%dT%H:%i:%sZ') AS created_at, \
		 v.game_versions, v.moderation_status, v.moderation_reason, v.argus_report, \
		 DATE_FORMAT(v.scan_requested_at, '%Y-%m-%dT%H:%i:%sZ') AS scan_requested_at, \
		 DATE_FORMAT(v.scanned_at, '%Y-%m-%dT%H:%i:%sZ') AS scanned_at, \
		 p.slug AS project_slug, p.title AS project_title, p.summary AS project_summary, \
		 p.icon_url AS project_icon_url, p.project_type, p.user_id AS project_owner_user_id, \
		 u.username AS owner_username, u.slug AS owner_slug \
		 FROM project_versions v \
		 INNER JOIN projects p ON p.id = v.project_id \
		 LEFT JOIN users u ON u.id = p.user_id \
		 {where_sql} ORDER BY v.created_at {dir}, v.id {dir} LIMIT ? OFFSET ?"
	);

	let mut q = sqlx::query(&list_sql);
	for b in &binds {
		q = q.bind(b);
	}
	let rows = q.bind(pag.limit).bind(pag.offset).fetch_all(&state.db).await?;

	let count_sql = format!(
		"SELECT COUNT(*) AS total FROM project_versions v \
		 INNER JOIN projects p ON p.id = v.project_id {where_sql}"
	);
	let mut cq = sqlx::query(&count_sql);
	for b in &binds {
		cq = cq.bind(b);
	}
	let total = row_i64(&cq.fetch_one(&state.db).await?, "total");

	let mut versions = Vec::with_capacity(rows.len());
	for r in rows {
		let file_url = match row_opt_str(&r, "file_url") {
			Some(u) if !u.is_empty() => Some(u),
			_ => match row_opt_str(&r, "quarantine_key") {
				Some(qk) if !qk.is_empty() => state
					.storage
					.presign_get_url(StorageScope::Private, &qk, 3600, None)
					.await
					.ok(),
				_ => None,
			},
		};
		let gv_raw = parse_json_array(row_opt_str(&r, "game_versions").as_deref());
		let game_versions = normalize_game_version_branches(&gv_raw);
		versions.push(json!({
			"id": row_str(&r, "id"),
			"project_id": row_str(&r, "project_id"),
			"project_slug": row_str(&r, "project_slug"),
			"project_title": row_str(&r, "project_title"),
			"project_summary": row_opt_str(&r, "project_summary"),
			"project_icon_url": row_opt_str(&r, "project_icon_url").filter(|s| !s.is_empty()).unwrap_or_else(|| DEFAULT_ICON.to_string()),
			"project_type": row_opt_str(&r, "project_type"),
			"owner_username": row_opt_str(&r, "owner_username"),
			"owner_slug": row_opt_str(&r, "owner_slug"),
			"version_number": row_str(&r, "version_number"),
			"changelog": row_opt_str(&r, "changelog"),
			"release_channel": row_opt_str(&r, "release_channel"),
			"file_url": file_url,
			"file_size": row_i64(&r, "file_size"),
			"downloads": row_i64(&r, "downloads"),
			"created_at": row_opt_str(&r, "created_at"),
			"game_versions": game_versions,
			"moderation_status": row_str(&r, "moderation_status"),
			"moderation_reason": row_opt_str(&r, "moderation_reason"),
			"argus_report": parse_json_value(row_opt_str(&r, "argus_report").as_deref()),
			"scan_requested_at": row_opt_str(&r, "scan_requested_at"),
			"scanned_at": row_opt_str(&r, "scanned_at"),
		}));
	}

	Ok(HttpResponse::Ok().json(json!({
		"versions": versions,
		"totalPages": (((total as f64) / (pag.limit as f64)).ceil() as i64).max(1),
		"currentPage": pag.page,
		"totalVersions": total,
	})))
}

#[post("/technical-review/{versionId}/decision")]
pub async fn decide_technical_review(
	path: web::Path<String>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	require_moderator(&state, auth.0.id).await?;
	let version_id = path.into_inner();
	let decision = body
		.get("decision")
		.and_then(|v| v.as_str())
		.map(str::trim)
		.unwrap_or("");
	let reason = body
		.get("reason")
		.and_then(|v| v.as_str())
		.map(|s| sanitize_plain_text(s, true))
		.unwrap_or_default();

	if !matches!(decision, "approved" | "blocked") {
		return Err(AppError::bad_request("Invalid decision"));
	}
	if decision == "blocked" && reason.is_empty() {
		return Err(AppError::bad_request("Reason is required"));
	}

	let ver = sqlx::query(
		"SELECT v.id, v.project_id, v.file_url, v.quarantine_key, v.moderation_status, \
		 DATE_FORMAT(v.scanned_at, '%Y-%m-%dT%H:%i:%sZ') AS scanned_at, v.argus_report, \
		 p.slug AS project_slug, p.user_id AS project_owner_user_id \
		 FROM project_versions v INNER JOIN projects p ON p.id = v.project_id \
		 WHERE v.id = ? LIMIT 1",
	)
	.bind(&version_id)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Version not found"))?;

	let pid = row_str(&ver, "project_id");
	let pslug = row_str(&ver, "project_slug");
	let owner_uid = row_i64(&ver, "project_owner_user_id");
	let prev_status = row_str(&ver, "moderation_status");
	let prev_file_url = row_opt_str(&ver, "file_url");
	let prev_q_key = row_opt_str(&ver, "quarantine_key");
	let prev_scanned_at = row_opt_str(&ver, "scanned_at");
	let prev_report_raw = row_opt_str(&ver, "argus_report");
	let prev_report = parse_json_value(prev_report_raw.as_deref());

	let previously_approved = prev_status == "approved";
	let mut next_q_key = prev_q_key.clone();
	let mut next_file_url = prev_file_url.clone();
	let mut promoted_from_quarantine = false;

	if decision == "approved" && !previously_approved {
		if prev_file_url.is_none() && prev_q_key.is_none() {
			return Err(AppError::conflict("Version file is unavailable"));
		}
		if !can_approve_scanned_version(
			&prev_status,
			prev_scanned_at.as_deref(),
			prev_report.as_ref(),
		) {
			return Err(AppError::conflict(
				"Version must complete the Argus scan before approval",
			));
		}
		if let Some(ref qk) = prev_q_key {
			let norm_qk = normalize_object_key(qk).map_err(|_| AppError::internal("Invalid quarantine key"))?;
			let expected_prefix = format!("quarantine/projects/{pid}/versions/{version_id}/");
			if !norm_qk.starts_with(&expected_prefix) {
				return Err(AppError::internal("Invalid version quarantine key"));
			}
			let fname = norm_qk.rsplit('/').next().unwrap_or("archive.jar");
			let dest_key = format!("projects/{pid}/versions/{version_id}/{}/{fname}", Uuid::new_v4());
			queue_unclaimed_version_object(&state.db, &version_id, &dest_key, "public").await?;

			let bytes = state
				.storage
				.get_bytes(StorageScope::Private, &norm_qk)
				.await
				.map_err(AppError::internal)?;
			state
				.storage
				.put_bytes(StorageScope::Public, &dest_key, bytes, None, None)
				.await
				.map_err(AppError::internal)?;

			next_file_url = Some(public_cdn_url(&dest_key));
			next_q_key = None;
			promoted_from_quarantine = true;
		}
	}

	if decision == "blocked" {
		if let Some(ref pub_url) = prev_file_url {
			let pub_key = pub_url
				.strip_prefix("https://cdn.modifold.com/")
				.unwrap_or(pub_url.as_str());
			if !pub_key.starts_with(&format!("projects/{pid}/")) {
				return Err(AppError::conflict("Cannot relocate the published archive"));
			}
			if next_q_key.is_none() {
				let fname = pub_key.rsplit('/').next().unwrap_or("archive.jar");
				let dest_key = format!(
					"quarantine/projects/{pid}/versions/{version_id}/{}/{fname}",
					Uuid::new_v4()
				);
				queue_unclaimed_version_object(&state.db, &version_id, &dest_key, "private").await?;
				let bytes = state
					.storage
					.get_bytes(StorageScope::Public, pub_key)
					.await
					.map_err(AppError::internal)?;
				state
					.storage
					.put_bytes(StorageScope::Private, &dest_key, bytes, None, None)
					.await
					.map_err(AppError::internal)?;
				next_q_key = Some(dest_key);
			}
			next_file_url = None;
		}
	}

	let created_at = Utc::now().timestamp();
	let mut tx = state.db.begin().await?;
	let proj_lock = sqlx::query("SELECT id FROM projects WHERE id = ? FOR UPDATE")
		.bind(&pid)
		.fetch_optional(&mut *tx)
		.await?;
	if proj_lock.is_none() {
		return Err(AppError::not_found("Project not found"));
	}

	let locked_ver = sqlx::query(
		"SELECT moderation_status, file_url, quarantine_key \
		 FROM project_versions WHERE id = ? FOR UPDATE",
	)
	.bind(&version_id)
	.fetch_optional(&mut *tx)
	.await?
	.ok_or_else(|| AppError::not_found("Version not found"))?;

	if row_str(&locked_ver, "moderation_status") != prev_status
		|| row_opt_str(&locked_ver, "file_url") != prev_file_url
		|| row_opt_str(&locked_ver, "quarantine_key") != prev_q_key
	{
		return Err(AppError::status_msg(
			StatusCode::CONFLICT,
			"Version changed during moderation. Reload and try again.",
		));
	}

	let mod_reason_val = if decision == "blocked" {
		Some(reason.as_str())
	} else {
		None
	};
	sqlx::query(
		"UPDATE project_versions \
		 SET moderation_status = ?, moderation_reason = ?, moderated_by = ?, moderated_at = NOW(), \
		 file_url = ?, quarantine_key = ? WHERE id = ?",
	)
	.bind(decision)
	.bind(mod_reason_val)
	.bind(auth.0.id)
	.bind(&next_file_url)
	.bind(&next_q_key)
	.bind(&version_id)
	.execute(&mut *tx)
	.await?;

	if promoted_from_quarantine {
		if let Some(ref qk) = prev_q_key {
			queue_storage_delete_tx(&mut tx, qk, "private").await?;
		}
	}
	if decision == "blocked" && prev_file_url != next_file_url {
		if let Some(ref old_url) = prev_file_url {
			if let Some(old_key) = old_url.strip_prefix("https://cdn.modifold.com/") {
				if old_key.starts_with(&format!("projects/{pid}/")) {
					queue_storage_delete_tx(&mut tx, old_key, "public").await?;
				}
			}
		}
	}

	if decision == "approved" && !previously_approved {
		sqlx::query("UPDATE projects SET updated_at = NOW() WHERE id = ?")
			.bind(&pid)
			.execute(&mut *tx)
			.await?;
		fanout_version_release_notifications_tx(&mut tx, owner_uid, &pid, &version_id, created_at)
			.await?;
	}

	let log_action = if decision == "approved" {
		"approved"
	} else {
		"rejected"
	};
	let log_reason = if decision == "blocked" {
		reason.as_str()
	} else {
		"Version approved by technical review"
	};
	sqlx::query(
		"INSERT INTO project_moderation_logs (project_id, action, moderator_id, reason, created_at) \
		 VALUES (?, ?, ?, ?, NOW())",
	)
	.bind(&pid)
	.bind(log_action)
	.bind(auth.0.id)
	.bind(log_reason)
	.execute(&mut *tx)
	.await?;

	tx.commit().await?;

	if decision == "approved" && !previously_approved {
		bump_project_cache_version(&state.redis, &pslug).await;
	}

	let owner_event = if decision == "approved" {
		"project_version_approved"
	} else {
		"project_version_rejected"
	};
	if owner_uid > 0 {
		let _ = insert_notification_row(
			&state.db,
			owner_uid,
			owner_uid,
			owner_event,
			"project_version",
			&version_id,
			created_at,
		)
		.await;
	}

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}