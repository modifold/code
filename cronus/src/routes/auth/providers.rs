use crate::{
	clients::db::{row_i64, row_opt_i64, row_opt_str, row_str},
	config::Config,
	error::AppError,
	middleware::auth::{get_session_version, sign_access_token, sign_two_factor_token, AuthUser},
	state::AppState,
	utils::{
		achievements::{award_achievement_to_user, codes},
		oauth::{
			consume_oauth_state, consume_telegram_data, create_oauth_state, exchange_hytale_code,
			get_hytale_redirect_uri, import_social_avatar,
		},
		sanitize::sanitize_display_name,
		slug::create_unique_slug,
		two_factor::get_two_factor_row,
	},
};
use actix_web::{delete, get, http::header, post, web, HttpRequest, HttpResponse, HttpResponseBuilder};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

const DEFAULT_AVATAR_URL: &str = "https://modifold.com/images/user/default_ava.png";

fn provider_columns(provider: &str) -> Option<(&'static str, &'static str)> {
	match provider {
		"discord" => Some(("discord_id", "discord_linked_at")),
		"github" => Some(("github_id", "github_linked_at")),
		"telegram" => Some(("telegram_id", "telegram_linked_at")),
		"hytale" => Some(("hytale_sub", "hytale_linked_at")),
		_ => None,
	}
}

fn public_api_base(config: &Config) -> String {
	if config.api_base.is_empty() {
		"https://api.modifold.com".to_string()
	} else {
		config.api_base.trim_end_matches('/').to_string()
	}
}

fn frontend_base(config: &Config) -> String {
	if config.frontend_base_raw.is_empty() {
		"https://modifold.com".to_string()
	} else {
		config
			.frontend_base_raw
			.split(',')
			.next()
			.unwrap_or("https://modifold.com")
			.trim()
			.trim_end_matches('/')
			.to_string()
	}
}

fn provider_redirect_uri(config: &Config, provider: &str) -> String {
	format!("{}/auth/{provider}-callback", public_api_base(config))
}

fn normalize_return_path(next_path: Option<&str>) -> String {
	let Some(p) = next_path else {
		return "/".to_string();
	};
	if !p.starts_with('/')
		|| p.starts_with("//")
		|| p.contains('\\')
		|| p.chars().any(|c| (c as u32) <= 0x20 || (c as u32) == 0x7f)
	{
		"/".to_string()
	} else {
		p.to_string()
	}
}

fn redirect_to_frontend_auth(config: &Config, params: &[(&str, &str)]) -> HttpResponse {
	let hash: String = url::form_urlencoded::Serializer::new(String::new())
		.extend_pairs(params)
		.finish();
	let loc = format!("{}/auth/callback#{hash}", frontend_base(config));
	HttpResponse::Found()
		.insert_header((header::LOCATION, loc))
		.insert_header((header::CACHE_CONTROL, "no-store, private"))
		.insert_header((header::PRAGMA, "no-cache"))
		.insert_header(("Referrer-Policy", "no-referrer"))
		.finish()
}

fn build_provider_payload(row: &sqlx::mysql::MySqlRow) -> Value {
	let has_password = row_opt_str(row, "email_login_key").is_some_and(|s| !s.is_empty())
		&& row_opt_str(row, "password_hash").is_some_and(|s| !s.is_empty());

	let mut connected_count = if has_password { 1 } else { 0 };
	let mut entries = Vec::new();
	for (name, (id_col, linked_col)) in [
		("discord", ("discord_id", "discord_linked_at")),
		("github", ("github_id", "github_linked_at")),
		("telegram", ("telegram_id", "telegram_linked_at")),
		("hytale", ("hytale_sub", "hytale_linked_at")),
	] {
		let conn = row_opt_str(row, id_col).is_some_and(|s| !s.is_empty());
		if conn {
			connected_count += 1;
		}
		entries.push((name, conn, row_opt_i64(row, linked_col)));
	}

	let mut providers = serde_json::Map::new();
	for (name, conn, linked_at) in entries {
		let mut obj = serde_json::Map::new();
		obj.insert("connected".to_string(), json!(conn));
		obj.insert(
			"connected_at".to_string(),
			if conn { json!(linked_at) } else { Value::Null },
		);
		obj.insert("can_disconnect".to_string(), json!(conn && connected_count > 1));
		if name == "hytale" {
			obj.insert(
				"account_name".to_string(),
				json!(row_opt_str(row, "hytale_profile_username")),
			);
		}
		providers.insert(name.to_string(), Value::Object(obj));
	}

	json!({
		"providers": providers,
		"login_method_count": connected_count,
		"password_enabled": has_password,
	})
}

async fn start_provider_auth(
	req: &HttpRequest,
	resp: &mut HttpResponseBuilder,
	state: &AppState,
	provider: &str,
	next: String,
	user_session: Option<(i64, i64)>,
) -> Result<String, AppError> {
	if provider == "hytale" {
		if state.config.hytale_client_id.is_empty() || secrecy::ExposeSecret::expose_secret(&state.config.hytale_client_secret).is_empty() {
			return Err(AppError::internal("Hytale OAuth is not configured"));
		}
		let (st, cc) = create_oauth_state(
			req,
			resp,
			&state.redis,
			&state.config,
			"hytale",
			Some(next),
			user_session,
			true,
		)
		.await?;
		let params = url::form_urlencoded::Serializer::new(String::new())
			.append_pair("response_type", "code")
			.append_pair("client_id", &state.config.hytale_client_id)
			.append_pair("redirect_uri", &get_hytale_redirect_uri(&state.config))
			.append_pair("scope", "openid hytale:profile")
			.append_pair("state", &st)
			.append_pair("code_challenge", cc.as_deref().unwrap_or(""))
			.append_pair("code_challenge_method", "S256")
			.finish();
		return Ok(format!("https://connect.accounts.hytale.com/oauth2/auth?{params}"));
	}

	let (st, cc) = create_oauth_state(
		req,
		resp,
		&state.redis,
		&state.config,
		provider,
		Some(next),
		user_session,
		provider == "github",
	)
	.await?;

	if provider == "telegram" {
		let bot_id = secrecy::ExposeSecret::expose_secret(&state.config.telegram_bot_token)
			.split(':')
			.next()
			.unwrap_or("")
			.to_string();
		if bot_id.is_empty() {
			return Err(AppError::internal("Telegram OAuth is not configured"));
		}
		let cb_url = format!("{}?state={}", provider_redirect_uri(&state.config, "telegram"), st);
		let params = url::form_urlencoded::Serializer::new(String::new())
			.append_pair("bot_id", &bot_id)
			.append_pair("origin", &frontend_base(&state.config))
			.append_pair("return_to", &cb_url)
			.finish();
		return Ok(format!("https://oauth.telegram.org/auth?{params}"));
	}

	let is_github = provider == "github";
	let client_id = if is_github {
		&state.config.github_client_id
	} else {
		&state.config.discord_client_id
	};
	if client_id.is_empty() {
		return Err(AppError::internal("OAuth provider is not configured"));
	}

	let mut ser = url::form_urlencoded::Serializer::new(String::new());
	ser.append_pair("client_id", client_id)
		.append_pair("redirect_uri", &provider_redirect_uri(&state.config, provider))
		.append_pair("response_type", "code")
		.append_pair("scope", if is_github { "user:email" } else { "identify email" })
		.append_pair("state", &st);
	if let Some(ref challenge) = cc {
		ser.append_pair("code_challenge", challenge)
			.append_pair("code_challenge_method", "S256");
	}
	let base = if is_github {
		"https://github.com/login/oauth/authorize"
	} else {
		"https://discord.com/api/oauth2/authorize"
	};
	Ok(format!("{base}?{}", ser.finish()))
}

async fn persist_avatar_best_effort(state: &AppState, user_id: i64, provider: &str, url: Option<&str>) {
	let Some(u) = url.filter(|s| !s.is_empty()) else {
		return;
	};
	if let Ok(cdn_url) = import_social_avatar(&state.http, &state.storage, user_id, provider, u).await {
		let _ = sqlx::query("UPDATE users SET avatar = ? WHERE id = ?")
			.bind(&cdn_url)
			.bind(user_id)
			.execute(&state.db)
			.await;
	}
}

async fn issue_login_redirect(state: &AppState, user_id: i64, next_path: &str) -> HttpResponse {
	let sv = get_session_version(&state.db, user_id).await.ok().flatten().unwrap_or(0);
	if let Some((secret, true)) = get_two_factor_row(&state.db, user_id).await {
		if !secret.is_empty() {
			if let Ok(tfa) = sign_two_factor_token(user_id, sv, secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret)) {
				return redirect_to_frontend_auth(
					&state.config,
					&[("twofactor", "1"), ("twofactor_token", &tfa), ("next", next_path)],
				);
			}
		}
	}
	match sign_access_token(user_id, sv, secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret)) {
		Ok(tok) => redirect_to_frontend_auth(&state.config, &[("token", &tok), ("next", next_path)]),
		Err(_) => redirect_to_frontend_auth(&state.config, &[("error", "Token error"), ("next", next_path)]),
	}
}

async fn issue_login_json(
	state: &AppState,
	user_id: i64,
	username: &str,
	slug: &str,
) -> Result<HttpResponse, AppError> {
	let sv = get_session_version(&state.db, user_id).await.ok().flatten().unwrap_or(0);
	if let Some((secret, true)) = get_two_factor_row(&state.db, user_id).await {
		if !secret.is_empty() {
			let tfa = sign_two_factor_token(user_id, sv, secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret))
				.map_err(AppError::internal)?;
			return Ok(HttpResponse::Ok().json(json!({
				"twoFactorRequired": true,
				"twoFactorToken": tfa,
				"success": true,
			})));
		}
	}
	let token = sign_access_token(user_id, sv, secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret)).map_err(AppError::internal)?;
	Ok(HttpResponse::Ok().json(json!({
		"token": token,
		"user": { "id": user_id, "username": username, "slug": slug },
		"success": true,
	})))
}

async fn link_provider_to_user(
	state: &AppState,
	provider: &str,
	external_id: &str,
	user_id: i64,
) -> Result<(), &'static str> {
	let Some((id_col, linked_col)) = provider_columns(provider) else {
		return Err("invalid_provider");
	};
	let existing = sqlx::query(&format!("SELECT id FROM users WHERE {id_col} = ? AND id <> ? LIMIT 1"))
		.bind(external_id)
		.bind(user_id)
		.fetch_optional(&state.db)
		.await
		.map_err(|_| "db_error")?;
	if existing.is_some() {
		return Err("provider_in_use");
	}
	let res = sqlx::query(&format!("UPDATE users SET {id_col} = ?, {linked_col} = ? WHERE id = ?"))
		.bind(external_id)
		.bind(Utc::now().timestamp_millis())
		.bind(user_id)
		.execute(&state.db)
		.await
		.map_err(|_| "db_error")?;
	if res.rows_affected() > 0 {
		Ok(())
	} else {
		Err("user_not_found")
	}
}

#[derive(Deserialize)]
pub struct StartQuery {
	pub next: Option<String>,
}

#[get("/{provider}-start")]
pub async fn provider_start(
	path: web::Path<String>,
	query: web::Query<StartQuery>,
	req: HttpRequest,
	state: web::Data<AppState>,
) -> HttpResponse {
	let provider = path.into_inner();
	if provider_columns(&provider).is_none() {
		return HttpResponse::NotFound().json(json!({ "message": "Unknown provider" }));
	}
	let next_path = normalize_return_path(query.next.as_deref());
	let mut builder = HttpResponse::Found();
	match start_provider_auth(&req, &mut builder, &state, &provider, next_path.clone(), None).await {
		Ok(url) => builder.insert_header((header::LOCATION, url)).finish(),
		Err(_) => redirect_to_frontend_auth(
			&state.config,
			&[("error", "Error starting authorization"), ("next", &next_path)],
		),
	}
}

#[post("/hytale-link/start")]
pub async fn hytale_link_start(
	req: HttpRequest,
	auth: AuthUser,
	body: Option<web::Json<Value>>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	if auth.0.via_api_token {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::FORBIDDEN,
			json!({ "success": false, "code": "session_required", "message": "A signed-in browser session is required" }),
		));
	}
	let next_path = normalize_return_path(
		body.as_ref().and_then(|b| b.get("next")).and_then(|v| v.as_str()),
	);
	let mut builder = HttpResponse::Ok();
	let url = start_provider_auth(
		&req,
		&mut builder,
		&state,
		"hytale",
		next_path,
		Some((auth.0.id, auth.0.session_version)),
	)
	.await?;
	Ok(builder.json(json!({ "success": true, "url": url })))
}

#[post("/providers/{provider}/link/start")]
pub async fn provider_link_start(
	path: web::Path<String>,
	req: HttpRequest,
	auth: AuthUser,
	body: Option<web::Json<Value>>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let provider = path.into_inner().to_lowercase();
	let Some((id_col, _)) = provider_columns(&provider) else {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "success": false, "code": "invalid_provider", "message": "Unknown authentication provider" }),
		));
	};
	if auth.0.via_api_token {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::FORBIDDEN,
			json!({ "success": false, "code": "session_required", "message": "A signed-in browser session is required" }),
		));
	}

	let user = sqlx::query(&format!("SELECT id, {id_col} FROM users WHERE id = ? LIMIT 1"))
		.bind(auth.0.id)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| {
			AppError::status_json(
				actix_web::http::StatusCode::NOT_FOUND,
				json!({ "success": false, "code": "user_not_found", "message": "User not found" }),
			)
		})?;

	if row_opt_str(&user, id_col).is_some_and(|s| !s.is_empty()) {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::CONFLICT,
			json!({ "success": false, "code": "provider_already_connected", "message": "This provider is already connected" }),
		));
	}

	let next_path = normalize_return_path(
		body.as_ref()
			.and_then(|b| b.get("next"))
			.and_then(|v| v.as_str())
			.or(Some("/settings/account-security")),
	);
	let mut builder = HttpResponse::Ok();
	let url = start_provider_auth(
		&req,
		&mut builder,
		&state,
		&provider,
		next_path,
		Some((auth.0.id, auth.0.session_version)),
	)
	.await?;
	Ok(builder.json(json!({ "success": true, "url": url })))
}

#[get("/hytale-callback")]
pub async fn hytale_callback(
	req: HttpRequest,
	query: web::Query<HashMap<String, String>>,
	state: web::Data<AppState>,
) -> HttpResponse {
	let mut builder = HttpResponse::Found();
	let oauth_state = match query.get("state") {
		Some(s) => consume_oauth_state(&req, &mut builder, &state.db, &state.redis, &state.config, "hytale", s).await,
		None => None,
	};
	let next_path = normalize_return_path(oauth_state.as_ref().and_then(|s| s.next.as_deref()));

	if let Some(err) = query.get("error") {
		let msg = query.get("error_description").unwrap_or(err);
		return redirect_to_frontend_auth(&state.config, &[("error", msg), ("next", &next_path)]);
	}
	let (Some(code), Some(st)) = (query.get("code"), oauth_state) else {
		return redirect_to_frontend_auth(
			&state.config,
			&[("error", "Hytale authorization state is missing or expired"), ("next", &next_path)],
		);
	};
	let Some(verifier) = st.code_verifier.as_deref() else {
		return redirect_to_frontend_auth(
			&state.config,
			&[("error", "Hytale authorization state is missing or expired"), ("next", &next_path)],
		);
	};

	let Ok((sub, uuid, uname)) = exchange_hytale_code(&state.http, &state.config, code, verifier).await else {
		return redirect_to_frontend_auth(
			&state.config,
			&[("error", "Error processing Hytale callback"), ("next", &next_path)],
		);
	};
	let linked_at = Utc::now().timestamp_millis();

	if st.mode == "link" {
		let Some(uid) = st.user_id else {
			return redirect_to_frontend_auth(&state.config, &[("error", "Unable to link Hytale account"), ("next", &next_path)]);
		};
		let existing = sqlx::query("SELECT id FROM users WHERE hytale_sub = ? AND id <> ? LIMIT 1")
			.bind(&sub)
			.bind(uid)
			.fetch_optional(&state.db)
			.await
			.ok()
			.flatten();
		if existing.is_some() {
			return redirect_to_frontend_auth(
				&state.config,
				&[("error", "This Hytale account is already linked to another Modifold account"), ("next", &next_path)],
			);
		}
		let _ = sqlx::query(
			"UPDATE users SET hytale_sub = ?, hytale_profile_uuid = ?, hytale_profile_username = ?, hytale_linked_at = ? WHERE id = ?",
		)
		.bind(&sub)
		.bind(&uuid)
		.bind(&uname)
		.bind(linked_at)
		.bind(uid)
		.execute(&state.db)
		.await;
		let _ = award_achievement_to_user(&state.db, uid, codes::HYTALE_LINKED, Some("hytale"), Some(&uuid), None, Some("Linked Hytale account")).await;
		return redirect_to_frontend_auth(&state.config, &[("provider_linked", "hytale"), ("next", &next_path)]);
	}

	let existing = sqlx::query("SELECT id FROM users WHERE hytale_sub = ? LIMIT 1")
		.bind(&sub)
		.fetch_optional(&state.db)
		.await
		.ok()
		.flatten();
	let uid = if let Some(u) = existing {
		let id = row_i64(&u, "id");
		let _ = sqlx::query(
			"UPDATE users SET hytale_profile_uuid = ?, hytale_profile_username = ?, hytale_linked_at = COALESCE(hytale_linked_at, ?) WHERE id = ?",
		)
		.bind(&uuid)
		.bind(&uname)
		.bind(linked_at)
		.bind(id)
		.execute(&state.db)
		.await;
		id
	} else {
		let display_name = sanitize_display_name(&uname, "Hytale Player");
		let slug = create_unique_slug(&state.db, &display_name, None).await;
		let Ok(res) = sqlx::query(
			"INSERT INTO users (username, slug, hytale_sub, hytale_profile_uuid, hytale_profile_username, hytale_linked_at, created_at, avatar) \
			 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
		)
		.bind(&display_name)
		.bind(&slug)
		.bind(&sub)
		.bind(&uuid)
		.bind(&uname)
		.bind(linked_at)
		.bind(linked_at)
		.bind(DEFAULT_AVATAR_URL)
		.execute(&state.db)
		.await
		else {
			return redirect_to_frontend_auth(&state.config, &[("error", "Error processing Hytale callback"), ("next", &next_path)]);
		};
		res.last_insert_id() as i64
	};

	let _ = award_achievement_to_user(&state.db, uid, codes::HYTALE_LINKED, Some("hytale"), Some(&uuid), None, Some("Linked Hytale account")).await;
	issue_login_redirect(&state, uid, &next_path).await
}

async fn exchange_discord_user(state: &AppState, code: &str) -> Result<(String, String, Option<String>, Option<String>), AppError> {
	let tok_resp: Value = state
		.http
		.post("https://discord.com/api/oauth2/token")
		.form(&[
			("client_id", state.config.discord_client_id.as_str()),
			("client_secret", secrecy::ExposeSecret::expose_secret(&state.config.discord_client_secret)),
			("grant_type", "authorization_code"),
			("code", code),
			("redirect_uri", &provider_redirect_uri(&state.config, "discord")),
		])
		.send()
		.await
		.map_err(AppError::internal)?
		.json()
		.await
		.map_err(AppError::internal)?;

	let access_token = tok_resp
		.get("access_token")
		.and_then(|v| v.as_str())
		.ok_or_else(|| AppError::unauthorized("Unable to obtain Discord access token"))?;

	let user: Value = state
		.http
		.get("https://discord.com/api/users/@me")
		.bearer_auth(access_token)
		.send()
		.await
		.map_err(AppError::internal)?
		.json()
		.await
		.map_err(AppError::internal)?;

	let id = user.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
	let uname = user.get("username").and_then(|v| v.as_str()).unwrap_or("User").to_string();
	let disc = user.get("discriminator").and_then(|v| v.as_str()).unwrap_or("0");
	let display = if disc == "0" { uname } else { format!("{uname}#{disc}") };
	let avatar_hash = user.get("avatar").and_then(|v| v.as_str());
	let avatar_url = avatar_hash.map(|h| format!("https://cdn.discordapp.com/avatars/{id}/{h}.png"));
	let email = user.get("email").and_then(|v| v.as_str()).map(str::to_string);
	Ok((id, display, avatar_url, email))
}

#[post("/discord-login")]
pub async fn discord_login(
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let code = body.get("code").and_then(|v| v.as_str()).unwrap_or("");
	let (discord_id, raw_name, avatar_url, email) = exchange_discord_user(&state, code).await?;

	if let Some(u) = sqlx::query("SELECT id, username, slug FROM users WHERE discord_id = ? LIMIT 1")
		.bind(&discord_id)
		.fetch_optional(&state.db)
		.await?
	{
		let uid = row_i64(&u, "id");
		let _ = sqlx::query("UPDATE users SET discord_linked_at = COALESCE(discord_linked_at, ?) WHERE id = ?")
			.bind(Utc::now().timestamp_millis())
			.bind(uid)
			.execute(&state.db)
			.await;
		return issue_login_json(&state, uid, &row_str(&u, "username"), &row_str(&u, "slug")).await;
	}

	let display = sanitize_display_name(&raw_name, "User");
	let slug = create_unique_slug(&state.db, &display, None).await;
	let now = Utc::now().timestamp_millis();
	let res = sqlx::query(
		"INSERT INTO users (username, slug, discord_id, discord_linked_at, email, created_at, avatar) VALUES (?, ?, ?, ?, ?, ?, ?)",
	)
	.bind(&display)
	.bind(&slug)
	.bind(&discord_id)
	.bind(now)
	.bind(&email)
	.bind(now)
	.bind(DEFAULT_AVATAR_URL)
	.execute(&state.db)
	.await?;
	let uid = res.last_insert_id() as i64;
	persist_avatar_best_effort(&state, uid, "discord", avatar_url.as_deref()).await;
	issue_login_json(&state, uid, &display, &slug).await
}

#[get("/discord-callback")]
pub async fn discord_callback(
	req: HttpRequest,
	query: web::Query<HashMap<String, String>>,
	state: web::Data<AppState>,
) -> HttpResponse {
	let mut builder = HttpResponse::Found();
	let oauth_state = match query.get("state") {
		Some(s) => consume_oauth_state(&req, &mut builder, &state.db, &state.redis, &state.config, "discord", s).await,
		None => None,
	};
	let next_path = oauth_state.as_ref().and_then(|s| s.next.clone()).unwrap_or_else(|| "/".to_string());
	let Some(st) = oauth_state else {
		return redirect_to_frontend_auth(&state.config, &[("error", "Discord authorization state is missing or expired"), ("next", &next_path)]);
	};
	let Some(code) = query.get("code").filter(|c| !c.is_empty()) else {
		return redirect_to_frontend_auth(&state.config, &[("error", "No code provided"), ("next", &next_path)]);
	};
	let Ok((discord_id, raw_name, avatar_url, email)) = exchange_discord_user(&state, code).await else {
		return redirect_to_frontend_auth(&state.config, &[("error", "Unable to obtain Discord access token"), ("next", &next_path)]);
	};

	if st.mode == "link" {
		return match link_provider_to_user(&state, "discord", &discord_id, st.user_id.unwrap_or(0)).await {
			Ok(()) => redirect_to_frontend_auth(&state.config, &[("provider_linked", "discord"), ("next", &next_path)]),
			Err("provider_in_use") => redirect_to_frontend_auth(&state.config, &[("error", "This Discord account is already linked to another Modifold account"), ("next", &next_path)]),
			Err(_) => redirect_to_frontend_auth(&state.config, &[("error", "Unable to link Discord account"), ("next", &next_path)]),
		};
	}

	let existing = sqlx::query("SELECT id FROM users WHERE discord_id = ? LIMIT 1")
		.bind(&discord_id)
		.fetch_optional(&state.db)
		.await
		.ok()
		.flatten();
	let uid = if let Some(u) = existing {
		let id = row_i64(&u, "id");
		let _ = sqlx::query("UPDATE users SET discord_linked_at = COALESCE(discord_linked_at, ?) WHERE id = ?")
			.bind(Utc::now().timestamp_millis())
			.bind(id)
			.execute(&state.db)
			.await;
		id
	} else {
		let display = sanitize_display_name(&raw_name, "User");
		let slug = create_unique_slug(&state.db, &display, None).await;
		let now = Utc::now().timestamp_millis();
		let Ok(res) = sqlx::query(
			"INSERT INTO users (username, slug, discord_id, discord_linked_at, email, created_at, avatar) VALUES (?, ?, ?, ?, ?, ?, ?)",
		)
		.bind(&display)
		.bind(&slug)
		.bind(&discord_id)
		.bind(now)
		.bind(&email)
		.bind(now)
		.bind(DEFAULT_AVATAR_URL)
		.execute(&state.db)
		.await
		else {
			return redirect_to_frontend_auth(&state.config, &[("error", "Error processing Discord callback"), ("next", &next_path)]);
		};
		let id = res.last_insert_id() as i64;
		persist_avatar_best_effort(&state, id, "discord", avatar_url.as_deref()).await;
		id
	};

	issue_login_redirect(&state, uid, &next_path).await
}

#[get("/telegram-callback")]
pub async fn telegram_callback(
	req: HttpRequest,
	query: web::Query<HashMap<String, String>>,
	state: web::Data<AppState>,
) -> HttpResponse {
	let mut builder = HttpResponse::Found();
	let oauth_state = match query.get("state") {
		Some(s) => consume_oauth_state(&req, &mut builder, &state.db, &state.redis, &state.config, "telegram", s).await,
		None => None,
	};
	let next_path = oauth_state.as_ref().and_then(|s| s.next.clone()).unwrap_or_else(|| "/".to_string());
	let Some(st) = oauth_state else {
		return redirect_to_frontend_auth(&state.config, &[("error", "Telegram authorization state is missing or expired"), ("next", &next_path)]);
	};

	let mut tg_map = serde_json::Map::new();
	for (k, v) in query.iter() {
		if k != "state" {
			tg_map.insert(k.clone(), Value::String(v.clone()));
		}
	}
	let tg_val = Value::Object(tg_map);
	if !consume_telegram_data(&state.redis, &tg_val, secrecy::ExposeSecret::expose_secret(&state.config.telegram_bot_token)).await {
		return redirect_to_frontend_auth(&state.config, &[("error", "Telegram signature is invalid or expired"), ("next", &next_path)]);
	}

	let tg_id = query.get("id").cloned().unwrap_or_default();
	if st.mode == "link" {
		return match link_provider_to_user(&state, "telegram", &tg_id, st.user_id.unwrap_or(0)).await {
			Ok(()) => redirect_to_frontend_auth(&state.config, &[("provider_linked", "telegram"), ("next", &next_path)]),
			Err("provider_in_use") => redirect_to_frontend_auth(&state.config, &[("error", "This Telegram account is already linked to another Modifold account"), ("next", &next_path)]),
			Err(_) => redirect_to_frontend_auth(&state.config, &[("error", "Unable to link Telegram account"), ("next", &next_path)]),
		};
	}

	let existing = sqlx::query("SELECT id FROM users WHERE telegram_id = ? LIMIT 1")
		.bind(&tg_id)
		.fetch_optional(&state.db)
		.await
		.ok()
		.flatten();
	let uid = if let Some(u) = existing {
		let id = row_i64(&u, "id");
		let _ = sqlx::query("UPDATE users SET telegram_linked_at = COALESCE(telegram_linked_at, ?) WHERE id = ?")
			.bind(Utc::now().timestamp_millis())
			.bind(id)
			.execute(&state.db)
			.await;
		id
	} else {
		let first = query.get("first_name").map(String::as_str).unwrap_or("User");
		let last = query.get("last_name").map(String::as_str).unwrap_or("");
		let raw = if last.is_empty() { first.to_string() } else { format!("{first} {last}") };
		let display = sanitize_display_name(&raw, "User");
		let slug = create_unique_slug(&state.db, &display, None).await;
		let now = Utc::now().timestamp_millis();
		let Ok(res) = sqlx::query(
			"INSERT INTO users (username, slug, telegram_id, telegram_linked_at, created_at, avatar) VALUES (?, ?, ?, ?, ?, ?)",
		)
		.bind(&display)
		.bind(&slug)
		.bind(&tg_id)
		.bind(now)
		.bind(now)
		.bind(DEFAULT_AVATAR_URL)
		.execute(&state.db)
		.await
		else {
			return redirect_to_frontend_auth(&state.config, &[("error", "Error processing Telegram callback"), ("next", &next_path)]);
		};
		let id = res.last_insert_id() as i64;
		persist_avatar_best_effort(&state, id, "telegram", query.get("photo_url").map(String::as_str)).await;
		id
	};

	issue_login_redirect(&state, uid, &next_path).await
}

#[post("/telegram-login")]
pub async fn telegram_login(
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	if !consume_telegram_data(&state.redis, &body, secrecy::ExposeSecret::expose_secret(&state.config.telegram_bot_token)).await {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::UNAUTHORIZED,
			json!({ "success": false, "message": "Telegram signature is invalid" }),
		));
	}
	let tg_id = body
		.get("id")
		.and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())))
		.unwrap_or_default();

	if let Some(u) = sqlx::query("SELECT id, username, slug FROM users WHERE telegram_id = ? LIMIT 1")
		.bind(&tg_id)
		.fetch_optional(&state.db)
		.await?
	{
		let uid = row_i64(&u, "id");
		let _ = sqlx::query("UPDATE users SET telegram_linked_at = COALESCE(telegram_linked_at, ?) WHERE id = ?")
			.bind(Utc::now().timestamp_millis())
			.bind(uid)
			.execute(&state.db)
			.await;
		return issue_login_json(&state, uid, &row_str(&u, "username"), &row_str(&u, "slug")).await;
	}

	let first = body.get("first_name").and_then(|v| v.as_str()).unwrap_or("User");
	let last = body.get("last_name").and_then(|v| v.as_str()).unwrap_or("");
	let raw = if last.is_empty() { first.to_string() } else { format!("{first} {last}") };
	let display = sanitize_display_name(&raw, "User");
	let slug = create_unique_slug(&state.db, &display, None).await;
	let now = Utc::now().timestamp_millis();
	let res = sqlx::query(
		"INSERT INTO users (username, slug, telegram_id, telegram_linked_at, created_at, avatar) VALUES (?, ?, ?, ?, ?, ?)",
	)
	.bind(&display)
	.bind(&slug)
	.bind(&tg_id)
	.bind(now)
	.bind(now)
	.bind(DEFAULT_AVATAR_URL)
	.execute(&state.db)
	.await?;
	let uid = res.last_insert_id() as i64;
	persist_avatar_best_effort(&state, uid, "telegram", body.get("photo_url").and_then(|v| v.as_str())).await;
	issue_login_json(&state, uid, &display, &slug).await
}

async fn exchange_github_user(
	state: &AppState,
	code: &str,
	code_verifier: Option<&str>,
) -> Result<(String, String, Option<String>, Option<String>), AppError> {
	let mut payload = json!({
		"client_id": state.config.github_client_id,
		"client_secret": secrecy::ExposeSecret::expose_secret(&state.config.github_client_secret),
		"code": code,
		"redirect_uri": provider_redirect_uri(&state.config, "github"),
	});
	if let Some(cv) = code_verifier {
		payload["code_verifier"] = json!(cv);
	}
	let tok_resp: Value = state
		.http
		.post("https://github.com/login/oauth/access_token")
		.header("Accept", "application/json")
		.json(&payload)
		.send()
		.await
		.map_err(AppError::internal)?
		.json()
		.await
		.map_err(AppError::internal)?;

	let access_token = tok_resp
		.get("access_token")
		.and_then(|v| v.as_str())
		.ok_or_else(|| AppError::unauthorized("Unable to obtain GitHub access token"))?;

	let user: Value = state
		.http
		.get("https://api.github.com/user")
		.bearer_auth(access_token)
		.send()
		.await
		.map_err(AppError::internal)?
		.json()
		.await
		.map_err(AppError::internal)?;

	let emails: Value = state
		.http
		.get("https://api.github.com/user/emails")
		.bearer_auth(access_token)
		.send()
		.await
		.map_err(AppError::internal)?
		.json()
		.await
		.unwrap_or(Value::Null);

	let email = emails
		.as_array()
		.and_then(|arr| {
			arr.iter()
				.find(|e| e.get("primary").and_then(|p| p.as_bool()) == Some(true))
				.and_then(|e| e.get("email").and_then(|s| s.as_str()))
		})
		.map(str::to_string);

	let gid = user
		.get("id")
		.and_then(|v| v.as_i64().map(|n| n.to_string()).or_else(|| v.as_str().map(str::to_string)))
		.unwrap_or_default();
	let name = user
		.get("name")
		.and_then(|v| v.as_str())
		.filter(|s| !s.is_empty())
		.or_else(|| user.get("login").and_then(|v| v.as_str()))
		.unwrap_or("User")
		.to_string();
	let avatar_url = user.get("avatar_url").and_then(|v| v.as_str()).map(str::to_string);
	Ok((gid, name, avatar_url, email))
}

#[post("/github-login")]
pub async fn github_login(
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let code = body.get("code").and_then(|v| v.as_str()).unwrap_or("");
	let (github_id, raw_name, avatar_url, email) = exchange_github_user(&state, code, None).await?;

	if let Some(u) = sqlx::query("SELECT id, username, slug FROM users WHERE github_id = ? LIMIT 1")
		.bind(&github_id)
		.fetch_optional(&state.db)
		.await?
	{
		let uid = row_i64(&u, "id");
		let _ = sqlx::query("UPDATE users SET github_linked_at = COALESCE(github_linked_at, ?) WHERE id = ?")
			.bind(Utc::now().timestamp_millis())
			.bind(uid)
			.execute(&state.db)
			.await;
		return issue_login_json(&state, uid, &row_str(&u, "username"), &row_str(&u, "slug")).await;
	}

	let display = sanitize_display_name(&raw_name, "User");
	let slug = create_unique_slug(&state.db, &display, None).await;
	let now = Utc::now().timestamp_millis();
	let res = sqlx::query(
		"INSERT INTO users (username, slug, github_id, github_linked_at, email, created_at, avatar) VALUES (?, ?, ?, ?, ?, ?, ?)",
	)
	.bind(&display)
	.bind(&slug)
	.bind(&github_id)
	.bind(now)
	.bind(&email)
	.bind(now)
	.bind(DEFAULT_AVATAR_URL)
	.execute(&state.db)
	.await?;
	let uid = res.last_insert_id() as i64;
	persist_avatar_best_effort(&state, uid, "github", avatar_url.as_deref()).await;
	issue_login_json(&state, uid, &display, &slug).await
}

#[get("/github-callback")]
pub async fn github_callback(
	req: HttpRequest,
	query: web::Query<HashMap<String, String>>,
	state: web::Data<AppState>,
) -> HttpResponse {
	let mut builder = HttpResponse::Found();
	let oauth_state = match query.get("state") {
		Some(s) => consume_oauth_state(&req, &mut builder, &state.db, &state.redis, &state.config, "github", s).await,
		None => None,
	};
	let next_path = oauth_state.as_ref().and_then(|s| s.next.clone()).unwrap_or_else(|| "/".to_string());
	let Some(st) = oauth_state else {
		return redirect_to_frontend_auth(&state.config, &[("error", "GitHub authorization state is missing or expired"), ("next", &next_path)]);
	};
	let Some(code) = query.get("code").filter(|c| !c.is_empty()) else {
		return redirect_to_frontend_auth(&state.config, &[("error", "No code provided"), ("next", &next_path)]);
	};
	let Ok((github_id, raw_name, avatar_url, email)) =
		exchange_github_user(&state, code, st.code_verifier.as_deref()).await
	else {
		return redirect_to_frontend_auth(&state.config, &[("error", "Unable to obtain GitHub access token"), ("next", &next_path)]);
	};

	if st.mode == "link" {
		return match link_provider_to_user(&state, "github", &github_id, st.user_id.unwrap_or(0)).await {
			Ok(()) => redirect_to_frontend_auth(&state.config, &[("provider_linked", "github"), ("next", &next_path)]),
			Err("provider_in_use") => redirect_to_frontend_auth(&state.config, &[("error", "This GitHub account is already linked to another Modifold account"), ("next", &next_path)]),
			Err(_) => redirect_to_frontend_auth(&state.config, &[("error", "Unable to link GitHub account"), ("next", &next_path)]),
		};
	}

	let existing = sqlx::query("SELECT id FROM users WHERE github_id = ? LIMIT 1")
		.bind(&github_id)
		.fetch_optional(&state.db)
		.await
		.ok()
		.flatten();
	let uid = if let Some(u) = existing {
		let id = row_i64(&u, "id");
		let _ = sqlx::query("UPDATE users SET github_linked_at = COALESCE(github_linked_at, ?) WHERE id = ?")
			.bind(Utc::now().timestamp_millis())
			.bind(id)
			.execute(&state.db)
			.await;
		id
	} else {
		let display = sanitize_display_name(&raw_name, "User");
		let slug = create_unique_slug(&state.db, &display, None).await;
		let now = Utc::now().timestamp_millis();
		let Ok(res) = sqlx::query(
			"INSERT INTO users (username, slug, github_id, github_linked_at, email, created_at, avatar) VALUES (?, ?, ?, ?, ?, ?, ?)",
		)
		.bind(&display)
		.bind(&slug)
		.bind(&github_id)
		.bind(now)
		.bind(&email)
		.bind(now)
		.bind(DEFAULT_AVATAR_URL)
		.execute(&state.db)
		.await
		else {
			return redirect_to_frontend_auth(&state.config, &[("error", "Error processing GitHub callback"), ("next", &next_path)]);
		};
		let id = res.last_insert_id() as i64;
		persist_avatar_best_effort(&state, id, "github", avatar_url.as_deref()).await;
		id
	};

	issue_login_redirect(&state, uid, &next_path).await
}

#[get("/providers")]
pub async fn get_providers(
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let row = sqlx::query(
		"SELECT id, email_login_key, password_hash, \
		 telegram_id, telegram_linked_at, github_id, github_linked_at, \
		 discord_id, discord_linked_at, hytale_sub, hytale_profile_uuid, \
		 hytale_profile_username, hytale_linked_at \
		 FROM users WHERE id = ? LIMIT 1",
	)
	.bind(auth.0.id)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| {
		AppError::status_json(
			actix_web::http::StatusCode::NOT_FOUND,
			json!({ "success": false, "code": "user_not_found", "message": "User not found" }),
		)
	})?;

	let mut payload = build_provider_payload(&row);
	if let Some(obj) = payload.as_object_mut() {
		obj.insert("success".to_string(), json!(true));
	}
	Ok(HttpResponse::Ok().json(payload))
}

#[delete("/providers/{provider}")]
pub async fn disconnect_provider(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let provider = path.into_inner().to_lowercase();
	let Some((id_col, linked_col)) = provider_columns(&provider) else {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "success": false, "code": "invalid_provider", "message": "Unknown authentication provider" }),
		));
	};
	if auth.0.via_api_token {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::FORBIDDEN,
			json!({ "success": false, "code": "session_required", "message": "A signed-in browser session is required" }),
		));
	}

	let mut tx = state.db.begin().await?;
	let row = sqlx::query(
		"SELECT id, email_login_key, password_hash, \
		 telegram_id, telegram_linked_at, github_id, github_linked_at, \
		 discord_id, discord_linked_at, hytale_sub, hytale_profile_uuid, \
		 hytale_profile_username, hytale_linked_at \
		 FROM users WHERE id = ? LIMIT 1 FOR UPDATE",
	)
	.bind(auth.0.id)
	.fetch_optional(&mut *tx)
	.await?
	.ok_or_else(|| {
		AppError::status_json(
			actix_web::http::StatusCode::NOT_FOUND,
			json!({ "success": false, "code": "user_not_found", "message": "User not found" }),
		)
	})?;

	if row_opt_str(&row, id_col).is_none_or(|s| s.is_empty()) {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "success": false, "code": "provider_not_connected", "message": "This provider is not connected" }),
		));
	}

	let payload = build_provider_payload(&row);
	let method_count = payload.get("login_method_count").and_then(|v| v.as_i64()).unwrap_or(0);
	if method_count <= 1 {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::CONFLICT,
			json!({ "success": false, "code": "last_login_method", "message": "Connect another sign-in method before disconnecting this one" }),
		));
	}

	if provider == "hytale" {
		sqlx::query(
			"UPDATE users SET hytale_sub = NULL, hytale_profile_uuid = NULL, hytale_profile_username = NULL, hytale_linked_at = NULL WHERE id = ?",
		)
		.bind(auth.0.id)
		.execute(&mut *tx)
		.await?;
	} else {
		sqlx::query(&format!("UPDATE users SET {id_col} = NULL, {linked_col} = NULL WHERE id = ?"))
			.bind(auth.0.id)
			.execute(&mut *tx)
			.await?;
	}
	tx.commit().await?;

	let updated = sqlx::query(
		"SELECT id, email_login_key, password_hash, \
		 telegram_id, telegram_linked_at, github_id, github_linked_at, \
		 discord_id, discord_linked_at, hytale_sub, hytale_profile_uuid, \
		 hytale_profile_username, hytale_linked_at \
		 FROM users WHERE id = ? LIMIT 1",
	)
	.bind(auth.0.id)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("User not found"))?;

	let mut res_payload = build_provider_payload(&updated);
	if let Some(obj) = res_payload.as_object_mut() {
		obj.insert("success".to_string(), json!(true));
	}
	Ok(HttpResponse::Ok().json(res_payload))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(provider_start)
		.service(hytale_link_start)
		.service(provider_link_start)
		.service(hytale_callback)
		.service(discord_login)
		.service(discord_callback)
		.service(telegram_callback)
		.service(telegram_login)
		.service(github_login)
		.service(github_callback)
		.service(get_providers)
		.service(disconnect_provider);
}