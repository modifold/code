use crate::{
	error::AppError,
	middleware::client_ip::get_request_ip,
	state::AppState,
	utils::{
		downloads::{has_trusted_download_page_origin, is_bot_ua},
		pagination::decode_cursor,
		project_search::PUBLIC_PROJECT_CONDITION,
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
	let viewer = mac.finalize().into_bytes().to_vec();
	let column = if body.click { "clicked_at" } else { "seen_at" };
	let sql = format!(
		"INSERT INTO recommendation_events(project_id,day_utc,viewer,{column})
		SELECT p.id,?,?,UTC_TIMESTAMP() FROM projects p WHERE p.id=? AND {PUBLIC_PROJECT_CONDITION}
		ON DUPLICATE KEY UPDATE {column}=COALESCE({column},UTC_TIMESTAMP())"
	);
	sqlx::query(&sql)
		.bind(day)
		.bind(viewer)
		.bind(id.as_str())
		.execute(&state.db)
		.await?;
	Ok(HttpResponse::NoContent().finish())
}