use crate::{
	clients::db::{row_bool, row_i64, row_opt_i64, row_opt_str, row_str},
	error::AppError,
	middleware::{
		auth::{AuthUser, OptionalAuthUser},
		project_access::{get_user_role, is_moderator_role},
	},
	state::AppState,
	utils::{
		organizations::{collaborator_permissions, resolve_project_access},
		pagination::parse_int_param,
		project_details::get_project_by_slug,
		project_visibility::can_read_project,
	},
};
use actix_web::{delete, get, http::StatusCode, patch, post, web, HttpResponse};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

#[derive(Deserialize)]
pub struct IssuesListQuery {
	pub status: Option<String>,
	pub sort: Option<String>,
	pub page: Option<String>,
	pub limit: Option<String>,
}

async fn can_manage_issues(
	state: &AppState,
	pid: &str,
	owner_id: i64,
	user_id: i64,
) -> Result<bool, AppError> {
	let access = resolve_project_access(&state.db, pid, Some(owner_id), user_id).await;
	if access.is_owner || access.has_project_permission(collaborator_permissions::EDIT_DETAILS) {
		return Ok(true);
	}
	let role = get_user_role(&state.db, user_id).await?;
	Ok(is_moderator_role(role.as_deref()))
}

fn format_user_ref(row: &sqlx::mysql::MySqlRow, prefix: &str) -> Value {
	let id = row_i64(row, &format!("{prefix}id"));
	let username = row_str(row, &format!("{prefix}username"));
	let avatar = row_opt_str(row, &format!("{prefix}avatar"));
	json!({
		"id": id,
		"username": username,
		"avatar": avatar,
	})
}

fn format_label(row: &sqlx::mysql::MySqlRow) -> Value {
	json!({
		"id": row_i64(row, "id"),
		"name": row_str(row, "name"),
		"color": row_str(row, "color"),
		"user_selectable": row_bool(row, "user_selectable"),
	})
}

fn format_template(row: &sqlx::mysql::MySqlRow) -> Value {
	json!({
		"id": row_i64(row, "id"),
		"name": row_str(row, "name"),
		"description": row_opt_str(row, "description"),
		"title_placeholder": row_opt_str(row, "title_placeholder"),
		"content": row_opt_str(row, "content"),
		"default_type": row_opt_str(row, "default_type"),
		"created_at": row_i64(row, "created_at"),
		"updated_at": row_i64(row, "updated_at"),
	})
}

async fn load_issue_labels_map(
	state: &AppState,
	issue_ids: &[i64],
) -> Result<HashMap<i64, Vec<Value>>, AppError> {
	let mut map: HashMap<i64, Vec<Value>> = HashMap::new();
	if issue_ids.is_empty() {
		return Ok(map);
	}
	let placeholders = issue_ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
	let sql = format!(
		"SELECT ill.issue_id, l.id, l.name, l.color, l.user_selectable \
		 FROM project_issue_label_links ill \
		 JOIN project_issue_labels l ON l.id = ill.label_id \
		 WHERE ill.issue_id IN ({placeholders}) AND l.is_archived = 0 \
		 ORDER BY l.name ASC"
	);
	let mut query = sqlx::query(&sql);
	for &iid in issue_ids {
		query = query.bind(iid);
	}
	let rows = query.fetch_all(&state.db).await?;
	for r in rows {
		let iid = row_i64(&r, "issue_id");
		map.entry(iid).or_default().push(format_label(&r));
	}
	Ok(map)
}

#[get("/{slug}/issues")]
pub async fn list_issues(
	path: web::Path<String>,
	query: web::Query<IssuesListQuery>,
	auth: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let (pid, owner_id, pslug, status, visibility, _icon) =
		get_project_by_slug(&state.db, &slug)
			.await?
			.ok_or_else(|| AppError::not_found("Project not found"))?;

	let uid = auth.0.as_ref().map(|u| u.id);
	if !can_read_project(&state.db, &pid, owner_id, &status, &visibility, uid).await {
		return Err(AppError::not_found("Project not found"));
	}

	let status_filter = match query.status.as_deref() {
		Some("closed") => "closed",
		Some("all") => "all",
		_ => "open",
	};
	let sort_dir = match query.sort.as_deref() {
		Some("oldest") => "ASC",
		_ => "DESC",
	};
	let page = parse_int_param(query.page.as_deref(), "page", 1, 500, 1, false)?;
	let limit = parse_int_param(query.limit.as_deref(), "limit", 1, 50, 20, true)?;
	let offset = (page - 1) * limit;

	let where_status = match status_filter {
		"open" => "AND i.status = 'open'",
		"closed" => "AND i.status = 'closed'",
		_ => "",
	};

	let counts_row = sqlx::query(
		"SELECT \
		 SUM(CASE WHEN status = 'open' THEN 1 ELSE 0 END) AS open_count, \
		 SUM(CASE WHEN status = 'closed' THEN 1 ELSE 0 END) AS closed_count, \
		 COUNT(*) AS total_all \
		 FROM project_issues WHERE project_id = ?",
	)
	.bind(&pid)
	.fetch_one(&state.db)
	.await?;
	let open_count = row_i64(&counts_row, "open_count");
	let closed_count = row_i64(&counts_row, "closed_count");
	let total_all = row_i64(&counts_row, "total_all");
	let total = match status_filter {
		"open" => open_count,
		"closed" => closed_count,
		_ => total_all,
	};

	let list_sql = format!(
		"SELECT i.id, i.project_id, i.author_user_id, i.title, i.body, i.status, i.is_pinned, \
		 i.created_at, i.updated_at, i.closed_at, i.closed_by, \
		 u.id AS author_uid, u.username AS author_username, u.avatar AS author_avatar, \
		 (SELECT COUNT(*) FROM project_issue_comments c WHERE c.issue_id = i.id AND c.status <> 'deleted') AS comments_count \
		 FROM project_issues i \
		 JOIN users u ON u.id = i.author_user_id \
		 WHERE i.project_id = ? {where_status} \
		 ORDER BY i.is_pinned DESC, i.created_at {sort_dir}, i.id {sort_dir} \
		 LIMIT ? OFFSET ?"
	);
	let rows = sqlx::query(&list_sql)
		.bind(&pid)
		.bind(limit)
		.bind(offset)
		.fetch_all(&state.db)
		.await?;

	let issue_ids: Vec<i64> = rows.iter().map(|r| row_i64(r, "id")).collect();
	let mut labels_map = load_issue_labels_map(&state, &issue_ids).await?;

	let issues: Vec<Value> = rows
		.iter()
		.map(|r| {
			let iid = row_i64(r, "id");
			let labels = labels_map.remove(&iid).unwrap_or_default();
			json!({
				"id": iid,
				"project_id": row_str(r, "project_id"),
				"title": row_str(r, "title"),
				"body": row_opt_str(r, "body").unwrap_or_default(),
				"status": row_str(r, "status"),
				"is_pinned": row_bool(r, "is_pinned"),
				"created_at": row_i64(r, "created_at"),
				"updated_at": row_i64(r, "updated_at"),
				"closed_at": row_opt_i64(r, "closed_at"),
				"comments_count": row_i64(r, "comments_count"),
				"author": {
					"id": row_i64(r, "author_uid"),
					"username": row_str(r, "author_username"),
					"avatar": row_opt_str(r, "author_avatar"),
				},
				"labels": labels,
			})
		})
		.collect();

	let can_manage = if let Some(user_id) = uid {
		can_manage_issues(&state, &pid, owner_id, user_id).await?
	} else {
		false
	};

	let total_pages = (((total as f64) / (limit as f64)).ceil() as i64).max(1);
	Ok(HttpResponse::Ok().json(json!({
		"issues": issues,
		"canManage": can_manage,
		"projectId": pid,
		"projectSlug": pslug,
		"openCount": open_count,
		"closedCount": closed_count,
		"totalCount": total,
		"page": page,
		"limit": limit,
		"totalPages": total_pages,
	})))
}

#[get("/{slug}/issues/templates")]
pub async fn list_issue_templates(
	path: web::Path<String>,
	auth: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let (pid, owner_id, _pslug, status, visibility, _icon) =
		get_project_by_slug(&state.db, &slug)
			.await?
			.ok_or_else(|| AppError::not_found("Project not found"))?;

	let uid = auth.0.as_ref().map(|u| u.id);
	if !can_read_project(&state.db, &pid, owner_id, &status, &visibility, uid).await {
		return Err(AppError::not_found("Project not found"));
	}

	let rows = sqlx::query(
		"SELECT id, name, description, title_placeholder, content, default_type, created_at, updated_at \
		 FROM project_issue_templates WHERE project_id = ? AND is_archived = 0 ORDER BY name ASC, id ASC",
	)
	.bind(&pid)
	.fetch_all(&state.db)
	.await?;

	let templates: Vec<Value> = rows.iter().map(format_template).collect();
	Ok(HttpResponse::Ok().json(json!({ "templates": templates })))
}

#[post("/{slug}/issues/templates")]
pub async fn create_issue_template(
	path: web::Path<String>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let (pid, owner_id, _pslug, _status, _visibility, _icon) =
		get_project_by_slug(&state.db, &slug)
			.await?
			.ok_or_else(|| AppError::not_found("Project not found"))?;

	if !can_manage_issues(&state, &pid, owner_id, auth.0.id).await? {
		return Err(AppError::forbidden("Forbidden"));
	}

	let name = body
		.get("name")
		.and_then(|v| v.as_str())
		.map(str::trim)
		.unwrap_or("");
	if name.is_empty() || name.len() > 120 {
		return Err(AppError::bad_request(
			"Template name is required and must be at most 120 characters",
		));
	}

	let description = body
		.get("description")
		.and_then(|v| v.as_str())
		.map(str::trim)
		.filter(|s| !s.is_empty())
		.map(|s| s.chars().take(255).collect::<String>());
	let title_placeholder = body
		.get("title_placeholder")
		.or_else(|| body.get("title_prefix"))
		.and_then(|v| v.as_str())
		.map(str::trim)
		.filter(|s| !s.is_empty())
		.map(|s| s.chars().take(160).collect::<String>());
	let content = body
		.get("content")
		.or_else(|| body.get("body_template"))
		.and_then(|v| v.as_str())
		.map(|s| s.chars().take(8000).collect::<String>());
	let now = Utc::now().timestamp();

	let res = sqlx::query(
		"INSERT INTO project_issue_templates \
		 (project_id, name, description, title_placeholder, content, created_by, updated_by, created_at, updated_at) \
		 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
	)
	.bind(&pid)
	.bind(name)
	.bind(&description)
	.bind(&title_placeholder)
	.bind(&content)
	.bind(auth.0.id)
	.bind(auth.0.id)
	.bind(now)
	.bind(now)
	.execute(&state.db)
	.await?;

	let tid = res.last_insert_id() as i64;
	let row = sqlx::query(
		"SELECT id, name, description, title_placeholder, content, default_type, created_at, updated_at \
		 FROM project_issue_templates WHERE id = ? LIMIT 1",
	)
	.bind(tid)
	.fetch_one(&state.db)
	.await?;

	Ok(HttpResponse::Created().json(json!({ "template": format_template(&row) })))
}

#[patch("/{slug}/issues/templates/{templateId}")]
pub async fn update_issue_template(
	path: web::Path<(String, i64)>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, template_id) = path.into_inner();
	let (pid, owner_id, _pslug, _status, _visibility, _icon) =
		get_project_by_slug(&state.db, &slug)
			.await?
			.ok_or_else(|| AppError::not_found("Project not found"))?;

	if !can_manage_issues(&state, &pid, owner_id, auth.0.id).await? {
		return Err(AppError::forbidden("Forbidden"));
	}

	let existing = sqlx::query(
		"SELECT id, name, description, title_placeholder, content \
		 FROM project_issue_templates WHERE id = ? AND project_id = ? LIMIT 1",
	)
	.bind(template_id)
	.bind(&pid)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Template not found"))?;

	let name = if let Some(v) = body.get("name").and_then(|v| v.as_str()) {
		let trimmed = v.trim();
		if trimmed.is_empty() || trimmed.len() > 120 {
			return Err(AppError::bad_request("Invalid template name"));
		}
		trimmed.to_string()
	} else {
		row_str(&existing, "name")
	};

	let description = if body.get("description").is_some() {
		body.get("description")
			.and_then(|v| v.as_str())
			.map(str::trim)
			.filter(|s| !s.is_empty())
			.map(|s| s.chars().take(255).collect::<String>())
	} else {
		row_opt_str(&existing, "description")
	};

	let title_placeholder = if body.get("title_placeholder").is_some() || body.get("title_prefix").is_some() {
		body.get("title_placeholder")
			.or_else(|| body.get("title_prefix"))
			.and_then(|v| v.as_str())
			.map(str::trim)
			.filter(|s| !s.is_empty())
			.map(|s| s.chars().take(160).collect::<String>())
	} else {
		row_opt_str(&existing, "title_placeholder")
	};

	let content = if body.get("content").is_some() || body.get("body_template").is_some() {
		body.get("content")
			.or_else(|| body.get("body_template"))
			.and_then(|v| v.as_str())
			.map(|s| s.chars().take(8000).collect::<String>())
	} else {
		row_opt_str(&existing, "content")
	};

	let now = Utc::now().timestamp();
	sqlx::query(
		"UPDATE project_issue_templates \
		 SET name = ?, description = ?, title_placeholder = ?, content = ?, updated_by = ?, updated_at = ? \
		 WHERE id = ? AND project_id = ?",
	)
	.bind(&name)
	.bind(&description)
	.bind(&title_placeholder)
	.bind(&content)
	.bind(auth.0.id)
	.bind(now)
	.bind(template_id)
	.bind(&pid)
	.execute(&state.db)
	.await?;

	let updated = sqlx::query(
		"SELECT id, name, description, title_placeholder, content, default_type, created_at, updated_at \
		 FROM project_issue_templates WHERE id = ? LIMIT 1",
	)
	.bind(template_id)
	.fetch_one(&state.db)
	.await?;

	Ok(HttpResponse::Ok().json(json!({ "template": format_template(&updated) })))
}

#[delete("/{slug}/issues/templates/{templateId}")]
pub async fn delete_issue_template(
	path: web::Path<(String, i64)>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, template_id) = path.into_inner();
	let (pid, owner_id, _pslug, _status, _visibility, _icon) =
		get_project_by_slug(&state.db, &slug)
			.await?
			.ok_or_else(|| AppError::not_found("Project not found"))?;

	if !can_manage_issues(&state, &pid, owner_id, auth.0.id).await? {
		return Err(AppError::forbidden("Forbidden"));
	}

	let res = sqlx::query(
		"DELETE FROM project_issue_templates WHERE id = ? AND project_id = ?",
	)
	.bind(template_id)
	.bind(&pid)
	.execute(&state.db)
	.await?;

	if res.rows_affected() == 0 {
		return Err(AppError::not_found("Template not found"));
	}

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[get("/{slug}/issues/labels")]
pub async fn list_issue_labels(
	path: web::Path<String>,
	auth: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let (pid, owner_id, _pslug, status, visibility, _icon) =
		get_project_by_slug(&state.db, &slug)
			.await?
			.ok_or_else(|| AppError::not_found("Project not found"))?;

	let uid = auth.0.as_ref().map(|u| u.id);
	if !can_read_project(&state.db, &pid, owner_id, &status, &visibility, uid).await {
		return Err(AppError::not_found("Project not found"));
	}

	let rows = sqlx::query(
		"SELECT id, name, color, user_selectable FROM project_issue_labels \
		 WHERE project_id = ? AND is_archived = 0 ORDER BY name ASC",
	)
	.bind(&pid)
	.fetch_all(&state.db)
	.await?;

	let labels: Vec<Value> = rows.iter().map(format_label).collect();
	Ok(HttpResponse::Ok().json(json!({ "labels": labels })))
}

fn normalize_hex_color(raw: Option<&str>) -> String {
	let s = raw.map(str::trim).unwrap_or("");
	let hex = s.strip_prefix('#').unwrap_or(s);
	if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
		format!("#{}", hex.to_lowercase())
	} else {
		"#6366f1".to_string()
	}
}

#[post("/{slug}/issues/labels")]
pub async fn create_issue_label(
	path: web::Path<String>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let (pid, owner_id, _pslug, _status, _visibility, _icon) =
		get_project_by_slug(&state.db, &slug)
			.await?
			.ok_or_else(|| AppError::not_found("Project not found"))?;

	if !can_manage_issues(&state, &pid, owner_id, auth.0.id).await? {
		return Err(AppError::forbidden("Forbidden"));
	}

	let name = body
		.get("name")
		.and_then(|v| v.as_str())
		.map(str::trim)
		.unwrap_or("");
	if name.is_empty() || name.len() > 60 {
		return Err(AppError::bad_request(
			"Label name is required and must be at most 60 characters",
		));
	}
	let color = normalize_hex_color(body.get("color").and_then(|v| v.as_str()));
	let user_selectable = body
		.get("user_selectable")
		.and_then(|v| v.as_bool())
		.unwrap_or(true);

	let dup = sqlx::query(
		"SELECT id FROM project_issue_labels WHERE project_id = ? AND LOWER(name) = LOWER(?) LIMIT 1",
	)
	.bind(&pid)
	.bind(name)
	.fetch_optional(&state.db)
	.await?;
	if dup.is_some() {
		return Err(AppError::conflict("Label already exists"));
	}

	let now = Utc::now().timestamp();
	let res = sqlx::query(
		"INSERT INTO project_issue_labels \
		 (project_id, name, color, user_selectable, created_by, updated_by, created_at, updated_at) \
		 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
	)
	.bind(&pid)
	.bind(name)
	.bind(&color)
	.bind(user_selectable)
	.bind(auth.0.id)
	.bind(auth.0.id)
	.bind(now)
	.bind(now)
	.execute(&state.db)
	.await?;

	let lid = res.last_insert_id() as i64;
	let row = sqlx::query(
		"SELECT id, name, color, user_selectable FROM project_issue_labels WHERE id = ? LIMIT 1",
	)
	.bind(lid)
	.fetch_one(&state.db)
	.await?;

	Ok(HttpResponse::Created().json(json!({ "label": format_label(&row) })))
}

#[patch("/{slug}/issues/labels/{labelId}")]
pub async fn update_issue_label(
	path: web::Path<(String, i64)>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, label_id) = path.into_inner();
	let (pid, owner_id, _pslug, _status, _visibility, _icon) =
		get_project_by_slug(&state.db, &slug)
			.await?
			.ok_or_else(|| AppError::not_found("Project not found"))?;

	if !can_manage_issues(&state, &pid, owner_id, auth.0.id).await? {
		return Err(AppError::forbidden("Forbidden"));
	}

	let existing = sqlx::query(
		"SELECT id, name, color, user_selectable FROM project_issue_labels WHERE id = ? AND project_id = ? LIMIT 1",
	)
	.bind(label_id)
	.bind(&pid)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Label not found"))?;

	let name = if let Some(v) = body.get("name").and_then(|v| v.as_str()) {
		let trimmed = v.trim();
		if trimmed.is_empty() || trimmed.len() > 60 {
			return Err(AppError::bad_request("Invalid label name"));
		}
		trimmed.to_string()
	} else {
		row_str(&existing, "name")
	};

	let color = if let Some(v) = body.get("color").and_then(|v| v.as_str()) {
		normalize_hex_color(Some(v))
	} else {
		row_str(&existing, "color")
	};

	let user_selectable = body
		.get("user_selectable")
		.and_then(|v| v.as_bool())
		.unwrap_or_else(|| row_bool(&existing, "user_selectable"));

	let now = Utc::now().timestamp();
	sqlx::query(
		"UPDATE project_issue_labels SET name = ?, color = ?, user_selectable = ?, updated_by = ?, updated_at = ? \
		 WHERE id = ? AND project_id = ?",
	)
	.bind(&name)
	.bind(&color)
	.bind(user_selectable)
	.bind(auth.0.id)
	.bind(now)
	.bind(label_id)
	.bind(&pid)
	.execute(&state.db)
	.await?;

	let updated = sqlx::query(
		"SELECT id, name, color, user_selectable FROM project_issue_labels WHERE id = ? LIMIT 1",
	)
	.bind(label_id)
	.fetch_one(&state.db)
	.await?;

	Ok(HttpResponse::Ok().json(json!({ "label": format_label(&updated) })))
}

#[delete("/{slug}/issues/labels/{labelId}")]
pub async fn delete_issue_label(
	path: web::Path<(String, i64)>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, label_id) = path.into_inner();
	let (pid, owner_id, _pslug, _status, _visibility, _icon) =
		get_project_by_slug(&state.db, &slug)
			.await?
			.ok_or_else(|| AppError::not_found("Project not found"))?;

	if !can_manage_issues(&state, &pid, owner_id, auth.0.id).await? {
		return Err(AppError::forbidden("Forbidden"));
	}

	let res = sqlx::query(
		"DELETE FROM project_issue_labels WHERE id = ? AND project_id = ?",
	)
	.bind(label_id)
	.bind(&pid)
	.execute(&state.db)
	.await?;

	if res.rows_affected() == 0 {
		return Err(AppError::not_found("Label not found"));
	}

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[get("/{slug}/issues/{issueId}")]
pub async fn get_issue_detail(
	path: web::Path<(String, i64)>,
	auth: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, issue_id) = path.into_inner();
	let (pid, owner_id, _pslug, status, visibility, _icon) =
		get_project_by_slug(&state.db, &slug)
			.await?
			.ok_or_else(|| AppError::not_found("Project not found"))?;

	let uid = auth.0.as_ref().map(|u| u.id);
	if !can_read_project(&state.db, &pid, owner_id, &status, &visibility, uid).await {
		return Err(AppError::not_found("Project not found"));
	}

	let issue_row = sqlx::query(
		"SELECT i.id, i.project_id, i.author_user_id, i.title, i.body, i.status, i.is_pinned, \
		 i.created_at, i.updated_at, i.closed_at, i.closed_by, \
		 u.id AS author_uid, u.username AS author_username, u.avatar AS author_avatar \
		 FROM project_issues i \
		 JOIN users u ON u.id = i.author_user_id \
		 WHERE i.id = ? AND i.project_id = ? LIMIT 1",
	)
	.bind(issue_id)
	.bind(&pid)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Issue not found"))?;

	let mut labels_map = load_issue_labels_map(&state, &[issue_id]).await?;
	let labels = labels_map.remove(&issue_id).unwrap_or_default();

	let comment_rows = sqlx::query(
		"SELECT c.id, c.issue_id, c.user_id, c.parent_id, c.content, c.status, \
		 c.created_at, c.updated_at, \
		 u.id AS author_uid, u.username AS author_username, u.avatar AS author_avatar \
		 FROM project_issue_comments c \
		 JOIN users u ON u.id = c.user_id \
		 WHERE c.issue_id = ? AND c.status <> 'deleted' \
		 ORDER BY c.created_at ASC, c.id ASC",
	)
	.bind(issue_id)
	.fetch_all(&state.db)
	.await?;

	let can_manage = if let Some(user_id) = uid {
		can_manage_issues(&state, &pid, owner_id, user_id).await?
	} else {
		false
	};

	let comments: Vec<Value> = comment_rows
		.iter()
		.map(|r| {
			let c_status = row_str(r, "status");
			let is_hidden = c_status == "hidden";
			let author_id = row_i64(r, "user_id");
			let can_see_hidden = can_manage || uid == Some(author_id);
			let body_val = if is_hidden && !can_see_hidden {
				Value::Null
			} else {
				Value::String(row_opt_str(r, "content").unwrap_or_default())
			};
			json!({
				"id": row_i64(r, "id"),
				"issue_id": row_i64(r, "issue_id"),
				"parent_id": row_opt_i64(r, "parent_id"),
				"body": body_val,
				"content": body_val,
				"is_hidden": is_hidden,
				"created_at": row_i64(r, "created_at"),
				"updated_at": row_i64(r, "updated_at"),
				"author": format_user_ref(r, "author_u"),
			})
		})
		.collect();

	let issue_author_id = row_i64(&issue_row, "author_user_id");
	let can_edit_issue = can_manage || uid == Some(issue_author_id);

	Ok(HttpResponse::Ok().json(json!({
		"issue": {
			"id": row_i64(&issue_row, "id"),
			"project_id": row_str(&issue_row, "project_id"),
			"title": row_str(&issue_row, "title"),
			"body": row_opt_str(&issue_row, "body").unwrap_or_default(),
			"status": row_str(&issue_row, "status"),
			"is_pinned": row_bool(&issue_row, "is_pinned"),
			"created_at": row_i64(&issue_row, "created_at"),
			"updated_at": row_i64(&issue_row, "updated_at"),
			"closed_at": row_opt_i64(&issue_row, "closed_at"),
			"author": {
				"id": row_i64(&issue_row, "author_uid"),
				"username": row_str(&issue_row, "author_username"),
				"avatar": row_opt_str(&issue_row, "author_avatar"),
			},
			"labels": labels,
		},
		"comments": comments,
		"canManage": can_manage,
		"canEdit": can_edit_issue,
	})))
}

#[post("/{slug}/issues")]
pub async fn create_issue(
	path: web::Path<String>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let (pid, owner_id, _pslug, status, visibility, _icon) =
		get_project_by_slug(&state.db, &slug)
			.await?
			.ok_or_else(|| AppError::not_found("Project not found"))?;

	if !can_read_project(&state.db, &pid, owner_id, &status, &visibility, Some(auth.0.id)).await {
		return Err(AppError::not_found("Project not found"));
	}

	let title = body
		.get("title")
		.and_then(|v| v.as_str())
		.map(str::trim)
		.unwrap_or("");
	let issue_body = body
		.get("body")
		.and_then(|v| v.as_str())
		.map(str::trim)
		.unwrap_or("");

	if title.is_empty() || title.len() > 180 {
		return Err(AppError::bad_request(
			"Title is required and must be at most 180 characters",
		));
	}
	if issue_body.is_empty() || issue_body.len() > 20_000 {
		return Err(AppError::bad_request(
			"Body is required and must be at most 20000 characters",
		));
	}

	let now = Utc::now().timestamp();
	let res = sqlx::query(
		"INSERT INTO project_issues (project_id, author_user_id, title, body, status, created_at, updated_at) \
		 VALUES (?, ?, ?, ?, 'open', ?, ?)",
	)
	.bind(&pid)
	.bind(auth.0.id)
	.bind(title)
	.bind(issue_body)
	.bind(now)
	.bind(now)
	.execute(&state.db)
	.await?;

	let issue_id = res.last_insert_id() as i64;

	if let Some(label_ids) = body.get("label_ids").and_then(|v| v.as_array()) {
		for lid in label_ids.iter().filter_map(|v| v.as_i64()).take(10) {
			let _ = sqlx::query(
				"INSERT IGNORE INTO project_issue_label_links (issue_id, label_id, added_by, created_at) \
				 SELECT ?, id, ?, ? FROM project_issue_labels WHERE id = ? AND project_id = ?",
			)
			.bind(issue_id)
			.bind(auth.0.id)
			.bind(now)
			.bind(lid)
			.bind(&pid)
			.execute(&state.db)
			.await;
		}
	}

	let created = sqlx::query(
		"SELECT i.id, i.project_id, i.title, i.body, i.status, i.is_pinned, i.created_at, i.updated_at, \
		 u.id AS author_uid, u.username AS author_username, u.avatar AS author_avatar \
		 FROM project_issues i JOIN users u ON u.id = i.author_user_id WHERE i.id = ? LIMIT 1",
	)
	.bind(issue_id)
	.fetch_one(&state.db)
	.await?;

	let mut labels_map = load_issue_labels_map(&state, &[issue_id]).await?;
	let labels = labels_map.remove(&issue_id).unwrap_or_default();

	Ok(HttpResponse::Created().json(json!({
		"issue": {
			"id": row_i64(&created, "id"),
			"project_id": row_str(&created, "project_id"),
			"title": row_str(&created, "title"),
			"body": row_opt_str(&created, "body").unwrap_or_default(),
			"status": row_str(&created, "status"),
			"is_pinned": row_bool(&created, "is_pinned"),
			"created_at": row_i64(&created, "created_at"),
			"updated_at": row_i64(&created, "updated_at"),
			"author": {
				"id": row_i64(&created, "author_uid"),
				"username": row_str(&created, "author_username"),
				"avatar": row_opt_str(&created, "author_avatar"),
			},
			"labels": labels,
		}
	})))
}

#[patch("/{slug}/issues/{issueId}")]
pub async fn update_issue(
	path: web::Path<(String, i64)>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, issue_id) = path.into_inner();
	let (pid, owner_id, _pslug, _status, _visibility, _icon) =
		get_project_by_slug(&state.db, &slug)
			.await?
			.ok_or_else(|| AppError::not_found("Project not found"))?;

	let issue = sqlx::query(
		"SELECT id, author_user_id, title, body, status, is_pinned FROM project_issues WHERE id = ? AND project_id = ? LIMIT 1",
	)
	.bind(issue_id)
	.bind(&pid)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Issue not found"))?;

	let can_manage = can_manage_issues(&state, &pid, owner_id, auth.0.id).await?;
	let is_author = row_i64(&issue, "author_user_id") == auth.0.id;
	let now = Utc::now().timestamp();

	if let Some(action) = body.get("action").and_then(|v| v.as_str()) {
		match action {
			"pin" | "unpin" => {
				if !can_manage {
					return Err(AppError::forbidden("Forbidden"));
				}
				let pinned = if action == "pin" { 1 } else { 0 };
				sqlx::query(
					"UPDATE project_issues SET is_pinned = ?, updated_at = ? WHERE id = ?",
				)
				.bind(pinned)
				.bind(now)
				.bind(issue_id)
				.execute(&state.db)
				.await?;
			}
			"close" => {
				if !can_manage && !is_author {
					return Err(AppError::forbidden("Forbidden"));
				}
				sqlx::query(
					"UPDATE project_issues SET status = 'closed', closed_at = ?, closed_by = ?, updated_at = ? WHERE id = ?",
				)
				.bind(now)
				.bind(auth.0.id)
				.bind(now)
				.bind(issue_id)
				.execute(&state.db)
				.await?;
			}
			"reopen" => {
				if !can_manage && !is_author {
					return Err(AppError::forbidden("Forbidden"));
				}
				sqlx::query(
					"UPDATE project_issues SET status = 'open', closed_at = NULL, closed_by = NULL, updated_at = ? WHERE id = ?",
				)
				.bind(now)
				.bind(issue_id)
				.execute(&state.db)
				.await?;
			}
			_ => return Err(AppError::bad_request("Invalid action")),
		}
	} else {
		if !can_manage && !is_author {
			return Err(AppError::forbidden("Forbidden"));
		}
		let title = if let Some(v) = body.get("title").and_then(|v| v.as_str()) {
			let t = v.trim();
			if t.is_empty() || t.len() > 180 {
				return Err(AppError::bad_request("Invalid title"));
			}
			t.to_string()
		} else {
			row_str(&issue, "title")
		};
		let issue_body = if let Some(v) = body.get("body").and_then(|v| v.as_str()) {
			let b = v.trim();
			if b.is_empty() || b.len() > 20_000 {
				return Err(AppError::bad_request("Invalid body"));
			}
			b.to_string()
		} else {
			row_opt_str(&issue, "body").unwrap_or_default()
		};

		sqlx::query(
			"UPDATE project_issues SET title = ?, body = ?, updated_at = ? WHERE id = ?",
		)
		.bind(&title)
		.bind(&issue_body)
		.bind(now)
		.bind(issue_id)
		.execute(&state.db)
		.await?;
	}

	let updated = sqlx::query(
		"SELECT id, project_id, title, body, status, is_pinned, created_at, updated_at, closed_at \
		 FROM project_issues WHERE id = ? LIMIT 1",
	)
	.bind(issue_id)
	.fetch_one(&state.db)
	.await?;

	Ok(HttpResponse::Ok().json(json!({
		"issue": {
			"id": row_i64(&updated, "id"),
			"project_id": row_str(&updated, "project_id"),
			"title": row_str(&updated, "title"),
			"body": row_opt_str(&updated, "body").unwrap_or_default(),
			"status": row_str(&updated, "status"),
			"is_pinned": row_bool(&updated, "is_pinned"),
			"created_at": row_i64(&updated, "created_at"),
			"updated_at": row_i64(&updated, "updated_at"),
			"closed_at": row_opt_i64(&updated, "closed_at"),
		}
	})))
}

#[delete("/{slug}/issues/{issueId}")]
pub async fn delete_issue(
	path: web::Path<(String, i64)>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, issue_id) = path.into_inner();
	let (pid, owner_id, _pslug, _status, _visibility, _icon) =
		get_project_by_slug(&state.db, &slug)
			.await?
			.ok_or_else(|| AppError::not_found("Project not found"))?;

	let issue = sqlx::query(
		"SELECT id, author_user_id FROM project_issues WHERE id = ? AND project_id = ? LIMIT 1",
	)
	.bind(issue_id)
	.bind(&pid)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Issue not found"))?;

	let can_manage = can_manage_issues(&state, &pid, owner_id, auth.0.id).await?;
	if !can_manage && row_i64(&issue, "author_user_id") != auth.0.id {
		return Err(AppError::forbidden("Forbidden"));
	}

	sqlx::query("DELETE FROM project_issues WHERE id = ? AND project_id = ?")
		.bind(issue_id)
		.bind(&pid)
		.execute(&state.db)
		.await?;

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[post("/{slug}/issues/{issueId}/labels")]
pub async fn update_issue_labels(
	path: web::Path<(String, i64)>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, issue_id) = path.into_inner();
	let (pid, owner_id, _pslug, _status, _visibility, _icon) =
		get_project_by_slug(&state.db, &slug)
			.await?
			.ok_or_else(|| AppError::not_found("Project not found"))?;

	if !can_manage_issues(&state, &pid, owner_id, auth.0.id).await? {
		return Err(AppError::forbidden("Forbidden"));
	}

	let exists = sqlx::query(
		"SELECT id FROM project_issues WHERE id = ? AND project_id = ? LIMIT 1",
	)
	.bind(issue_id)
	.bind(&pid)
	.fetch_optional(&state.db)
	.await?;
	if exists.is_none() {
		return Err(AppError::not_found("Issue not found"));
	}

	let label_id = body
		.get("label_id")
		.and_then(|v| v.as_i64())
		.ok_or_else(|| AppError::bad_request("label_id is required"))?;
	let action = body
		.get("action")
		.and_then(|v| v.as_str())
		.unwrap_or("add");

	match action {
		"add" => {
			let label_exists = sqlx::query(
				"SELECT id FROM project_issue_labels WHERE id = ? AND project_id = ? LIMIT 1",
			)
			.bind(label_id)
			.bind(&pid)
			.fetch_optional(&state.db)
			.await?;
			if label_exists.is_none() {
				return Err(AppError::not_found("Label not found"));
			}
			let now = Utc::now().timestamp();
			sqlx::query(
				"INSERT IGNORE INTO project_issue_label_links (issue_id, label_id, added_by, created_at) VALUES (?, ?, ?, ?)",
			)
			.bind(issue_id)
			.bind(label_id)
			.bind(auth.0.id)
			.bind(now)
			.execute(&state.db)
			.await?;
		}
		"remove" => {
			sqlx::query(
				"DELETE FROM project_issue_label_links WHERE issue_id = ? AND label_id = ?",
			)
			.bind(issue_id)
			.bind(label_id)
			.execute(&state.db)
			.await?;
		}
		_ => return Err(AppError::bad_request("Invalid action")),
	}

	let mut labels_map = load_issue_labels_map(&state, &[issue_id]).await?;
	let labels = labels_map.remove(&issue_id).unwrap_or_default();
	Ok(HttpResponse::Ok().json(json!({ "labels": labels })))
}

#[post("/{slug}/issues/{issueId}/comments")]
pub async fn create_issue_comment(
	path: web::Path<(String, i64)>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, issue_id) = path.into_inner();
	let (pid, owner_id, _pslug, status, visibility, _icon) =
		get_project_by_slug(&state.db, &slug)
			.await?
			.ok_or_else(|| AppError::not_found("Project not found"))?;

	if !can_read_project(&state.db, &pid, owner_id, &status, &visibility, Some(auth.0.id)).await {
		return Err(AppError::not_found("Project not found"));
	}

	let issue_exists = sqlx::query(
		"SELECT id FROM project_issues WHERE id = ? AND project_id = ? LIMIT 1",
	)
	.bind(issue_id)
	.bind(&pid)
	.fetch_optional(&state.db)
	.await?;
	if issue_exists.is_none() {
		return Err(AppError::not_found("Issue not found"));
	}

	let comment_body = body
		.get("body")
		.or_else(|| body.get("content"))
		.and_then(|v| v.as_str())
		.map(str::trim)
		.unwrap_or("");
	if comment_body.is_empty() || comment_body.len() > 10_000 {
		return Err(AppError::bad_request(
			"Comment body is required and must be at most 10000 characters",
		));
	}

	let parent_id = body.get("parent_id").and_then(|v| v.as_i64());
	if let Some(pid_parent) = parent_id {
		let parent_exists = sqlx::query(
			"SELECT id FROM project_issue_comments WHERE id = ? AND issue_id = ? AND status <> 'deleted' LIMIT 1",
		)
		.bind(pid_parent)
		.bind(issue_id)
		.fetch_optional(&state.db)
		.await?;
		if parent_exists.is_none() {
			return Err(AppError::bad_request("Parent comment not found"));
		}
	}

	let now = Utc::now().timestamp();
	let recent = sqlx::query(
		"SELECT id FROM project_issue_comments \
		 WHERE issue_id = ? AND user_id = ? AND created_at >= ? LIMIT 1",
	)
	.bind(issue_id)
	.bind(auth.0.id)
	.bind(now - 15)
	.fetch_optional(&state.db)
	.await?;
	if recent.is_some() {
		return Err(AppError::status_msg(
			StatusCode::TOO_MANY_REQUESTS,
			"Please wait before posting another comment",
		));
	}

	let dup = sqlx::query(
		"SELECT id FROM project_issue_comments \
		 WHERE issue_id = ? AND user_id = ? AND content = ? AND status <> 'deleted' \
		 AND created_at >= ? LIMIT 1",
	)
	.bind(issue_id)
	.bind(auth.0.id)
	.bind(comment_body)
	.bind(now - 3600)
	.fetch_optional(&state.db)
	.await?;
	if dup.is_some() {
		return Err(AppError::conflict("Duplicate comment"));
	}

	let res = sqlx::query(
		"INSERT INTO project_issue_comments (issue_id, user_id, parent_id, content, status, created_at, updated_at) \
		 VALUES (?, ?, ?, ?, 'visible', ?, ?)",
	)
	.bind(issue_id)
	.bind(auth.0.id)
	.bind(parent_id)
	.bind(comment_body)
	.bind(now)
	.bind(now)
	.execute(&state.db)
	.await?;

	let cid = res.last_insert_id() as i64;
	let row = sqlx::query(
		"SELECT c.id, c.issue_id, c.parent_id, c.content, c.status, c.created_at, c.updated_at, \
		 u.id AS author_uid, u.username AS author_username, u.avatar AS author_avatar \
		 FROM project_issue_comments c JOIN users u ON u.id = c.user_id WHERE c.id = ? LIMIT 1",
	)
	.bind(cid)
	.fetch_one(&state.db)
	.await?;

	let content_str = row_opt_str(&row, "content").unwrap_or_default();
	Ok(HttpResponse::Created().json(json!({
		"comment": {
			"id": row_i64(&row, "id"),
			"issue_id": row_i64(&row, "issue_id"),
			"parent_id": parent_id,
			"body": content_str,
			"content": content_str,
			"is_hidden": row_str(&row, "status") == "hidden",
			"created_at": row_i64(&row, "created_at"),
			"updated_at": row_i64(&row, "updated_at"),
			"author": format_user_ref(&row, "author_u"),
		}
	})))
}

#[patch("/{slug}/issues/{issueId}/comments/{commentId}")]
pub async fn update_issue_comment(
	path: web::Path<(String, i64, i64)>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, issue_id, comment_id) = path.into_inner();
	let (pid, owner_id, _pslug, _status, _visibility, _icon) =
		get_project_by_slug(&state.db, &slug)
			.await?
			.ok_or_else(|| AppError::not_found("Project not found"))?;

	let comment = sqlx::query(
		"SELECT c.id, c.user_id, c.content, c.status \
		 FROM project_issue_comments c \
		 JOIN project_issues i ON i.id = c.issue_id \
		 WHERE c.id = ? AND c.issue_id = ? AND i.project_id = ? AND c.status <> 'deleted' LIMIT 1",
	)
	.bind(comment_id)
	.bind(issue_id)
	.bind(&pid)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Comment not found"))?;

	let can_manage = can_manage_issues(&state, &pid, owner_id, auth.0.id).await?;
	let is_author = row_i64(&comment, "user_id") == auth.0.id;
	let action = body
		.get("action")
		.and_then(|v| v.as_str())
		.unwrap_or("edit");
	let now = Utc::now().timestamp();

	match action {
		"edit" => {
			if !is_author {
				return Err(AppError::forbidden("Forbidden"));
			}
			let new_body = body
				.get("body")
				.or_else(|| body.get("content"))
				.and_then(|v| v.as_str())
				.map(str::trim)
				.unwrap_or("");
			if new_body.is_empty() || new_body.len() > 10_000 {
				return Err(AppError::bad_request("Invalid comment body"));
			}
			sqlx::query(
				"UPDATE project_issue_comments SET content = ?, updated_at = ? WHERE id = ?",
			)
			.bind(new_body)
			.bind(now)
			.bind(comment_id)
			.execute(&state.db)
			.await?;
		}
		"delete" => {
			if !can_manage && !is_author {
				return Err(AppError::forbidden("Forbidden"));
			}
			sqlx::query(
				"UPDATE project_issue_comments SET status = 'deleted', updated_at = ? WHERE id = ?",
			)
			.bind(now)
			.bind(comment_id)
			.execute(&state.db)
			.await?;
			return Ok(HttpResponse::Ok().json(json!({ "success": true, "deleted": true })));
		}
		"hide" | "show" => {
			if !can_manage {
				return Err(AppError::forbidden("Forbidden"));
			}
			let next_status = if action == "hide" { "hidden" } else { "visible" };
			sqlx::query(
				"UPDATE project_issue_comments SET status = ?, updated_at = ? WHERE id = ?",
			)
			.bind(next_status)
			.bind(now)
			.bind(comment_id)
			.execute(&state.db)
			.await?;
		}
		_ => return Err(AppError::bad_request("Invalid action")),
	}

	let updated = sqlx::query(
		"SELECT c.id, c.issue_id, c.parent_id, c.content, c.status, c.created_at, c.updated_at, \
		 u.id AS author_uid, u.username AS author_username, u.avatar AS author_avatar \
		 FROM project_issue_comments c JOIN users u ON u.id = c.user_id WHERE c.id = ? LIMIT 1",
	)
	.bind(comment_id)
	.fetch_one(&state.db)
	.await?;

	let content_str = row_opt_str(&updated, "content").unwrap_or_default();
	Ok(HttpResponse::Ok().json(json!({
		"comment": {
			"id": row_i64(&updated, "id"),
			"issue_id": row_i64(&updated, "issue_id"),
			"parent_id": row_opt_i64(&updated, "parent_id"),
			"body": content_str,
			"content": content_str,
			"is_hidden": row_str(&updated, "status") == "hidden",
			"created_at": row_i64(&updated, "created_at"),
			"updated_at": row_i64(&updated, "updated_at"),
			"author": format_user_ref(&updated, "author_u"),
		}
	})))
}