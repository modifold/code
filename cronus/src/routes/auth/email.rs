use crate::{
	clients::db::{row_i64, row_json, row_opt_str, row_str},
	error::AppError,
	middleware::auth::{sign_access_token, sign_two_factor_token, AuthUser},
	state::AppState,
	utils::{
		profile_badges::get_visible_profile_badge,
		sanitize::contains_emoji_like,
		slug::create_unique_slug,
		two_factor::get_two_factor_row,
	},
};
use actix_web::{get, http::header, post, web, HttpRequest, HttpResponse};
use chrono::Utc;
use rand::Rng;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const EMAIL_CODE_TTL_MS: i64 = 5 * 60 * 1000;
const EMAIL_CODE_MAX_ATTEMPTS: i64 = 5;
const BCRYPT_COST: u32 = 12;

fn normalize_email(email: &str) -> String {
	email.trim().to_lowercase()
}

fn normalize_code(code: &str) -> String {
	code.chars().filter(|c| c.is_ascii_digit()).take(6).collect()
}

fn hash_email_code(email: &str, code: &str, secret: &str) -> String {
	let mut h = Sha256::new();
	h.update(format!("{}:{code}:{secret}", normalize_email(email)).as_bytes());
	hex::encode(h.finalize())
}

fn is_email(value: &str) -> bool {
	let parts: Vec<&str> = value.split('@').collect();
	parts.len() == 2 && !parts[0].is_empty() && parts[1].contains('.') && !value.contains(' ')
}

fn build_email_verification_html(code: &str) -> String {
	let digits: String = code
		.chars()
		.map(|d| format!(
			r#"<td style="width:44px;height:52px;border-radius:12px;background:#f5f5f5;border:1px solid #ececec;text-align:center;font-size:28px;line-height:52px;font-weight:700;color:#000000;font-family:Inter,Arial,sans-serif;">{d}</td>"#
		))
		.collect();

	format!(
		r##"<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Modifold verification code</title></head>
<body style="margin:0;padding:0;background:#f5f7fb;color:#172033;font-family:Inter,Arial,sans-serif;">
	<table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="background:#dfdfdf;padding:32px 12px;">
		<tr><td align="center">
			<table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="max-width:560px;background:#ffffff;border-radius:24px;overflow:hidden;">
				<tr><td style="padding:30px 32px 18px;text-align:center;background:#f5f5f5;">
					<img src="https://cdn.modifold.com/static/email-logo.png" width="48" height="48" alt="Modifold" style="display:block;margin:0 auto;border:0;">
					<h1 style="margin:18px 0 8px;font-size:26px;line-height:32px;color:#000000;">Confirm your email</h1>
					<p style="margin:0;color:#595959;font-size:15px;line-height:22px;">Your code to create a Modifold account</p>
				</td></tr>
				<tr><td style="padding:32px;text-align:center;">
					<p style="margin:0 0 22px;color:#000000;font-size:16px;line-height:24px;">Enter this code in the registration window. It is valid for 5 minutes.</p>
					<table role="presentation" cellspacing="8" cellpadding="0" align="center" style="margin:0 auto 24px;"><tr>{digits}</tr></table>
					<p style="margin:0;color:#595959;font-size:13px;line-height:20px;">If you did not create a Modifold account, you can safely ignore this email.</p>
				</td></tr>
			</table>
			<p style="margin:18px 0 0;color:#595959;font-size:12px;line-height:18px;">Modifold • no-reply@modifold.com</p>
		</td></tr>
	</table>
</body>
</html>"##
	)
}

#[post("/email-login")]
pub async fn email_login(
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let email = normalize_email(body.get("email").and_then(|v| v.as_str()).unwrap_or(""));
	let Some(password) = body.get("password").and_then(|v| v.as_str()) else {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "success": false, "message": "Email and password are required" }),
		));
	};
	if !is_email(&email) {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "success": false, "message": "Email and password are required" }),
		));
	}

	let row = sqlx::query(
		"SELECT id, username, slug, password_hash, sessions_revoked_at FROM users WHERE email_login_key = ? LIMIT 1",
	)
	.bind(&email)
	.fetch_optional(&state.db)
	.await?;

	let Some(user) = row else {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::UNAUTHORIZED,
			json!({ "success": false, "message": "Invalid email or password" }),
		));
	};

	let hash = row_opt_str(&user, "password_hash").unwrap_or_default();
	if hash.is_empty() {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::UNAUTHORIZED,
			json!({ "success": false, "message": "Invalid email or password" }),
		));
	}

	let pw_owned = password.to_string();
	let matches = tokio::task::spawn_blocking(move || bcrypt::verify(pw_owned, &hash))
		.await
		.map_err(AppError::internal)?
		.unwrap_or(false);

	if !matches {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::UNAUTHORIZED,
			json!({ "success": false, "message": "Invalid email or password" }),
		));
	}

	let user_id = row_i64(&user, "id");
	let session_version = row_i64(&user, "sessions_revoked_at");

	if let Some((secret, enabled)) = get_two_factor_row(&state.db, user_id).await {
		if enabled && !secret.is_empty() {
			let tfa_token = sign_two_factor_token(user_id, session_version, secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret))
				.map_err(AppError::internal)?;
			return Ok(HttpResponse::Ok().json(json!({
				"twoFactorRequired": true,
				"twoFactorToken": tfa_token,
				"success": true,
			})));
		}
	}

	let token = sign_access_token(user_id, session_version, secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret))
		.map_err(AppError::internal)?;

	Ok(HttpResponse::Ok().json(json!({
		"token": token,
		"user": {
			"id": user_id,
			"username": row_str(&user, "username"),
			"slug": row_str(&user, "slug"),
		},
		"success": true,
	})))
}

#[post("/email-register/start")]
pub async fn email_register_start(
	req: HttpRequest,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let username = body.get("username").and_then(|v| v.as_str()).unwrap_or("").trim();
	let email = normalize_email(body.get("email").and_then(|v| v.as_str()).unwrap_or(""));
	let password = body.get("password").and_then(|v| v.as_str()).unwrap_or("");
	let hcaptcha_token = body.get("hcaptchaToken").and_then(|v| v.as_str()).unwrap_or("");

	if contains_emoji_like(username) {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "success": false, "code": "name_emoji", "message": "Names cannot contain emoji" }),
		));
	}
	if username.chars().count() < 2 || username.chars().count() > 100 {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "success": false, "message": "Username must be between 2 and 100 characters" }),
		));
	}
	if !is_email(&email) {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "success": false, "message": "Valid email is required" }),
		));
	}
	if password.len() < 8 {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "success": false, "message": "Password must be at least 8 characters long" }),
		));
	}
	if hcaptcha_token.is_empty() {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "success": false, "message": "Captcha is required" }),
		));
	}

	let hcaptcha_secret = secrecy::ExposeSecret::expose_secret(&state.config.hcaptcha_secret);
	if hcaptcha_secret.is_empty() || state.config.hcaptcha_site_key.is_empty() {
		return Err(AppError::internal("hCaptcha is not configured"));
	}

	let mut params = vec![
		("secret", hcaptcha_secret.to_string()),
		("response", hcaptcha_token.to_string()),
		("sitekey", state.config.hcaptcha_site_key.clone()),
	];
	if let Some(ip) = crate::middleware::client_ip::get_request_ip(&req, &state.config) {
		params.push(("remoteip", ip));
	}
	let cap_resp: Value = state
		.http
		.post("https://api.hcaptcha.com/siteverify")
		.form(&params)
		.send()
		.await
		.map_err(AppError::internal)?
		.json()
		.await
		.map_err(AppError::internal)?;

	if cap_resp.get("success").and_then(|v| v.as_bool()) != Some(true) {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "success": false, "message": "Captcha verification failed" }),
		));
	}

	let existing = sqlx::query("SELECT id FROM users WHERE email_login_key = ? LIMIT 1")
		.bind(&email)
		.fetch_optional(&state.db)
		.await?;
	if existing.is_some() {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::CONFLICT,
			json!({ "success": false, "message": "Email is already registered" }),
		));
	}

	let code: u32 = rand::thread_rng().gen_range(100_000..1_000_000);
	let code_str = code.to_string();
	let code_hash = hash_email_code(&email, &code_str, secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret));
	let pw_owned = password.to_string();
	let pw_hash = tokio::task::spawn_blocking(move || bcrypt::hash(pw_owned, BCRYPT_COST))
		.await
		.map_err(AppError::internal)?
		.map_err(AppError::internal)?;

	let now = Utc::now().timestamp_millis();
	let expires_at = now + EMAIL_CODE_TTL_MS;

	sqlx::query("DELETE FROM email_auth_verifications WHERE email = ? OR expires_at < ?")
		.bind(&email)
		.bind(now)
		.execute(&state.db)
		.await?;

	sqlx::query(
		"INSERT INTO email_auth_verifications \
		 (email, username, password_hash, code_hash, expires_at, created_at) \
		 VALUES (?, ?, ?, ?, ?, ?)",
	)
	.bind(&email)
	.bind(username)
	.bind(&pw_hash)
	.bind(&code_hash)
	.bind(expires_at)
	.bind(now)
	.execute(&state.db)
	.await?;

	if let Some(ref mailer) = state.mailer {
		mailer
			.send_mail(
				&email,
				"Your Modifold verification code",
				&build_email_verification_html(&code_str),
				&format!("Your Modifold verification code is {code_str}. It is valid for 5 minutes."),
			)
			.await
			.map_err(AppError::internal)?;
	}

	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"expiresIn": EMAIL_CODE_TTL_MS / 1000,
	})))
}

#[post("/email-register/confirm")]
pub async fn email_register_confirm(
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let email = normalize_email(body.get("email").and_then(|v| v.as_str()).unwrap_or(""));
	let code = normalize_code(body.get("code").and_then(|v| v.as_str()).unwrap_or(""));
	let now = Utc::now().timestamp_millis();

	if !is_email(&email) || code.len() != 6 {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "success": false, "message": "Email and 6-digit code are required" }),
		));
	}

	let ver = sqlx::query(
		"SELECT id, username, password_hash, code_hash, expires_at, attempts \
		 FROM email_auth_verifications WHERE email = ? AND used_at IS NULL \
		 ORDER BY id DESC LIMIT 1",
	)
	.bind(&email)
	.fetch_optional(&state.db)
	.await?;

	let Some(ver) = ver else {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "success": false, "message": "Code is expired" }),
		));
	};

	if row_i64(&ver, "expires_at") < now {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "success": false, "message": "Code is expired" }),
		));
	}
	if row_i64(&ver, "attempts") >= EMAIL_CODE_MAX_ATTEMPTS {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::TOO_MANY_REQUESTS,
			json!({ "success": false, "message": "Too many code attempts" }),
		));
	}

	let ver_id = row_i64(&ver, "id");
	let expected_hash = hash_email_code(&email, &code, secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret));
	if !crate::utils::security::constant_time_eq(&expected_hash, &row_str(&ver, "code_hash")) {
		sqlx::query("UPDATE email_auth_verifications SET attempts = attempts + 1 WHERE id = ?")
			.bind(ver_id)
			.execute(&state.db)
			.await?;
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "success": false, "message": "Invalid code" }),
		));
	}

	let existing = sqlx::query("SELECT id FROM users WHERE email_login_key = ? LIMIT 1")
		.bind(&email)
		.fetch_optional(&state.db)
		.await?;
	if existing.is_some() {
		sqlx::query("UPDATE email_auth_verifications SET used_at = ? WHERE id = ?")
			.bind(now)
			.bind(ver_id)
			.execute(&state.db)
			.await?;
		return Err(AppError::status_json(
			actix_web::http::StatusCode::CONFLICT,
			json!({ "success": false, "message": "Email is already registered" }),
		));
	}

	let username = row_str(&ver, "username");
	if contains_emoji_like(&username) {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "success": false, "code": "name_emoji", "message": "Names cannot contain emoji" }),
		));
	}

	let pw_hash = row_str(&ver, "password_hash");
	let slug = create_unique_slug(&state.db, &username, None).await;
	let res = sqlx::query(
		"INSERT INTO users (username, slug, email, email_login_key, password_hash, email_verified_at, created_at, avatar) \
		 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
	)
	.bind(&username)
	.bind(&slug)
	.bind(&email)
	.bind(&email)
	.bind(&pw_hash)
	.bind(now)
	.bind(now)
	.bind("https://modifold.com/images/user/default_ava.png")
	.execute(&state.db)
	.await?;

	let user_id = res.last_insert_id() as i64;
	sqlx::query("UPDATE email_auth_verifications SET used_at = ? WHERE id = ?")
		.bind(now)
		.bind(ver_id)
		.execute(&state.db)
		.await?;

	let token = sign_access_token(user_id, 0, secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret)).map_err(AppError::internal)?;
	Ok(HttpResponse::Ok().json(json!({
		"token": token,
		"user": { "id": user_id, "username": username, "slug": slug },
		"success": true,
	})))
}

#[get("/user")]
pub async fn get_auth_user(
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let row = sqlx::query(
		"SELECT id, username, slug, avatar, cover, description, created_at, isVerified, \
		 telegram_id, telegram_linked_at, github_id, github_linked_at, \
		 discord_id, discord_linked_at, hytale_sub, hytale_profile_uuid, \
		 hytale_profile_username, hytale_linked_at, isRole, active_profile_badge, social_links \
		 FROM users WHERE id = ?",
	)
	.bind(auth.0.id)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("User not found"))?;

	let uid = row_i64(&row, "id");
	let is_verified = row_i64(&row, "isVerified") == 1;
	let role = row_opt_str(&row, "isRole");
	let active_raw = row_opt_str(&row, "active_profile_badge");
	let active_badge = get_visible_profile_badge(
		&state.db,
		uid,
		is_verified,
		role.as_deref(),
		active_raw.as_deref(),
	)
	.await;
	let social_links = row_json(&row, "social_links").unwrap_or_else(|| json!({}));

	let user_data = json!({
		"id": uid,
		"username": row_str(&row, "username"),
		"slug": row_str(&row, "slug"),
		"avatar": row_opt_str(&row, "avatar"),
		"cover": row_opt_str(&row, "cover"),
		"description": row_opt_str(&row, "description"),
		"created_at": crate::clients::db::row_opt_i64(&row, "created_at"),
		"isVerified": row_i64(&row, "isVerified"),
		"telegram_id": row_opt_str(&row, "telegram_id"),
		"telegram_linked_at": crate::clients::db::row_opt_i64(&row, "telegram_linked_at"),
		"github_id": row_opt_str(&row, "github_id"),
		"github_linked_at": crate::clients::db::row_opt_i64(&row, "github_linked_at"),
		"discord_id": row_opt_str(&row, "discord_id"),
		"discord_linked_at": crate::clients::db::row_opt_i64(&row, "discord_linked_at"),
		"hytale_sub": row_opt_str(&row, "hytale_sub"),
		"hytale_profile_uuid": row_opt_str(&row, "hytale_profile_uuid"),
		"hytale_profile_username": row_opt_str(&row, "hytale_profile_username"),
		"hytale_linked_at": crate::clients::db::row_opt_i64(&row, "hytale_linked_at"),
		"isRole": role,
		"activeProfileBadge": active_badge,
		"social_links": social_links,
	});

	Ok(HttpResponse::Ok().json(json!({ "user": user_data, "success": true })))
}

#[get("/password/status")]
pub async fn get_password_status(
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let row = sqlx::query("SELECT password_hash, email_login_key FROM users WHERE id = ? LIMIT 1")
		.bind(auth.0.id)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("User not found"))?;

	let enabled = row_opt_str(&row, "password_hash").is_some_and(|s| !s.is_empty())
		&& row_opt_str(&row, "email_login_key").is_some_and(|s| !s.is_empty());

	Ok(HttpResponse::Ok().json(json!({ "enabled": enabled })))
}

#[post("/password/change")]
pub async fn change_password(
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let Some(current_pw) = body.get("currentPassword").and_then(|v| v.as_str()) else {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "code": "missing_fields", "message": "Current password and new password are required" }),
		));
	};
	let Some(new_pw) = body.get("newPassword").and_then(|v| v.as_str()) else {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "code": "missing_fields", "message": "Current password and new password are required" }),
		));
	};
	if new_pw.len() < 8 {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "code": "password_too_short", "message": "Password must be at least 8 characters long" }),
		));
	}

	let row = sqlx::query("SELECT password_hash, email_login_key, sessions_revoked_at FROM users WHERE id = ? LIMIT 1")
		.bind(auth.0.id)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| {
			AppError::status_json(
				actix_web::http::StatusCode::NOT_FOUND,
				json!({ "code": "user_not_found", "message": "User not found" }),
			)
		})?;

	let old_hash = row_opt_str(&row, "password_hash").unwrap_or_default();
	let email_key = row_opt_str(&row, "email_login_key").unwrap_or_default();
	if old_hash.is_empty() || email_key.is_empty() {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "code": "password_login_disabled", "message": "Password login is not enabled for this account" }),
		));
	}

	let session_version = row_i64(&row, "sessions_revoked_at");
	if !auth.0.via_api_token && auth.0.session_version != session_version {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::UNAUTHORIZED,
			json!({ "code": "session_expired", "message": "Invalid or expired session" }),
		));
	}

	let cur_owned = current_pw.to_string();
	let new_owned = new_pw.to_string();
	let old_hash_c = old_hash.clone();
	let (cur_ok, same_ok, new_hash) = tokio::task::spawn_blocking(move || -> anyhow::Result<(bool, bool, String)> {
		let cur_ok = bcrypt::verify(&cur_owned, &old_hash_c).unwrap_or(false);
		let same_ok = bcrypt::verify(&new_owned, &old_hash_c).unwrap_or(false);
		let new_hash = bcrypt::hash(&new_owned, BCRYPT_COST)?;
		Ok((cur_ok, same_ok, new_hash))
	})
	.await
	.map_err(AppError::internal)?
	.map_err(AppError::internal)?;

	if !cur_ok {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "code": "current_password_incorrect", "message": "Current password is incorrect" }),
		));
	}
	if same_ok {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "code": "password_unchanged", "message": "New password must be different from the current password" }),
		));
	}

	let next_version = Utc::now().timestamp_millis().max(session_version + 1);
	let upd = sqlx::query(
		"UPDATE users SET password_hash = ?, sessions_revoked_at = ? \
		 WHERE id = ? AND BINARY password_hash = BINARY ? AND COALESCE(sessions_revoked_at, 0) = ?",
	)
	.bind(&new_hash)
	.bind(next_version)
	.bind(auth.0.id)
	.bind(&old_hash)
	.bind(session_version)
	.execute(&state.db)
	.await?;

	if upd.rows_affected() == 0 {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::CONFLICT,
			json!({ "code": "password_changed", "message": "Password was changed. Try again." }),
		));
	}

	let mut resp = HttpResponse::Ok();
	resp.insert_header((header::CACHE_CONTROL, "no-store"));
	if auth.0.via_api_token {
		Ok(resp.json(json!({ "success": true })))
	} else {
		let tok = sign_access_token(auth.0.id, next_version, secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret))
			.map_err(AppError::internal)?;
		Ok(resp.json(json!({ "success": true, "token": tok })))
	}
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(email_login)
		.service(email_register_start)
		.service(email_register_confirm)
		.service(get_auth_user)
		.service(get_password_status)
		.service(change_password);
}