use crate::{
	clients::{
		db::row_str,
		storage::{StorageScope, DEFAULT_PUBLIC_BASE},
	},
	error::AppError,
	state::AppState,
	utils::archive::{
		download_archive_bytes, list_zip_entries_from_bytes, normalize_archive_entry,
		read_zip_entry_from_bytes,
	},
};
use actix_web::{get, http::header, web, HttpResponse};
use serde_json::{json, Value};

const MAX_PREFAB_BYTES: usize = 128 * 1024 * 1024;
const ALLOWED_ASSET_EXTENSIONS: &[&str] = &[".blockymodel", ".json", ".jpg", ".jpeg", ".png", ".webp"];

fn is_prefab_document(doc: &Value) -> bool {
	let Some(obj) = doc.as_object() else {
		return false;
	};
	if !obj.contains_key("version") || !obj.contains_key("blockIdVersion") {
		return false;
	}
	let anchors_ok = ["anchorX", "anchorY", "anchorZ"]
		.iter()
		.all(|k| obj.get(*k).and_then(|v| v.as_f64()).is_some());
	if !anchors_ok {
		return false;
	}

	let blocks = obj.get("blocks").and_then(|v| v.as_array());
	let fluids = obj.get("fluids").and_then(|v| v.as_array());
	let entities = obj.get("entities").and_then(|v| v.as_array());

	let has_coords = |v: &Value| {
		v.as_object()
			.map(|o| {
				o.get("x").and_then(|n| n.as_f64()).is_some()
					&& o.get("y").and_then(|n| n.as_f64()).is_some()
					&& o.get("z").and_then(|n| n.as_f64()).is_some()
					&& o.get("name").and_then(|n| n.as_str()).is_some_and(|s| !s.is_empty())
			})
			.unwrap_or(false)
	};

	let has_blocks = blocks.map(|a| a.iter().any(has_coords)).unwrap_or(false);
	let has_fluids = fluids.map(|a| a.iter().any(has_coords)).unwrap_or(false);
	let has_entities = entities.map(|a| !a.is_empty()).unwrap_or(false);
	has_blocks || has_fluids || has_entities
}

async fn get_latest_prefab(
	state: &AppState,
	slug: &str,
) -> Result<Option<(String, String, String, String, Vec<u8>)>, AppError> {
	let row = sqlx::query(
		"SELECT p.id AS project_id, p.slug AS project_slug, \
		 v.id AS version_id, v.version_number, v.file_url \
		 FROM projects p \
		 INNER JOIN project_versions v ON v.project_id = p.id \
		 WHERE p.slug = ? AND p.project_type = 'prefab' \
		 AND p.status = 'approved' AND p.visibility IN ('public', 'unlisted') \
		 AND v.moderation_status = 'approved' \
		 ORDER BY v.created_at DESC LIMIT 1",
	)
	.bind(slug)
	.fetch_optional(&state.db)
	.await?;

	let Some(r) = row else {
		return Ok(None);
	};

	let project_id = row_str(&r, "project_id");
	let project_slug = row_str(&r, "project_slug");
	let version_id = row_str(&r, "version_id");
	let version_number = row_str(&r, "version_number");
	let file_url = row_str(&r, "file_url");

	let key = file_url
		.strip_prefix("https://cdn.modifold.com/")
		.map(str::to_string)
		.unwrap_or_else(|| {
			let fname = file_url.rsplit('/').next().unwrap_or("archive.zip");
			format!("projects/{project_id}/{fname}")
		});

	let Ok(bytes) = download_archive_bytes(&state.storage, StorageScope::Public, &key).await else {
		return Ok(None);
	};

	let validated = tokio::task::spawn_blocking(move || -> Option<(String, Vec<u8>)> {
		let entries = list_zip_entries_from_bytes(&bytes).ok()?;
		let prefab_entries: Vec<String> = entries
			.into_iter()
			.filter(|e| e.to_lowercase().ends_with(".prefab.json") && !e.starts_with('/') && !e.split('/').any(|s| s == ".."))
			.collect();
		if prefab_entries.len() != 1 {
			return None;
		}
		let entry = prefab_entries[0].clone();
		let data = read_zip_entry_from_bytes(&bytes, &entry, MAX_PREFAB_BYTES).ok()?;
		let doc: Value = serde_json::from_slice(&data).ok()?;
		if is_prefab_document(&doc) {
			Some((entry, data))
		} else {
			None
		}
	})
	.await
	.map_err(AppError::internal)?;

	Ok(validated.map(|(entry, data)| (project_slug, version_id, version_number, entry, data)))
}

#[get("/assets/{assetPath:.*}")]
pub async fn get_prefab_asset(
	path: web::Path<String>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let raw = path.into_inner();
	let Some(normalized) = normalize_archive_entry(&raw) else {
		return Err(AppError::bad_request("Invalid Hytale asset path"));
	};
	let lower = normalized.to_lowercase();
	if !ALLOWED_ASSET_EXTENSIONS.iter().any(|ext| lower.ends_with(ext)) {
		return Err(AppError::bad_request("Invalid Hytale asset path"));
	}

	let encoded_path = normalized
		.split('/')
		.map(|seg| url::form_urlencoded::byte_serialize(seg.as_bytes()).collect::<String>())
		.collect::<Vec<_>>()
		.join("/");
	let url = format!("{DEFAULT_PUBLIC_BASE}/hytale-assets/{encoded_path}");

	let resp = state
		.http
		.get(&url)
		.timeout(std::time::Duration::from_secs(30))
		.send()
		.await
		.map_err(|_| AppError::status_msg(actix_web::http::StatusCode::BAD_GATEWAY, "Hytale asset is unavailable"))?;

	if !resp.status().is_success() {
		return Err(AppError::status_msg(
			actix_web::http::StatusCode::from_u16(resp.status().as_u16())
				.unwrap_or(actix_web::http::StatusCode::BAD_GATEWAY),
			"Hytale asset is unavailable",
		));
	}

	let ct = resp
		.headers()
		.get("content-type")
		.and_then(|v| v.to_str().ok())
		.unwrap_or("application/octet-stream")
		.to_string();
	let bytes = resp.bytes().await.map_err(|_| {
		AppError::status_msg(actix_web::http::StatusCode::BAD_GATEWAY, "Hytale asset is unavailable")
	})?;

	Ok(HttpResponse::Ok()
		.insert_header((header::CONTENT_TYPE, ct))
		.insert_header((header::CACHE_CONTROL, "public, max-age=86400, stale-while-revalidate=604800"))
		.body(bytes))
}

#[get("/{slug}/preview")]
pub async fn get_prefab_preview(
	path: web::Path<String>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let Some((pslug, vid, vnum, entry, _)) = get_latest_prefab(&state, &slug).await? else {
		return Err(AppError::not_found(
			"The latest version does not contain exactly one valid prefab file",
		));
	};

	let fname = entry.rsplit('/').next().unwrap_or(&entry);
	let enc_slug: String = url::form_urlencoded::byte_serialize(pslug.as_bytes()).collect();
	Ok(HttpResponse::Ok()
		.insert_header((header::CACHE_CONTROL, "no-store"))
		.json(json!({
			"project_slug": pslug,
			"version_id": vid,
			"version_number": vnum,
			"file_name": fname,
			"url": format!("/prefabs/{enc_slug}/preview/file"),
		})))
}

#[get("/{slug}/preview/file")]
pub async fn get_prefab_preview_file(
	path: web::Path<String>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let Some((_, _, _, entry, data)) = get_latest_prefab(&state, &slug).await? else {
		return Err(AppError::not_found(
			"The latest version does not contain exactly one valid prefab file",
		));
	};

	let fname = entry.rsplit('/').next().unwrap_or("prefab.json").replace('"', "");
	Ok(HttpResponse::Ok()
		.insert_header((header::CONTENT_TYPE, "application/json; charset=utf-8"))
		.insert_header((header::CACHE_CONTROL, "no-store"))
		.insert_header((header::CONTENT_DISPOSITION, format!("inline; filename=\"{fname}\"")))
		.body(data))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(get_prefab_asset)
		.service(get_prefab_preview)
		.service(get_prefab_preview_file);
}