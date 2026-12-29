use crate::{
	clients::{
		db::{row_bool, row_dt_iso, row_i64, row_opt_i64, row_opt_str, row_str},
		storage::StorageScope,
	},
	error::AppError,
	middleware::{
		auth::{AuthUser, OptionalAuthUser},
		project_access::get_user_role,
	},
	state::AppState,
	utils::{
		achievements::award_first_approved_project_achievement,
		argus::queue_argus_scan,
		author_support::get_author_support_recipient,
		cache::{get_cache_json, set_cache_json},
		game_version_branches::normalize_game_version_branches,
		images::{process_image, store_image, ProcessImageOptions},
		organizations::{collaborator_permissions, org_project_permissions, resolve_project_access},
		project_cache::{bump_project_cache_version, bump_project_cache_version_by_id, get_project_cache_version},
		project_deletion::delete_projects_tx,
		project_details::{
			get_project_by_slug, get_version_file_fields, normalize_project_owner_role,
			normalize_project_type, parse_json_string_array, DEFAULT_VERSION_LIMIT, MAX_VERSION_LIMIT,
			MAX_VERSION_OFFSET,
		},
		project_disclosures::get_project_disclosure_state,
		project_players::get_project_players_in_last_days_by_slug,
		project_visibility::{
			can_access_restricted_project, can_read_project, can_view_private_project_versions,
			PRIVATE_VERSION_STATUSES, VISIBLE_VERSION_STATUSES,
		},
		sanitize::{contains_emoji_like, sanitize_plain_text},
		slug::{generate_random_slug, get_slug_validation_message, slugify_basic, validate_slug},
		version_deps::get_version_dependencies_by_ids,
		version_notifications::{
			fanout_project_release_notifications_tx, send_project_moderation_owner_notification,
		},
	},
};
use actix_multipart::Multipart;
use actix_web::{delete, get, http::header, post, put, web, HttpResponse};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::Utc;
use futures_util::TryStreamExt;
use rand::Rng;
use rand::RngCore;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

const MAX_ICON_BYTES: usize = 20 * 1024 * 1024;

fn generate_project_id() -> String {
	let mut bytes = [0u8; 4];
	rand::thread_rng().fill_bytes(&mut bytes);
	URL_SAFE_NO_PAD.encode(bytes)
}

#[derive(Deserialize)]
pub struct ProjectDetailQuery {
	pub versions_limit: Option<String>,
	pub versions_offset: Option<String>,
}

fn parse_ver_int(raw: Option<&str>, name: &str, fallback: i64, max_val: i64) -> Result<i64, AppError> {
	let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
		return Ok(fallback);
	};
	if !s.chars().all(|c| c.is_ascii_digit()) {
		return Err(AppError::bad_request(format!("Invalid {name}")));
	}
	let v = s
		.parse::<i64>()
		.map_err(|_| AppError::bad_request(format!("{name} is too large or invalid")))?;
	if v < 0 || v > max_val {
		return Err(AppError::bad_request(format!("{name} is too large or invalid")));
	}
	Ok(v)
}

#[get("/{id}/slug-availability/{candidate}")]
pub async fn check_project_slug_availability(
	path: web::Path<(String, String)>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (id, candidate) = path.into_inner();
	let proj = sqlx::query("SELECT id, user_id, slug FROM projects WHERE id = ? LIMIT 1")
		.bind(&id)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let pid = row_str(&proj, "id");
	let owner_id = row_i64(&proj, "user_id");
	let cur_slug = row_str(&proj, "slug");

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(org_project_permissions::EDIT_DETAILS) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let v = validate_slug(&candidate, 4, 30, candidate == cur_slug);
	if !v.valid {
		return Ok(HttpResponse::Ok()
			.insert_header((header::CACHE_CONTROL, "no-store"))
			.json(json!({
				"available": false,
				"normalized": v.normalized,
				"reason": v.reason,
				"message": get_slug_validation_message(v.reason),
			})));
	}

	let taken = candidate != cur_slug
		&& sqlx::query("SELECT 1 FROM projects WHERE slug = ? AND id <> ? LIMIT 1")
			.bind(&v.normalized)
			.bind(&pid)
			.fetch_optional(&state.db)
			.await?
			.is_some();

	Ok(HttpResponse::Ok()
		.insert_header((header::CACHE_CONTROL, "no-store"))
		.json(json!({
			"available": !taken,
			"normalized": v.normalized,
			"reason": if taken { Some("slug_taken") } else { None },
			"message": if taken { Some("Slug is already taken") } else { None },
		})))
}

#[post("")]
pub async fn create_project(
	auth: AuthUser,
	req: actix_web::HttpRequest,
	body_payload: web::Payload,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let mut fields: HashMap<String, String> = HashMap::new();
	let mut icon_bytes: Option<Vec<u8>> = None;

	let ct = req
		.headers()
		.get("content-type")
		.and_then(|v| v.to_str().ok())
		.unwrap_or("")
		.to_lowercase();

	if ct.starts_with("multipart/form-data") {
		let mut payload = Multipart::new(req.headers(), body_payload);
		while let Some(mut field) = payload.try_next().await.map_err(|e| AppError::bad_request(e.to_string()))? {
			let name = field
				.content_disposition()
				.and_then(|cd| cd.get_name())
				.unwrap_or("")
				.to_string();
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
			if name == "icon" && !buf.is_empty() {
				icon_bytes = Some(buf);
			} else if let Ok(text) = String::from_utf8(buf) {
				fields.insert(name, text);
			}
		}
	} else {
		let bytes = body_payload
			.to_bytes()
			.await
			.map_err(|e| AppError::bad_request(e.to_string()))?;
		if let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&bytes) {
			for (k, v) in map {
				if let Some(s) = v.as_str() {
					fields.insert(k, s.to_string());
				} else if !v.is_null() {
					fields.insert(k, v.to_string());
				}
			}
		}
	}

	let title = fields.get("title").map(String::as_str).unwrap_or("");
	let summary = fields.get("summary").map(String::as_str).unwrap_or("");
	let visibility = fields.get("visibility").map(String::as_str).unwrap_or("public");
	let project_type = fields
		.get("project_type")
		.and_then(|t| normalize_project_type(t))
		.ok_or_else(|| AppError::bad_request("Missing required fields or invalid project type"))?;

	if title.is_empty() || summary.is_empty() {
		return Err(AppError::bad_request(
			"Missing required fields or invalid project type",
		));
	}

	let safe_title = sanitize_plain_text(title, false);
	let safe_summary = sanitize_plain_text(summary, false);
	if contains_emoji_like(&safe_title) {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "code": "name_emoji", "message": "Names cannot contain emoji" }),
		));
	}
	if safe_title.is_empty() || safe_summary.is_empty() {
		return Err(AppError::bad_request("Title and summary cannot be empty"));
	}
	if safe_title.chars().count() > 70 {
		return Err(AppError::bad_request("Title must be 70 characters or fewer"));
	}
	if safe_summary.chars().count() < 30 {
		return Err(AppError::bad_request("Summary must be at least 30 characters"));
	}
	if safe_summary.chars().count() > 256 {
		return Err(AppError::bad_request("Summary must be 256 characters or fewer"));
	}

	let base_slug = slugify_basic(&safe_title);
	let use_random = base_slug.is_empty();
	let mut slug = if use_random {
		generate_random_slug()
	} else {
		base_slug.clone()
	};

	let mut unique = false;
	for _ in 0..10 {
		let exists = sqlx::query("SELECT id FROM projects WHERE slug = ? LIMIT 1")
			.bind(&slug)
			.fetch_optional(&state.db)
			.await?
			.is_some();
		if !exists {
			unique = true;
			break;
		}
		if use_random {
			slug = generate_random_slug();
		} else {
			let n: u32 = rand::thread_rng().gen_range(1..=10000);
			slug = format!("{base_slug}-{n}");
		}
	}
	if !unique {
		return Err(AppError::bad_request("Unable to generate unique slug"));
	}

	let project_id = generate_project_id();
	let mut icon_url = "https://modifold.com/images/no-project-icon.svg".to_string();
	let mut color: Option<u32> = None;

	if let Some(raw_img) = icon_bytes {
		let img = process_image(
			&raw_img,
			ProcessImageOptions {
				color: true,
				keep_webp: true,
				..Default::default()
			},
		)
		.await?;
		color = img.color;
		let (_, url) = store_image(&state.storage, &format!("projects/{project_id}"), &img).await?;
		icon_url = url;
	}

	sqlx::query(
		"INSERT INTO projects (id, slug, user_id, title, summary, visibility, project_type, icon_url, color, license_id, license_name) \
		 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'arr', 'All Rights Reserved / No License')",
	)
	.bind(&project_id)
	.bind(&slug)
	.bind(auth.0.id)
	.bind(&safe_title)
	.bind(&safe_summary)
	.bind(visibility)
	.bind(project_type)
	.bind(&icon_url)
	.bind(color.map(|c| c as i64))
	.execute(&state.db)
	.await?;

	Ok(HttpResponse::Ok().json(json!({
		"id": project_id,
		"slug": slug,
		"title": safe_title,
		"summary": safe_summary,
		"visibility": visibility,
		"project_type": project_type,
		"icon_url": icon_url,
		"color": color,
		"success": true,
	})))
}

#[get("/moderation")]
pub async fn list_moderation_projects(
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let role = get_user_role(&state.db, auth.0.id).await?;
	if !matches!(role.as_deref(), Some("admin") | Some("moderator")) {
		return Err(AppError::forbidden("Unauthorized"));
	}

	let rows = sqlx::query(
		"SELECT id, slug, title, summary, project_type, status, tags, icon_url AS icon \
		 FROM projects WHERE status IN ('queued', 'pending')",
	)
	.fetch_all(&state.db)
	.await?;

	let projects: Vec<Value> = rows
		.iter()
		.map(|r| {
			json!({
				"id": row_str(r, "id"),
				"slug": row_str(r, "slug"),
				"title": row_str(r, "title"),
				"summary": row_opt_str(r, "summary"),
				"project_type": row_str(r, "project_type"),
				"status": row_str(r, "status"),
				"tags": row_opt_str(r, "tags"),
				"icon": row_opt_str(r, "icon"),
			})
		})
		.collect();

	Ok(HttpResponse::Ok().json(json!({ "projects": projects })))
}

#[get("/license/{licenseKey}")]
pub async fn get_license_text(
	path: web::Path<String>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let raw_key = path.into_inner();
	if let Some((spdx_id, full_name, text)) = crate::utils::license::get_local_spdx_license(&raw_key) {
		return Ok(HttpResponse::Ok().json(json!({
			"key": spdx_id.to_lowercase(),
			"name": full_name,
			"spdx_id": spdx_id,
			"body": text,
			"html_url": format!("https://spdx.org/licenses/{spdx_id}.html"),
		})));
	}

	let key = raw_key.to_lowercase();
	let resp = state
		.http
		.get(format!("https://api.github.com/licenses/{key}"))
		.header("Accept", "application/vnd.github.v3+json")
		.header("User-Agent", "Modifold/1.0 (support@modifold.com)")
		.send()
		.await
		.map_err(|_| AppError::internal("Failed to fetch license text"))?;

	if resp.status().as_u16() == 404 {
		return Err(AppError::not_found("License not found"));
	}
	if !resp.status().is_success() {
		return Err(AppError::internal("Failed to fetch license text"));
	}

	let data: Value = resp.json().await.map_err(AppError::internal)?;
	Ok(HttpResponse::Ok().json(json!({
		"key": data.get("key").cloned().unwrap_or(Value::Null),
		"name": data.get("name").cloned().unwrap_or(Value::Null),
		"spdx_id": data.get("spdx_id").cloned().unwrap_or(Value::Null),
		"body": data.get("body").cloned().unwrap_or(Value::Null),
		"html_url": data.get("html_url").cloned().unwrap_or(Value::Null),
	})))
}

#[get("/{projectId}/support")]
pub async fn get_project_support(
	path: web::Path<String>,
	auth_user: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let pid = path.into_inner();
	let row = sqlx::query(
		"SELECT p.id, p.user_id, p.status, p.visibility, u.username, u.social_links, o.id AS organization_id \
		 FROM projects p \
		 LEFT JOIN users u ON u.id = p.user_id \
		 LEFT JOIN organization_projects op ON op.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci \
		 LEFT JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci \
		 WHERE p.id = ? AND BINARY p.id = BINARY ? LIMIT 1",
	)
	.bind(&pid)
	.bind(&pid)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Project not found"))?;

	let uid = auth_user.0.as_ref().map(|u| u.id);
	if !can_read_project(
		&state.db,
		&row_str(&row, "id"),
		row_i64(&row, "user_id"),
		&row_str(&row, "status"),
		&row_str(&row, "visibility"),
		uid,
	)
	.await
	{
		return Err(AppError::forbidden(
			"You do not have permission to view this project",
		));
	}

	let recipient = if row_opt_str(&row, "organization_id").is_some() {
		None
	} else {
		let links = crate::clients::db::row_json(&row, "social_links");
		get_author_support_recipient(&row_str(&row, "username"), links.as_ref())
	};

	Ok(HttpResponse::Ok()
		.insert_header((header::CACHE_CONTROL, "no-store"))
		.json(json!({ "recipient": recipient })))
}

async fn fetch_hytale_wiki_api(state: &AppState, pathname: &str) -> Result<Value, AppError> {
	let encoded_key = URL_SAFE_NO_PAD.encode(pathname.as_bytes());
	let cache_key = format!("modifold_hytale_wiki_api_{encoded_key}");
	if let Some(cached) = get_cache_json(&state.redis, &cache_key).await {
		return Ok(cached);
	}

	let url = format!("https://wiki.hytalemodding.dev/api{pathname}");
	let resp = state
		.http
		.get(&url)
		.header("Accept", "application/json")
		.bearer_auth(secrecy::ExposeSecret::expose_secret(&state.config.hytale_wiki_api_token))
		.send()
		.await
		.map_err(AppError::internal)?;

	if !resp.status().is_success() {
		return Err(AppError::status_msg(
			actix_web::http::StatusCode::from_u16(resp.status().as_u16())
				.unwrap_or(actix_web::http::StatusCode::BAD_GATEWAY),
			format!("Hytale wiki request failed ({})", resp.status().as_u16()),
		));
	}

	let json_val: Value = resp.json().await.map_err(AppError::internal)?;
	set_cache_json(&state.redis, &cache_key, &json_val, 60).await;
	Ok(json_val)
}

fn flatten_wiki_pages(nodes: &[Value], out: &mut Vec<Value>) {
	for node in nodes {
		out.push(node.clone());
		if let Some(children) = node.get("children").and_then(|c| c.as_array()) {
			flatten_wiki_pages(children, out);
		}
	}
}

async fn handle_project_wiki(
	state: &AppState,
	slug: &str,
	page_slug: Option<&str>,
	user_id: Option<i64>,
) -> Result<HttpResponse, AppError> {
	let row = sqlx::query(
		"SELECT id, user_id, slug, title, summary, status, visibility, hytale_wiki_slug FROM projects WHERE slug = ? LIMIT 1",
	)
	.bind(slug)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("project_not_found"))?;

	if !can_read_project(
		&state.db,
		&row_str(&row, "id"),
		row_i64(&row, "user_id"),
		&row_str(&row, "status"),
		&row_str(&row, "visibility"),
		user_id,
	)
	.await
	{
		return Err(AppError::not_found("project_not_found"));
	}

	let wiki_slug = row_opt_str(&row, "hytale_wiki_slug")
		.map(|s| s.trim().to_string())
		.filter(|s| !s.is_empty())
		.ok_or_else(|| AppError::not_found("wiki_not_configured"))?;

	let enc_slug: String = url::form_urlencoded::byte_serialize(wiki_slug.as_bytes()).collect();
	let details = fetch_hytale_wiki_api(state, &format!("/mods/{enc_slug}")).await?;
	let target_mod = details.get("mod").cloned().unwrap_or(Value::Null);
	let mod_id = target_mod
		.get("id")
		.and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())))
		.ok_or_else(|| AppError::not_found("wiki_mod_not_found"))?;

	let pages = details
		.get("pages")
		.and_then(|p| p.as_array())
		.cloned()
		.unwrap_or_default();
	let mut flat = Vec::new();
	flatten_wiki_pages(&pages, &mut flat);

	let fallback_slug = target_mod
		.get("index")
		.and_then(|i| i.get("slug"))
		.and_then(|s| s.as_str())
		.or_else(|| flat.first().and_then(|n| n.get("slug")).and_then(|s| s.as_str()))
		.or_else(|| target_mod.get("slug").and_then(|s| s.as_str()))
		.unwrap_or("");

	let selected_slug = page_slug
		.unwrap_or(fallback_slug)
		.trim()
		.to_lowercase();
	if selected_slug.is_empty() {
		return Err(AppError::not_found("wiki_page_not_found"));
	}

	let selected_meta = flat
		.iter()
		.find(|n| {
			n.get("slug")
				.and_then(|s| s.as_str())
				.is_some_and(|s| s.eq_ignore_ascii_case(&selected_slug))
		})
		.cloned();

	let enc_page: String = url::form_urlencoded::byte_serialize(selected_slug.as_bytes()).collect();
	let page_data = fetch_hytale_wiki_api(state, &format!("/mods/{mod_id}/{enc_page}")).await?;

	Ok(HttpResponse::Ok().json(json!({
		"project": {
			"id": row_str(&row, "id"),
			"slug": row_str(&row, "slug"),
			"title": row_str(&row, "title"),
			"summary": row_opt_str(&row, "summary"),
			"hytale_wiki_slug": wiki_slug,
		},
		"mod": target_mod,
		"pages": pages,
		"page": page_data,
		"selected_page": selected_meta,
		"selected_page_slug": selected_slug,
		"hytale_wiki_url": format!("https://wiki.hytalemodding.dev/mod/{wiki_slug}"),
	})))
}

#[get("/{slug}/wiki")]
pub async fn get_project_wiki_root(
	path: web::Path<String>,
	auth_user: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	handle_project_wiki(&state, &path.into_inner(), None, auth_user.0.map(|u| u.id)).await
}

#[get("/{slug}/wiki/{pageSlug}")]
pub async fn get_project_wiki_page(
	path: web::Path<(String, String)>,
	auth_user: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, page_slug) = path.into_inner();
	handle_project_wiki(&state, &slug, Some(&page_slug), auth_user.0.map(|u| u.id)).await
}

#[get("/{slug}/moderation-history")]
pub async fn get_moderation_history(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let proj = sqlx::query("SELECT id, user_id FROM projects WHERE slug = ? LIMIT 1")
		.bind(&slug)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;
	let pid = row_str(&proj, "id");
	let owner_id = row_i64(&proj, "user_id");

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(org_project_permissions::EDIT_DETAILS) {
		return Err(AppError::forbidden(
			"You do not have permission to view this project's moderation history",
		));
	}

	let rows = sqlx::query(
		"SELECT id, action, reason, created_at FROM project_moderation_logs WHERE project_id = ? ORDER BY created_at DESC",
	)
	.bind(&pid)
	.fetch_all(&state.db)
	.await?;

	let history: Vec<Value> = rows
		.iter()
		.map(|r| {
			json!({
				"id": row_i64(r, "id"),
				"action": row_str(r, "action"),
				"reason": row_opt_str(r, "reason"),
				"createdAt": row_dt_iso(r, "created_at"),
			})
		})
		.collect();

	Ok(HttpResponse::Ok().json(json!({ "success": true, "history": history })))
}

#[post("/{slug}/submit")]
pub async fn submit_project(
	path: web::Path<String>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let status = body.get("status").and_then(|v| v.as_str()).unwrap_or("");
	if status != "queued" {
		return Err(AppError::bad_request("Invalid status"));
	}

	let (pid, owner_id, pslug, _, _, _) = get_project_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(org_project_permissions::EDIT_DETAILS) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let meta = sqlx::query("SELECT icon_url, summary, description FROM projects WHERE id = ?")
		.bind(&pid)
		.fetch_one(&state.db)
		.await?;
	let versions = sqlx::query(
		"SELECT id, file_url, quarantine_key, file_size, moderation_status FROM project_versions WHERE project_id = ?",
	)
	.bind(&pid)
	.fetch_all(&state.db)
	.await?;

	if row_opt_str(&meta, "icon_url").is_none_or(|s| s.is_empty())
		|| row_opt_str(&meta, "summary").is_none_or(|s| s.is_empty())
		|| row_opt_str(&meta, "description").is_none_or(|s| s.is_empty())
		|| versions.is_empty()
	{
		return Err(AppError::bad_request(
			"Project missing required fields: icon, description, summary or versions",
		));
	}

	let draft_versions: Vec<(String, Option<String>, Option<String>, i64)> = versions
		.iter()
		.filter(|v| row_str(v, "moderation_status") == "draft")
		.map(|v| {
			(
				row_str(v, "id"),
				row_opt_str(v, "quarantine_key"),
				row_opt_str(v, "file_url"),
				row_i64(v, "file_size"),
			)
		})
		.collect();

	let mut tx = state.db.begin().await?;
	sqlx::query("UPDATE projects SET status = ?, updated_at = NOW() WHERE id = ?")
		.bind(status)
		.bind(&pid)
		.execute(&mut *tx)
		.await?;

	if !draft_versions.is_empty() {
		sqlx::query(
			"UPDATE project_versions SET moderation_status = 'pending', moderation_reason = NULL, \
			 moderated_by = NULL, moderated_at = NULL, scan_requested_at = NOW(), scanned_at = NULL, argus_report = NULL \
			 WHERE project_id = ? AND moderation_status = 'draft'",
		)
		.bind(&pid)
		.execute(&mut *tx)
		.await?;
	}

	sqlx::query(
		"INSERT INTO project_moderation_logs (project_id, action, moderator_id, reason, created_at) \
		 VALUES (?, ?, NULL, NULL, NOW())",
	)
	.bind(&pid)
	.bind(status)
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;

	for (vid, qkey, furl, fsize) in draft_versions {
		let db_c = state.db.clone();
		let st_c = state.storage.clone();
		let http_c = state.http.clone();
		let cfg_c = state.config.clone();
		let pid_c = pid.clone();
		let slug_c = pslug.clone();
		tokio::spawn(async move {
			let fname = qkey
				.as_deref()
				.or(furl.as_deref())
				.and_then(|s| s.rsplit('/').next())
				.unwrap_or(&vid);
			queue_argus_scan(
				&db_c,
				&st_c,
				&http_c,
				&cfg_c,
				&vid,
				&pid_c,
				&slug_c,
				qkey.as_deref(),
				furl.as_deref(),
				fname,
				fsize,
			)
			.await;
		});
	}

	bump_project_cache_version(&state.redis, &pslug).await;
	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[post("/{id}/moderate")]
pub async fn moderate_project(
	path: web::Path<String>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let id = path.into_inner();
	let status = body.get("status").and_then(|v| v.as_str()).unwrap_or("");
	if !matches!(status, "approved" | "rejected") {
		return Err(AppError::bad_request("Invalid status"));
	}

	let role = get_user_role(&state.db, auth.0.id).await?;
	if !matches!(role.as_deref(), Some("admin") | Some("moderator")) {
		return Err(AppError::forbidden("Unauthorized"));
	}

	let created_at = Utc::now().timestamp();
	let mut tx = state.db.begin().await?;
	let before = sqlx::query("SELECT id, user_id, status FROM projects WHERE id = ? LIMIT 1 FOR UPDATE")
		.bind(&id)
		.fetch_optional(&mut *tx)
		.await?;

	let changed = before
		.as_ref()
		.map(|r| row_str(r, "status") != status)
		.unwrap_or(false);

	sqlx::query("UPDATE projects SET status = ? WHERE id = ?")
		.bind(status)
		.bind(&id)
		.execute(&mut *tx)
		.await?;

	if status == "approved" && changed {
		if let Some(ref b) = before {
			let owner_id = row_i64(b, "user_id");
			let pid = row_str(b, "id");
			fanout_project_release_notifications_tx(&mut tx, owner_id, owner_id, &pid, created_at).await?;
		}
	}
	tx.commit().await?;

	bump_project_cache_version_by_id(&state.db, &state.redis, id.parse::<i64>().unwrap_or(0)).await;

	if let Some(ref b) = before {
		let owner_id = row_i64(b, "user_id");
		let pid = row_str(b, "id");
		if changed {
			let _ = send_project_moderation_owner_notification(
				&state.db,
				owner_id,
				owner_id,
				&pid,
				status == "approved",
				created_at,
			)
			.await;
		}
		if status == "approved" {
			let _ = award_first_approved_project_achievement(&state.db, pid.parse::<i64>().unwrap_or(0), owner_id, Some(auth.0.id)).await;
		}
	}

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[put("/{id}")]
pub async fn update_project(
	path: web::Path<String>,
	auth: AuthUser,
	mut payload: Multipart,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let id = path.into_inner();
	let proj = sqlx::query("SELECT id, user_id, slug, icon_url, color, project_type FROM projects WHERE id = ? LIMIT 1")
		.bind(&id)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let pid = row_str(&proj, "id");
	let owner_id = row_i64(&proj, "user_id");
	let old_slug = row_str(&proj, "slug");
	let old_icon = row_opt_str(&proj, "icon_url");
	let old_color = row_opt_i64(&proj, "color");

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(org_project_permissions::EDIT_DETAILS) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let mut fields: HashMap<String, String> = HashMap::new();
	let mut icon_bytes: Option<Vec<u8>> = None;

	while let Some(mut field) = payload.try_next().await.map_err(|e| AppError::bad_request(e.to_string()))? {
		let name = field
			.content_disposition()
			.and_then(|cd| cd.get_name())
			.unwrap_or("")
			.to_string();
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
		if name == "icon" && !buf.is_empty() {
			icon_bytes = Some(buf);
		} else if let Ok(text) = String::from_utf8(buf) {
			fields.insert(name, text);
		}
	}

	let safe_title = sanitize_plain_text(fields.get("title").map(String::as_str).unwrap_or(""), false);
	let safe_summary = sanitize_plain_text(fields.get("summary").map(String::as_str).unwrap_or(""), false);
	if contains_emoji_like(&safe_title) {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "code": "name_emoji", "message": "Names cannot contain emoji" }),
		));
	}
	if safe_title.is_empty() {
		return Err(AppError::bad_request("Title cannot be empty"));
	}
	if safe_title.chars().count() > 70 {
		return Err(AppError::bad_request("Title must be 70 characters or fewer"));
	}
	if safe_summary.is_empty() {
		return Err(AppError::bad_request("Summary cannot be empty"));
	}
	if safe_summary.chars().count() < 30 {
		return Err(AppError::bad_request("Summary must be at least 30 characters"));
	}
	if safe_summary.chars().count() > 256 {
		return Err(AppError::bad_request("Summary must be 256 characters or fewer"));
	}

	let mut next_slug = old_slug.clone();
	if let Some(req_slug) = fields.get("slug").filter(|s| !s.is_empty() && *s != &old_slug) {
		let v = validate_slug(req_slug, 4, 30, false);
		if !v.valid {
			let msg = if v.reason == Some("too_short") {
				"Slug must be at least 4 characters"
			} else {
				"Slug must be 4-30 characters, lowercase, alphanumeric, or hyphens"
			};
			return Err(AppError::bad_request(msg));
		}
		let taken = sqlx::query("SELECT 1 FROM projects WHERE slug = ? AND id <> ? LIMIT 1")
			.bind(&v.normalized)
			.bind(&pid)
			.fetch_optional(&state.db)
			.await?
			.is_some();
		if taken {
			return Err(AppError::status_json(
				actix_web::http::StatusCode::BAD_REQUEST,
				json!({ "code": "slug_taken", "message": "Slug is already taken" }),
			));
		}
		next_slug = v.normalized;
	}

	let visibility = fields.get("visibility").map(String::as_str).unwrap_or("public");
	let mut icon_url = old_icon
		.clone()
		.unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string());
	let mut color = old_color;

	if let Some(raw_img) = icon_bytes {
		let img = process_image(
			&raw_img,
			ProcessImageOptions {
				color: true,
				keep_webp: true,
				..Default::default()
			},
		)
		.await?;
		color = img.color.map(|c| c as i64);
		let (_, url) = store_image(&state.storage, &format!("projects/{pid}"), &img).await?;
		icon_url = url;
	}

	let library = match fields.get("is_library").map(String::as_str) {
		Some(_) if row_str(&proj, "project_type") != "mod" => return Err(AppError::bad_request("Expected a mod")),
		Some("true" | "1") => Some(true),
		Some("false" | "0") => Some(false),
		Some(_) => return Err(AppError::bad_request("is_library must be a boolean")),
		None => None,
	};
	let issues_enabled: Option<i64> = match fields.get("issues_enabled").map(String::as_str) {
		Some("true") | Some("1") => Some(1),
		Some("false") | Some("0") => Some(0),
		Some(_) => return Err(AppError::bad_request("issues_enabled must be a boolean")),
		None => None,
	};
	let show_players: Option<i64> = match fields.get("show_players_last_14d").map(String::as_str) {
		Some("true") | Some("1") => Some(1),
		Some("false") | Some("0") => Some(0),
		Some(_) => return Err(AppError::bad_request("show_players_last_14d must be a boolean")),
		None => None,
	};

	let mut tx = state.db.begin().await?;
	sqlx::query(
		"UPDATE projects SET title = ?, summary = ?, visibility = ?, icon_url = ?, color = ?, slug = ?, \
		 issues_enabled = COALESCE(?, issues_enabled), show_players_last_14d = COALESCE(?, show_players_last_14d) WHERE id = ?",
	)
	.bind(&safe_title)
	.bind(&safe_summary)
	.bind(visibility)
	.bind(&icon_url)
	.bind(color)
	.bind(&next_slug)
	.bind(issues_enabled)
	.bind(show_players)
	.bind(&pid)
	.execute(&mut *tx)
	.await?;
	if let Some(enabled) = library {
		let sql = if enabled {
			"INSERT IGNORE INTO project_libraries(project_id) VALUES (?)"
		} else {
			"DELETE FROM project_libraries WHERE project_id=?"
		};
		sqlx::query(sql).bind(&pid).execute(&mut *tx).await?;
	}
	tx.commit().await?;
	if library.is_some() {
		crate::utils::cache::bump_cache_generation(&state.redis, "projects").await;
	}

	if let Some(old) = old_icon {
		if old != icon_url {
			if let Some(k) = old.strip_prefix("https://cdn.modifold.com/") {
				if k.starts_with(&format!("projects/{pid}/")) {
					let _ = state.storage.delete_object(StorageScope::Public, k).await;
				}
			}
		}
	}

	bump_project_cache_version(&state.redis, &old_slug).await;
	if next_slug != old_slug {
		bump_project_cache_version(&state.redis, &next_slug).await;
	}

	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"message": "Project updated",
		"slug": next_slug,
	})))
}

#[delete("/{slug}")]
pub async fn delete_project(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let (pid, owner_id, pslug, _, _, _) = get_project_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(org_project_permissions::DELETE_PROJECT) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let mut tx = state.db.begin().await?;
	let rows = sqlx::query("SELECT id, slug FROM projects WHERE id = ? FOR UPDATE")
		.bind(&pid)
		.fetch_all(&mut *tx)
		.await?;
	if rows.is_empty() {
		return Err(AppError::not_found("Project not found"));
	}
	let list: Vec<(String, String)> = rows
		.iter()
		.map(|r| (row_str(r, "id"), row_str(r, "slug")))
		.collect();
	delete_projects_tx(&mut tx, state.clickhouse.is_some(), &list).await?;
	tx.commit().await?;

	bump_project_cache_version(&state.redis, &pslug).await;
	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"message": "Project deleted and file cleanup queued",
	})))
}

#[get("/{slug}")]
pub async fn get_project_detail(
	path: web::Path<String>,
	query: web::Query<ProjectDetailQuery>,
	auth_user: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let ident = path.into_inner();
	let versions_limit = parse_ver_int(
		query.versions_limit.as_deref(),
		"versions_limit",
		DEFAULT_VERSION_LIMIT,
		i64::MAX,
	)?
	.min(MAX_VERSION_LIMIT);
	let versions_offset = parse_ver_int(
		query.versions_offset.as_deref(),
		"versions_offset",
		0,
		MAX_VERSION_OFFSET,
	)?;

	let p = sqlx::query(
		"SELECT p.*, u.username, u.slug AS user_slug, u.avatar, u.isVerified, \
		 EXISTS(SELECT 1 FROM project_libraries l WHERE l.project_id=p.id) AS is_library, \
		 u.active_profile_badge AS activeProfileBadge, \
		 o.id AS organization_id, o.slug AS organization_slug, o.name AS organization_name, \
		 o.summary AS organization_summary, o.icon_url AS organization_icon_url \
		 FROM projects p \
		 LEFT JOIN users u ON p.user_id = u.id \
		 LEFT JOIN organization_projects op ON op.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci \
		 LEFT JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci \
		 WHERE BINARY p.id = BINARY ? OR p.slug = ? \
		 ORDER BY (BINARY p.id = BINARY ?) DESC LIMIT 1",
	)
	.bind(&ident)
	.bind(&ident)
	.bind(&ident)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Project not found"))?;

	let pid = row_str(&p, "id");
	let pslug = row_str(&p, "slug");
	let owner_id = row_i64(&p, "user_id");
	let p_status = row_str(&p, "status");
	let p_vis = row_str(&p, "visibility");
	let uid = auth_user.0.as_ref().map(|u| u.id);

	let (access, role) = if let Some(u) = uid {
		let (acc, r) = tokio::join!(
			resolve_project_access(&state.db, &pid, Some(owner_id), u),
			get_user_role(&state.db, u)
		);
		(Some(acc), r.ok().flatten())
	} else {
		(None, None)
	};

	if !can_access_restricted_project(&p_status, &p_vis, uid, role.as_deref(), access.as_ref()) {
		return Err(AppError::forbidden(
			"You do not have permission to view this project",
		));
	}

	let cache_ver = get_project_cache_version(&state.redis, &pslug).await;
	let cache_key = format!(
		"modifold_project_details_publicsafe_v5_{pslug}_{}_{versions_limit}_{versions_offset}_{cache_ver}",
		uid.map(|u| u.to_string()).unwrap_or_else(|| "anon".to_string())
	);
	if uid.is_none() {
		if let Some(cached) = get_cache_json(&state.redis, &cache_key).await {
			return Ok(HttpResponse::Ok().json(cached));
		}
	}

	let can_view_mod = can_view_private_project_versions(
		uid,
		role.as_deref(),
		access.as_ref(),
		access
			.as_ref()
			.map(|a| a.has_project_permission(org_project_permissions::MANAGE_VERSIONS))
			.unwrap_or(false),
	);

	let allowed_statuses: Vec<&str> = if can_view_mod {
		VISIBLE_VERSION_STATUSES
			.iter()
			.chain(PRIVATE_VERSION_STATUSES.iter())
			.copied()
			.collect()
	} else {
		VISIBLE_VERSION_STATUSES.to_vec()
	};
	let st_ph = allowed_statuses.iter().map(|_| "?").collect::<Vec<_>>().join(", ");

	let raw_versions = if versions_limit == 0 {
		Vec::new()
	} else {
		let vsql = format!(
			"SELECT v.id, v.project_id, v.downloads, v.version_number, v.changelog, v.release_channel, \
			 v.file_url, v.quarantine_key, v.file_size, v.file_sha256, v.created_at, v.game_versions, \
			 v.moderation_status, v.moderation_reason \
			 FROM project_versions v WHERE v.project_id = ? AND v.moderation_status IN ({st_ph}) \
			 ORDER BY v.created_at DESC LIMIT ? OFFSET ?"
		);
		let mut vq = sqlx::query(&vsql).bind(&pid);
		for s in &allowed_statuses {
			vq = vq.bind(*s);
		}
		vq.bind(versions_limit + 1)
			.bind(versions_offset)
			.fetch_all(&state.db)
			.await?
	};

	let has_more_versions = versions_limit > 0 && raw_versions.len() > versions_limit as usize;
	let versions = if has_more_versions {
		&raw_versions[..versions_limit as usize]
	} else {
		&raw_versions[..]
	};

	let ver_ids: Vec<String> = versions.iter().map(|v| row_str(v, "id")).collect();
	let deps_map = get_version_dependencies_by_ids(&state.db, &ver_ids).await?;

	let mut formatted_versions = Vec::with_capacity(versions.len());
	for v in versions {
		let vid = row_str(v, "id");
		let mut file_url = row_opt_str(v, "file_url");
		if file_url.is_none() && can_view_mod {
			if let Some(qkey) = row_opt_str(v, "quarantine_key").filter(|s| !s.is_empty()) {
				file_url = state
					.storage
					.presign_get_url(StorageScope::Private, &qkey, 3600, None)
					.await
					.ok();
			}
		}
		let fsize = row_opt_i64(v, "file_size");
		let fsha = row_opt_str(v, "file_sha256");
		let ff = get_version_file_fields(file_url.as_deref(), fsize, fsha.as_deref());
		let gvs = normalize_game_version_branches(&parse_json_string_array(
			row_opt_str(v, "game_versions").as_deref(),
		))
		.join(",");

		let mut item = json!({
			"id": vid,
			"project_id": row_str(v, "project_id"),
			"downloads": row_i64(v, "downloads"),
			"version_number": row_str(v, "version_number"),
			"changelog": row_opt_str(v, "changelog"),
			"release_channel": row_opt_str(v, "release_channel"),
			"file_url": file_url,
			"file_size": fsize,
			"created_at": row_dt_iso(v, "created_at"),
			"game_versions": gvs,
			"download_url": ff.get("download_url").cloned().unwrap_or(Value::Null),
			"file_sha256": ff.get("file_sha256").cloned().unwrap_or(Value::Null),
			"hashes": ff.get("hashes").cloned().unwrap_or(json!({})),
			"primary_file": ff.get("primary_file").cloned().unwrap_or(Value::Null),
			"files": ff.get("files").cloned().unwrap_or(json!([])),
			"dependencies": deps_map.get(&vid).cloned().unwrap_or_default(),
		});
		if can_view_mod {
			item["moderation_status"] = json!(row_str(v, "moderation_status"));
			item["moderation_reason"] = json!(row_opt_str(v, "moderation_reason"));
		}
		formatted_versions.push(item);
	}

	let (gallery_rows, member_rows, disc_state, agg_row) = tokio::join!(
		sqlx::query("SELECT * FROM project_gallery WHERE project_id = ? ORDER BY ordering ASC, id ASC")
			.bind(&pid)
			.fetch_all(&state.db),
		sqlx::query(
			"SELECT pm.user_id, pm.role, pm.status, u.username, u.slug, u.avatar, u.isVerified, \
			 u.active_profile_badge AS activeProfileBadge \
			 FROM project_members pm LEFT JOIN users u ON pm.user_id = u.id \
			 WHERE pm.project_id = ? AND pm.user_id <> ? AND pm.show_as_author = 1 AND pm.status IN ('accept', 'accepted')",
		)
		.bind(&pid)
		.bind(owner_id)
		.fetch_all(&state.db),
		get_project_disclosure_state(
			&state.db,
			&pid,
			Some((row_bool(&p, "is_archived"), row_opt_str(&p, "archive_explanation"))),
		),
		sqlx::query(
			"SELECT \
			 (SELECT COUNT(*) FROM subs WHERE userid = ?) AS subscribers, \
			 (SELECT id FROM subs WHERE userid = ? AND author_id = ? LIMIT 1) AS subscriptionId, \
			 (SELECT COUNT(*) FROM project_likes WHERE project_id = ?) AS followersCount, \
			 (SELECT 1 FROM project_likes WHERE project_id = ? AND user_id = ? LIMIT 1) AS isLiked, \
			 (SELECT COUNT(*) FROM project_issues WHERE project_id = ?) AS issuesCount, \
			 (SELECT COUNT(*) FROM projects WHERE user_id = ? AND status = 'approved') AS totalProjects, \
			 (SELECT COALESCE(SUM(downloads), 0) FROM projects WHERE user_id = ? AND status = 'approved') AS totalDownloads",
		)
		.bind(owner_id)
		.bind(owner_id)
		.bind(uid)
		.bind(&pid)
		.bind(&pid)
		.bind(uid)
		.bind(&pid)
		.bind(owner_id)
		.bind(owner_id)
		.fetch_one(&state.db),
	);

	let gallery: Vec<Value> = gallery_rows
		.unwrap_or_default()
		.iter()
		.map(|g| {
			json!({
				"id": row_i64(g, "id"),
				"project_id": row_str(g, "project_id"),
				"media_type": row_str(g, "media_type"),
				"url": row_opt_str(g, "url"),
				"raw_url": row_opt_str(g, "raw_url"),
				"youtube_url": row_opt_str(g, "youtube_url"),
				"youtube_video_id": row_opt_str(g, "youtube_video_id"),
				"title": row_opt_str(g, "title"),
				"description": row_opt_str(g, "description"),
				"ordering": row_i64(g, "ordering"),
				"featured": row_i64(g, "featured"),
			})
		})
		.collect();

	let members: Vec<Value> = member_rows
		.unwrap_or_default()
		.iter()
		.map(|m| {
			json!({
				"user_id": row_i64(m, "user_id"),
				"role": row_opt_str(m, "role"),
				"status": row_str(m, "status"),
				"username": row_str(m, "username"),
				"slug": row_str(m, "slug"),
				"avatar": row_opt_str(m, "avatar"),
				"isVerified": row_i64(m, "isVerified"),
				"activeProfileBadge": row_opt_str(m, "activeProfileBadge"),
			})
		})
		.collect();

	let agg = agg_row?;
	let followers_count = row_i64(&agg, "followersCount");
	let is_liked = row_opt_i64(&agg, "isLiked").is_some();
	let issues_count = row_i64(&agg, "issuesCount");
	let total_projects = row_i64(&agg, "totalProjects");
	let total_downloads = row_i64(&agg, "totalDownloads");
	let subscribers = row_i64(&agg, "subscribers");
	let sub_id = row_opt_i64(&agg, "subscriptionId");

	let show_14d = row_i64(&p, "show_players_last_14d") == 1;
	let players_14d = if show_14d {
		let map = get_project_players_in_last_days_by_slug(
			state.clickhouse.as_ref(),
			&state.redis,
			&[pslug.clone()],
			14,
		)
		.await;
		map.get(&pslug).copied().unwrap_or(0)
	} else {
		0
	};

	let org_id = row_opt_str(&p, "organization_id");
	let org_slug = row_opt_str(&p, "organization_slug");
	let owner_role = normalize_project_owner_role(row_opt_str(&p, "owner_role").as_deref());
	let uslug = row_str(&p, "user_slug");
	let owner_dto = if let (Some(ref oid), Some(ref oslug)) = (&org_id, &org_slug) {
		json!({
			"id": oid,
			"username": row_opt_str(&p, "organization_name"),
			"slug": oslug,
			"avatar": row_opt_str(&p, "organization_icon_url").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
			"summary": row_opt_str(&p, "organization_summary").unwrap_or_default(),
			"isVerified": 0,
			"type": "organization",
			"profile_url": format!("/organization/{oslug}"),
			"totalProjects": total_projects,
			"totalDownloads": total_downloads,
		})
	} else {
		json!({
			"id": owner_id,
			"user_id": owner_id,
			"username": row_str(&p, "username"),
			"slug": uslug,
			"avatar": row_opt_str(&p, "avatar"),
			"isVerified": row_i64(&p, "isVerified"),
			"activeProfileBadge": row_opt_str(&p, "activeProfileBadge"),
			"role": owner_role,
			"type": "user",
			"profile_url": format!("/user/{uslug}"),
			"subscribers": subscribers,
			"totalProjects": total_projects,
			"totalDownloads": total_downloads,
			"isSubscribed": sub_id.is_some(),
			"subscriptionId": sub_id,
		})
	};

	let hw_slug = row_opt_str(&p, "hytale_wiki_slug");
	let gvs_list = row_opt_str(&p, "game_versions")
		.map(|s| normalize_game_version_branches(&s.split(',').map(|x| x.trim().to_string()).collect::<Vec<_>>()))
		.unwrap_or_default();

	let acc_ref = access.as_ref();
	let has_perm = |perm: &str| acc_ref.map(|a| a.has_project_permission(perm)).unwrap_or(false);

	let resp = json!({
		"id": pid,
		"slug": pslug,
		"project_type": row_str(&p, "project_type"),
		"title": row_str(&p, "title"),
		"summary": row_opt_str(&p, "summary"),
		"description": row_opt_str(&p, "description"),
		"visibility": p_vis,
		"issues_enabled": row_i64(&p, "issues_enabled") != 0,
		"is_library": row_bool(&p, "is_library"),
		"issues_count": issues_count,
		"created_at": row_dt_iso(&p, "created_at"),
		"updated_at": row_dt_iso(&p, "updated_at"),
		"status": p_status,
		"license": {
			"id": row_opt_str(&p, "license_id"),
			"name": row_opt_str(&p, "license_name"),
		},
		"issue_url": row_opt_str(&p, "issue_url"),
		"source_url": row_opt_str(&p, "source_url"),
		"wiki_url": row_opt_str(&p, "wiki_url"),
		"discord_url": row_opt_str(&p, "discord_url"),
		"hytale_wiki_slug": hw_slug,
		"hytale_wiki_url": hw_slug.as_ref().map(|s| format!("https://wiki.hytalemodding.dev/mod/{s}")),
		"icon_url": row_opt_str(&p, "icon_url").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
		"downloads": row_i64(&p, "downloads"),
		"show_players_last_14d": show_14d,
		"players_last_14d": players_14d,
		"followers": followers_count,
		"color": row_opt_i64(&p, "color"),
		"game_versions": gvs_list,
		"versions": formatted_versions,
		"versions_pagination": {
			"limit": versions_limit,
			"offset": versions_offset,
			"returned": formatted_versions.len(),
			"has_more": has_more_versions,
			"next_offset": if has_more_versions { Some(versions_offset + versions_limit) } else { None },
		},
		"gallery": gallery,
		"tags": row_opt_str(&p, "tags"),
		"user_id": owner_id,
		"showProjectBackground": row_opt_i64(&p, "showProjectBackground"),
		"show_owner_as_author": row_bool(&p, "show_owner_as_author"),
		"owner": owner_dto,
		"original_author": {
			"id": owner_id,
			"user_id": owner_id,
			"username": row_str(&p, "username"),
			"slug": uslug,
			"avatar": row_opt_str(&p, "avatar"),
			"isVerified": row_i64(&p, "isVerified"),
			"activeProfileBadge": row_opt_str(&p, "activeProfileBadge"),
			"role": owner_role,
			"type": "user",
			"profile_url": format!("/user/{uslug}"),
		},
		"organization": org_id.map(|oid| json!({
			"id": oid,
			"slug": org_slug,
			"name": row_opt_str(&p, "organization_name"),
			"summary": row_opt_str(&p, "organization_summary").unwrap_or_default(),
			"icon_url": row_opt_str(&p, "organization_icon_url").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
		})),
		"disclosures": disc_state.0,
		"archive": disc_state.1,
		"members": members,
		"mod_jam_participations": [],
		"is_liked": is_liked,
		"permissions": {
			"is_owner": acc_ref.map(|a| a.is_owner).unwrap_or(false),
			"can_manage_collaborators": has_perm(collaborator_permissions::MANAGE_INVITES)
				|| has_perm(collaborator_permissions::EDIT_MEMBERS)
				|| has_perm(collaborator_permissions::REMOVE_MEMBERS),
			"can_manage_invites": has_perm(collaborator_permissions::MANAGE_INVITES),
			"can_edit_members": has_perm(collaborator_permissions::EDIT_MEMBERS),
			"can_remove_members": has_perm(collaborator_permissions::REMOVE_MEMBERS),
			"can_edit_details": has_perm(org_project_permissions::EDIT_DETAILS),
			"can_edit_body": has_perm(org_project_permissions::EDIT_BODY),
			"can_edit_gallery": has_perm(org_project_permissions::EDIT_GALLERY),
			"can_manage_versions": has_perm(org_project_permissions::MANAGE_VERSIONS),
			"can_upload_versions": has_perm(collaborator_permissions::UPLOAD_VERSION),
			"can_edit_versions": has_perm(collaborator_permissions::EDIT_VERSION),
			"can_delete_versions": has_perm(collaborator_permissions::DELETE_VERSION),
			"can_view_analytics": has_perm(collaborator_permissions::VIEW_ANALYTICS),
			"can_delete_project": has_perm(org_project_permissions::DELETE_PROJECT),
		}
	});

	if uid.is_none() {
		set_cache_json(&state.redis, &cache_key, &resp, 30).await;
	}
	Ok(HttpResponse::Ok().json(resp))
}