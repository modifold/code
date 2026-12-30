use crate::{
	error::AppError,
	middleware::client_ip::get_request_ip,
	state::AppState,
	utils::{
		downloads::{has_trusted_download_page_origin, is_bot_ua},
		pagination::decode_cursor,
		telemetry::RecommendationEventRow,
	},
};
use actix_web::{get, post, web, HttpRequest, HttpResponse};
use chrono::Utc;
use hmac::{Hmac, Mac};
use secrecy::ExposeSecret;
use serde::Deserialize;
use serde_json::json;
use sha2::Sha256;

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(similar).service(track);
}

#[derive(Deserialize)]
struct SimilarQuery {
	limit: Option<usize>,
}

#[get("/{slug}/similar")]
async fn similar(
	slug: web::Path<String>,
	query: web::Query<SimilarQuery>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let projects = crate::utils::recommendations::get_similar_projects(
		&state,
		&slug,
		query.limit.unwrap_or(10),
	)
	.await?;
	Ok(HttpResponse::Ok()
		.insert_header(("Cache-Control", "public, max-age=300, s-maxage=300"))
		.json(json!({ "projects": projects })))
}

#[derive(Deserialize)]
struct RecommendationEvent {
	ticket: String,
	#[serde(default)]
	click: bool,
}

#[post("/{id}/recommendation")]
async fn track(
	id: web::Path<String>,
	body: web::Json<RecommendationEvent>,
	req: HttpRequest,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	if is_bot_ua(&req) || !has_trusted_download_page_origin(&req, &state.config) {
		return Err(AppError::forbidden("Untrusted event"));
	}
	let secret = state.config.jwt_secret.expose_secret();
	let ticket = decode_cursor(Some(&body.ticket), secret, "impression", "catalog")?
		.ok_or_else(|| AppError::bad_request("Missing ticket"))?;
	let now = Utc::now();
	if ticket.id != *id || ticket.value.as_i64().unwrap_or(0) < now.timestamp() {
		return Err(AppError::bad_request("Invalid event"));
	}
	let Some(ip) = get_request_ip(&req, &state.config) else {
		return Ok(HttpResponse::NoContent().finish());
	};
	let ua = req
		.headers()
		.get("user-agent")
		.and_then(|h| h.to_str().ok())
		.unwrap_or("");
	let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).map_err(AppError::internal)?;
	let day = now.date_naive();
	mac.update(format!("rec:{day}:{}:{ip}:{ua}", id.as_str()).as_bytes());
	let digest = mac.finalize().into_bytes();
	let viewer = u64::from_be_bytes(digest[..8].try_into().unwrap());
	state.telemetry.record_recommendation_event(RecommendationEventRow {
		day_utc: day.format("%Y-%m-%d").to_string(),
		project_id: id.into_inner(),
		viewer,
		seen: if body.click { 0 } else { 1 },
		clicked: if body.click { 1 } else { 0 },
	});
	Ok(HttpResponse::NoContent().finish())
}