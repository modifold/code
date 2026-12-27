use crate::{
	clients::{
		db::{row_i64, row_opt_str, row_str},
		storage::StorageScope,
	},
	error::AppError,
	middleware::auth::AuthUser,
	state::AppState,
	utils::{
		archive::{
			download_archive_bytes, inspect_icon_archive_bytes, normalize_archive_entry,
			read_zip_entry_from_bytes,
		},
		organizations::{org_project_permissions, resolve_project_access},
	},
};
use actix_web::{get, http::header, web, HttpResponse};
use serde::Deserialize;
use serde_json::json;

const MAX_STREAMED_ASSET_BYTES: usize = 16 * 1024 * 1024;

#[derive(Deserialize)]
pub struct FileQuery {
	pub path: Option<String>,
	pub version: Option<String>,
}

async fn get_project_latest_version(
	state: &AppState,
	slug: &str,
	user_id: i64,
) -> Result<(String, String, String, Option<String>, Option<String>), AppError> {
	let proj = sqlx::query("SELECT id, user_id, slug FROM projects WHERE slug = ? LIMIT 1")
		.bind(slug)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let project_id = row_str(&proj, "id");
	let owner_id = row_i64(&proj, "user_id");
	let access = resolve_project_access(&state.db, &project_id, Some(owner_id), user_id).await;
	if !access.has_project_permission(org_project_permissions::EDIT_DETAILS) {
		return Err(AppError::forbidden(
			"You do not have permission to edit this project",
		));
	}

	let ver = sqlx::query(
		"SELECT id, version_number, file_url, quarantine_key \
		 FROM project_versions \
		 WHERE project_id = ? AND (file_url IS NOT NULL OR quarantine_key IS NOT NULL) \
		 ORDER BY created_at DESC, id DESC LIMIT 1",
	)
	.bind(&project_id)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Upload a project version before opening the icon editor"))?;

	Ok((
		project_id,
		row_str(&ver, "id"),
		row_str(&ver, "version_number"),
		row_opt_str(&ver, "file_url"),
		row_opt_str(&ver, "quarantine_key"),
	))
}

async fn fetch_version_archive_bytes(
	state: &AppState,
	project_id: &str,
	file_url: Option<&str>,
	quarantine_key: Option<&str>,
) -> Result<Vec<u8>, AppError> {
	if let Some(qkey) = quarantine_key.filter(|s| !s.is_empty()) {
		return download_archive_bytes(&state.storage, StorageScope::Private, qkey).await;
	}
	let url = file_url.ok_or_else(|| AppError::not_found("Version archive unavailable"))?;
	let key = url
		.strip_prefix("https://cdn.modifold.com/")
		.map(str::to_string)
		.unwrap_or_else(|| {
			let fname = url.rsplit('/').next().unwrap_or("archive.zip");
			format!("projects/{project_id}/{fname}")
		});
	download_archive_bytes(&state.storage, StorageScope::Public, &key).await
}

#[get("/{slug}/assets")]
pub async fn get_icon_assets(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let (project_id, ver_id, ver_num, file_url, qkey) =
		get_project_latest_version(&state, &slug, auth.0.id).await?;

	let bytes = fetch_version_archive_bytes(&state, &project_id, file_url.as_deref(), qkey.as_deref()).await?;
	let manifest = tokio::task::spawn_blocking(move || inspect_icon_archive_bytes(&bytes))
		.await
		.map_err(AppError::internal)??;

	Ok(HttpResponse::Ok()
		.insert_header((header::CACHE_CONTROL, "no-store"))
		.json(json!({
			"version": { "id": ver_id, "number": ver_num },
			"assets": manifest.assets,
			"texture_overrides": manifest.texture_overrides,
			"stats": {
				"models": manifest.stats_models,
				"textures": manifest.stats_textures,
			},
		})))
}

#[get("/{slug}/file")]
pub async fn get_icon_file(
	path: web::Path<String>,
	query: web::Query<FileQuery>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let entry = query
		.path
		.as_deref()
		.and_then(normalize_archive_entry)
		.ok_or_else(|| AppError::bad_request("Invalid asset path"))?;

	let lower = entry.to_lowercase();
	let content_type = if lower.ends_with(".blockymodel") {
		"application/json; charset=utf-8"
	} else if lower.ends_with(".png") {
		"image/png"
	} else {
		return Err(AppError::bad_request("Invalid asset path"));
	};

	let (project_id, ver_id, _, file_url, qkey) =
		get_project_latest_version(&state, &slug, auth.0.id).await?;

	if query.version.as_deref().unwrap_or("") != ver_id {
		return Err(AppError::conflict(
			"The project version changed. Reopen the icon editor",
		));
	}

	let bytes = fetch_version_archive_bytes(&state, &project_id, file_url.as_deref(), qkey.as_deref()).await?;
	let entry_c = entry.clone();
	let data = tokio::task::spawn_blocking(move || {
		read_zip_entry_from_bytes(&bytes, &entry_c, MAX_STREAMED_ASSET_BYTES)
	})
	.await
	.map_err(AppError::internal)??;

	let fname = entry.rsplit('/').next().unwrap_or("asset").replace('"', "");
	Ok(HttpResponse::Ok()
		.insert_header((header::CACHE_CONTROL, "private, no-store"))
		.insert_header((header::CONTENT_TYPE, content_type))
		.insert_header((header::CONTENT_DISPOSITION, format!("inline; filename=\"{fname}\"")))
		.body(data))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(get_icon_assets).service(get_icon_file);
}