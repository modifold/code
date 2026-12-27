use crate::{
	clients::db::{row_bool, row_dt_iso, row_i64, row_str},
	error::AppError,
	middleware::auth::AuthUser,
	state::AppState,
	utils::validation::validate_dto,
};
use actix_web::{delete, get, post, web, HttpResponse};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{Duration, Utc};
use rand::RngCore;
use serde::Deserialize;
use serde_json::{json, Value};
use validator::Validate;

#[derive(Deserialize, Validate)]
pub struct CreateApiTokenBody {
	#[validate(length(min = 1, max = 100, message = "Token name is required"))]
	name: Option<String>,
	duration: Option<String>,
}

fn generate_api_token() -> String {
	let mut bytes = [0u8; 48];
	rand::thread_rng().fill_bytes(&mut bytes);
	format!("mf_{}", URL_SAFE_NO_PAD.encode(bytes))
}

#[get("")]
pub async fn list_tokens(
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let rows = sqlx::query(
		"SELECT id, name, token, expires_at, created_at, last_used_at, revoked \
		 FROM api_tokens WHERE user_id = ? ORDER BY created_at DESC",
	)
	.bind(auth.0.id)
	.fetch_all(&state.db)
	.await?;

	let masked: Vec<Value> = rows
		.iter()
		.map(|r| {
			let tok = row_str(r, "token");
			let prefix: String = tok.chars().take(12).collect();
			let suffix: String = tok
				.chars()
				.rev()
				.take(8)
				.collect::<String>()
				.chars()
				.rev()
				.collect();
			json!({
				"id": row_i64(r, "id"),
				"name": row_str(r, "name"),
				"token": format!("{prefix}...{suffix}"),
				"expires_at": row_dt_iso(r, "expires_at"),
				"created_at": row_dt_iso(r, "created_at"),
				"last_used_at": row_dt_iso(r, "last_used_at"),
				"revoked": row_bool(r, "revoked"),
			})
		})
		.collect();

	Ok(HttpResponse::Ok().json(json!({ "tokens": masked })))
}

#[post("")]
pub async fn create_token(
	auth: AuthUser,
	body: web::Json<CreateApiTokenBody>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let dto = CreateApiTokenBody {
		name: Some(
			body.name
				.as_deref()
				.map(str::trim)
				.unwrap_or("New API token")
				.to_string(),
		),
		duration: body.duration.clone(),
	};
	validate_dto(&dto)?;
	let name = dto.name.as_deref().unwrap_or("New API token");
	let duration = dto.duration.as_deref();

	let now = Utc::now();
	let expires_at = match duration {
		Some("1w") => Some(now + Duration::days(7)),
		Some("1m") => Some(now + Duration::days(30)),
		Some("3m") => Some(now + Duration::days(90)),
		Some("1y") => Some(now + Duration::days(365)),
		Some("forever") | None => None,
		Some(_) => {
			return Ok(HttpResponse::BadRequest()
				.json(json!({ "error": "Invalid duration. Use: 1w, 1m, 3m, 1y, forever" })));
		}
	};

	let token = generate_api_token();
	sqlx::query("INSERT INTO api_tokens (user_id, token, name, expires_at) VALUES (?, ?, ?, ?)")
		.bind(auth.0.id)
		.bind(&token)
		.bind(name)
		.bind(expires_at.map(|d| d.naive_utc()))
		.execute(&state.db)
		.await?;

	Ok(HttpResponse::Created().json(json!({
		"token": token,
		"name": name,
		"expires_at": expires_at.map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
		"message": "Token created successfully. Save it now — it will not be shown again!",
	})))
}

#[delete("/{id}")]
pub async fn delete_token(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let id = path.into_inner();
	let res = sqlx::query("DELETE FROM api_tokens WHERE id = ? AND user_id = ?")
		.bind(&id)
		.bind(auth.0.id)
		.execute(&state.db)
		.await?;

	if res.rows_affected() == 0 {
		return Ok(HttpResponse::NotFound()
			.json(json!({ "error": "Token not found or does not belong to you" })));
	}

	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"message": "API token has been permanently deleted",
	})))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(list_tokens)
		.service(create_token)
		.service(delete_token);
}