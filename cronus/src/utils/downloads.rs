use crate::{
	clients::db::{row_i64, row_str},
	config::Config,
	error::AppError,
	middleware::client_ip::{get_request_country_code, get_request_ip},
	state::AppState,
	utils::{async_jobs::enqueue_job_tx, project_visibility::can_read_project},
};
use actix_web::HttpRequest;
use chrono::Utc;
use hmac::{Hmac, Mac};
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Value};
use sha2::Sha256;
use std::collections::HashSet;
use url::Url;
use uuid::Uuid;

pub const DOWNLOAD_DEDUPE_TTL_SECONDS: i64 = 6 * 60 * 60;
const DOWNLOAD_EXTENSIONS: &[&str] = &[".jar", ".zip", ".rar"];
static BOT_UA_RE: Lazy<Regex> = Lazy::new(|| {
	Regex::new(r"(?i)(bot|crawler|spider|preview|facebookexternalhit|discordbot|telegrambot|slackbot|semrush|ahrefs|mj12|dotbot|blexbot|bytespider|petalbot|curl|wget|python-requests|go-http-client)").unwrap()
});

#[derive(Clone, Debug)]
pub struct DownloadVersionRow {
	pub id: String,
	pub file_url: String,
	pub project_id: String,
	pub project_slug: String,
	pub project_user_id: i64,
	pub project_status: String,
	pub project_visibility: String,
	pub project_downloads: i64,
}

fn trusted_download_origins(config: &Config) -> HashSet<String> {
	let mut set: HashSet<String> = [
		"https://modifold.com",
		"http://localhost:3000",
		"http://127.0.0.1:3000",
	]
	.into_iter()
	.map(str::to_string)
	.collect();

	for part in config.download_page_origins.split(',') {
		let trimmed = part.trim().trim_end_matches('/');
		if !trimmed.is_empty() {
			set.insert(trimmed.to_string());
		}
	}
	set
}

fn parse_origin(raw: Option<&str>) -> Option<String> {
	let val = raw?.trim();
	if val.is_empty() {
		return None;
	}
	let u = Url::parse(val).ok()?;
	Some(u.origin().ascii_serialization().trim_end_matches('/').to_string())
}

fn header_str<'a>(req: &'a HttpRequest, name: &str) -> Option<&'a str> {
	req.headers().get(name).and_then(|v| v.to_str().ok())
}

pub fn has_trusted_download_page_origin(req: &HttpRequest, config: &Config) -> bool {
	let origins = trusted_download_origins(config);
	let origin = parse_origin(header_str(req, "origin"));
	let referer = parse_origin(header_str(req, "referer").or_else(|| header_str(req, "referrer")));
	origin.as_ref().is_some_and(|o| origins.contains(o))
		|| referer.as_ref().is_some_and(|r| origins.contains(r))
}

pub fn has_trusted_download_page_referer(req: &HttpRequest, config: &Config) -> bool {
	let origins = trusted_download_origins(config);
	let referer = parse_origin(header_str(req, "referer").or_else(|| header_str(req, "referrer")));
	referer.as_ref().is_some_and(|r| origins.contains(r))
}

pub fn get_safe_download_url(file_url: &str) -> Option<String> {
	let u = Url::parse(file_url).ok()?;
	if u.scheme() == "https" && u.origin().ascii_serialization() == "https://cdn.modifold.com" {
		Some(u.to_string())
	} else {
		None
	}
}

pub(crate) fn is_bot_ua(req: &HttpRequest) -> bool {
	header_str(req, "user-agent")
		.map(|ua| BOT_UA_RE.is_match(ua))
		.unwrap_or(false)
}

pub async fn find_approved_version_by_project_version_id(
	state: &AppState,
	slug: &str,
	version_id: &str,
) -> Result<Option<DownloadVersionRow>, AppError> {
	let row = sqlx::query(
		"SELECT v.id, v.file_url, p.id AS project_id, p.slug AS project_slug, \
		 p.user_id AS project_user_id, p.status AS project_status, \
		 p.visibility AS project_visibility, p.downloads AS project_downloads \
		 FROM project_versions v \
		 INNER JOIN projects p ON p.id = v.project_id \
		 WHERE p.slug = ? AND v.id = ? AND v.file_url IS NOT NULL AND v.file_url != '' \
		 AND v.moderation_status = 'approved' LIMIT 1",
	)
	.bind(slug.trim())
	.bind(version_id.trim())
	.fetch_optional(&state.db)
	.await?;

	Ok(row.map(|r| DownloadVersionRow {
		id: row_str(&r, "id"),
		file_url: row_str(&r, "file_url"),
		project_id: row_str(&r, "project_id"),
		project_slug: row_str(&r, "project_slug"),
		project_user_id: row_i64(&r, "project_user_id"),
		project_status: row_str(&r, "project_status"),
		project_visibility: row_str(&r, "project_visibility"),
		project_downloads: row_i64(&r, "project_downloads"),
	}))
}

async fn find_approved_version_by_file_path(
	state: &AppState,
	file_path: &str,
) -> Result<Option<DownloadVersionRow>, AppError> {
	if !file_path.starts_with('/') {
		return Ok(None);
	}
	let candidate = format!("https://cdn.modifold.com{file_path}");
	let row = sqlx::query(
		"SELECT v.id, v.file_url, p.id AS project_id, p.slug AS project_slug, \
		 p.user_id AS project_user_id, p.status AS project_status, \
		 p.visibility AS project_visibility, p.downloads AS project_downloads \
		 FROM project_versions v \
		 INNER JOIN projects p ON p.id = v.project_id \
		 WHERE v.file_url = ? AND v.moderation_status = 'approved' LIMIT 1",
	)
	.bind(&candidate)
	.fetch_optional(&state.db)
	.await?;

	Ok(row.map(|r| DownloadVersionRow {
		id: row_str(&r, "id"),
		file_url: row_str(&r, "file_url"),
		project_id: row_str(&r, "project_id"),
		project_slug: row_str(&r, "project_slug"),
		project_user_id: row_i64(&r, "project_user_id"),
		project_status: row_str(&r, "project_status"),
		project_visibility: row_str(&r, "project_visibility"),
		project_downloads: row_i64(&r, "project_downloads"),
	}))
}

async fn enqueue_download(
	state: &AppState,
	version: &DownloadVersionRow,
	ip_address: &str,
	country_code: Option<String>,
) -> Result<bool, AppError> {
	let ip_identity = ip_address.trim().to_lowercase();
	let jwt_secret = secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret);
	if jwt_secret.is_empty() {
		return Err(AppError::internal("JWT_SECRET is required for download deduplication"));
	}
	let mut mac = Hmac::<Sha256>::new_from_slice(jwt_secret.as_bytes())
		.map_err(|e| AppError::internal(e))?;
	mac.update(format!("{ip_identity}:{}", version.project_id).as_bytes());
	let identity_hash = hex::encode(mac.finalize().into_bytes());

	let dedupe_limit = state.config.download_dedupe_limit.max(1) as i64;
	let mut tx = state.db.begin().await?;

	let ins = sqlx::query(
		"INSERT IGNORE INTO download_dedupe (project_id, identity_hash, request_count, expires_at) \
		 VALUES (?, ?, 1, DATE_ADD(UTC_TIMESTAMP(3), INTERVAL ? SECOND))",
	)
	.bind(&version.project_id)
	.bind(&identity_hash)
	.bind(DOWNLOAD_DEDUPE_TTL_SECONDS)
	.execute(&mut *tx)
	.await?;

	if ins.rows_affected() != 1 {
		let row = sqlx::query(
			"SELECT request_count, expires_at <= UTC_TIMESTAMP(3) AS expired \
			 FROM download_dedupe WHERE project_id = ? AND identity_hash = ? FOR UPDATE",
		)
		.bind(&version.project_id)
		.bind(&identity_hash)
		.fetch_optional(&mut *tx)
		.await?;

		let expired = row.as_ref().map(|r| row_i64(r, "expired") == 1).unwrap_or(false);
		if expired {
			sqlx::query(
				"UPDATE download_dedupe SET request_count = 1, \
				 expires_at = DATE_ADD(UTC_TIMESTAMP(3), INTERVAL ? SECOND) \
				 WHERE project_id = ? AND identity_hash = ?",
			)
			.bind(DOWNLOAD_DEDUPE_TTL_SECONDS)
			.bind(&version.project_id)
			.bind(&identity_hash)
			.execute(&mut *tx)
			.await?;
		} else {
			let current_count = row.as_ref().map(|r| row_i64(r, "request_count")).unwrap_or(0);
			if current_count >= dedupe_limit {
				tx.commit().await?;
				return Ok(false);
			}
			sqlx::query(
				"UPDATE download_dedupe SET request_count = request_count + 1 \
				 WHERE project_id = ? AND identity_hash = ?",
			)
			.bind(&version.project_id)
			.bind(&identity_hash)
			.execute(&mut *tx)
			.await?;
		}
	}

	let event_id = Uuid::new_v4().to_string();
	enqueue_job_tx(
		&mut tx,
		"download.account",
		&format!("download:{event_id}"),
		&json!({
			"eventId": event_id,
			"projectId": version.project_id,
			"projectSlug": version.project_slug,
			"projectUserId": if version.project_user_id > 0 { Some(version.project_user_id.to_string()) } else { None },
			"versionId": version.id,
			"ipAddress": ip_address,
			"countryCode": country_code,
			"occurredAt": Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
		}),
		10,
		None,
	)
	.await?;

	tx.commit().await?;
	Ok(true)
}

async fn count_approved_version_download(
	req: &HttpRequest,
	state: &AppState,
	version: &DownloadVersionRow,
	source: &str,
) -> Result<(u16, Value), AppError> {
	let Some(ip) = get_request_ip(req, &state.config) else {
		return Ok((200, json!({ "success": true, "counted": false, "reason": "no_ip" })));
	};

	let country = get_request_country_code(req, &state.config);
	let country_str = country.clone().unwrap_or_default();
	let accepted = enqueue_download(state, version, &ip, country).await?;
	let limit = state.config.download_dedupe_limit.max(1);
	let user_agent = header_str(req, "user-agent")
		.unwrap_or("")
		.chars()
		.take(256)
		.collect::<String>();
	let referer = header_str(req, "referer")
		.unwrap_or("")
		.chars()
		.take(256)
		.collect::<String>();

	state.telemetry.record_download_audit(crate::utils::telemetry::DownloadAuditRow {
		ts: Utc::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
		project_id: version.project_id.clone(),
		project_slug: version.project_slug.clone(),
		version_id: version.id.clone(),
		country: country_str,
		client_ip: ip,
		user_agent,
		referer,
		counted: if accepted { 1 } else { 0 },
		reason: if accepted { "counted" } else { "deduped" }.to_string(),
		source: source.to_string(),
	});

	if !accepted {
		return Ok((
			200,
			json!({
				"success": true,
				"counted": false,
				"reason": "deduped",
				"limit": limit,
				"ttlSeconds": DOWNLOAD_DEDUPE_TTL_SECONDS,
			}),
		));
	}

	Ok((
		200,
		json!({
			"success": true,
			"counted": true,
			"totalDownloads": version.project_downloads + 1,
			"limit": limit,
			"ttlSeconds": DOWNLOAD_DEDUPE_TTL_SECONDS,
		}),
	))
}

pub async fn count_cdn_download(req: &HttpRequest, state: &AppState) -> Result<(u16, Value), AppError> {
	let expected = secrecy::ExposeSecret::expose_secret(&state.config.internal_downloads_secret);
	let provided = header_str(req, "x-internal-secret").unwrap_or("");
	if expected.is_empty() || !crate::utils::security::constant_time_eq(provided, expected) {
		return Ok((403, json!({ "success": false, "counted": false, "reason": "forbidden" })));
	}

	let orig_method = header_str(req, "x-original-method")
		.unwrap_or_else(|| req.method().as_str())
		.to_uppercase();
	if orig_method != "GET" {
		let reason = if orig_method == "HEAD" { "head" } else { "method" };
		return Ok((200, json!({ "success": true, "counted": false, "reason": reason })));
	}

	if is_bot_ua(req) {
		return Ok((200, json!({ "success": true, "counted": false, "reason": "bot" })));
	}

	if has_trusted_download_page_referer(req, &state.config) {
		return Ok((200, json!({ "success": true, "counted": false, "reason": "site_page_click" })));
	}

	let orig_uri = header_str(req, "x-original-uri").unwrap_or_else(|| req.uri().path());
	let path_only = orig_uri.split('?').next().unwrap_or("");
	let lower = path_only.to_lowercase();
	if !DOWNLOAD_EXTENSIONS.iter().any(|ext| lower.ends_with(ext)) {
		return Ok((200, json!({ "success": true, "counted": false, "reason": "not_download_file" })));
	}

	let Some(version) = find_approved_version_by_file_path(state, path_only).await? else {
		return Ok((404, json!({ "success": false, "counted": false, "reason": "version_not_found" })));
	};

	if !can_read_project(
		&state.db,
		&version.project_id,
		version.project_user_id,
		&version.project_status,
		&version.project_visibility,
		None,
	)
	.await
	{
		return Ok((404, json!({ "success": false, "counted": false, "reason": "version_not_found" })));
	}

	count_approved_version_download(req, state, &version, "cdn").await
}

pub async fn count_project_version_download(
	req: &HttpRequest,
	state: &AppState,
	slug: &str,
	version_id: &str,
	user_id: Option<i64>,
) -> Result<(u16, Value), AppError> {
	if !has_trusted_download_page_origin(req, &state.config) {
		return Ok((403, json!({ "success": false, "counted": false, "reason": "untrusted_origin" })));
	}
	if is_bot_ua(req) {
		return Ok((200, json!({ "success": true, "counted": false, "reason": "bot" })));
	}
	let Some(version) = find_approved_version_by_project_version_id(state, slug, version_id).await? else {
		return Ok((404, json!({ "success": false, "counted": false, "reason": "version_not_found" })));
	};
	if !can_read_project(
		&state.db,
		&version.project_id,
		version.project_user_id,
		&version.project_status,
		&version.project_visibility,
		user_id,
	)
	.await
	{
		return Ok((404, json!({ "success": false, "counted": false, "reason": "version_not_found" })));
	}
	count_approved_version_download(req, state, &version, "api").await
}

pub async fn prepare_project_version_download_redirect(
	req: &HttpRequest,
	state: &AppState,
	slug: &str,
	version_id: &str,
	user_id: Option<i64>,
) -> Result<(u16, Option<String>, Value), AppError> {
	if !has_trusted_download_page_origin(req, &state.config) {
		return Ok((403, None, json!({ "success": false, "counted": false, "reason": "untrusted_origin" })));
	}
	let Some(version) = find_approved_version_by_project_version_id(state, slug, version_id).await? else {
		return Ok((404, None, json!({ "success": false, "counted": false, "reason": "version_not_found" })));
	};
	if !can_read_project(
		&state.db,
		&version.project_id,
		version.project_user_id,
		&version.project_status,
		&version.project_visibility,
		user_id,
	)
	.await
	{
		return Ok((404, None, json!({ "success": false, "counted": false, "reason": "version_not_found" })));
	}
	let Some(download_url) = get_safe_download_url(&version.file_url) else {
		return Ok((409, None, json!({ "success": false, "counted": false, "reason": "unsafe_download_url" })));
	};
	if req.method() == actix_web::http::Method::HEAD {
		return Ok((302, Some(download_url), json!({ "success": true, "counted": false, "reason": "head" })));
	}
	if is_bot_ua(req) {
		return Ok((200, Some(download_url), json!({ "success": true, "counted": false, "reason": "bot" })));
	}
	let (status, body) = count_approved_version_download(req, state, &version, "redirect").await?;
	Ok((status, Some(download_url), body))
}