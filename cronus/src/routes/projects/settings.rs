use crate::{
	clients::{
		db::{row_bool, row_dt_iso, row_i64, row_opt_i64, row_opt_str, row_str},
		storage::StorageScope,
	},
	error::AppError,
	middleware::{auth::AuthUser, project_access::get_user_role},
	state::AppState,
	utils::{
		cache::bump_cache_generation,
		images::{process_image, store_image, ProcessImageOptions},
		organizations::{
			collaborator_permissions, log_organization_audit, org_permissions,
			org_project_permissions, parse_permissions_json, resolve_project_access,
			DEFAULT_ORG_PROJECT_PERMISSIONS,
		},
		project_cache::bump_project_cache_version,
		project_disclosures::get_project_disclosure_state,
		sanitize::{
			contains_emoji_like, sanitize_external_url, sanitize_markdown_text, sanitize_plain_text,
		},
	},
};
use actix_multipart::Multipart;
use actix_web::{get, put, web, HttpResponse};
use chrono::Utc;
use futures_util::TryStreamExt;
use serde_json::{json, Value};
use std::collections::HashSet;
use url::Url;

const MAX_ICON_BYTES: usize = 20 * 1024 * 1024;
const DISCLOSURE_TEXT_LIMIT: usize = 2000;
const DISCLOSURE_LIST_LIMIT: usize = 12;
const DISCLOSURE_LIST_ITEM_LIMIT: usize = 240;

async fn resolve_project_meta(
	db: &sqlx::MySqlPool,
	ident: &str,
) -> Result<Option<(String, String, i64, Option<String>)>, AppError> {
	let row = sqlx::query(
		"SELECT id, slug, user_id, icon_url FROM projects \
		 WHERE BINARY id = BINARY ? OR slug = ? ORDER BY (BINARY id = BINARY ?) DESC LIMIT 1",
	)
	.bind(ident)
	.bind(ident)
	.bind(ident)
	.fetch_optional(db)
	.await?;
	Ok(row.map(|r| {
		(
			row_str(&r, "id"),
			row_str(&r, "slug"),
			row_i64(&r, "user_id"),
			row_opt_str(&r, "icon_url"),
		)
	}))
}

fn parse_bool_val(v: &Value) -> Option<bool> {
	match v {
		Value::Bool(b) => Some(*b),
		Value::Number(n) => match n.as_i64() {
			Some(1) => Some(true),
			Some(0) => Some(false),
			_ => None,
		},
		Value::String(s) => match s.trim().to_lowercase().as_str() {
			"true" | "1" => Some(true),
			"false" | "0" => Some(false),
			_ => None,
		},
		_ => None,
	}
}

fn extract_hytale_wiki_slug(url_val: &str) -> Option<String> {
	let parsed = Url::parse(url_val).ok()?;
	if !parsed.host_str()?.eq_ignore_ascii_case("wiki.hytalemodding.dev") {
		return None;
	}
	let parts: Vec<&str> = parsed.path_segments()?.filter(|s| !s.is_empty()).collect();
	let idx = parts.iter().position(|p| p.eq_ignore_ascii_case("mod"))?;
	let slug = parts.get(idx + 1)?.trim().to_lowercase();
	if !slug.is_empty() && slug.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
		Some(slug)
	} else {
		None
	}
}

#[put("/{slug}/settings")]
pub async fn update_project_settings(
	path: web::Path<String>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let ident = path.into_inner();
	let (pid, pslug, owner_id, _) = resolve_project_meta(&state.db, &ident)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(org_project_permissions::EDIT_DETAILS) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let mut set_parts: Vec<&str> = Vec::new();
	let mut title_val: Option<String> = None;
	let mut summary_val: Option<String> = None;
	let mut vis_val: Option<String> = None;
	let mut players_val: Option<i64> = None;

	if let Some(t) = body.get("title").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
		let clean = sanitize_plain_text(t, false);
		if contains_emoji_like(&clean) {
			return Err(AppError::status_json(
				actix_web::http::StatusCode::BAD_REQUEST,
				json!({ "code": "name_emoji", "message": "Names cannot contain emoji" }),
			));
		}
		title_val = Some(clean);
		set_parts.push("title = ?");
	}

	if let Some(s_raw) = body.get("summary") {
		let safe = sanitize_plain_text(s_raw.as_str().unwrap_or(""), false);
		if safe.is_empty() {
			return Err(AppError::bad_request("Summary cannot be empty"));
		}
		if safe.chars().count() < 30 {
			return Err(AppError::bad_request("Summary must be at least 30 characters"));
		}
		if safe.chars().count() > 256 {
			return Err(AppError::bad_request("Summary must be 256 characters or fewer"));
		}
		summary_val = Some(safe);
		set_parts.push("summary = ?");
	}

	if let Some(v) = body.get("visibility").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
		vis_val = Some(v.to_string());
		set_parts.push("visibility = ?");
	}

	if let Some(p) = body.get("show_players_last_14d") {
		let b = parse_bool_val(p)
			.ok_or_else(|| AppError::bad_request("show_players_last_14d must be a boolean"))?;
		players_val = Some(if b { 1 } else { 0 });
		set_parts.push("show_players_last_14d = ?");
	}

	if set_parts.is_empty() {
		return Err(AppError::bad_request("No data to update"));
	}

	let sql = format!("UPDATE projects SET {} WHERE id = ?", set_parts.join(", "));
	let mut q = sqlx::query(&sql);
	if let Some(ref v) = title_val {
		q = q.bind(v);
	}
	if let Some(ref v) = summary_val {
		q = q.bind(v);
	}
	if let Some(ref v) = vis_val {
		q = q.bind(v);
	}
	if let Some(v) = players_val {
		q = q.bind(v);
	}
	q.bind(&pid).execute(&state.db).await?;

	bump_project_cache_version(&state.redis, &pslug).await;
	Ok(HttpResponse::Ok().json(json!({ "success": true, "message": "Project settings updated" })))
}

#[put("/{slug}/description")]
pub async fn update_project_description(
	path: web::Path<String>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let ident = path.into_inner();
	let (pid, pslug, owner_id, _) = resolve_project_meta(&state.db, &ident)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(org_project_permissions::EDIT_BODY) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let desc = sanitize_markdown_text(body.get("description").and_then(|v| v.as_str()).unwrap_or(""));
	sqlx::query("UPDATE projects SET description = ? WHERE id = ?")
		.bind(&desc)
		.bind(&pid)
		.execute(&state.db)
		.await?;

	bump_project_cache_version(&state.redis, &pslug).await;
	Ok(HttpResponse::Ok().json(json!({ "success": true, "message": "Project description updated" })))
}

#[put("/{slug}/license")]
pub async fn update_project_license(
	path: web::Path<String>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let ident = path.into_inner();
	let (pid, pslug, owner_id, _) = resolve_project_meta(&state.db, &ident)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(org_project_permissions::EDIT_DETAILS) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let lid_raw = body.get("license_id");
	let lname_raw = body.get("license_name");

	if lid_raw.is_none() && lname_raw.is_none() {
		return Err(AppError::bad_request("No data to update"));
	}

	let validated = crate::utils::license::validate_and_normalize_license(
		lid_raw.and_then(|v| v.as_str()),
		lname_raw.and_then(|v| v.as_str()),
	)?;

	let mut set_parts = Vec::new();
	if lid_raw.is_some() {
		set_parts.push("license_id = ?");
	}
	if lname_raw.is_some() || lid_raw.is_some() {
		set_parts.push("license_name = ?");
	}
	let sql = format!("UPDATE projects SET {} WHERE id = ?", set_parts.join(", "));
	let mut q = sqlx::query(&sql);
	if lid_raw.is_some() {
		q = q.bind(&validated.id);
	}
	if lname_raw.is_some() || lid_raw.is_some() {
		q = q.bind(&validated.name);
	}
	q.bind(&pid).execute(&state.db).await?;

	bump_project_cache_version(&state.redis, &pslug).await;
	Ok(HttpResponse::Ok().json(json!({ "success": true, "message": "Project license updated" })))
}

#[put("/{slug}/links")]
pub async fn update_project_links(
	path: web::Path<String>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let ident = path.into_inner();
	let (pid, pslug, owner_id, _) = resolve_project_meta(&state.db, &ident)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(org_project_permissions::EDIT_DETAILS) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let mut set_parts: Vec<&str> = Vec::new();
	let mut vals: Vec<Option<String>> = Vec::new();

	for (field, label) in [
		("issue_url", "Issue Tracker URL"),
		("source_url", "Source Code URL"),
		("wiki_url", "Wiki URL"),
		("discord_url", "Discord URL"),
	] {
		if let Some(v) = body.get(field) {
			let raw = v.as_str().unwrap_or("").trim();
			if raw.is_empty() {
				set_parts.push(match field {
					"issue_url" => "issue_url = ?",
					"source_url" => "source_url = ?",
					"wiki_url" => "wiki_url = ?",
					_ => "discord_url = ?",
				});
				vals.push(None);
			} else {
				let safe = sanitize_external_url(raw)
					.ok_or_else(|| AppError::bad_request(format!("Invalid {label}")))?;
				set_parts.push(match field {
					"issue_url" => "issue_url = ?",
					"source_url" => "source_url = ?",
					"wiki_url" => "wiki_url = ?",
					_ => "discord_url = ?",
				});
				vals.push(Some(safe));
			}
		}
	}

	if let Some(hw) = body.get("hytale_wiki_url") {
		let raw = hw.as_str().unwrap_or("").trim();
		if raw.is_empty() {
			set_parts.push("hytale_wiki_slug = ?");
			vals.push(None);
		} else {
			let safe = sanitize_external_url(raw);
			if let Some(s) = safe {
				let slug_val = extract_hytale_wiki_slug(&s)
					.ok_or_else(|| AppError::bad_request("Invalid HytaleModding Wiki URL"))?;
				set_parts.push("hytale_wiki_slug = ?");
				vals.push(Some(slug_val));
			} else {
				set_parts.push("hytale_wiki_slug = ?");
				vals.push(None);
			}
		}
	}

	if set_parts.is_empty() {
		return Err(AppError::bad_request("No data to update"));
	}

	let sql = format!("UPDATE projects SET {} WHERE id = ?", set_parts.join(", "));
	let mut q = sqlx::query(&sql);
	for v in &vals {
		q = q.bind(v);
	}
	q.bind(&pid).execute(&state.db).await?;

	bump_project_cache_version(&state.redis, &pslug).await;
	Ok(HttpResponse::Ok().json(json!({ "success": true, "message": "Project links updated" })))
}

#[put("/{slug}/icon")]
pub async fn update_project_icon(
	path: web::Path<String>,
	auth: AuthUser,
	mut payload: Multipart,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let ident = path.into_inner();
	let (pid, pslug, owner_id, old_icon) = resolve_project_meta(&state.db, &ident)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(org_project_permissions::EDIT_DETAILS) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let mut icon_bytes: Option<Vec<u8>> = None;
	while let Some(mut field) = payload.try_next().await.map_err(|e| AppError::bad_request(e.to_string()))? {
		let name = field
			.content_disposition()
			.and_then(|cd| cd.get_name())
			.unwrap_or("")
			.to_string();
		if name == "icon" {
			let mut buf = Vec::new();
			while let Some(chunk) = field.try_next().await.map_err(|e| AppError::bad_request(e.to_string()))? {
				if buf.len() + chunk.len() > MAX_ICON_BYTES {
					return Err(AppError::status_msg(
						actix_web::http::StatusCode::PAYLOAD_TOO_LARGE,
						"Image must be 20 MB or smaller",
					));
				}
				buf.extend_from_slice(&chunk);
			}
			if !buf.is_empty() {
				icon_bytes = Some(buf);
			}
		}
	}

	let raw = icon_bytes.ok_or_else(|| AppError::bad_request("No file uploaded"))?;
	let img = process_image(
		&raw,
		ProcessImageOptions {
			color: true,
			keep_webp: true,
			..Default::default()
		},
	)
	.await?;
	let color = img.color;
	let (_, icon_url) = store_image(&state.storage, &format!("projects/{pid}"), &img).await?;

	sqlx::query("UPDATE projects SET icon_url = ?, color = ? WHERE id = ?")
		.bind(&icon_url)
		.bind(color.map(|c| c as i64))
		.bind(&pid)
		.execute(&state.db)
		.await?;

	if let Some(old) = old_icon {
		if let Some(k) = old.strip_prefix("https://cdn.modifold.com/") {
			if k.starts_with(&format!("projects/{pid}/")) {
				let _ = state.storage.delete_object(StorageScope::Public, k).await;
			}
		}
	}

	bump_project_cache_version(&state.redis, &pslug).await;
	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"icon_url": icon_url,
		"color": color,
	})))
}

#[get("/{slug}/settings")]
pub async fn get_project_settings(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let ident = path.into_inner();
	let (pid, _pslug, owner_id, _) = resolve_project_meta(&state.db, &ident)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let uid = auth.0.id;
	let (access, role) = tokio::join!(
		resolve_project_access(&state.db, &pid, Some(owner_id), uid),
		get_user_role(&state.db, uid)
	);
	let is_mod = matches!(role.ok().flatten().as_deref(), Some("admin") | Some("moderator"));
	let can_access = is_mod
		|| access.has_project_permission(org_project_permissions::EDIT_DETAILS)
		|| access.has_project_permission(org_project_permissions::EDIT_BODY)
		|| access.has_project_permission(org_project_permissions::EDIT_GALLERY)
		|| access.has_project_permission(org_project_permissions::MANAGE_VERSIONS)
		|| access.has_project_permission(collaborator_permissions::VIEW_ANALYTICS)
		|| access.has_project_permission(collaborator_permissions::MANAGE_INVITES)
		|| access.has_project_permission(collaborator_permissions::EDIT_MEMBERS)
		|| access.has_project_permission(collaborator_permissions::REMOVE_MEMBERS)
		|| access.has_project_permission(org_project_permissions::DELETE_PROJECT);

	if !can_access {
		return Err(AppError::forbidden(
			"Access denied. You do not have permissions to edit this project.",
		));
	}

	let r = sqlx::query(
		"SELECT *, EXISTS(SELECT 1 FROM project_libraries l WHERE l.project_id=projects.id) AS is_library, \
		 (SELECT COUNT(*) FROM project_versions WHERE project_id = projects.id) AS versions_count \
		 FROM projects WHERE id = ? LIMIT 1",
	)
	.bind(&pid)
	.fetch_one(&state.db)
	.await?;

	let org_row = sqlx::query(
		"SELECT o.id, o.slug, o.name, o.summary, o.icon_url \
		 FROM organization_projects op \
		 INNER JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci \
		 WHERE op.project_id = ? LIMIT 1",
	)
	.bind(&pid)
	.fetch_optional(&state.db)
	.await?;

	let org_json = org_row.map(|o| {
		json!({
			"id": row_str(&o, "id"),
			"slug": row_str(&o, "slug"),
			"name": row_str(&o, "name"),
			"summary": row_opt_str(&o, "summary").unwrap_or_default(),
			"icon_url": row_opt_str(&o, "icon_url").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
		})
	});

	let (disclosures, archive) = get_project_disclosure_state(
		&state.db,
		&pid,
		Some((row_bool(&r, "is_archived"), row_opt_str(&r, "archive_explanation"))),
	)
	.await;

	Ok(HttpResponse::Ok().json(json!({
		"id": row_str(&r, "id"),
		"slug": row_str(&r, "slug"),
		"user_id": row_i64(&r, "user_id"),
		"title": row_str(&r, "title"),
		"summary": row_opt_str(&r, "summary"),
		"description": row_opt_str(&r, "description"),
		"visibility": row_str(&r, "visibility"),
		"project_type": row_str(&r, "project_type"),
		"status": row_str(&r, "status"),
		"icon_url": row_opt_str(&r, "icon_url"),
		"color": row_opt_i64(&r, "color"),
		"tags": row_opt_str(&r, "tags"),
		"issue_url": row_opt_str(&r, "issue_url"),
		"source_url": row_opt_str(&r, "source_url"),
		"wiki_url": row_opt_str(&r, "wiki_url"),
		"discord_url": row_opt_str(&r, "discord_url"),
		"hytale_wiki_slug": row_opt_str(&r, "hytale_wiki_slug"),
		"issues_enabled": row_bool(&r, "issues_enabled"),
		"is_library": row_bool(&r, "is_library"),
		"comments_enabled": row_bool(&r, "comments_enabled"),
		"show_players_last_14d": row_bool(&r, "show_players_last_14d"),
		"show_owner_as_author": row_bool(&r, "show_owner_as_author"),
		"showProjectBackground": row_bool(&r, "showProjectBackground"),
		"owner_role": row_opt_str(&r, "owner_role"),
		"downloads": row_i64(&r, "downloads"),
		"followers": row_i64(&r, "followers"),
		"views": row_i64(&r, "views"),
		"is_archived": row_bool(&r, "is_archived"),
		"archive_explanation": row_opt_str(&r, "archive_explanation"),
		"license_id": row_opt_str(&r, "license_id"),
		"license_name": row_opt_str(&r, "license_name"),
		"source_platform": row_opt_str(&r, "source_platform"),
		"source_project_id": row_opt_str(&r, "source_project_id"),
		"versions_count": row_i64(&r, "versions_count"),
		"created_at": row_dt_iso(&r, "created_at"),
		"updated_at": row_dt_iso(&r, "updated_at"),
		"license": {
			"id": row_opt_str(&r, "license_id"),
			"name": row_opt_str(&r, "license_name"),
		},
		"organization": org_json,
		"organization_options": [],
		"disclosures": disclosures,
		"archive": archive,
		"permissions": {
			"is_owner": access.is_owner,
			"can_manage_collaborators": access.has_project_permission(collaborator_permissions::MANAGE_INVITES)
				|| access.has_project_permission(collaborator_permissions::EDIT_MEMBERS)
				|| access.has_project_permission(collaborator_permissions::REMOVE_MEMBERS),
			"can_manage_invites": access.has_project_permission(collaborator_permissions::MANAGE_INVITES),
			"can_edit_members": access.has_project_permission(collaborator_permissions::EDIT_MEMBERS),
			"can_remove_members": access.has_project_permission(collaborator_permissions::REMOVE_MEMBERS),
			"can_edit_details": access.has_project_permission(org_project_permissions::EDIT_DETAILS),
			"can_edit_body": access.has_project_permission(org_project_permissions::EDIT_BODY),
			"can_edit_gallery": access.has_project_permission(org_project_permissions::EDIT_GALLERY),
			"can_manage_versions": access.has_project_permission(org_project_permissions::MANAGE_VERSIONS),
			"can_upload_versions": access.has_project_permission(collaborator_permissions::UPLOAD_VERSION),
			"can_edit_versions": access.has_project_permission(collaborator_permissions::EDIT_VERSION),
			"can_delete_versions": access.has_project_permission(collaborator_permissions::DELETE_VERSION),
			"can_view_analytics": access.has_project_permission(collaborator_permissions::VIEW_ANALYTICS),
			"can_delete_project": access.has_project_permission(org_project_permissions::DELETE_PROJECT),
		}
	})))
}

#[put("/{slug}/disclosures")]
pub async fn update_project_disclosures(
	path: web::Path<String>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let ident = path.into_inner();
	let (pid, pslug, owner_id, _) = resolve_project_meta(&state.db, &ident)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(org_project_permissions::EDIT_DETAILS) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let source = body.get("disclosures").and_then(|v| v.as_object());
	let archive_src = body.get("archive").and_then(|v| v.as_object());
	let license_src = body.get("license").and_then(|v| v.as_object());

	let has_license = license_src
		.map(|l| l.contains_key("id") || l.contains_key("name"))
		.unwrap_or(false);
	let (license_id, license_name) = if has_license {
		let validated = crate::utils::license::validate_and_normalize_license(
			license_src.and_then(|l| l.get("id").and_then(|v| v.as_str())),
			license_src
				.and_then(|l| l.get("name").and_then(|v| v.as_str()))
				.map(|s| sanitize_plain_text(s, true))
				.as_deref(),
		)?;
		(validated.id, validated.name)
	} else {
		(
			"arr".to_string(),
			"All Rights Reserved / No License".to_string(),
		)
	};

	let get_b = |map: Option<&serde_json::Map<String, Value>>, k: &str| -> bool {
		map.and_then(|m| m.get(k)).and_then(parse_bool_val).unwrap_or(false)
	};
	let get_text = |map: Option<&serde_json::Map<String, Value>>, k: &str| -> String {
		map.and_then(|m| m.get(k))
			.and_then(|v| v.as_str())
			.map(|s| sanitize_plain_text(s, true).chars().take(DISCLOSURE_TEXT_LIMIT).collect())
			.unwrap_or_default()
	};
	let get_list = |map: Option<&serde_json::Map<String, Value>>, k: &str| -> Vec<String> {
		let mut seen = HashSet::new();
		let mut out = Vec::new();
		if let Some(arr) = map.and_then(|m| m.get(k)).and_then(|v| v.as_array()) {
			for item in arr {
				if let Some(s) = item.as_str() {
					let clean: String = sanitize_plain_text(s, true)
						.chars()
						.take(DISCLOSURE_LIST_ITEM_LIMIT)
						.collect();
					if !clean.is_empty() && seen.insert(clean.clone()) {
						out.push(clean);
						if out.len() >= DISCLOSURE_LIST_LIMIT {
							break;
						}
					}
				}
			}
		}
		out
	};

	let ai_gen = get_b(source, "ai_generated");
	let ai_code = ai_gen && get_b(source, "ai_code");
	let ai_assets = ai_gen && get_b(source, "ai_assets");
	let ai_text = ai_gen && get_b(source, "ai_text");
	let ai_func = ai_gen && get_b(source, "ai_functionality");
	let paid = get_b(source, "contains_paid_features");
	let telemetry = get_b(source, "contains_telemetry");
	let photo = get_b(source, "photosensitivity_warning");
	let is_archived = get_b(archive_src, "is_archived");

	let ai_expl = if ai_gen { get_text(source, "ai_explanation") } else { String::new() };
	let paid_list = if paid { get_list(source, "paid_features") } else { Vec::new() };
	let telemetry_consent = if telemetry {
		source
			.and_then(|m| m.get("telemetry_consent"))
			.and_then(|v| v.as_str())
			.filter(|s| matches!(*s, "opt_in" | "opt_out" | "always_active"))
			.map(str::to_string)
	} else {
		None
	};
	let telemetry_data = if telemetry { get_list(source, "telemetry_data") } else { Vec::new() };
	let photo_expl = if photo { get_text(source, "photosensitivity_explanation") } else { String::new() };
	let archive_expl = if is_archived { get_text(archive_src, "explanation") } else { String::new() };

	if ai_gen && !ai_code && !ai_assets && !ai_text && !ai_func {
		return Err(AppError::bad_request("Select at least one way generative AI is used"));
	}
	if paid && paid_list.is_empty() {
		return Err(AppError::bad_request("List at least one paid feature"));
	}
	if telemetry && (telemetry_consent.is_none() || telemetry_data.is_empty()) {
		return Err(AppError::bad_request("Select a telemetry consent model and list the collected data"));
	}
	if photo && photo_expl.is_empty() {
		return Err(AppError::bad_request("Add an explanation for the photosensitivity warning"));
	}

	let mut tx = state.db.begin().await?;
	sqlx::query(
		"INSERT INTO project_disclosures \
		 (project_id, ai_generated, ai_code, ai_assets, ai_text, ai_functionality, ai_explanation, \
		  contains_paid_features, paid_features, contains_telemetry, telemetry_consent, telemetry_data, \
		  photosensitivity_warning, photosensitivity_explanation) \
		 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
		 ON DUPLICATE KEY UPDATE \
		 ai_generated = VALUES(ai_generated), ai_code = VALUES(ai_code), ai_assets = VALUES(ai_assets), \
		 ai_text = VALUES(ai_text), ai_functionality = VALUES(ai_functionality), ai_explanation = VALUES(ai_explanation), \
		 contains_paid_features = VALUES(contains_paid_features), paid_features = VALUES(paid_features), \
		 contains_telemetry = VALUES(contains_telemetry), telemetry_consent = VALUES(telemetry_consent), \
		 telemetry_data = VALUES(telemetry_data), photosensitivity_warning = VALUES(photosensitivity_warning), \
		 photosensitivity_explanation = VALUES(photosensitivity_explanation)",
	)
	.bind(&pid)
	.bind(ai_gen)
	.bind(ai_code)
	.bind(ai_assets)
	.bind(ai_text)
	.bind(ai_func)
	.bind(if ai_expl.is_empty() { None } else { Some(&ai_expl) })
	.bind(paid)
	.bind(serde_json::to_string(&paid_list)?)
	.bind(telemetry)
	.bind(&telemetry_consent)
	.bind(serde_json::to_string(&telemetry_data)?)
	.bind(photo)
	.bind(if photo_expl.is_empty() { None } else { Some(&photo_expl) })
	.execute(&mut *tx)
	.await?;

	if has_license {
		sqlx::query("UPDATE projects SET license_id = ?, license_name = ? WHERE id = ?")
			.bind(&license_id)
			.bind(&license_name)
			.bind(&pid)
			.execute(&mut *tx)
			.await?;
	}
	sqlx::query("UPDATE projects SET is_archived = ?, archive_explanation = ? WHERE id = ?")
		.bind(is_archived)
		.bind(if archive_expl.is_empty() { None } else { Some(&archive_expl) })
		.bind(&pid)
		.execute(&mut *tx)
		.await?;
	tx.commit().await?;

	bump_project_cache_version(&state.redis, &pslug).await;
	bump_cache_generation(&state.redis, "projects").await;
	bump_cache_generation(&state.redis, "discover").await;
	bump_cache_generation(&state.redis, "user_likes").await;

	let (disclosures, archive) = get_project_disclosure_state(&state.db, &pid, None).await;
	let mut resp = json!({
		"success": true,
		"disclosures": disclosures,
		"archive": archive,
	});
	if has_license {
		resp["license"] = json!({ "id": license_id, "name": license_name });
	}
	Ok(HttpResponse::Ok().json(resp))
}

#[get("/{slug}/organization-options")]
pub async fn get_project_organization_options(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let ident = path.into_inner();
	let (pid, _pslug, owner_id, _) = resolve_project_meta(&state.db, &ident)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(org_project_permissions::EDIT_DETAILS) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let rows = sqlx::query(
		"SELECT o.id, o.slug, o.name, o.summary, o.icon_url, o.owner_user_id, om.organization_permissions \
		 FROM organization_members om \
		 INNER JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = om.organization_id COLLATE utf8mb4_unicode_ci \
		 WHERE om.user_id = ? AND om.status = 'accepted' ORDER BY o.updated_at DESC",
	)
	.bind(auth.0.id)
	.fetch_all(&state.db)
	.await?;

	let orgs: Vec<Value> = rows
		.into_iter()
		.filter(|r| {
			if row_i64(r, "owner_user_id") == auth.0.id {
				return true;
			}
			let perms = parse_permissions_json(row_opt_str(r, "organization_permissions").as_deref());
			perms.iter().any(|p| p == org_permissions::ADD_PROJECT)
		})
		.map(|r| {
			json!({
				"id": row_str(&r, "id"),
				"slug": row_str(&r, "slug"),
				"name": row_str(&r, "name"),
				"summary": row_opt_str(&r, "summary").unwrap_or_default(),
				"icon_url": row_opt_str(&r, "icon_url").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
			})
		})
		.collect();

	Ok(HttpResponse::Ok().json(json!({ "organizations": orgs })))
}

#[put("/{slug}/organization")]
pub async fn update_project_organization(
	path: web::Path<String>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let ident = path.into_inner();
	let (pid, pslug, owner_id, _) = resolve_project_meta(&state.db, &ident)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let target_org_slug = sanitize_plain_text(
		body.get("organization_slug").and_then(|v| v.as_str()).unwrap_or(""),
		false,
	);
	let now = Utc::now().timestamp();

	let current = sqlx::query(
		"SELECT op.organization_id, o.slug AS organization_slug \
		 FROM organization_projects op \
		 INNER JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci \
		 WHERE op.project_id = ? LIMIT 1",
	)
	.bind(&pid)
	.fetch_optional(&state.db)
	.await?;
	let current_org_id = current.as_ref().map(|r| row_str(r, "organization_id"));

	let project_access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;

	if target_org_slug.is_empty() {
		let Some(cur_id) = current_org_id else {
			return Ok(HttpResponse::Ok().json(json!({ "success": true, "organization": null })));
		};
		let can_remove = project_access.is_owner;
		if !can_remove {
			let org_acc = sqlx::query(
				"SELECT o.owner_user_id, om.organization_permissions FROM organization_members om \
				 INNER JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = om.organization_id COLLATE utf8mb4_unicode_ci \
				 WHERE om.organization_id = ? AND om.user_id = ? AND om.status = 'accepted' LIMIT 1",
			)
			.bind(&cur_id)
			.bind(auth.0.id)
			.fetch_optional(&state.db)
			.await?;
			let allowed = org_acc
				.map(|r| {
					row_i64(&r, "owner_user_id") == auth.0.id
						|| parse_permissions_json(row_opt_str(&r, "organization_permissions").as_deref())
							.iter()
							.any(|p| p == org_permissions::REMOVE_PROJECT)
				})
				.unwrap_or(false);
			if !allowed {
				return Err(AppError::forbidden(
					"You do not have permission to remove this project from organization",
				));
			}
		}

		sqlx::query("DELETE FROM organization_projects WHERE project_id = ?")
			.bind(&pid)
			.execute(&state.db)
			.await?;
		sqlx::query("DELETE FROM organization_member_project_overrides WHERE organization_id = ? AND project_id = ?")
			.bind(&cur_id)
			.bind(&pid)
			.execute(&state.db)
			.await?;
		log_organization_audit(
			&state.db,
			&cur_id,
			auth.0.id,
			"organization_project_detached",
			Some("project"),
			Some(&pid),
			Some(&json!({ "project_slug": pslug })),
		)
		.await;
		bump_project_cache_version(&state.redis, &pslug).await;
		return Ok(HttpResponse::Ok().json(json!({ "success": true, "organization": null })));
	}

	if !project_access.has_project_permission(org_project_permissions::EDIT_DETAILS) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let target = sqlx::query(
		"SELECT id, slug, name, summary, icon_url, owner_user_id FROM organizations WHERE slug = ? LIMIT 1",
	)
	.bind(&target_org_slug)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Organization not found"))?;
	let target_id = row_str(&target, "id");

	let target_member = sqlx::query(
		"SELECT organization_permissions FROM organization_members WHERE organization_id = ? AND user_id = ? AND status = 'accepted' LIMIT 1",
	)
	.bind(&target_id)
	.bind(auth.0.id)
	.fetch_optional(&state.db)
	.await?;
	let can_add = row_i64(&target, "owner_user_id") == auth.0.id
		|| target_member
			.map(|r| {
				parse_permissions_json(row_opt_str(&r, "organization_permissions").as_deref())
					.iter()
					.any(|p| p == org_permissions::ADD_PROJECT)
			})
			.unwrap_or(false);
	if !can_add {
		return Err(AppError::forbidden(
			"You do not have permission to add projects to this organization",
		));
	}

	sqlx::query(
		"INSERT INTO organization_projects (organization_id, project_id, attached_by_user_id, created_at) \
		 VALUES (?, ?, ?, ?) \
		 ON DUPLICATE KEY UPDATE organization_id = VALUES(organization_id), \
		 attached_by_user_id = VALUES(attached_by_user_id), created_at = VALUES(created_at)",
	)
	.bind(&target_id)
	.bind(&pid)
	.bind(auth.0.id)
	.bind(now)
	.execute(&state.db)
	.await?;

	sqlx::query("DELETE FROM organization_member_project_overrides WHERE project_id = ? AND organization_id <> ?")
		.bind(&pid)
		.bind(&target_id)
		.execute(&state.db)
		.await?;

	let default_perms = serde_json::to_string(DEFAULT_ORG_PROJECT_PERMISSIONS)?;
	sqlx::query(
		"INSERT INTO organization_member_project_overrides \
		 (organization_id, user_id, project_id, role, project_permissions, created_at, updated_at) \
		 SELECT om.organization_id, om.user_id, ?, NULL, ?, ?, ? \
		 FROM organization_members om \
		 INNER JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = om.organization_id COLLATE utf8mb4_unicode_ci \
		 WHERE om.organization_id = ? AND om.status = 'accepted' AND om.user_id <> o.owner_user_id \
		 ON DUPLICATE KEY UPDATE updated_at = VALUES(updated_at)",
	)
	.bind(&pid)
	.bind(&default_perms)
	.bind(now)
	.bind(now)
	.bind(&target_id)
	.execute(&state.db)
	.await?;

	log_organization_audit(
		&state.db,
		&target_id,
		auth.0.id,
		if current_org_id.is_some() {
			"organization_project_moved_in"
		} else {
			"organization_project_attached"
		},
		Some("project"),
		Some(&pid),
		Some(&json!({ "project_slug": pslug, "from_organization_id": current_org_id })),
	)
	.await;

	bump_project_cache_version(&state.redis, &pslug).await;
	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"organization": {
			"id": target_id,
			"slug": row_str(&target, "slug"),
			"name": row_str(&target, "name"),
			"summary": row_opt_str(&target, "summary").unwrap_or_default(),
			"icon_url": row_opt_str(&target, "icon_url").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
		}
	})))
}