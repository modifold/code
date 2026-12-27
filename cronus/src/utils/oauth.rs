use crate::{
	clients::redis::RedisClient,
	config::Config,
	error::AppError,
	middleware::auth::get_session_version,
	utils::images::{process_image, ProcessImageOptions, ResizeOptions},
	clients::storage::StorageClients,
};
use actix_web::{
	cookie::{Cookie, SameSite},
	http::header,
	HttpRequest, HttpResponseBuilder,
};
use base64::{engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD}, Engine as _};
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::MySqlPool;
use url::Url;

const STATE_TTL_SECS: u64 = 600;
const TELEGRAM_TTL_SECS: i64 = 300;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OAuthStatePayload {
	pub mode: String,
	#[serde(rename = "userId")]
	pub user_id: Option<i64>,
	pub session_version: Option<i64>,
	pub next: Option<String>,
	#[serde(rename = "codeVerifier")]
	pub code_verifier: Option<String>,
}

fn random_b64url(len: usize) -> String {
	let mut buf = vec![0u8; len];
	rand::thread_rng().fill_bytes(&mut buf);
	URL_SAFE_NO_PAD.encode(buf)
}

fn sha256_b64url(val: &str) -> String {
	let mut hasher = Sha256::new();
	hasher.update(val.as_bytes());
	URL_SAFE_NO_PAD.encode(hasher.finalize())
}

fn is_valid_state_token(val: &str) -> bool {
	val.len() == 43
		&& val
			.chars()
			.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn is_secure_cookie(req: &HttpRequest, config: &Config) -> bool {
	req.connection_info().scheme() == "https" || config.api_base.starts_with("https:")
}

fn cookie_name(secure: bool, state: &str) -> String {
	if secure {
		format!("__Host-cronus-oauth-{state}")
	} else {
		format!("cronus-oauth-{state}")
	}
}

pub async fn create_oauth_state(
	req: &HttpRequest,
	resp: &mut HttpResponseBuilder,
	redis: &RedisClient,
	config: &Config,
	provider: &str,
	next: Option<String>,
	user_session: Option<(i64, i64)>,
	pkce: bool,
) -> Result<(String, Option<String>), AppError> {
	let state = random_b64url(32);
	let proof = random_b64url(32);
	let code_verifier = if pkce { Some(random_b64url(48)) } else { None };
	let code_challenge = code_verifier.as_deref().map(sha256_b64url);

	let payload = OAuthStatePayload {
		mode: if user_session.is_some() { "link" } else { "login" }.to_string(),
		user_id: user_session.map(|(id, _)| id),
		session_version: user_session.map(|(_, sv)| sv),
		next,
		code_verifier,
	};

	let key = format!("oauth_state:{provider}:{state}:{}", sha256_b64url(&proof));
	let serialized = serde_json::to_vec(&payload)?;
	redis
		.set_ex(&key, &serialized, STATE_TTL_SECS, false)
		.await
		.map_err(|_| AppError::dependency_unavailable())?;

	let secure = is_secure_cookie(req, config);
	let mut cookie = Cookie::build(cookie_name(secure, &state), proof)
		.path("/")
		.http_only(true)
		.same_site(SameSite::Lax)
		.max_age(actix_web::cookie::time::Duration::seconds(STATE_TTL_SECS as i64))
		.finish();
	if secure {
		cookie.set_secure(true);
	}
	resp.cookie(cookie);
	resp.insert_header((header::CACHE_CONTROL, "no-store"));

	Ok((state, code_challenge))
}

pub async fn consume_oauth_state(
	req: &HttpRequest,
	resp: &mut HttpResponseBuilder,
	db: &MySqlPool,
	redis: &RedisClient,
	config: &Config,
	provider: &str,
	state: &str,
) -> Option<OAuthStatePayload> {
	if !is_valid_state_token(state) {
		return None;
	}
	let secure = is_secure_cookie(req, config);
	let cname = cookie_name(secure, state);
	let proof = req.cookie(&cname)?.value().to_string();
	if !is_valid_state_token(&proof) {
		return None;
	}

	let mut clear = Cookie::build(cname, "")
		.path("/")
		.http_only(true)
		.same_site(SameSite::Lax)
		.max_age(actix_web::cookie::time::Duration::seconds(0))
		.finish();
	if secure {
		clear.set_secure(true);
	}
	resp.cookie(clear);

	let key = format!("oauth_state:{provider}:{state}:{}", sha256_b64url(&proof));
	let bytes = redis.get_del(&key).await.ok().flatten()?;
	let payload: OAuthStatePayload = serde_json::from_slice(&bytes).ok()?;

	if let Some(uid) = payload.user_id {
		let current_ver = get_session_version(db, uid).await.ok().flatten()?;
		if payload.session_version.unwrap_or(0) != current_ver {
			return None;
		}
	}

	Some(payload)
}

pub async fn consume_telegram_data(
	redis: &RedisClient,
	data: &Value,
	bot_token: &str,
) -> bool {
	let Some(obj) = data.as_object() else {
		return false;
	};
	if bot_token.is_empty() {
		return false;
	}
	let Some(id_val) = obj.get("id") else {
		return false;
	};
	if id_val.is_null() {
		return false;
	}
	let Some(auth_date) = obj.get("auth_date").and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok())) else {
		return false;
	};
	let now_secs = chrono::Utc::now().timestamp();
	let age = now_secs - auth_date;
	if age < -30 || age >= TELEGRAM_TTL_SECS {
		return false;
	}
	let Some(hash_hex) = obj.get("hash").and_then(|v| v.as_str()) else {
		return false;
	};
	if hash_hex.len() != 64 || !hash_hex.chars().all(|c| c.is_ascii_hexdigit()) {
		return false;
	}
	let Ok(expected_bytes) = hex::decode(hash_hex) else {
		return false;
	};

	let mut pairs: Vec<(&str, String)> = Vec::new();
	for (k, v) in obj {
		if k == "hash" {
			continue;
		}
		if !k.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
			return false;
		}
		let val_str = match v {
			Value::String(s) => s.clone(),
			Value::Number(n) => n.to_string(),
			_ => return false,
		};
		if val_str.contains('\r') || val_str.contains('\n') {
			return false;
		}
		pairs.push((k.as_str(), val_str));
	}
	pairs.sort_by(|a, b| a.0.cmp(b.0));

	let check_str = pairs
		.into_iter()
		.map(|(k, v)| format!("{k}={v}"))
		.collect::<Vec<_>>()
		.join("\n");

	let mut secret_hasher = Sha256::new();
	secret_hasher.update(bot_token.as_bytes());
	let secret = secret_hasher.finalize();

	let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(&secret) else {
		return false;
	};
	mac.update(check_str.as_bytes());
	if mac.verify_slice(&expected_bytes).is_err() {
		return false;
	}

	let ttl = (TELEGRAM_TTL_SECS - age).max(1) as u64;
	redis
		.set_ex(&format!("oauth_telegram_used:{hash_hex}"), b"1", ttl, true)
		.await
		.unwrap_or(false)
}

pub fn get_hytale_redirect_uri(config: &Config) -> String {
	if !config.hytale_redirect_uri.is_empty() {
		return config.hytale_redirect_uri.clone();
	}
	let base = if config.api_base.is_empty() {
		"https://api.modifold.com"
	} else {
		config.api_base.trim_end_matches('/')
	};
	format!("{base}/auth/hytale-callback")
}

pub async fn exchange_hytale_code(
	http: &reqwest::Client,
	config: &Config,
	code: &str,
	code_verifier: &str,
) -> Result<(String, String, String), AppError> {
	let hytale_secret = secrecy::ExposeSecret::expose_secret(&config.hytale_client_secret);
	if config.hytale_client_id.is_empty() || hytale_secret.is_empty() {
		return Err(AppError::internal("Hytale OAuth is not configured"));
	}
	let basic = STANDARD.encode(format!("{}:{hytale_secret}", config.hytale_client_id));
	let redirect_uri = get_hytale_redirect_uri(config);

	let token_resp = http
		.post("https://connect.accounts.hytale.com/oauth2/token")
		.header("Authorization", format!("Basic {basic}"))
		.form(&[
			("grant_type", "authorization_code"),
			("code", code),
			("redirect_uri", redirect_uri.as_str()),
			("code_verifier", code_verifier),
		])
		.send()
		.await
		.map_err(AppError::internal)?;

	let token_json: Value = token_resp.json().await.map_err(AppError::internal)?;
	let access_token = token_json
		.get("access_token")
		.and_then(|v| v.as_str())
		.ok_or_else(|| {
			let desc = token_json
				.get("error_description")
				.and_then(|v| v.as_str())
				.unwrap_or("Unable to obtain Hytale access token");
			AppError::bad_request(desc)
		})?;

	let user_resp = http
		.get("https://connect.accounts.hytale.com/userinfo")
		.bearer_auth(access_token)
		.send()
		.await
		.map_err(AppError::internal)?;
	let user_info: Value = user_resp.json().await.map_err(AppError::internal)?;

	let sub = user_info
		.get("sub")
		.and_then(|v| v.as_str())
		.map(str::trim)
		.filter(|s| !s.is_empty())
		.ok_or_else(|| AppError::bad_request("Hytale account identifier is missing"))?
		.to_string();

	let profile_uuid = user_info
		.get("profile")
		.and_then(|p| p.get("uuid"))
		.and_then(|v| v.as_str())
		.map(str::trim)
		.filter(|s| !s.is_empty())
		.ok_or_else(|| AppError::bad_request("Hytale game profile is missing"))?
		.to_string();

	let profile_username = user_info
		.get("profile")
		.and_then(|p| p.get("username"))
		.and_then(|v| v.as_str())
		.map(|s| s.trim().chars().take(100).collect::<String>())
		.filter(|s| !s.is_empty())
		.ok_or_else(|| AppError::bad_request("Hytale game profile is missing"))?;

	Ok((sub, profile_uuid, profile_username))
}

fn is_allowed_avatar_host(provider: &str, host: &str) -> bool {
	match provider {
		"discord" => matches!(host, "cdn.discordapp.com" | "media.discordapp.net"),
		"github" => matches!(host, "avatars.githubusercontent.com" | "avatars.github.com" | "github.com"),
		"telegram" => {
			matches!(host, "t.me" | "telegram.org")
				|| (host.starts_with("cdn") && host.ends_with(".telesco.pe"))
		}
		_ => false,
	}
}

pub async fn import_social_avatar(
	http: &reqwest::Client,
	storage: &StorageClients,
	user_id: i64,
	provider: &str,
	source_url: &str,
) -> Result<String, AppError> {
	let mut url = Url::parse(source_url).map_err(|_| AppError::bad_request("Invalid avatar URL"))?;
	let client = reqwest::Client::builder()
		.redirect(reqwest::redirect::Policy::none())
		.timeout(std::time::Duration::from_secs(10))
		.build()
		.unwrap_or_else(|_| http.clone());

	let mut final_bytes = None;
	for _ in 0..=3 {
		let host = url.host_str().unwrap_or("");
		if url.scheme() != "https"
			|| url.port().is_some()
			|| !url.username().is_empty()
			|| url.password().is_some()
			|| !is_allowed_avatar_host(provider, host)
		{
			return Err(AppError::bad_request("Unsupported avatar origin"));
		}

		let resp = client
			.get(url.clone())
			.header("Accept", "image/*")
			.send()
			.await
			.map_err(AppError::internal)?;

		if resp.status().is_redirection() {
			let loc = resp
				.headers()
				.get("location")
				.and_then(|v| v.to_str().ok())
				.unwrap_or("");
			url = url.join(loc).map_err(|_| AppError::bad_request("Invalid redirect"))?;
			continue;
		}
		if !resp.status().is_success() {
			return Err(AppError::internal("Social avatar request failed"));
		}
		let bytes = resp.bytes().await.map_err(AppError::internal)?;
		if bytes.len() > 5 * 1024 * 1024 {
			return Err(AppError::bad_request("Avatar exceeds 5MB limit"));
		}
		final_bytes = Some(bytes.to_vec());
		break;
	}

	let raw = final_bytes.ok_or_else(|| AppError::internal("Social avatar request failed"))?;
	let img = process_image(
		&raw,
		ProcessImageOptions {
			flatten_animation: true,
			resize: Some(ResizeOptions {
				width: 512,
				height: 512,
				cover: false,
			}),
			..Default::default()
		},
	)
	.await?;

	let mut rnd = [0u8; 6];
	rand::thread_rng().fill_bytes(&mut rnd);
	let key = format!("users/{user_id}/avatar/{provider}-{}.webp", hex::encode(rnd));
	storage
		.put_bytes(
			crate::clients::storage::StorageScope::Public,
			&key,
			img.buffer,
			Some(img.mime_type),
			Some(crate::clients::storage::IMMUTABLE_CACHE_CONTROL),
		)
		.await
		.map_err(AppError::internal)?;

	Ok(crate::clients::storage::public_cdn_url(&key))
}

pub fn json_error_body(msg: &str) -> Value {
	json!({ "message": msg })
}