use crate::{
	clients::db::{row_i64, row_opt_str, row_str},
	clients::storage::{StorageClients, StorageScope},
	error::AppError,
	utils::sanitize::sanitize_plain_text,
};
use serde_json::{json, Value};
use sqlx::MySqlPool;

pub const DEFAULT_VERSION_LIMIT: i64 = 100;
pub const MAX_VERSION_LIMIT: i64 = 100;
pub const MAX_VERSION_OFFSET: i64 = 1000;

pub fn normalize_project_type(raw: &str) -> Option<&'static str> {
	match raw.trim().to_lowercase().as_str() {
		"mod" | "mods" => Some("mod"),
		"modpack" | "modpacks" => Some("modpack"),
		"world" | "worlds" => Some("world"),
		"prefab" | "prefabs" => Some("prefab"),
		_ => None,
	}
}

pub fn normalize_project_role(value: Option<&str>, fallback: &str) -> String {
	let raw = value.unwrap_or_default();
	let cleaned = sanitize_plain_text(raw, false);
	let trimmed: String = cleaned.chars().take(50).collect();
	if trimmed.is_empty() {
		fallback.to_string()
	} else {
		trimmed
	}
}

pub fn normalize_project_owner_role(value: Option<&str>) -> String {
	normalize_project_role(value, "Owner")
}

pub fn parse_json_string_array(raw: Option<&str>) -> Vec<String> {
	let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
		return Vec::new();
	};
	serde_json::from_str::<Vec<String>>(s).unwrap_or_default()
}

pub fn get_version_file_fields(file_url: Option<&str>, file_size: Option<i64>, file_sha256: Option<&str>) -> Value {
	let sha = file_url.and_then(|_| {
		file_sha256.filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()))
	}).map(|s| s.to_lowercase());

	let hashes = match &sha {
		Some(h) => json!({ "sha256": h }),
		None => json!({}),
	};

	let primary_file = file_url.map(|url| {
		json!({
			"url": url,
			"size": file_size,
			"primary": true,
			"hashes": hashes.clone(),
		})
	});

	let files = match &primary_file {
		Some(pf) => vec![pf.clone()],
		None => Vec::new(),
	};

	json!({
		"download_url": file_url,
		"file_sha256": sha,
		"hashes": hashes,
		"primary_file": primary_file,
		"files": files,
	})
}

pub async fn get_private_version_url(
	storage: &StorageClients,
	quarantine_key: Option<&str>,
) -> Option<String> {
	let key = quarantine_key.filter(|k| !k.is_empty())?;
	storage
		.presign_get_url(StorageScope::Private, key, 3600, None)
		.await
		.ok()
}

pub async fn get_project_by_slug(
	db: &MySqlPool,
	slug: &str,
) -> Result<Option<(String, i64, String, String, String, Option<String>)>, AppError> {
	let row = sqlx::query(
		"SELECT id, user_id, slug, status, visibility, icon_url FROM projects WHERE slug = ? LIMIT 1",
	)
	.bind(slug)
	.fetch_optional(db)
	.await?;

	Ok(row.map(|r| {
		(
			row_str(&r, "id"),
			row_i64(&r, "user_id"),
			row_str(&r, "slug"),
			row_str(&r, "status"),
			row_str(&r, "visibility"),
			row_opt_str(&r, "icon_url"),
		)
	}))
}