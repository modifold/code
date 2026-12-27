use crate::{
	clients::db::{row_i64, row_opt_str, row_str},
	error::AppError,
	middleware::{auth::AuthUser, project_access::require_moderator},
	state::AppState,
	utils::{
		achievements::{award_achievement_to_user, codes},
		pagination::{normalize_enum, normalize_search, parse_pagination},
		project_details::normalize_project_type,
		sanitize::sanitize_plain_text,
	},
};
use actix_web::{get, post, web, HttpResponse};
use serde::Deserialize;
use serde_json::{json, Value};

const DEFAULT_ICON: &str = "https://modifold.com/images/no-project-icon.svg";

#[derive(Deserialize)]
pub struct ModerationProjectsQuery {
	pub search: Option<String>,
	#[serde(rename = "type")]
	pub project_type: Option<String>,
	pub sort: Option<String>,
	pub page: Option<String>,
	pub limit: Option<String>,
}

#[get("")]
pub async fn list_moderation_projects(
	query: web::Query<ModerationProjectsQuery>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	require_moderator(&state, auth.0.id).await?;

	let search = normalize_search(query.search.as_deref(), 80);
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
		50,
		false,
	)?;
	let normalized_type = match query.project_type.as_deref() {
		Some(t) if !t.is_empty() => {
			Some(normalize_project_type(t).ok_or_else(|| AppError::bad_request("Invalid project type"))?)
		}
		_ => None,
	};

	let mut where_parts = vec!["status IN ('queued', 'pending')".to_string()];
	let mut binds: Vec<String> = Vec::new();
	if !search.is_empty() {
		where_parts.push("title LIKE ?".to_string());
		binds.push(format!("%{search}%"));
	}
	if let Some(nt) = normalized_type {
		where_parts.push("project_type = ?".to_string());
		binds.push(nt.to_string());
	}
	let where_sql = where_parts.join(" AND ");
	let order_sql = if sort == "newest" {
		"ORDER BY created_at DESC, id DESC"
	} else {
		"ORDER BY created_at ASC, id ASC"
	};

	let list_sql = format!(
		"SELECT id, slug, title, summary, project_type, status, visibility, \
		 DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%sZ') AS created_at, icon_url, tags \
		 FROM projects WHERE {where_sql} {order_sql} LIMIT ? OFFSET ?"
	);
	let mut q = sqlx::query(&list_sql);
	for b in &binds {
		q = q.bind(b);
	}
	let rows = q.bind(pag.limit).bind(pag.offset).fetch_all(&state.db).await?;

	let count_sql = format!("SELECT COUNT(*) AS total FROM projects WHERE {where_sql}");
	let mut cq = sqlx::query(&count_sql);
	for b in &binds {
		cq = cq.bind(b);
	}
	let total = row_i64(&cq.fetch_one(&state.db).await?, "total");

	let projects: Vec<Value> = rows
		.iter()
		.map(|r| {
			json!({
				"id": row_str(r, "id"),
				"slug": row_str(r, "slug"),
				"title": row_str(r, "title"),
				"summary": row_opt_str(r, "summary"),
				"project_type": row_opt_str(r, "project_type"),
				"status": row_str(r, "status"),
				"visibility": row_str(r, "visibility"),
				"created_at": row_opt_str(r, "created_at"),
				"icon_url": row_opt_str(r, "icon_url").filter(|s| !s.is_empty()).unwrap_or_else(|| DEFAULT_ICON.to_string()),
				"tags": row_opt_str(r, "tags"),
			})
		})
		.collect();

	Ok(HttpResponse::Ok().json(json!({
		"projects": projects,
		"totalPages": ((total as f64) / (pag.limit as f64)).ceil() as i64,
		"currentPage": pag.page,
		"totalProjects": total,
	})))
}

#[post("/{id}/moderate")]
pub async fn moderate_project(
	path: web::Path<String>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	require_moderator(&state, auth.0.id).await?;
	let id = path.into_inner();
	let status = body.get("status").and_then(|v| v.as_str()).unwrap_or("");
	if !matches!(status, "approved" | "rejected") {
		return Err(AppError::bad_request("Invalid status"));
	}
	let send_discord = body
		.get("sendDiscordNotification")
		.and_then(|v| v.as_bool())
		.unwrap_or(false);
	let reason_clean = body
		.get("reason")
		.and_then(|v| v.as_str())
		.map(|s| sanitize_plain_text(s, true))
		.filter(|s| !s.is_empty());

	let before = sqlx::query("SELECT status, visibility FROM projects WHERE id = ? LIMIT 1")
		.bind(&id)
		.fetch_optional(&state.db)
		.await?;
	let should_notify = status == "approved"
		&& send_discord
		&& before.as_ref().and_then(|r| row_opt_str(r, "status")).as_deref() != Some("approved")
		&& before
			.as_ref()
			.and_then(|r| row_opt_str(r, "visibility"))
			.as_deref()
			!= Some("unlisted");

	sqlx::query("UPDATE projects SET status = ? WHERE id = ?")
		.bind(status)
		.bind(&id)
		.execute(&state.db)
		.await?;

	sqlx::query(
		"INSERT INTO project_moderation_logs (project_id, action, moderator_id, reason, created_at) \
		 VALUES (?, ?, ?, ?, NOW())",
	)
	.bind(&id)
	.bind(status)
	.bind(auth.0.id)
	.bind(&reason_clean)
	.execute(&state.db)
	.await?;

	if status == "approved" {
		if let Ok(Some(proj)) = sqlx::query(
			"SELECT p.id, p.user_id, p.slug, p.title, p.summary, p.icon_url, p.project_type, u.username \
			 FROM projects p LEFT JOIN users u ON p.user_id = u.id WHERE p.id = ? LIMIT 1",
		)
		.bind(&id)
		.fetch_optional(&state.db)
		.await
		{
			let pid = row_str(&proj, "id");
			let owner_uid = row_i64(&proj, "user_id");
			let _ = award_achievement_to_user(
				&state.db,
				owner_uid,
				codes::FIRST_PROJECT,
				Some("project"),
				Some(&pid),
				Some(auth.0.id),
				None,
			)
			.await;

			if should_notify {
				let ptype = row_opt_str(&proj, "project_type").unwrap_or_else(|| "mod".to_string());
				let seg = match ptype.as_str() {
					"modpack" => "modpack",
					"world" => "world",
					"prefab" => "prefab",
					_ => "mod",
				};
				let pslug = row_str(&proj, "slug");
				let payload = json!({
					"apiKey": secrecy::ExposeSecret::expose_secret(&state.config.hytale_modding_api_key),
					"type": "New",
					"title": row_str(&proj, "title"),
					"description": row_opt_str(&proj, "summary"),
					"iconLink": row_opt_str(&proj, "icon_url").filter(|s| !s.is_empty()).unwrap_or_else(|| DEFAULT_ICON.to_string()),
					"modLink": format!("https://modifold.com/{seg}/{pslug}"),
					"developerName": row_opt_str(&proj, "username").unwrap_or_else(|| "Unknown".to_string()),
				});
				let _ = state
					.http
					.post("https://api.hytalemodd.ing/published-mod")
					.json(&payload)
					.send()
					.await;
			}
		}
	}

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[derive(Deserialize)]
pub struct ReportsListQuery {
	pub search: Option<String>,
	pub status: Option<String>,
	pub reason: Option<String>,
	pub sort: Option<String>,
	pub page: Option<String>,
	pub limit: Option<String>,
}

#[get("/reports")]
pub async fn list_reports(
	query: web::Query<ReportsListQuery>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	require_moderator(&state, auth.0.id).await?;

	let search = normalize_search(query.search.as_deref(), 80);
	let status = normalize_enum(
		query.status.as_deref(),
		&["open", "resolved", "dismissed", "all"],
		"open",
		"report status",
		true,
	)?;
	let reason = {
		let r = normalize_search(query.reason.as_deref(), 64);
		if r.is_empty() { "all".to_string() } else { r }
	};
	let sort = normalize_enum(
		query.sort.as_deref(),
		&["newest", "oldest"],
		"newest",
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
		where_parts.push("pr.status = ?".to_string());
		binds.push(status);
	}
	if reason != "all" {
		where_parts.push("pr.reason_code = ?".to_string());
		binds.push(reason);
	}
	if !search.is_empty() {
		let q = format!("%{search}%");
		where_parts.push(
			"(p.title LIKE ? OR p.slug LIKE ? OR reporter.username LIKE ? OR pr.comment LIKE ?)"
				.to_string(),
		);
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
	let order_sql = if sort == "oldest" {
		"ORDER BY pr.created_at ASC, pr.id ASC"
	} else {
		"ORDER BY pr.created_at DESC, pr.id DESC"
	};

	let list_sql = format!(
		"SELECT pr.id, pr.project_id, pr.project_slug, \
		 COALESCE(p.title, pr.project_title_snapshot) AS project_title, \
		 p.project_type, pr.reason_code, pr.comment, pr.status, \
		 DATE_FORMAT(pr.created_at, '%Y-%m-%dT%H:%i:%sZ') AS created_at, \
		 DATE_FORMAT(pr.updated_at, '%Y-%m-%dT%H:%i:%sZ') AS updated_at, \
		 DATE_FORMAT(pr.resolved_at, '%Y-%m-%dT%H:%i:%sZ') AS resolved_at, \
		 pr.moderator_note, pr.reporter_user_id, \
		 reporter.username AS reporter_username, reporter.slug AS reporter_slug, reporter.avatar AS reporter_avatar, \
		 pr.resolved_by_user_id, resolver.username AS resolver_username \
		 FROM project_reports pr \
		 LEFT JOIN projects p ON BINARY p.id = BINARY pr.project_id \
		 LEFT JOIN users reporter ON BINARY reporter.id = BINARY pr.reporter_user_id \
		 LEFT JOIN users resolver ON BINARY resolver.id = BINARY pr.resolved_by_user_id \
		 {where_sql} {order_sql} LIMIT ? OFFSET ?"
	);

	let mut q = sqlx::query(&list_sql);
	for b in &binds {
		q = q.bind(b);
	}
	let rows = q.bind(pag.limit).bind(pag.offset).fetch_all(&state.db).await?;

	let count_sql = format!(
		"SELECT COUNT(*) AS total FROM project_reports pr \
		 LEFT JOIN projects p ON BINARY p.id = BINARY pr.project_id \
		 LEFT JOIN users reporter ON BINARY reporter.id = BINARY pr.reporter_user_id \
		 {where_sql}"
	);
	let mut cq = sqlx::query(&count_sql);
	for b in &binds {
		cq = cq.bind(b);
	}
	let total = row_i64(&cq.fetch_one(&state.db).await?, "total");

	let reports: Vec<Value> = rows
		.iter()
		.map(|r| {
			json!({
				"id": row_i64(r, "id"),
				"project_id": row_str(r, "project_id"),
				"project_slug": row_str(r, "project_slug"),
				"project_title": row_opt_str(r, "project_title"),
				"project_type": row_opt_str(r, "project_type"),
				"reason_code": row_str(r, "reason_code"),
				"comment": row_opt_str(r, "comment"),
				"status": row_str(r, "status"),
				"created_at": row_opt_str(r, "created_at"),
				"updated_at": row_opt_str(r, "updated_at"),
				"resolved_at": row_opt_str(r, "resolved_at"),
				"moderator_note": row_opt_str(r, "moderator_note"),
				"reporter_user_id": row_i64(r, "reporter_user_id"),
				"reporter_username": row_opt_str(r, "reporter_username"),
				"reporter_slug": row_opt_str(r, "reporter_slug"),
				"reporter_avatar": row_opt_str(r, "reporter_avatar"),
				"resolved_by_user_id": sqlx::Row::try_get::<Option<i64>, _>(r, "resolved_by_user_id").ok().flatten(),
				"resolver_username": row_opt_str(r, "resolver_username"),
			})
		})
		.collect();

	Ok(HttpResponse::Ok().json(json!({
		"reports": reports,
		"totalPages": (((total as f64) / (pag.limit as f64)).ceil() as i64).max(1),
		"currentPage": pag.page,
		"totalReports": total,
	})))
}

#[post("/reports/{id}/decision")]
pub async fn decide_report(
	path: web::Path<i64>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	require_moderator(&state, auth.0.id).await?;
	let report_id = path.into_inner();
	let status = body
		.get("status")
		.and_then(|v| v.as_str())
		.map(str::trim)
		.unwrap_or("");
	if !matches!(status, "resolved" | "dismissed") {
		return Err(AppError::bad_request("Invalid decision status"));
	}

	let note_clean = body
		.get("moderator_note")
		.and_then(|v| v.as_str())
		.map(|s| sanitize_plain_text(s, true))
		.filter(|s| !s.is_empty());
	if let Some(ref n) = note_clean {
		if n.chars().count() > 1000 {
			return Err(AppError::bad_request("Moderator note too long"));
		}
	}

	let exists = sqlx::query("SELECT id FROM project_reports WHERE id = ? LIMIT 1")
		.bind(report_id)
		.fetch_optional(&state.db)
		.await?;
	if exists.is_none() {
		return Err(AppError::not_found("Report not found"));
	}

	sqlx::query(
		"UPDATE project_reports \
		 SET status = ?, moderator_note = ?, resolved_by_user_id = ?, resolved_at = NOW(), updated_at = NOW() \
		 WHERE id = ?",
	)
	.bind(status)
	.bind(&note_clean)
	.bind(auth.0.id)
	.bind(report_id)
	.execute(&state.db)
	.await?;

	let updated = sqlx::query(
		"SELECT id, status, moderator_note, \
		 DATE_FORMAT(resolved_at, '%Y-%m-%dT%H:%i:%sZ') AS resolved_at, resolved_by_user_id \
		 FROM project_reports WHERE id = ? LIMIT 1",
	)
	.bind(report_id)
	.fetch_one(&state.db)
	.await?;

	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"report": {
			"id": row_i64(&updated, "id"),
			"status": row_str(&updated, "status"),
			"moderator_note": row_opt_str(&updated, "moderator_note"),
			"resolved_at": row_opt_str(&updated, "resolved_at"),
			"resolved_by_user_id": row_i64(&updated, "resolved_by_user_id"),
		}
	})))
}