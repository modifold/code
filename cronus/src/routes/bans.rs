use crate::{error::AppError, state::AppState};
use actix_web::{get, web, HttpResponse};
use serde_json::json;

#[get("/{id}")]
pub async fn check_ban(
	path: web::Path<String>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let id = path.into_inner();
	let rows = sqlx::query("SELECT id FROM bans WHERE user_id = ? LIMIT 1")
		.bind(&id)
		.fetch_all(&state.db)
		.await?;

	Ok(HttpResponse::Ok().json(json!({ "isBanned": !rows.is_empty() })))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(check_ban);
}