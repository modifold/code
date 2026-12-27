use crate::{
	clients::db::{row_opt_str, row_str},
	error::AppError,
	middleware::auth::{get_session_version, sign_access_token, verify_two_factor_token, AuthUser},
	state::AppState,
	utils::two_factor::{build_totp_uri, generate_totp_secret, get_two_factor_row, verify_totp_code},
};
use actix_web::{get, post, web, HttpResponse};
use chrono::Utc;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[get("/2fa/status")]
pub async fn get_2fa_status(
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let enabled = get_two_factor_row(&state.db, auth.0.id)
		.await
		.map(|(s, e)| e && !s.is_empty())
		.unwrap_or(false);
	Ok(HttpResponse::Ok().json(json!({ "enabled": enabled })))
}

#[post("/2fa/setup")]
pub async fn setup_2fa(
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	if let Some((_s, true)) = get_two_factor_row(&state.db, auth.0.id).await {
		return Err(AppError::bad_request("2FA already enabled"));
	}

	let user = sqlx::query("SELECT username, slug, email FROM users WHERE id = ? LIMIT 1")
		.bind(auth.0.id)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("User not found"))?;

	let label = row_opt_str(&user, "email")
		.filter(|s| !s.is_empty())
		.or_else(|| row_opt_str(&user, "username").filter(|s| !s.is_empty()))
		.unwrap_or_else(|| row_str(&user, "slug"));
	let secret = generate_totp_secret();
	let otpauth = build_totp_uri(&secret, &label);
	let now = Utc::now().timestamp_millis();

	sqlx::query(
		"INSERT INTO user_two_factor (user_id, secret, enabled, created_at, updated_at) \
		 VALUES (?, ?, 0, ?, ?) \
		 ON DUPLICATE KEY UPDATE \
		 secret = IF(enabled = 0, VALUES(secret), secret), \
		 updated_at = IF(enabled = 0, VALUES(updated_at), updated_at), \
		 last_used_at = IF(enabled = 0, NULL, last_used_at)",
	)
	.bind(auth.0.id)
	.bind(&secret)
	.bind(now)
	.bind(now)
	.execute(&state.db)
	.await?;

	Ok(HttpResponse::Ok().json(json!({ "secret": secret, "otpauth": otpauth })))
}

#[post("/2fa/confirm")]
pub async fn confirm_2fa(
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let code: String = body
		.get("code")
		.and_then(|v| v.as_str())
		.unwrap_or("")
		.chars()
		.filter(|c| !c.is_whitespace())
		.collect();
	if code.is_empty() {
		return Err(AppError::bad_request("Code is required"));
	}

	let Some((secret, _)) = get_two_factor_row(&state.db, auth.0.id).await.filter(|(s, _)| !s.is_empty()) else {
		return Err(AppError::bad_request("2FA setup not initialized"));
	};

	if !verify_totp_code(&secret, &code) {
		return Err(AppError::bad_request("Invalid code"));
	}

	let now = Utc::now().timestamp_millis();
	let res = sqlx::query(
		"UPDATE user_two_factor SET enabled = 1, enabled_at = ?, updated_at = ? \
		 WHERE user_id = ? AND BINARY secret = BINARY ?",
	)
	.bind(now)
	.bind(now)
	.bind(auth.0.id)
	.bind(&secret)
	.execute(&state.db)
	.await?;

	if res.rows_affected() == 0 {
		return Err(AppError::conflict("2FA setup has changed"));
	}

	Ok(HttpResponse::Ok().json(json!({ "enabled": true })))
}

#[post("/2fa/disable")]
pub async fn disable_2fa(
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let code: String = body
		.get("code")
		.and_then(|v| v.as_str())
		.unwrap_or("")
		.chars()
		.filter(|c| !c.is_whitespace())
		.collect();
	if code.is_empty() {
		return Err(AppError::bad_request("Code is required"));
	}

	let Some((secret, true)) = get_two_factor_row(&state.db, auth.0.id).await.filter(|(s, _)| !s.is_empty()) else {
		return Err(AppError::bad_request("2FA is not enabled"));
	};

	if !verify_totp_code(&secret, &code) {
		return Err(AppError::bad_request("Invalid code"));
	}

	let now = Utc::now().timestamp_millis();
	let res = sqlx::query(
		"UPDATE user_two_factor SET enabled = 0, secret = NULL, updated_at = ? \
		 WHERE user_id = ? AND enabled = 1 AND BINARY secret = BINARY ?",
	)
	.bind(now)
	.bind(auth.0.id)
	.bind(&secret)
	.execute(&state.db)
	.await?;

	if res.rows_affected() == 0 {
		return Err(AppError::conflict("2FA setup has changed"));
	}

	Ok(HttpResponse::Ok().json(json!({ "enabled": false })))
}

#[post("/2fa/verify-login")]
pub async fn verify_2fa_login(
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let token = body.get("token").and_then(|v| v.as_str()).unwrap_or("");
	let code = body.get("code").and_then(|v| v.as_str()).unwrap_or("");
	if token.is_empty() || code.is_empty() {
		return Err(AppError::bad_request("Token and code are required"));
	}

	let Some((user_id, session_version)) = verify_two_factor_token(token, secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret)) else {
		return Err(AppError::unauthorized("Invalid or expired 2FA token"));
	};

	let current_ver = get_session_version(&state.db, user_id).await?;
	if current_ver != Some(session_version) {
		return Err(AppError::unauthorized("Invalid 2FA token"));
	}

	let Some((secret, true)) = get_two_factor_row(&state.db, user_id).await.filter(|(s, _)| !s.is_empty()) else {
		return Err(AppError::bad_request("2FA is not enabled"));
	};

	if !verify_totp_code(&secret, code) {
		return Err(AppError::bad_request("Invalid code"));
	}

	let mut h = Sha256::new();
	h.update(token.as_bytes());
	let challenge_id = hex::encode(h.finalize());
	let consumed = state
		.redis
		.set_ex(&format!("two_factor_used:{challenge_id}"), b"1", 600, true)
		.await
		.unwrap_or(false);
	if !consumed {
		return Err(AppError::unauthorized("Invalid or expired 2FA token"));
	}

	let auth_token = sign_access_token(user_id, session_version, secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret))
		.map_err(AppError::internal)?;

	Ok(HttpResponse::Ok().json(json!({ "token": auth_token, "success": true })))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(get_2fa_status)
		.service(setup_2fa)
		.service(confirm_2fa)
		.service(disable_2fa)
		.service(verify_2fa_login);
}