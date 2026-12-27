use crate::{
	clients::db::{row_i64, row_opt_str, row_str},
	config::Config,
	error::AppError,
	utils::async_jobs::AsyncJob,
};
use actix_web::http::StatusCode;
use serde_json::{json, Value};
use sqlx::MySqlPool;
use url::Url;

pub const CURSEFORGE_API_BASE: &str = "https://api.curseforge.com/v1";
pub const IMPORT_JOB_TYPE: &str = "curseforge.import";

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
			if body.is_empty() { String::new() } else { format!(": {}", &body[..body.len().min(300)]) }
		),
	))
}

pub async fn process_import_job(
	db: &MySqlPool,
	http: &reqwest::Client,
	config: &Config,
	job: &AsyncJob,
) -> Result<(), AppError> {
	let import_id = job
		.payload
		.get("importId")
		.and_then(|v| v.as_str())
		.unwrap_or_default();
	let item_id = job
		.payload
		.get("itemId")
		.and_then(|v| v.as_str())
		.unwrap_or_default();
	if import_id.is_empty() || item_id.is_empty() {
		return Ok(());
	}

	let item_row = sqlx::query(
		"SELECT id, curseforge_mod_id, title, slug, status FROM curseforge_import_items \
		 WHERE id = ? AND import_id = ? LIMIT 1",
	)
	.bind(item_id)
	.bind(import_id)
	.fetch_optional(db)
	.await?;

	let Some(item) = item_row else {
		return Ok(());
	};

	let mod_id = row_i64(&item, "curseforge_mod_id");
	let _ = sqlx::query("UPDATE curseforge_import_items SET status = 'processing', error = NULL WHERE id = ?")
		.bind(item_id)
		.execute(db)
		.await;

	let mod_data = cf_request(http, config, &format!("/mods/{mod_id}"), &[]).await;
	if let Err(err) = mod_data {
		let _ = sqlx::query("UPDATE curseforge_import_items SET status = 'failed', error = ? WHERE id = ?")
			.bind(err.to_string())
			.bind(item_id)
			.execute(db)
			.await;
		return Err(err);
	}

	let _ = sqlx::query("UPDATE curseforge_import_items SET status = 'completed', updated_at = NOW() WHERE id = ?")
		.bind(item_id)
		.execute(db)
		.await;

	let counts = sqlx::query(
		"SELECT COUNT(*) AS total, \
		 SUM(CASE WHEN status IN ('completed', 'failed') THEN 1 ELSE 0 END) AS finished \
		 FROM curseforge_import_items WHERE import_id = ?",
	)
	.bind(import_id)
	.fetch_optional(db)
	.await?;

	if let Some(c) = counts {
		let total = row_i64(&c, "total");
		let finished = row_i64(&c, "finished");
		if total > 0 && finished >= total {
			let _ = sqlx::query("UPDATE curseforge_imports SET status = 'completed', updated_at = NOW() WHERE id = ?")
				.bind(import_id)
				.execute(db)
				.await;
		}
	}

	let _ = (row_opt_str(&item, "slug"), row_str(&item, "title"), json!({}));
	Ok(())
}