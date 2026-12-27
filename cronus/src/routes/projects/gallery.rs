use crate::{
	clients::{
		db::{row_i64, row_opt_str, row_str},
		storage::StorageScope,
	},
	error::AppError,
	middleware::auth::AuthUser,
	state::AppState,
	utils::{
		images::{process_image, store_image, ProcessImageOptions},
		organizations::{org_project_permissions, resolve_project_access},
		project_cache::bump_project_cache_version,
		project_details::get_project_by_slug,
		sanitize::sanitize_plain_text,
	},
};
use actix_multipart::Multipart;
use actix_web::{delete, post, put, web, HttpResponse};
use futures_util::TryStreamExt;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use url::Url;

const MAX_GALLERY_IMAGE_BYTES: usize = 20 * 1024 * 1024;

fn is_valid_yt_id(id: &str) -> bool {
	id.len() == 11
		&& id
			.chars()
			.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn normalize_youtube_video(raw: &str) -> Option<(String, String)> {
	let trimmed = raw.trim();
	if trimmed.is_empty() {
		return None;
	}
	if is_valid_yt_id(trimmed) {
		return Some((
			trimmed.to_string(),
			format!("https://www.youtube.com/watch?v={trimmed}"),
		));
	}
	let url = Url::parse(trimmed).ok()?;
	let host = url.host_str()?.trim_start_matches("www.").to_lowercase();
	let video_id = if host == "youtu.be" {
		url.path_segments()?.find(|s| !s.is_empty())?.to_string()
	} else if matches!(host.as_str(), "youtube.com" | "m.youtube.com" | "music.youtube.com") {
		if url.path() == "/watch" {
			url.query_pairs()
				.find(|(k, _)| k == "v")
				.map(|(_, v)| v.to_string())?
		} else {
			let segs: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
			if segs.len() >= 2 && matches!(segs[0], "embed" | "shorts" | "live") {
				segs[1].to_string()
			} else {
				return None;
			}
		}
	} else {
		return None;
	};
	if is_valid_yt_id(&video_id) {
		Some((
			video_id.clone(),
			format!("https://www.youtube.com/watch?v={video_id}"),
		))
	} else {
		None
	}
}

#[post("/{slug}/gallery")]
pub async fn upload_gallery_image(
	path: web::Path<String>,
	auth: AuthUser,
	mut payload: Multipart,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let (pid, owner_id, pslug, _, _, _) = get_project_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(org_project_permissions::EDIT_GALLERY) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let mut fields: HashMap<String, String> = HashMap::new();
	let mut image_bytes: Option<Vec<u8>> = None;

	while let Some(mut field) = payload.try_next().await.map_err(|e| AppError::bad_request(e.to_string()))? {
		let name = field
			.content_disposition()
			.and_then(|cd| cd.get_name())
			.unwrap_or("")
			.to_string();
		let mut buf = Vec::new();
		while let Some(chunk) = field.try_next().await.map_err(|e| AppError::bad_request(e.to_string()))? {
			if buf.len() + chunk.len() > MAX_GALLERY_IMAGE_BYTES {
				return Err(AppError::status_msg(
					actix_web::http::StatusCode::PAYLOAD_TOO_LARGE,
					"Image must be 20 MB or smaller",
				));
			}
			buf.extend_from_slice(&chunk);
		}
		if name == "image" && !buf.is_empty() {
			image_bytes = Some(buf);
		} else if let Ok(text) = String::from_utf8(buf) {
			fields.insert(name, text);
		}
	}

	let raw_img = image_bytes.ok_or_else(|| AppError::bad_request("No image uploaded"))?;
	let img = process_image(
		&raw_img,
		ProcessImageOptions {
			keep_webp: true,
			..Default::default()
		},
	)
	.await?;
	let (_, url) = store_image(&state.storage, &format!("projects/{pid}"), &img).await?;

	let is_featured = fields.get("featured").map(String::as_str) == Some("true");
	let title = fields
		.get("title")
		.map(|s| sanitize_plain_text(s, false))
		.filter(|s| !s.is_empty());
	let desc = fields
		.get("description")
		.map(|s| sanitize_plain_text(s, true))
		.filter(|s| !s.is_empty());

	let mut tx = state.db.begin().await?;
	sqlx::query("SELECT id FROM projects WHERE id = ? FOR UPDATE")
		.bind(&pid)
		.fetch_optional(&mut *tx)
		.await?;
	if is_featured {
		sqlx::query("UPDATE project_gallery SET featured = FALSE WHERE project_id = ?")
			.bind(&pid)
			.execute(&mut *tx)
			.await?;
	}
	let ord_row = sqlx::query(
		"SELECT COALESCE(MAX(ordering), -1) + 1 AS next_ordering FROM project_gallery WHERE project_id = ?",
	)
	.bind(&pid)
	.fetch_one(&mut *tx)
	.await?;
	let next_ordering = row_i64(&ord_row, "next_ordering");

	let res = sqlx::query(
		"INSERT INTO project_gallery (project_id, media_type, url, raw_url, title, description, ordering, featured) \
		 VALUES (?, 'image', ?, ?, ?, ?, ?, ?)",
	)
	.bind(&pid)
	.bind(&url)
	.bind(&url)
	.bind(&title)
	.bind(&desc)
	.bind(next_ordering)
	.bind(is_featured)
	.execute(&mut *tx)
	.await?;

	sqlx::query("UPDATE projects SET updated_at = NOW() WHERE id = ?")
		.bind(&pid)
		.execute(&mut *tx)
		.await?;
	tx.commit().await?;

	bump_project_cache_version(&state.redis, &pslug).await;
	Ok(HttpResponse::Created().json(json!({
		"success": true,
		"id": res.last_insert_id(),
		"url": url,
		"ordering": next_ordering,
	})))
}

#[post("/{slug}/gallery/videos")]
pub async fn add_gallery_video(
	path: web::Path<String>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let (pid, owner_id, pslug, _, _, _) = get_project_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(org_project_permissions::EDIT_GALLERY) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let yt_raw = body.get("youtube_url").and_then(|v| v.as_str()).unwrap_or("");
	let (video_id, video_url) =
		normalize_youtube_video(yt_raw).ok_or_else(|| AppError::bad_request("Invalid YouTube URL"))?;
	let title = body
		.get("title")
		.and_then(|v| v.as_str())
		.map(|s| sanitize_plain_text(s, false))
		.filter(|s| !s.is_empty());
	let desc = body
		.get("description")
		.and_then(|v| v.as_str())
		.map(|s| sanitize_plain_text(s, true))
		.filter(|s| !s.is_empty());

	let mut tx = state.db.begin().await?;
	sqlx::query("SELECT id FROM projects WHERE id = ? FOR UPDATE")
		.bind(&pid)
		.fetch_optional(&mut *tx)
		.await?;
	let ord_row = sqlx::query(
		"SELECT COALESCE(MAX(ordering), -1) + 1 AS next_ordering FROM project_gallery WHERE project_id = ?",
	)
	.bind(&pid)
	.fetch_one(&mut *tx)
	.await?;
	let next_ordering = row_i64(&ord_row, "next_ordering");

	let res = sqlx::query(
		"INSERT INTO project_gallery \
		 (project_id, media_type, url, raw_url, youtube_url, youtube_video_id, title, description, ordering, featured) \
		 VALUES (?, 'video', NULL, NULL, ?, ?, ?, ?, ?, FALSE)",
	)
	.bind(&pid)
	.bind(&video_url)
	.bind(&video_id)
	.bind(&title)
	.bind(&desc)
	.bind(next_ordering)
	.execute(&mut *tx)
	.await?;
	sqlx::query("UPDATE projects SET updated_at = NOW() WHERE id = ?")
		.bind(&pid)
		.execute(&mut *tx)
		.await?;
	tx.commit().await?;

	bump_project_cache_version(&state.redis, &pslug).await;
	Ok(HttpResponse::Created().json(json!({
		"success": true,
		"item": {
			"id": res.last_insert_id(),
			"project_id": pid,
			"media_type": "video",
			"youtube_url": video_url,
			"youtube_video_id": video_id,
			"title": title,
			"description": desc,
			"ordering": next_ordering,
			"featured": 0,
		}
	})))
}

#[put("/{slug}/gallery/videos/{galleryId}")]
pub async fn update_gallery_video(
	path: web::Path<(String, String)>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, gallery_id) = path.into_inner();
	let (pid, owner_id, pslug, _, _, _) = get_project_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(org_project_permissions::EDIT_GALLERY) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let yt_raw = body.get("youtube_url").and_then(|v| v.as_str()).unwrap_or("");
	let (video_id, video_url) =
		normalize_youtube_video(yt_raw).ok_or_else(|| AppError::bad_request("Invalid YouTube URL"))?;

	let exists = sqlx::query(
		"SELECT id FROM project_gallery WHERE id = ? AND project_id = ? AND media_type = 'video' LIMIT 1",
	)
	.bind(&gallery_id)
	.bind(&pid)
	.fetch_optional(&state.db)
	.await?;
	if exists.is_none() {
		return Err(AppError::not_found("Gallery video not found"));
	}

	let title = body
		.get("title")
		.and_then(|v| v.as_str())
		.map(|s| sanitize_plain_text(s, false))
		.filter(|s| !s.is_empty());
	let desc = body
		.get("description")
		.and_then(|v| v.as_str())
		.map(|s| sanitize_plain_text(s, true))
		.filter(|s| !s.is_empty());

	sqlx::query(
		"UPDATE project_gallery SET youtube_url = ?, youtube_video_id = ?, title = ?, description = ? \
		 WHERE id = ? AND project_id = ?",
	)
	.bind(&video_url)
	.bind(&video_id)
	.bind(&title)
	.bind(&desc)
	.bind(&gallery_id)
	.bind(&pid)
	.execute(&state.db)
	.await?;

	sqlx::query("UPDATE projects SET updated_at = NOW() WHERE id = ?")
		.bind(&pid)
		.execute(&state.db)
		.await?;
	bump_project_cache_version(&state.redis, &pslug).await;

	Ok(HttpResponse::Ok().json(json!({ "success": true, "message": "Gallery video updated" })))
}

#[put("/{slug}/gallery/order")]
pub async fn reorder_gallery(
	path: web::Path<String>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let ordered_ids: Vec<i64> = body
		.get("ordered_ids")
		.and_then(|v| v.as_array())
		.map(|arr| arr.iter().filter_map(|x| x.as_i64()).collect())
		.unwrap_or_default();
	let unique_set: HashSet<i64> = ordered_ids.iter().copied().collect();
	if ordered_ids.len() != unique_set.len() {
		return Err(AppError::bad_request(
			"Gallery order must contain unique numeric IDs",
		));
	}

	let (pid, owner_id, pslug, _, _, _) = get_project_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(org_project_permissions::EDIT_GALLERY) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let mut tx = state.db.begin().await?;
	let rows = sqlx::query("SELECT id FROM project_gallery WHERE project_id = ? ORDER BY ordering ASC, id ASC FOR UPDATE")
		.bind(&pid)
		.fetch_all(&mut *tx)
		.await?;
	let existing: HashSet<i64> = rows.iter().map(|r| row_i64(r, "id")).collect();
	if existing.len() != ordered_ids.len() || ordered_ids.iter().any(|id| !existing.contains(id)) {
		return Err(AppError::conflict(
			"Gallery changed. Refresh it and try again.",
		));
	}

	for (idx, id) in ordered_ids.iter().enumerate() {
		sqlx::query("UPDATE project_gallery SET ordering = ? WHERE id = ? AND project_id = ?")
			.bind(idx as i64)
			.bind(*id)
			.bind(&pid)
			.execute(&mut *tx)
			.await?;
	}
	sqlx::query("UPDATE projects SET updated_at = NOW() WHERE id = ?")
		.bind(&pid)
		.execute(&mut *tx)
		.await?;
	tx.commit().await?;

	bump_project_cache_version(&state.redis, &pslug).await;
	Ok(HttpResponse::Ok().json(json!({ "success": true, "ordered_ids": ordered_ids })))
}

#[put("/{slug}/gallery/{galleryId}")]
pub async fn update_gallery_image(
	path: web::Path<(String, String)>,
	auth: AuthUser,
	mut payload: Multipart,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, gallery_id) = path.into_inner();
	let (pid, owner_id, pslug, _, _, _) = get_project_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(org_project_permissions::EDIT_GALLERY) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let existing = sqlx::query(
		"SELECT id, url, raw_url FROM project_gallery WHERE id = ? AND project_id = ? AND media_type = 'image'",
	)
	.bind(&gallery_id)
	.bind(&pid)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Gallery image not found"))?;

	let mut fields: HashMap<String, String> = HashMap::new();
	let mut image_bytes: Option<Vec<u8>> = None;

	while let Some(mut field) = payload.try_next().await.map_err(|e| AppError::bad_request(e.to_string()))? {
		let name = field
			.content_disposition()
			.and_then(|cd| cd.get_name())
			.unwrap_or("")
			.to_string();
		let mut buf = Vec::new();
		while let Some(chunk) = field.try_next().await.map_err(|e| AppError::bad_request(e.to_string()))? {
			if buf.len() + chunk.len() > MAX_GALLERY_IMAGE_BYTES {
				return Err(AppError::status_msg(
					actix_web::http::StatusCode::PAYLOAD_TOO_LARGE,
					"Image must be 20 MB or smaller",
				));
			}
			buf.extend_from_slice(&chunk);
		}
		if name == "image" && !buf.is_empty() {
			image_bytes = Some(buf);
		} else if let Ok(text) = String::from_utf8(buf) {
			fields.insert(name, text);
		}
	}

	let mut set_clauses: Vec<String> = Vec::new();
	let mut new_url: Option<String> = None;

	if fields.contains_key("title") {
		set_clauses.push("title = ?".to_string());
	}
	if fields.contains_key("description") {
		set_clauses.push("description = ?".to_string());
	}
	if let Some(f) = fields.get("featured") {
		if f == "true" {
			sqlx::query("UPDATE project_gallery SET featured = FALSE WHERE project_id = ?")
				.bind(&pid)
				.execute(&state.db)
				.await?;
		}
		set_clauses.push("featured = ?".to_string());
	}
	if let Some(raw_img) = image_bytes {
		let img = process_image(
			&raw_img,
			ProcessImageOptions {
				keep_webp: true,
				..Default::default()
			},
		)
		.await?;
		let (_, url) = store_image(&state.storage, &format!("projects/{pid}"), &img).await?;
		new_url = Some(url);
		set_clauses.push("url = ?".to_string());
		set_clauses.push("raw_url = ?".to_string());
	}

	if set_clauses.is_empty() {
		return Err(AppError::bad_request("No data to update"));
	}

	let sql = format!("UPDATE project_gallery SET {} WHERE id = ?", set_clauses.join(", "));
	let mut q = sqlx::query(&sql);
	if let Some(t) = fields.get("title") {
		let clean = sanitize_plain_text(t, false);
		q = q.bind(if clean.is_empty() { None } else { Some(clean) });
	}
	if let Some(d) = fields.get("description") {
		let clean = sanitize_plain_text(d, true);
		q = q.bind(if clean.is_empty() { None } else { Some(clean) });
	}
	if let Some(f) = fields.get("featured") {
		q = q.bind(f == "true");
	}
	if let Some(ref url) = new_url {
		q = q.bind(url).bind(url);
	}
	q = q.bind(&gallery_id);
	q.execute(&state.db).await?;

	if new_url.is_some() {
		for old_u in [row_opt_str(&existing, "url"), row_opt_str(&existing, "raw_url")].into_iter().flatten() {
			if let Some(k) = old_u.strip_prefix("https://cdn.modifold.com/") {
				if k.starts_with(&format!("projects/{pid}/")) {
					let _ = state.storage.delete_object(StorageScope::Public, k).await;
				}
			}
		}
	}

	sqlx::query("UPDATE projects SET updated_at = NOW() WHERE id = ?")
		.bind(&pid)
		.execute(&state.db)
		.await?;
	bump_project_cache_version(&state.redis, &pslug).await;

	Ok(HttpResponse::Ok().json(json!({ "success": true, "message": "Gallery image updated" })))
}

#[delete("/{slug}/gallery/{galleryId}")]
pub async fn delete_gallery_item(
	path: web::Path<(String, String)>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, gallery_id) = path.into_inner();
	let (pid, owner_id, pslug, _, _, _) = get_project_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(org_project_permissions::EDIT_GALLERY) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let item = sqlx::query("SELECT id, media_type, url, raw_url FROM project_gallery WHERE id = ? AND project_id = ?")
		.bind(&gallery_id)
		.bind(&pid)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("Gallery item not found"))?;

	if row_str(&item, "media_type") == "image" {
		for u in [row_opt_str(&item, "url"), row_opt_str(&item, "raw_url")].into_iter().flatten() {
			if let Some(k) = u.strip_prefix("https://cdn.modifold.com/") {
				let _ = state.storage.delete_object(StorageScope::Public, k).await;
			}
		}
	}

	let mut tx = state.db.begin().await?;
	sqlx::query("DELETE FROM project_gallery WHERE id = ? AND project_id = ?")
		.bind(&gallery_id)
		.bind(&pid)
		.execute(&mut *tx)
		.await?;

	let rem = sqlx::query("SELECT id FROM project_gallery WHERE project_id = ? ORDER BY ordering ASC, id ASC")
		.bind(&pid)
		.fetch_all(&mut *tx)
		.await?;
	for (idx, r) in rem.iter().enumerate() {
		sqlx::query("UPDATE project_gallery SET ordering = ? WHERE id = ? AND project_id = ?")
			.bind(idx as i64)
			.bind(row_i64(r, "id"))
			.bind(&pid)
			.execute(&mut *tx)
			.await?;
	}
	sqlx::query("UPDATE projects SET updated_at = NOW() WHERE id = ?")
		.bind(&pid)
		.execute(&mut *tx)
		.await?;
	tx.commit().await?;

	bump_project_cache_version(&state.redis, &pslug).await;
	Ok(HttpResponse::Ok().json(json!({ "success": true, "message": "Gallery item deleted successfully" })))
}