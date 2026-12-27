use crate::{
	error::AppError,
	middleware::client_ip::get_request_country_code,
	state::AppState,
};
use actix_web::{post, web, HttpRequest, HttpResponse};
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Value};

static UUID_V4_RE: Lazy<Regex> = Lazy::new(|| {
	Regex::new(r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$").unwrap()
});
static APP_VERSION_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[0-9A-Za-z._+-]{1,32}$").unwrap());
static ARCH_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[0-9A-Za-z_-]{1,24}$").unwrap());
static CHANNEL_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[0-9A-Za-z.-]{0,40}$").unwrap());
static GAME_VERSION_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[0-9A-Za-z._+-]{0,40}$").unwrap());
static LOCALE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Za-z_-]{0,16}$").unwrap());

#[post("/heartbeat")]
pub async fn heartbeat(
	req: HttpRequest,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let install_id = body.get("installId").and_then(|v| v.as_str()).unwrap_or("").trim();
	let app_version = body.get("appVersion").and_then(|v| v.as_str()).unwrap_or("").trim();
	let os = body.get("os").and_then(|v| v.as_str()).unwrap_or("").trim().to_lowercase();
	let arch = body.get("arch").and_then(|v| v.as_str()).unwrap_or("").trim();
	let state_val = body.get("state").and_then(|v| v.as_str()).unwrap_or("").trim().to_lowercase();
	let channel = body.get("channel").and_then(|v| v.as_str()).unwrap_or("").trim();
	let game_version = body.get("gameVersion").and_then(|v| v.as_str()).unwrap_or("").trim();
	let locale = body.get("locale").and_then(|v| v.as_str()).unwrap_or("").trim();

	if !UUID_V4_RE.is_match(install_id) {
		return Err(AppError::bad_request("Invalid installId"));
	}
	if !APP_VERSION_RE.is_match(app_version) {
		return Err(AppError::bad_request("Invalid appVersion"));
	}
	if !matches!(os.as_str(), "macos" | "windows" | "linux" | "unknown") {
		return Err(AppError::bad_request("Invalid os"));
	}
	if !ARCH_RE.is_match(arch) {
		return Err(AppError::bad_request("Invalid arch"));
	}
	if !matches!(state_val.as_str(), "idle" | "playing") {
		return Err(AppError::bad_request("Invalid state"));
	}
	if !CHANNEL_RE.is_match(channel) {
		return Err(AppError::bad_request("Invalid channel"));
	}
	if !GAME_VERSION_RE.is_match(game_version) {
		return Err(AppError::bad_request("Invalid gameVersion"));
	}
	if !LOCALE_RE.is_match(locale) {
		return Err(AppError::bad_request("Invalid locale"));
	}

	let Some(ref ch) = state.clickhouse else {
		return Ok(HttpResponse::Accepted().json(json!({ "ok": true, "recorded": false })));
	};

	let country_code = get_request_country_code(&req, &state.config).unwrap_or_default();
	let row = json!({
		"install_id": install_id.to_lowercase(),
		"app_version": app_version,
		"os": os,
		"arch": arch,
		"state": state_val,
		"channel": channel,
		"game_version": game_version,
		"locale": locale,
		"country_code": country_code,
	});

	match ch.insert_json_each_row("launcher_heartbeats", &[row]).await {
		Ok(()) => Ok(HttpResponse::NoContent().finish()),
		Err(err) => {
			tracing::warn!(error = %err, "Failed to record launcher heartbeat");
			Ok(HttpResponse::ServiceUnavailable().json(json!({ "code": "telemetry_unavailable" })))
		}
	}
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(heartbeat);
}