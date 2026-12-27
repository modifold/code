use crate::{
	clients::{
		db::{row_dt_iso, row_i64, row_opt_i64, row_opt_str, row_str},
		storage::{build_safe_object_filename, StorageScope},
	},
	error::AppError,
	middleware::{
		auth::{AuthUser, OptionalAuthUser},
		project_access::get_user_role,
	},
	state::AppState,
	utils::{
		downloads::{count_project_version_download, prepare_project_version_download_redirect},
		game_version_branches::{normalize_game_version_branches},
		organizations::{collaborator_permissions, org_project_permissions, resolve_project_access},
		pagination::{build_boolean_fulltext_search, parse_pagination},
		project_cache::bump_project_cache_version,
		project_details::{get_project_by_slug, get_version_file_fields, parse_json_string_array},
		project_version_mutations::{
			create_project_version, delete_project_version, parse_json_string_array_val,
			validate_game_versions, UploadedVersionFile,
		},
		project_visibility::{can_access_restricted_project, can_view_private_project_versions},
		sanitize::{sanitize_markdown_text, sanitize_plain_text},
		storage_cleanup::{queue_storage_delete_tx, queue_unclaimed_version_object},
		version_deps::{
			get_version_dependencies_by_ids, replace_version_dependencies,
			resolve_version_dependencies,
		},
	},
};
use actix_multipart::Multipart;
use actix_web::{delete, get, http::header, patch, post, put, web, HttpRequest, HttpResponse};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use futures_util::TryStreamExt;
use rand::RngCore;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

const MAX_ARCHIVE_BYTES: usize = 512 * 1024 * 1024;
const ALLOWED_ARCHIVE_EXTS: &[&str] = &[".zip", ".jar", ".rar"];

fn generate_version_id() -> String {
	let mut bytes = [0u8; 4];
	rand::thread_rng().fill_bytes(&mut bytes);
	URL_SAFE_NO_PAD.encode(bytes)
}

#[derive(Deserialize)]
pub struct DependencyOptionsQuery {
	pub search: Option<String>,
	pub id: Option<String>,
	pub limit: Option<String>,
}

#[get("/dependency-options")]
pub async fn get_dependency_options(
	query: web::Query<DependencyOptionsQuery>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let search: String = query.search.as_deref().unwrap_or("").trim().chars().take(120).collect();
	let project_id: String = query.id.as_deref().unwrap_or("").trim().chars().take(120).collect();
	let pag = parse_pagination(query.limit.as_deref(), None, None, None, 8, 12, false)?;

	if search.is_empty() && project_id.is_empty() {
		return Ok(HttpResponse::Ok().json(json!({ "projects": [] })));
	}

	let mut where_parts = vec![
		"p.status = 'approved'".to_string(),
		"p.is_archived = 0".to_string(),
		"p.visibility = 'public'".to_string(),
	];
	let mut params = Vec::new();

	if !project_id.is_empty() {
		where_parts.push("p.id = ?".to_string());
		params.push(project_id.clone());
	} else {
		let escaped = search.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
		let prefix = format!("{escaped}%");
		if let Some(ft) = build_boolean_fulltext_search(Some(&search)) {
			where_parts.push("(p.id = ? OR p.slug LIKE ? OR MATCH(p.title, p.summary) AGAINST (? IN BOOLEAN MODE))".to_string());
			params.push(search.clone());
			params.push(prefix);
			params.push(ft);
		} else {
			where_parts.push("(p.id = ? OR p.slug LIKE ? OR p.title LIKE ?)".to_string());
			params.push(search.clone());
			params.push(prefix.clone());
			params.push(prefix);
		}
	}

	let target = if !search.is_empty() { &search } else { &project_id };
	let sql = format!(
		"SELECT p.id, p.slug, p.title, p.icon_url, p.project_type \
		 FROM projects p WHERE {} \
		 ORDER BY CASE WHEN p.id = ? THEN 0 WHEN p.slug = ? THEN 1 WHEN p.title = ? THEN 2 ELSE 3 END, \
		 p.downloads DESC, p.title ASC LIMIT ?",
		where_parts.join(" AND ")
	);

	let mut q = sqlx::query(&sql);
	for p in &params {
		q = q.bind(p);
	}
	q = q.bind(target).bind(target).bind(target).bind(pag.limit);

	let rows = q.fetch_all(&state.db).await?;
	let projects: Vec<Value> = rows
		.iter()
		.map(|r| {
			json!({
				"id": row_str(r, "id"),
				"slug": row_str(r, "slug"),
				"title": row_str(r, "title"),
				"icon_url": row_opt_str(r, "icon_url").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
				"project_type": row_str(r, "project_type"),
			})
		})
		.collect();

	Ok(HttpResponse::Ok().json(json!({ "projects": projects })))
}

async fn parse_version_multipart(
	state: &AppState,
	project_id: &str,
	version_id: &str,
	mut payload: Multipart,
) -> Result<(Option<UploadedVersionFile>, HashMap<String, String>), AppError> {
	let mut fields = HashMap::new();
	let mut file_out: Option<UploadedVersionFile> = None;

	while let Some(mut field) = payload.try_next().await.map_err(|e| AppError::bad_request(e.to_string()))? {
		let name = field
			.content_disposition()
			.and_then(|cd| cd.get_name())
			.unwrap_or("")
			.to_string();
		let filename = field
			.content_disposition()
			.and_then(|cd| cd.get_filename())
			.unwrap_or("archive.zip")
			.to_string();

		if name == "file" {
			let lower = filename.to_lowercase();
			if !ALLOWED_ARCHIVE_EXTS.iter().any(|ext| lower.ends_with(ext)) {
				return Err(AppError::bad_request("Only .zip, .jar, and .rar files are allowed"));
			}
			let mut buf = Vec::new();
			while let Some(chunk) = field.try_next().await.map_err(|e| AppError::bad_request(e.to_string()))? {
				if buf.len() + chunk.len() > MAX_ARCHIVE_BYTES {
					return Err(AppError::status_msg(
						actix_web::http::StatusCode::PAYLOAD_TOO_LARGE,
						"File is too large",
					));
				}
				buf.extend_from_slice(&chunk);
			}
			if !buf.is_empty() {
				let size = buf.len() as i64;
				let mut hasher = Sha256::new();
				hasher.update(&buf);
				let sha256 = hex::encode(hasher.finalize());
				let safe_name = build_safe_object_filename(&filename);
				let obj_key = format!("quarantine/projects/{project_id}/versions/{version_id}/{safe_name}");
				state
					.storage
					.put_bytes(StorageScope::Private, &obj_key, buf, Some("application/octet-stream"), None)
					.await
					.map_err(AppError::internal)?;
				let _ = queue_unclaimed_version_object(&state.db, version_id, &obj_key, "private").await;
				file_out = Some(UploadedVersionFile {
					object_key: obj_key,
					original_name: filename,
					size,
					sha256,
				});
			}
		} else {
			let mut buf = Vec::new();
			while let Some(chunk) = field.try_next().await.map_err(|e| AppError::bad_request(e.to_string()))? {
				if buf.len() + chunk.len() > 2 * 1024 * 1024 {
					break;
				}
				buf.extend_from_slice(&chunk);
			}
			if let Ok(text) = String::from_utf8(buf) {
				fields.insert(name, text);
			}
		}
	}

	Ok((file_out, fields))
}

#[post("/{slug}/versions")]
pub async fn create_version_route(
	path: web::Path<String>,
	auth: AuthUser,
	payload: Multipart,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let (pid, owner_id, pslug, _, _, _) = get_project_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(collaborator_permissions::UPLOAD_VERSION) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let version_id = generate_version_id();
	let (file_opt, fields) = parse_version_multipart(&state, &pid, &version_id, payload).await?;
	let file = file_opt.ok_or_else(|| AppError::bad_request("Missing required fields or file"))?;
	let version_number = fields
		.get("version_number")
		.map(|s| s.as_str())
		.filter(|s| !s.is_empty())
		.ok_or_else(|| AppError::bad_request("Missing required fields or file"))?;
	let gvs_raw = fields
		.get("game_versions")
		.map(|s| Value::String(s.clone()))
		.ok_or_else(|| AppError::bad_request("Missing required fields or file"))?;
	let game_versions = parse_json_string_array_val(Some(&gvs_raw));
	let deps_val = fields.get("dependencies").map(|s| Value::String(s.clone()));

	let res = create_project_version(
		&state.db,
		&state.storage,
		&state.http,
		&state.config,
		auth.0.id,
		&pid,
		&version_id,
		file,
		version_number,
		fields.get("changelog").map(String::as_str),
		fields.get("release_channel").map(String::as_str),
		&game_versions,
		deps_val.as_ref(),
	)
	.await?;

	bump_project_cache_version(&state.redis, &pslug).await;
	Ok(HttpResponse::Ok().json(res))
}

#[put("/{slug}/versions/{versionId}")]
pub async fn update_version_route(
	path: web::Path<(String, String)>,
	auth: AuthUser,
	payload: Multipart,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, version_id) = path.into_inner();
	let (pid, owner_id, pslug, proj_status, _, _) = get_project_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(collaborator_permissions::EDIT_VERSION) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let (file_opt, fields) = parse_version_multipart(&state, &pid, &version_id, payload).await?;
	let gvs_raw = fields.get("game_versions").map(|s| Value::String(s.clone()));
	let game_versions = parse_json_string_array_val(gvs_raw.as_ref());
	if !validate_game_versions(&state.db, &game_versions).await? {
		return Err(AppError::bad_request("Invalid game versions"));
	}
	let norm_gvs = serde_json::to_string(&normalize_game_version_branches(&game_versions))?;
	let deps_val = fields.get("dependencies").map(|s| Value::String(s.clone()));

	let mut tx = state.db.begin().await?;
	let ver = sqlx::query(
		"SELECT moderation_status, file_url, quarantine_key FROM project_versions WHERE id = ? AND project_id = ? FOR UPDATE",
	)
	.bind(&version_id)
	.bind(&pid)
	.fetch_optional(&mut *tx)
	.await?
	.ok_or_else(|| AppError::not_found("Version not found"))?;

	let old_mod_status = row_str(&ver, "moderation_status");
	let old_file_url = row_opt_str(&ver, "file_url");
	let old_qkey = row_opt_str(&ver, "quarantine_key");

	let resolved_deps = resolve_version_dependencies(&mut tx, deps_val.as_ref()).await?;
	let ver_num = fields
		.get("version_number")
		.map(|v| sanitize_plain_text(v, false))
		.unwrap_or_default();
	let changelog = fields
		.get("changelog")
		.map(|c| sanitize_markdown_text(c))
		.filter(|c| !c.is_empty());
	let channel = fields
		.get("release_channel")
		.map(String::as_str)
		.filter(|s| !s.is_empty())
		.unwrap_or("release");

	if let Some(ref file) = file_opt {
		let next_status = if proj_status == "draft" && old_mod_status == "draft" {
			"draft"
		} else {
			"pending"
		};
		sqlx::query(
			"UPDATE project_versions SET version_number = ?, changelog = ?, release_channel = ?, game_versions = ?, \
			 file_url = NULL, quarantine_key = ?, file_size = ?, file_sha256 = ?, moderation_status = ?, \
			 moderation_reason = NULL, moderated_by = NULL, moderated_at = NULL, \
			 scan_requested_at = IF(? = 'draft', NULL, NOW()), scanned_at = NULL, argus_report = NULL WHERE id = ?",
		)
		.bind(&ver_num)
		.bind(&changelog)
		.bind(channel)
		.bind(&norm_gvs)
		.bind(&file.object_key)
		.bind(file.size)
		.bind(&file.sha256)
		.bind(next_status)
		.bind(next_status)
		.bind(&version_id)
		.execute(&mut *tx)
		.await?;

		if let Some(url) = old_file_url.as_deref() {
			if let Some(k) = url.strip_prefix("https://cdn.modifold.com/") {
				if k.starts_with(&format!("projects/{pid}/")) {
					queue_storage_delete_tx(&mut tx, k, "public").await?;
				}
			}
		}
		if let Some(old_q) = old_qkey.as_deref() {
			if old_q != file.object_key {
				queue_storage_delete_tx(&mut tx, old_q, "private").await?;
			}
		}
	} else {
		sqlx::query(
			"UPDATE project_versions SET version_number = ?, changelog = ?, release_channel = ?, game_versions = ? WHERE id = ?",
		)
		.bind(&ver_num)
		.bind(&changelog)
		.bind(channel)
		.bind(&norm_gvs)
		.bind(&version_id)
		.execute(&mut *tx)
		.await?;

		if old_mod_status == "approved" {
			sqlx::query("UPDATE projects SET updated_at = NOW() WHERE id = ?")
				.bind(&pid)
				.execute(&mut *tx)
				.await?;
		}
	}

	replace_version_dependencies(&mut tx, &version_id, &resolved_deps).await?;
	tx.commit().await?;

	if let Some(file) = file_opt {
		if !(proj_status == "draft" && old_mod_status == "draft") {
			let db_c = state.db.clone();
			let st_c = state.storage.clone();
			let http_c = state.http.clone();
			let cfg_c = state.config.clone();
			let vid_c = version_id.clone();
			let pid_c = pid.clone();
			let slug_c = pslug.clone();
			tokio::spawn(async move {
				crate::utils::argus::queue_argus_scan(
					&db_c,
					&st_c,
					&http_c,
					&cfg_c,
					&vid_c,
					&pid_c,
					&slug_c,
					Some(&file.object_key),
					None,
					&file.original_name,
					file.size,
				)
				.await;
			});
		}
	}

	bump_project_cache_version(&state.redis, &pslug).await;
	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[delete("/{slug}/versions/{versionId}")]
pub async fn delete_version_route(
	path: web::Path<(String, String)>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, version_id) = path.into_inner();
	let (pid, owner_id, pslug, _, _, _) = get_project_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(collaborator_permissions::DELETE_VERSION) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	delete_project_version(&state.db, &pid, &version_id, auth.0.id).await?;
	bump_project_cache_version(&state.redis, &pslug).await;
	Ok(HttpResponse::Ok().json(json!({ "success": true, "message": "Version deleted successfully" })))
}

#[patch("/{slug}/versions/{versionId}/changelog")]
pub async fn patch_version_changelog(
	path: web::Path<(String, String)>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, version_id) = path.into_inner();
	let Some(raw_cl) = body.get("changelog").and_then(|v| v.as_str()) else {
		return Err(AppError::bad_request("Changelog must be a string"));
	};

	let (pid, owner_id, pslug, _, _, _) = get_project_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(collaborator_permissions::EDIT_VERSION) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let exists = sqlx::query("SELECT id FROM project_versions WHERE id = ? AND project_id = ?")
		.bind(&version_id)
		.bind(&pid)
		.fetch_optional(&state.db)
		.await?;
	if exists.is_none() {
		return Err(AppError::not_found("Version not found"));
	}

	let changelog = sanitize_markdown_text(raw_cl);
	let val = if changelog.is_empty() { None } else { Some(changelog.as_str()) };
	sqlx::query("UPDATE project_versions SET changelog = ? WHERE id = ? AND project_id = ?")
		.bind(val)
		.bind(&version_id)
		.bind(&pid)
		.execute(&state.db)
		.await?;

	bump_project_cache_version(&state.redis, &pslug).await;
	Ok(HttpResponse::Ok().json(json!({ "changelog": changelog })))
}

#[post("/{slug}/versions/{versionId}/download")]
pub async fn post_version_download(
	path: web::Path<(String, String)>,
	req: HttpRequest,
	auth_user: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, version_id) = path.into_inner();
	let uid = auth_user.0.as_ref().map(|u| u.id);
	let (status, body) = count_project_version_download(&req, &state, &slug, &version_id, uid).await?;
	Ok(HttpResponse::build(
		actix_web::http::StatusCode::from_u16(status).unwrap_or(actix_web::http::StatusCode::OK),
	)
	.json(body))
}

#[get("/{slug}/versions/{versionId}/download")]
pub async fn get_version_download(
	path: web::Path<(String, String)>,
	req: HttpRequest,
	auth_user: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, version_id) = path.into_inner();
	let uid = auth_user.0.as_ref().map(|u| u.id);
	let (status, download_url, body) =
		prepare_project_version_download_redirect(&req, &state, &slug, &version_id, uid).await?;
	let Some(url) = download_url else {
		return Ok(HttpResponse::build(
			actix_web::http::StatusCode::from_u16(status).unwrap_or(actix_web::http::StatusCode::NOT_FOUND),
		)
		.json(body));
	};
	Ok(HttpResponse::Found()
		.insert_header((header::CACHE_CONTROL, "private, no-store"))
		.insert_header((header::LOCATION, url))
		.finish())
}

#[get("/{slug}/version/{version_number}")]
pub async fn get_project_version(
	path: web::Path<(String, String)>,
	auth_user: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, version_number) = path.into_inner();
	let proj = sqlx::query("SELECT id, user_id, slug, status, visibility FROM projects WHERE slug = ?")
		.bind(&slug)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let pid = row_str(&proj, "id");
	let owner_id = row_i64(&proj, "user_id");
	let p_status = row_str(&proj, "status");
	let p_vis = row_str(&proj, "visibility");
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

	let can_view_priv = can_view_private_project_versions(
		uid,
		role.as_deref(),
		access.as_ref(),
		access
			.as_ref()
			.map(|a| a.has_project_permission(org_project_permissions::MANAGE_VERSIONS))
			.unwrap_or(false),
	);

	let ver = sqlx::query(
		"SELECT id, project_id, version_number, downloads, changelog, release_channel, game_versions, \
		 file_url, quarantine_key, file_size, file_sha256, created_at, moderation_status, moderation_reason \
		 FROM project_versions WHERE project_id = ? AND id = ?",
	)
	.bind(&pid)
	.bind(&version_number)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Version not found"))?;

	let mod_status = row_str(&ver, "moderation_status");
	if mod_status != "approved" && !can_view_priv {
		return Err(AppError::not_found("Version not found"));
	}

	let vid = row_str(&ver, "id");
	let deps_map = get_version_dependencies_by_ids(&state.db, &[vid.clone()]).await?;
	let deps = deps_map.get(&vid).cloned().unwrap_or_default();

	let mut file_url = row_opt_str(&ver, "file_url");
	if file_url.is_none() && can_view_priv {
		if let Some(qkey) = row_opt_str(&ver, "quarantine_key").filter(|s| !s.is_empty()) {
			file_url = state
				.storage
				.presign_get_url(StorageScope::Private, &qkey, 3600, None)
				.await
				.ok();
		}
	}

	let file_size = row_opt_i64(&ver, "file_size");
	let file_sha = row_opt_str(&ver, "file_sha256");
	let file_fields = get_version_file_fields(file_url.as_deref(), file_size, file_sha.as_deref());
	let gvs = normalize_game_version_branches(&parse_json_string_array(
		row_opt_str(&ver, "game_versions").as_deref(),
	));

	let mut resp = json!({
		"id": vid,
		"project_id": pid,
		"version_number": row_str(&ver, "version_number"),
		"downloads": row_i64(&ver, "downloads"),
		"changelog": row_opt_str(&ver, "changelog"),
		"release_channel": row_opt_str(&ver, "release_channel"),
		"game_versions": gvs,
		"file_url": file_url,
		"file_size": file_size,
		"created_at": row_dt_iso(&ver, "created_at"),
		"download_url": file_fields.get("download_url").cloned().unwrap_or(Value::Null),
		"file_sha256": file_fields.get("file_sha256").cloned().unwrap_or(Value::Null),
		"hashes": file_fields.get("hashes").cloned().unwrap_or(json!({})),
		"primary_file": file_fields.get("primary_file").cloned().unwrap_or(Value::Null),
		"files": file_fields.get("files").cloned().unwrap_or(json!([])),
		"dependencies": deps,
	});

	if can_view_priv {
		if let Some(obj) = resp.as_object_mut() {
			obj.insert("moderation_status".to_string(), json!(mod_status));
			obj.insert(
				"moderation_reason".to_string(),
				json!(row_opt_str(&ver, "moderation_reason")),
			);
		}
	}

	Ok(HttpResponse::Ok().json(resp))
}