use crate::{
	clients::{
		db::{row_i64, row_str},
		storage::{build_safe_object_filename, public_cdn_url, StorageScope, IMMUTABLE_CACHE_CONTROL},
	},
	config::Config,
	error::AppError,
	state::AppState,
	utils::{
		async_jobs::{AsyncJob, ACTIVE_LEASE},
		game_version_branches::normalize_game_version_branches,
		images::{process_image, ProcessImageOptions},
		sanitize::{sanitize_display_name, sanitize_markdown_text, sanitize_plain_text},
		slug::slugify_basic,
		storage_cleanup::queue_unclaimed_version_object,
	},
};
use actix_web::http::StatusCode;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::MySqlPool;
use std::time::Duration;
use url::Url;

pub const CURSEFORGE_API_BASE: &str = "https://api.curseforge.com/v1";
pub const IMPORT_JOB_TYPE: &str = "curseforge.import";
pub const LEGACY_IMPORT_JOB_TYPE: &str = "project.import.curseforge";
const MAX_VERSION_FILES: usize = 10;
const MAX_VERSION_BYTES: usize = 100 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;

pub fn parse_curseforge_url(value: &str, expected_type: &str) -> Option<(String, Option<String>, String)> {
	let url = Url::parse(value.trim()).ok()?;
	let host = url.host_str()?.trim_start_matches("www.").to_lowercase();
	if url.scheme() != "https" || !matches!(host.as_str(), "curseforge.com" | "legacy.curseforge.com") {
		return None;
	}
	let parts: Vec<&str> = url
		.path_segments()
		.map(|s| s.filter(|p| !p.is_empty()).collect())
		.unwrap_or_default();

	if expected_type == "profile" {
		let idx = parts.iter().position(|p| p.eq_ignore_ascii_case("members"))?;
		let username = parts.get(idx + 1)?.to_string();
		let norm_url = format!(
			"https://www.curseforge.com/members/{}",
			url::form_urlencoded::byte_serialize(username.as_bytes()).collect::<String>()
		);
		return Some((username, None, norm_url));
	}

	if parts.first().map(|p| p.eq_ignore_ascii_case("hytale")) != Some(true) || parts.len() < 3 {
		return None;
	}
	let class_slug = parts[1].to_lowercase();
	let slug = parts[2].to_lowercase();
	let norm_url = format!(
		"https://www.curseforge.com/hytale/{}/{}",
		url::form_urlencoded::byte_serialize(parts[1].as_bytes()).collect::<String>(),
		url::form_urlencoded::byte_serialize(parts[2].as_bytes()).collect::<String>(),
	);
	Some((slug, Some(class_slug), norm_url))
}

pub async fn cf_request(
	http: &reqwest::Client,
	config: &Config,
	pathname: &str,
	query: &[(&str, String)],
) -> Result<Value, AppError> {
	let api_key = secrecy::ExposeSecret::expose_secret(&config.curseforge_api_key);
	if api_key.is_empty() || config.curseforge_hytale_game_id == 0 {
		return Err(AppError::status_msg(
			StatusCode::SERVICE_UNAVAILABLE,
			"CurseForge import is not configured",
		));
	}
	let url = format!("{CURSEFORGE_API_BASE}{pathname}");
	let resp = http
		.get(&url)
		.header("x-api-key", api_key)
		.header("Accept", "application/json")
		.query(query)
		.timeout(std::time::Duration::from_secs(20))
		.send()
		.await
		.map_err(AppError::internal)?;

	let status = resp.status();
	if status.is_success() {
		return resp.json::<Value>().await.map_err(AppError::internal);
	}
	let body = resp.text().await.unwrap_or_default();
	let mapped = match status.as_u16() {
		404 => StatusCode::NOT_FOUND,
		429 => StatusCode::SERVICE_UNAVAILABLE,
		_ => StatusCode::BAD_GATEWAY,
	};
	Err(AppError::status_msg(
		mapped,
		format!(
			"CurseForge API request failed ({}){}",
			status.as_u16(),
			if body.is_empty() { String::new() } else { format!(": {}", body.chars().take(300).collect::<String>()) }
		),
	))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CurseForgeFile {
	id: i64,
	file_name: String,
	display_name: String,
	file_date: String,
	file_length: usize,
	download_url: Option<String>,
	game_versions: Vec<String>,
	release_type: u8,
}

pub fn project_type(project_url: &str) -> &'static str {
	let class = parse_curseforge_url(project_url, "project").and_then(|(_, class, _)| class);
	match class.as_deref() {
		Some("modpacks") => "modpack",
		Some("worlds" | "maps") => "world",
		Some("prefabs" | "blueprints" | "schematics") => "prefab",
		_ => "mod",
	}
}

fn allowed_media_url(url: &Url) -> bool {
	url.scheme() == "https"
		&& url.port().is_none()
		&& url.username().is_empty()
		&& url.password().is_none()
		&& url.host_str().is_some_and(|host| {
			["forgecdn.net", "curseforge.com"]
				.iter()
				.any(|domain| host == *domain || host.strip_suffix(domain).is_some_and(|prefix| prefix.ends_with('.')))
		})
}

async fn download_media(
	client: &reqwest::Client,
	url: &str,
	limit: usize,
	expected_length: Option<usize>,
) -> Result<Vec<u8>, AppError> {
	let url = Url::parse(url).map_err(AppError::internal)?;
	if !allowed_media_url(&url) {
		return Err(AppError::bad_request("Unsupported CurseForge download URL"));
	}
	if expected_length.is_some_and(|length| length > limit) {
		return Err(AppError::bad_request("CurseForge file exceeds the size limit"));
	}

	let mut response = client.get(url).send().await.map_err(AppError::internal)?;
	if response.status() != reqwest::StatusCode::OK {
		return Err(AppError::status_msg(
			StatusCode::BAD_GATEWAY,
			format!("CurseForge download returned {}", response.status()),
		));
	}
	if response.content_length().is_some_and(|length| length > limit as u64) {
		return Err(AppError::bad_request("CurseForge file exceeds the size limit"));
	}

	let mut bytes = Vec::new();
	while let Some(chunk) = response.chunk().await.map_err(AppError::internal)? {
		if chunk.len() > limit - bytes.len() {
			return Err(AppError::bad_request("CurseForge file exceeds the size limit"));
		}
		bytes.extend_from_slice(&chunk);
	}
	if bytes.is_empty() || expected_length.is_some_and(|length| length != bytes.len()) {
		return Err(AppError::bad_request(
			"CurseForge file size does not match the declared size",
		));
	}
	Ok(bytes)
}

fn map_game_versions(source: &[String], active: &[String]) -> Vec<String> {
	if source
		.iter()
		.any(|version| version.trim().eq_ignore_ascii_case("early access"))
	{
		return normalize_game_version_branches(active);
	}

	let matching = active
		.iter()
		.filter(|version| {
			source.iter().any(|source_version| {
				let source_version = source_version.trim();
				version.as_str() == source_version
					|| (!source_version.is_empty()
						&& source_version.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.')
						&& version
							.strip_prefix(source_version)
							.is_some_and(|suffix| suffix.starts_with(['.', '-'])))
			})
		})
		.cloned()
		.collect::<Vec<_>>();

	normalize_game_version_branches(&matching)
}

fn new_id() -> String {
	URL_SAFE_NO_PAD.encode(rand::random::<[u8; 4]>())
}

fn import_error_message(error: &AppError, fallback: &str) -> String {
	let message = match error {
		AppError::Status { body, .. } => body["message"].as_str().unwrap_or(fallback),
		_ => fallback,
	};
	message.chars().take(1000).collect()
}

async fn find_or_create_project(
	db: &MySqlPool,
	item_id: &str,
	user_id: i64,
	source_id: &str,
	project: &Value,
	description: &str,
) -> Result<String, AppError> {
	let mut tx = db.begin().await?;
	let linked_project: Option<String> =
		sqlx::query_scalar("SELECT modifold_project_id FROM project_import_items WHERE id = ? FOR UPDATE")
			.bind(item_id)
			.fetch_one(&mut *tx)
			.await?;
	let existing =
		sqlx::query("SELECT id, user_id FROM projects WHERE source_platform = 'curseforge' AND source_project_id = ?")
			.bind(source_id)
			.fetch_optional(&mut *tx)
			.await?;
	if let Some(existing) = existing {
		let project_id = row_str(&existing, "id");
		if row_i64(&existing, "user_id") != user_id || linked_project.as_deref() != Some(project_id.as_str()) {
			return Err(AppError::conflict("This CurseForge project has already been imported"));
		}
		return Ok(project_id);
	}

	let project_id = new_id();
	let title: String = sanitize_display_name(project["name"].as_str().unwrap_or(""), "CurseForge project")
		.chars()
		.take(70)
		.collect();
	let mut summary = sanitize_plain_text(project["summary"].as_str().unwrap_or(""), false);
	if summary.chars().count() < 30 {
		summary = format!("{summary} {title} imported from CurseForge.")
			.trim()
			.to_string();
	}
	let summary: String = summary.chars().take(256).collect();
	let base_slug = slugify_basic(&title);
	let slug = if base_slug.is_empty() {
		format!("curseforge-{source_id}")
	} else if sqlx::query("SELECT id FROM projects WHERE slug = ?")
		.bind(&base_slug)
		.fetch_optional(&mut *tx)
		.await?
		.is_some()
	{
		format!(
			"{base_slug}-{source_id}-{}",
			project_id.to_ascii_lowercase().replace('_', "-")
		)
	} else {
		base_slug
	};
	let description = sanitize_markdown_text(&description.chars().take(60_000).collect::<String>());

	sqlx::query(
		"INSERT INTO projects \
		 (id, slug, user_id, title, summary, description, visibility, project_type, icon_url, license_id, license_name, source_platform, source_project_id) \
		 VALUES (?, ?, ?, ?, ?, ?, 'public', ?, ?, 'arr', 'All Rights Reserved / No License', 'curseforge', ?)",
	)
	.bind(&project_id)
	.bind(&slug)
	.bind(user_id)
	.bind(&title)
	.bind(summary)
	.bind(description)
	.bind(project_type(project["links"]["websiteUrl"].as_str().unwrap_or("")))
	.bind(public_cdn_url("static/no-project-icon.svg"))
	.bind(source_id)
	.execute(&mut *tx)
	.await?;
	sqlx::query("UPDATE project_import_items SET modifold_project_id = ?, modifold_project_slug = ? WHERE id = ?")
		.bind(&project_id)
		.bind(&slug)
		.bind(item_id)
		.execute(&mut *tx)
		.await?;
	tx.commit().await?;

	Ok(project_id)
}

async fn import_image(
	state: &AppState,
	client: &reqwest::Client,
	project_id: &str,
	url: &str,
	kind: &str,
) -> Result<String, AppError> {
	let bytes = download_media(client, url, MAX_IMAGE_BYTES, None).await?;
	let image = process_image(
		&bytes,
		ProcessImageOptions {
			flatten_animation: true,
			..Default::default()
		},
	)
	.await?;
	let digest = hex::encode(Sha256::digest(&image.buffer));
	let key = format!("projects/{project_id}/curseforge-{kind}-{digest}.{}", image.extension);
	state
		.storage
		.put_bytes(
			StorageScope::Public,
			&key,
			image.buffer,
			Some(image.mime_type),
			Some(IMMUTABLE_CACHE_CONTROL),
		)
		.await
		.map_err(AppError::internal)?;

	Ok(public_cdn_url(&key))
}

async fn import_gallery_image(
	state: &AppState,
	client: &reqwest::Client,
	project_id: &str,
	screenshot: &Value,
	index: usize,
) -> Result<(), AppError> {
	let Some(url) = screenshot["url"]
		.as_str()
		.or_else(|| screenshot["thumbnailUrl"].as_str())
	else {
		return Ok(());
	};
	let stored_url = import_image(state, client, project_id, url, "gallery").await?;
	let title: String = sanitize_plain_text(screenshot["title"].as_str().unwrap_or(""), false)
		.chars()
		.take(255)
		.collect();
	sqlx::query(
		"INSERT INTO project_gallery (project_id, media_type, url, raw_url, title, ordering, featured) \
		 SELECT ?, 'image', ?, ?, NULLIF(?, ''), ?, ? WHERE NOT EXISTS \
		 (SELECT 1 FROM project_gallery WHERE project_id = ? AND url = ?)",
	)
	.bind(project_id)
	.bind(&stored_url)
	.bind(&stored_url)
	.bind(title)
	.bind(index as u32)
	.bind(index == 0)
	.bind(project_id)
	.bind(&stored_url)
	.execute(&state.db)
	.await?;
	Ok(())
}

async fn import_version(
	state: &AppState,
	client: &reqwest::Client,
	project_id: &str,
	mod_id: i64,
	file: &CurseForgeFile,
	active_versions: &[String],
) -> Result<(), AppError> {
	let source_file_id = file.id.to_string();
	if sqlx::query("SELECT id FROM project_versions WHERE project_id = ? AND source_platform = 'curseforge' AND source_file_id = ?")
		.bind(project_id)
		.bind(&source_file_id)
		.fetch_optional(&state.db)
		.await?
		.is_some()
	{
		return Ok(());
	}

	let game_versions = map_game_versions(&file.game_versions, active_versions);
	if game_versions.is_empty() {
		return Err(AppError::bad_request("No matching active Hytale version"));
	}
	if file.file_length > MAX_VERSION_BYTES {
		return Err(AppError::bad_request("CurseForge file exceeds the size limit"));
	}
	let download_url = match file.download_url.as_deref().filter(|url| !url.is_empty()) {
		Some(url) => url.to_string(),
		None => cf_request(
			&state.http,
			&state.config,
			&format!("/mods/{mod_id}/files/{}/download-url", file.id),
			&[],
		)
		.await?["data"]
			.as_str()
			.filter(|url| !url.is_empty())
			.map(str::to_string)
			.ok_or_else(|| AppError::bad_request("CurseForge did not provide a download URL"))?,
	};
	let expected_length = (file.file_length > 0).then_some(file.file_length);
	let bytes = download_media(client, &download_url, MAX_VERSION_BYTES, expected_length).await?;
	let size = bytes.len() as i64;
	let sha256 = hex::encode(Sha256::digest(&bytes));
	let version_id = new_id();
	let filename = build_safe_object_filename(&file.file_name);
	let key = format!("quarantine/projects/{project_id}/versions/{version_id}/{filename}");
	queue_unclaimed_version_object(&state.db, &version_id, &key, "private").await?;
	state
		.storage
		.put_bytes(
			StorageScope::Private,
			&key,
			bytes,
			Some("application/octet-stream"),
			None,
		)
		.await
		.map_err(AppError::internal)?;

	let version_number: String = sanitize_plain_text(&file.display_name, false)
		.chars()
		.take(255)
		.collect();
	let version_number = if version_number.is_empty() {
		filename
	} else {
		version_number
	};
	let release_channel = match file.release_type {
		2 => "beta",
		3 => "alpha",
		_ => "release",
	};
	sqlx::query(
		"INSERT INTO project_versions \
		 (id, project_id, version_number, release_channel, quarantine_key, source_platform, source_file_id, file_size, file_sha256, game_versions, moderation_status) \
		 VALUES (?, ?, ?, ?, ?, 'curseforge', ?, ?, ?, ?, 'draft')",
	)
	.bind(&version_id)
	.bind(project_id)
	.bind(version_number)
	.bind(release_channel)
	.bind(key)
	.bind(source_file_id)
	.bind(size)
	.bind(sha256)
	.bind(serde_json::to_string(&game_versions)?)
	.execute(&state.db)
	.await?;
	Ok(())
}

async fn update_import_stage(
	db: &MySqlPool,
	import_id: &str,
	item_id: &str,
	stage: &str,
	progress: u8,
) -> Result<(), AppError> {
	sqlx::query("UPDATE project_imports SET status = 'processing', current_stage = ? WHERE id = ?")
		.bind(stage)
		.bind(import_id)
		.execute(db)
		.await?;
	sqlx::query("UPDATE project_import_items SET status = 'processing', stage = ?, progress = ? WHERE id = ?")
		.bind(stage)
		.bind(progress)
		.bind(item_id)
		.execute(db)
		.await?;
	Ok(())
}

async fn import_project(
	state: &AppState,
	import_id: &str,
	item_id: &str,
	user_id: i64,
	mod_id: i64,
) -> Result<Vec<String>, AppError> {
	update_import_stage(&state.db, import_id, item_id, "metadata", 10).await?;
	let mod_path = format!("/mods/{mod_id}");
	let description_path = format!("{mod_path}/description");
	let files_path = format!("{mod_path}/files");
	let files_query = [("pageSize", "50".to_string())];
	let (project, description, files) = tokio::try_join!(
		cf_request(&state.http, &state.config, &mod_path, &[]),
		cf_request(&state.http, &state.config, &description_path, &[]),
		cf_request(&state.http, &state.config, &files_path, &files_query),
	)?;
	let data = &project["data"];
	if data["id"].as_i64() != Some(mod_id) {
		return Err(AppError::status_msg(
			StatusCode::BAD_GATEWAY,
			"Unexpected CurseForge project response",
		));
	}

	let mut files: Vec<CurseForgeFile> = serde_json::from_value(files["data"].clone())?;
	files.sort_by(|left, right| right.file_date.cmp(&left.file_date));
	files.truncate(MAX_VERSION_FILES);
	let active_versions: Vec<String> = sqlx::query_scalar(
		"SELECT version FROM game_versions WHERE is_active = 1 AND version_type = 'release' ORDER BY id DESC",
	)
	.fetch_all(&state.db)
	.await?;
	if !files
		.iter()
		.any(|file| !map_game_versions(&file.game_versions, &active_versions).is_empty())
	{
		return Err(AppError::bad_request(
			"No CurseForge files match an active Hytale version",
		));
	}

	let source_id = mod_id.to_string();
	let project_id = find_or_create_project(
		&state.db,
		item_id,
		user_id,
		&source_id,
		data,
		description["data"].as_str().unwrap_or(""),
	)
	.await?;

	let download_client = reqwest::Client::builder()
		.timeout(Duration::from_secs(120))
		.redirect(reqwest::redirect::Policy::custom(|attempt| {
			if attempt.previous().len() > 5 || !allowed_media_url(attempt.url()) {
				attempt.error("Unsupported CurseForge download redirect")
			} else {
				attempt.follow()
			}
		}))
		.build()
		.map_err(AppError::internal)?;

	update_import_stage(&state.db, import_id, item_id, "versions", 30).await?;
	let mut warnings = Vec::new();
	let mut imported = 0;
	for (index, file) in files.iter().rev().enumerate() {
		match import_version(state, &download_client, &project_id, mod_id, file, &active_versions).await {
			Ok(()) => imported += 1,
			Err(error) => {
				tracing::warn!(mod_id, file_id = file.id, %error, "CurseForge file import failed");
				let message = import_error_message(&error, "Unable to import the file");
				warnings.push(format!("{}: {message}", file.file_name));
			}
		}
		let progress = 30 + (index + 1) * 50 / files.len();
		update_import_stage(&state.db, import_id, item_id, "versions", progress as u8).await?;
	}
	if imported == 0 {
		tracing::warn!(mod_id, ?warnings, "No CurseForge files could be imported");
		return Err(AppError::status_msg(
			StatusCode::BAD_GATEWAY,
			"Unable to import any CurseForge files",
		));
	}

	if let Some(url) = data["logo"]["url"]
		.as_str()
		.or_else(|| data["logo"]["thumbnailUrl"].as_str())
	{
		update_import_stage(&state.db, import_id, item_id, "icon", 85).await?;
		match import_image(state, &download_client, &project_id, url, "icon").await {
			Ok(icon_url) => {
				sqlx::query("UPDATE projects SET icon_url = ? WHERE id = ?")
					.bind(icon_url)
					.bind(&project_id)
					.execute(&state.db)
					.await?;
			}
			Err(error) => {
				tracing::warn!(mod_id, %error, "CurseForge icon import failed");
				warnings.push(import_error_message(&error, "Unable to import the icon"));
			}
		}
	}
	if let Some(screenshots) = data["screenshots"]
		.as_array()
		.filter(|screenshots| !screenshots.is_empty())
	{
		update_import_stage(&state.db, import_id, item_id, "gallery", 90).await?;
		for (index, screenshot) in screenshots.iter().take(20).enumerate() {
			if let Err(error) = import_gallery_image(state, &download_client, &project_id, screenshot, index).await {
				tracing::warn!(mod_id, %error, "CurseForge gallery image import failed");
				let message = import_error_message(&error, "Unable to import the image");
				warnings.push(format!("Gallery image {}: {message}", index + 1));
			}
		}
	}
	Ok(warnings)
}

pub async fn process_import_job(state: &AppState, job: &AsyncJob) -> Result<(), AppError> {
	let (Some(import_id), Some(item_id)) = (job.payload["importId"].as_str(), job.payload["itemId"].as_str()) else {
		return Ok(());
	};
	let item = sqlx::query(
		"SELECT i.curseforge_project_id, s.user_id FROM project_import_items i \
		 JOIN project_imports s ON s.id = i.import_id \
		 WHERE i.id = ? AND i.import_id = ? AND i.selected = 1 AND i.status IN ('pending', 'processing') \
		 AND s.provider = 'curseforge' AND s.status IN ('queued', 'processing')",
	)
	.bind(item_id)
	.bind(import_id)
	.fetch_optional(&state.db)
	.await?;
	let Some(item) = item else {
		return Ok(());
	};

	let result = import_project(
		state,
		import_id,
		item_id,
		row_i64(&item, "user_id"),
		row_i64(&item, "curseforge_project_id"),
	)
	.await;
	let (status, error, warning) = match result {
		Ok(warnings) => {
			let message: String = warnings.join(" | ").chars().take(1000).collect();
			("completed", None, (!message.is_empty()).then_some(message))
		}
		Err(err) => {
			let client_error = matches!(&err, AppError::Status { status, .. } if status.is_client_error());
			if !client_error && job.attempts + 1 < job.max_attempts {
				return Err(err);
			}
			tracing::warn!(error = %err, import_id, item_id, "CurseForge import failed");
			let message = import_error_message(&err, "Import failed");
			("failed", Some(message), None)
		}
	};

	let mut tx = state.db.begin().await?;
	let lease = format!("SELECT id FROM async_jobs WHERE id = ? AND {ACTIVE_LEASE} FOR UPDATE");
	if sqlx::query(&lease)
		.bind(&job.id)
		.bind(&job.lease_id)
		.fetch_optional(&mut *tx)
		.await?
		.is_none()
	{
		return Ok(());
	}
	sqlx::query("SELECT id FROM project_imports WHERE id = ? FOR UPDATE")
		.bind(import_id)
		.fetch_one(&mut *tx)
		.await?;
	sqlx::query("UPDATE project_import_items SET status = ?, stage = ?, progress = 100, error_message = ?, warning_message = ? WHERE id = ?")
		.bind(status)
		.bind(status)
		.bind(error)
		.bind(warning)
		.bind(item_id)
		.execute(&mut *tx)
		.await?;
	let totals = sqlx::query(
		"SELECT COUNT(CASE WHEN status = 'completed' THEN 1 END) AS completed, \
		 COUNT(CASE WHEN status = 'failed' THEN 1 END) AS failed, \
		 COUNT(CASE WHEN status IN ('pending', 'processing') THEN 1 END) AS active \
		 FROM project_import_items WHERE import_id = ? AND selected = 1",
	)
	.bind(import_id)
	.fetch_one(&mut *tx)
	.await?;
	let completed = row_i64(&totals, "completed");
	let failed = row_i64(&totals, "failed");
	let active = row_i64(&totals, "active") > 0;
	let status = match (active, completed, failed) {
		(true, _, _) => "processing",
		(false, _, 0) => "completed",
		(false, 0, _) => "failed",
		_ => "partial",
	};
	sqlx::query(
		"UPDATE project_imports SET status = ?, completed_items = ?, failed_items = ?, current_stage = ?, \
		 completed_at = IF(?, NULL, UTC_TIMESTAMP(3)) WHERE id = ?",
	)
	.bind(status)
	.bind(completed)
	.bind(failed)
	.bind(if active { "importing" } else { "finished" })
	.bind(active)
	.bind(import_id)
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;
	Ok(())
}