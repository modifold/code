use crate::{error::AppError, state::AppState};
use actix_web::{get, web, HttpResponse};
use serde_json::json;

#[get("/health")]
pub async fn health(state: web::Data<AppState>) -> HttpResponse {
	HttpResponse::Ok().json(json!({
		"status": "OK",
		"uptime": state.started_at.elapsed().as_secs_f64(),
	}))
}

#[get("/ready")]
pub async fn ready(state: web::Data<AppState>) -> Result<HttpResponse, AppError> {
	let check1 = tokio::time::timeout(
		std::time::Duration::from_millis(1500),
		sqlx::query("SELECT file_sha256 FROM project_versions LIMIT 0").execute(&state.db),
	);
	let check2 = tokio::time::timeout(
		std::time::Duration::from_millis(1500),
		sqlx::query("SELECT sessions_revoked_at FROM users LIMIT 0").execute(&state.db),
	);

	let (r1, r2) = tokio::join!(check1, check2);
	match (r1, r2) {
		(Ok(Ok(_)), Ok(Ok(_))) => Ok(HttpResponse::Ok().json(json!({ "status": "ready" }))),
		(e1, e2) => {
			tracing::warn!(?e1, ?e2, "MySQL readiness check failed");
			Err(AppError::dependency_unavailable())
		}
	}
}