use crate::{
	clients::db::{row_i64, row_opt_str, row_str},
	error::AppError,
	state::AppState,
	utils::password_recovery_mail::build_password_recovery_mail,
};
use actix_web::{http::header, post, web, HttpResponse};
use chrono::Utc;
use rand::RngCore;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const TTL_MS: i64 = 30 * 60 * 1000;
const BCRYPT_COST: u32 = 12;

fn token_hash(token: &str) -> String {
	let mut h = Sha256::new();
	h.update(token.as_bytes());
	hex::encode(h.finalize())
}

fn valid_token(token: &str) -> bool {
	token.len() == 64 && token.chars().all(|c| c.is_ascii_hexdigit())
}

fn is_recovery_email(email: &str) -> bool {
	if email.len() > 254 || email.contains(' ') {
		return false;
	}
	let parts: Vec<&str> = email.split('@').collect();
	parts.len() == 2 && !parts[0].is_empty() && parts[1].contains('.')
}

#[post("/request")]
pub async fn request_recovery(
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let email = body
		.get("email")
		.and_then(|v| v.as_str())
		.unwrap_or("")
		.trim()
		.to_lowercase();

	if !is_recovery_email(&email) {
		return Ok(HttpResponse::BadRequest()
			.insert_header((header::CACHE_CONTROL, "no-store"))
			.json(json!({ "success": false, "code": "invalid_email" })));
	}

	let mut tx = state.db.begin().await?;
	let user = sqlx::query(
		"SELECT id, password_hash FROM users WHERE email_login_key = ? AND password_hash IS NOT NULL LIMIT 1 FOR UPDATE",
	)
	.bind(&email)
	.fetch_optional(&mut *tx)
	.await?;

	let mut mail_to_send = None;
	let mut hash_to_delete = None;

	if let Some(u) = user {
		let uid = row_i64(&u, "id");
		let pw_hash = row_opt_str(&u, "password_hash").unwrap_or_default();
		if !pw_hash.is_empty() {
			let prev = sqlx::query("SELECT created_at FROM password_recoveries WHERE user_id = ?")
				.bind(uid)
				.fetch_optional(&mut *tx)
				.await?;
			let now = Utc::now().timestamp_millis();
			let can_send = prev
				.map(|p| now - row_i64(&p, "created_at") >= 60_000)
				.unwrap_or(true);
			if can_send {
				let mut bytes = [0u8; 32];
				rand::thread_rng().fill_bytes(&mut bytes);
				let raw_token = hex::encode(bytes);
				let hash = token_hash(&raw_token);
				let base = if state.config.frontend_base_raw.is_empty() {
					"https://modifold.com"
				} else {
					state.config.frontend_base_raw.split(',').next().unwrap_or("https://modifold.com").trim().trim_end_matches('/')
				};
				let mail = build_password_recovery_mail(&format!("{base}/auth/recovery#token={raw_token}"));
				sqlx::query(
					"INSERT INTO password_recoveries \
					 (user_id, token_hash, password_hash, email, created_at, expires_at) \
					 VALUES (?, ?, ?, ?, ?, ?) \
					 ON DUPLICATE KEY UPDATE \
					 token_hash = VALUES(token_hash), password_hash = VALUES(password_hash), \
					 email = VALUES(email), created_at = VALUES(created_at), expires_at = VALUES(expires_at)",
				)
				.bind(uid)
				.bind(&hash)
				.bind(&pw_hash)
				.bind(&email)
				.bind(now)
				.bind(now + TTL_MS)
				.execute(&mut *tx)
				.await?;

				mail_to_send = Some(mail);
				hash_to_delete = Some(hash);
			}
		}
	}

	tx.commit().await?;

	if let (Some(mail), Some(hash)) = (mail_to_send, hash_to_delete) {
		if let Some(ref mailer) = state.mailer {
			if mailer
				.send_mail(&email, &mail.subject, &mail.html, &mail.text)
				.await
				.is_err()
			{
				let _ = sqlx::query("DELETE FROM password_recoveries WHERE token_hash = ?")
					.bind(&hash)
					.execute(&state.db)
					.await;
				tracing::error!("Password recovery email delivery failed");
			}
		}
	}

	Ok(HttpResponse::Ok()
		.insert_header((header::CACHE_CONTROL, "no-store"))
		.json(json!({ "success": true })))
}

#[post("/validate")]
pub async fn validate_recovery(
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let token = body.get("token").and_then(|v| v.as_str()).unwrap_or("");
	if !valid_token(token) {
		return Ok(HttpResponse::BadRequest()
			.insert_header((header::CACHE_CONTROL, "no-store"))
			.json(json!({ "success": false, "code": "invalid_link" })));
	}

	let now = Utc::now().timestamp_millis();
	let rows = sqlx::query(
		"SELECT r.user_id FROM password_recoveries r \
		 JOIN users u ON u.id = r.user_id \
		 WHERE r.token_hash = ? AND r.expires_at > ? \
		 AND BINARY r.password_hash = BINARY u.password_hash \
		 AND BINARY r.email = BINARY u.email_login_key",
	)
	.bind(token_hash(token))
	.bind(now)
	.fetch_all(&state.db)
	.await?;

	if rows.is_empty() {
		Ok(HttpResponse::BadRequest()
			.insert_header((header::CACHE_CONTROL, "no-store"))
			.json(json!({ "success": false, "code": "invalid_link" })))
	} else {
		Ok(HttpResponse::Ok()
			.insert_header((header::CACHE_CONTROL, "no-store"))
			.json(json!({ "success": true })))
	}
}

#[post("/confirm")]
pub async fn confirm_recovery(
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let token = body.get("token").and_then(|v| v.as_str()).unwrap_or("");
	let password = body.get("password").and_then(|v| v.as_str()).unwrap_or("");
	let confirm = body.get("confirmPassword").and_then(|v| v.as_str()).unwrap_or("");

	if !valid_token(token) {
		return Ok(HttpResponse::BadRequest()
			.insert_header((header::CACHE_CONTROL, "no-store"))
			.json(json!({ "success": false, "code": "invalid_link" })));
	}
	if password.len() < 8 {
		return Ok(HttpResponse::BadRequest()
			.insert_header((header::CACHE_CONTROL, "no-store"))
			.json(json!({ "success": false, "code": "invalid_password" })));
	}
	if password.len() > 72 {
		return Ok(HttpResponse::BadRequest()
			.insert_header((header::CACHE_CONTROL, "no-store"))
			.json(json!({ "success": false, "code": "password_too_long" })));
	}
	if password != confirm {
		return Ok(HttpResponse::BadRequest()
			.insert_header((header::CACHE_CONTROL, "no-store"))
			.json(json!({ "success": false, "code": "password_mismatch" })));
	}

	let hash = token_hash(token);
	let now = Utc::now().timestamp_millis();
	let row = sqlx::query("SELECT user_id FROM password_recoveries WHERE token_hash = ? AND expires_at > ?")
		.bind(&hash)
		.bind(now)
		.fetch_optional(&state.db)
		.await?;

	let Some(r) = row else {
		return Ok(HttpResponse::BadRequest()
			.insert_header((header::CACHE_CONTROL, "no-store"))
			.json(json!({ "success": false, "code": "invalid_link" })));
	};
	let uid = row_i64(&r, "user_id");

	let pw_owned = password.to_string();
	let new_hash = tokio::task::spawn_blocking(move || bcrypt::hash(pw_owned, BCRYPT_COST))
		.await
		.map_err(AppError::internal)?
		.map_err(AppError::internal)?;

	let mut tx = state.db.begin().await?;
	let user = sqlx::query("SELECT id, email_login_key, password_hash FROM users WHERE id = ? FOR UPDATE")
		.bind(uid)
		.fetch_optional(&mut *tx)
		.await?;
	let link = sqlx::query(
		"SELECT * FROM password_recoveries WHERE user_id = ? AND token_hash = ? AND expires_at > ? FOR UPDATE",
	)
	.bind(uid)
	.bind(&hash)
	.bind(now)
	.fetch_optional(&mut *tx)
	.await?;

	let (Some(u), Some(l)) = (user, link) else {
		return Ok(HttpResponse::BadRequest()
			.insert_header((header::CACHE_CONTROL, "no-store"))
			.json(json!({ "success": false, "code": "invalid_link" })));
	};

	let u_pw = row_opt_str(&u, "password_hash").unwrap_or_default();
	let u_email = row_opt_str(&u, "email_login_key").unwrap_or_default();
	let l_pw = row_opt_str(&l, "password_hash").unwrap_or_default();
	let l_email = row_opt_str(&l, "email").unwrap_or_default();

	if u_pw.is_empty() || u_pw != l_pw || u_email != l_email {
		return Ok(HttpResponse::BadRequest()
			.insert_header((header::CACHE_CONTROL, "no-store"))
			.json(json!({ "success": false, "code": "invalid_link" })));
	}

	sqlx::query(
		"UPDATE users SET password_hash = ?, sessions_revoked_at = GREATEST(\
			COALESCE(sessions_revoked_at, 0) + 1, CAST(UNIX_TIMESTAMP(CURRENT_TIMESTAMP(3)) * 1000 AS UNSIGNED)\
		 ) WHERE id = ?",
	)
	.bind(&new_hash)
	.bind(uid)
	.execute(&mut *tx)
	.await?;

	sqlx::query("UPDATE password_recoveries SET token_hash = NULL WHERE user_id = ?")
		.bind(uid)
		.execute(&mut *tx)
		.await?;

	tx.commit().await?;
	Ok(HttpResponse::Ok()
		.insert_header((header::CACHE_CONTROL, "no-store"))
		.json(json!({ "success": true, "email": row_str(&l, "email") })))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(
		web::scope("/password/recovery")
			.service(request_recovery)
			.service(validate_recovery)
			.service(confirm_recovery),
	);
}