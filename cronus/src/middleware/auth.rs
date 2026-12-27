use crate::{
	clients::db::{row_i64, row_opt_str},
	error::AppError,
	state::AppState,
};
use actix_web::{dev::Payload, web, FromRequest, HttpMessage, HttpRequest};
use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::Row;
use std::future::Future;
use std::pin::Pin;
use uuid::Uuid;

pub const ACCESS_ISSUER: &str = "cronus";
pub const ACCESS_AUDIENCE: &str = "modifold-api";
pub const TOKEN_PREFIX_API: &str = "mf_";

#[derive(Clone, Debug)]
pub struct AuthenticatedUser {
	pub id: i64,
	pub via_api_token: bool,
	pub session_version: i64,
}

#[derive(Clone, Debug)]
pub struct AuthUser(pub AuthenticatedUser);

#[derive(Clone, Debug)]
pub struct OptionalAuthUser(pub Option<AuthenticatedUser>);

#[derive(Debug, Serialize, Deserialize)]
struct AccessClaims {
	id: Value,
	#[serde(rename = "type")]
	token_type: String,
	session_version: i64,
	iss: String,
	aud: String,
	exp: usize,
	iat: usize,
}

#[derive(Debug, Serialize, Deserialize)]
struct TwoFactorClaims {
	id: i64,
	#[serde(rename = "type")]
	token_type: String,
	jti: String,
	session_version: i64,
	exp: usize,
	iat: usize,
}

#[derive(Debug, Deserialize)]
struct GenericClaims {
	id: Option<Value>,
	#[serde(rename = "type")]
	token_type: Option<String>,
	iss: Option<String>,
	aud: Option<Value>,
	session_version: Option<i64>,
	exp: Option<usize>,
	#[allow(dead_code)]
	iat: Option<usize>,
	#[serde(flatten)]
	extra: std::collections::HashMap<String, Value>,
}

pub fn sign_access_token(id: i64, session_version: i64, secret: &str) -> Result<String, jsonwebtoken::errors::Error> {
	let now = Utc::now();
	let exp = (now + Duration::days(30)).timestamp() as usize;
	let iat = now.timestamp() as usize;
	let claims = AccessClaims {
		id: Value::Number(id.into()),
		token_type: "access".to_string(),
		session_version,
		iss: ACCESS_ISSUER.to_string(),
		aud: ACCESS_AUDIENCE.to_string(),
		exp,
		iat,
	};
	encode(
		&Header::new(Algorithm::HS256),
		&claims,
		&EncodingKey::from_secret(secret.as_bytes()),
	)
}

pub fn sign_two_factor_token(id: i64, session_version: i64, secret: &str) -> Result<String, jsonwebtoken::errors::Error> {
	let now = Utc::now();
	let exp = (now + Duration::minutes(10)).timestamp() as usize;
	let iat = now.timestamp() as usize;
	let claims = TwoFactorClaims {
		id,
		token_type: "2fa".to_string(),
		jti: Uuid::new_v4().to_string(),
		session_version,
		exp,
		iat,
	};
	encode(
		&Header::new(Algorithm::HS256),
		&claims,
		&EncodingKey::from_secret(secret.as_bytes()),
	)
}

fn parse_user_id(val: &Value) -> Option<i64> {
	match val {
		Value::Number(n) => n.as_i64().filter(|&id| id > 0),
		Value::String(s) => {
			if !s.is_empty() && !s.starts_with('0') && s.chars().all(|c| c.is_ascii_digit()) {
				s.parse::<i64>().ok().filter(|&id| id > 0)
			} else {
				None
			}
		}
		_ => None,
	}
}

fn aud_matches(aud: Option<&Value>, expected: &str) -> bool {
	match aud {
		Some(Value::String(s)) => s == expected,
		Some(Value::Array(arr)) => arr.iter().any(|v| v.as_str() == Some(expected)),
		_ => false,
	}
}

pub fn verify_access_token(token: &str, secret: &str) -> Option<(i64, i64)> {
	let mut validation = Validation::new(Algorithm::HS256);
	validation.validate_aud = false;
	validation.required_spec_claims.clear();
	validation.required_spec_claims.insert("exp".to_string());

	let data = decode::<GenericClaims>(
		token,
		&DecodingKey::from_secret(secret.as_bytes()),
		&validation,
	)
	.ok()?;

	let claims = data.claims;
	let _exp = claims.exp?;
	let id = claims.id.as_ref().and_then(parse_user_id)?;

	let is_access = claims.token_type.as_deref() == Some("access")
		&& claims.iss.as_deref() == Some(ACCESS_ISSUER)
		&& aud_matches(claims.aud.as_ref(), ACCESS_AUDIENCE);

	let is_legacy = claims.token_type.is_none()
		&& claims.iss.is_none()
		&& claims.aud.is_none()
		&& claims.session_version.is_none()
		&& claims.extra.is_empty();

	if !is_access && !is_legacy {
		return None;
	}

	Some((id, claims.session_version.unwrap_or(0)))
}

pub fn verify_two_factor_token(token: &str, secret: &str) -> Option<(i64, i64)> {
	let mut validation = Validation::new(Algorithm::HS256);
	validation.validate_aud = false;
	validation.required_spec_claims.clear();
	validation.required_spec_claims.insert("exp".to_string());

	let data = decode::<GenericClaims>(
		token,
		&DecodingKey::from_secret(secret.as_bytes()),
		&validation,
	)
	.ok()?;

	let claims = data.claims;
	let _exp = claims.exp?;
	if claims.token_type.as_deref() != Some("2fa") {
		return None;
	}
	let id = claims.id.as_ref().and_then(parse_user_id)?;
	Some((id, claims.session_version.unwrap_or(0)))
}

pub fn extract_bearer_token(req: &HttpRequest) -> Option<String> {
	let header = req.headers().get("authorization")?.to_str().ok()?;
	let token = header.strip_prefix("Bearer ")?.trim();
	if token.is_empty() {
		Some(String::new())
	} else {
		Some(token.to_string())
	}
}

pub async fn get_session_version(db: &sqlx::MySqlPool, user_id: i64) -> Result<Option<i64>, sqlx::Error> {
	let row = sqlx::query("SELECT sessions_revoked_at FROM users WHERE id = ? LIMIT 1")
		.bind(user_id)
		.fetch_optional(db)
		.await?;
	Ok(row.map(|r| row_i64(&r, "sessions_revoked_at")))
}

async fn authenticate_api_token(
	state: &AppState,
	token: &str,
) -> Result<Result<AuthenticatedUser, (actix_web::http::StatusCode, &'static str)>, sqlx::Error> {
	let row = sqlx::query(
		"SELECT id, user_id, expires_at, last_used_at FROM api_tokens \
		 WHERE token = ? AND BINARY token = BINARY ? AND revoked = 0 LIMIT 1",
	)
	.bind(token)
	.bind(token)
	.fetch_optional(&state.db)
	.await?;

	let Some(row) = row else {
		return Ok(Err((
			actix_web::http::StatusCode::UNAUTHORIZED,
			"Invalid or deleted API token",
		)));
	};

	let token_id = row_i64(&row, "id");
	let user_id = row_i64(&row, "user_id");

	if let Ok(Some(expires_at)) = row.try_get::<Option<DateTime<Utc>>, _>("expires_at") {
		if expires_at < Utc::now() {
			return Ok(Err((
				actix_web::http::StatusCode::FORBIDDEN,
				"API token has expired",
			)));
		}
	} else if let Some(exp_str) = row_opt_str(&row, "expires_at") {
		if let Ok(dt) = DateTime::parse_from_rfc3339(&exp_str) {
			if dt.with_timezone(&Utc) < Utc::now() {
				return Ok(Err((
					actix_web::http::StatusCode::FORBIDDEN,
					"API token has expired",
				)));
			}
		}
	}

	let cutoff = Utc::now() - Duration::minutes(5);
	let needs_update = match row.try_get::<Option<DateTime<Utc>>, _>("last_used_at") {
		Ok(Some(last)) => last < cutoff,
		_ => true,
	};

	if needs_update {
		let _ = sqlx::query(
			"UPDATE api_tokens SET last_used_at = NOW() \
			 WHERE id = ? AND revoked = 0 AND (last_used_at IS NULL OR last_used_at < ?)",
		)
		.bind(token_id)
		.bind(cutoff.naive_utc())
		.execute(&state.db)
		.await;
	}

	Ok(Ok(AuthenticatedUser {
		id: user_id,
		via_api_token: true,
		session_version: 0,
	}))
}

pub async fn resolve_auth_user(
	req: &HttpRequest,
	state: &AppState,
	required: bool,
) -> Result<Option<AuthenticatedUser>, AppError> {
	if let Some(cached) = req.extensions().get::<Option<AuthenticatedUser>>() {
		if let Some(user) = cached {
			return Ok(Some(user.clone()));
		}
		if required {
			return Err(AppError::forbidden("Invalid JWT token"));
		}
		return Ok(None);
	}

	let Some(token) = extract_bearer_token(req) else {
		if required {
			return Err(AppError::unauthorized("No token provided"));
		}
		return Ok(None);
	};

	if token.starts_with(TOKEN_PREFIX_API) {
		match authenticate_api_token(state, &token).await {
			Ok(Ok(user)) => {
				req.extensions_mut().insert(Some(user.clone()));
				return Ok(Some(user));
			}
			Ok(Err((status, msg))) => {
				if required {
					return Err(AppError::status_msg(status, msg));
				}
				return Ok(None);
			}
			Err(err) => {
				tracing::error!(error = %err, "API token check failed");
				if required {
					return Err(AppError::internal("Server error during token validation"));
				}
				return Ok(None);
			}
		}
	}

	let Some((user_id, session_version)) = verify_access_token(&token, secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret)) else {
		if required {
			return Err(AppError::forbidden("Invalid JWT token"));
		}
		return Ok(None);
	};

	match get_session_version(&state.db, user_id).await {
		Ok(Some(current_ver)) if current_ver == session_version => {
			let user = AuthenticatedUser {
				id: user_id,
				via_api_token: false,
				session_version,
			};
			req.extensions_mut().insert(Some(user.clone()));
			Ok(Some(user))
		}
		Ok(_) => {
			req.extensions_mut().insert(Option::<AuthenticatedUser>::None);
			if required {
				Err(AppError::forbidden("Invalid JWT token"))
			} else {
				Ok(None)
			}
		}
		Err(err) => {
			tracing::warn!(error = %err, "Unable to validate access session");
			if required {
				Err(AppError::internal("Server error during token validation"))
			} else {
				Ok(None)
			}
		}
	}
}

impl FromRequest for AuthUser {
	type Error = AppError;
	type Future = Pin<Box<dyn Future<Output = Result<Self, Self::Error>>>>;

	fn from_request(req: &HttpRequest, _payload: &mut Payload) -> Self::Future {
		let req = req.clone();
		Box::pin(async move {
			let state = req
				.app_data::<web::Data<AppState>>()
				.ok_or_else(|| AppError::internal("Missing AppState"))?
				.clone();
			let user = resolve_auth_user(&req, &state, true)
				.await?
				.ok_or_else(|| AppError::unauthorized("No token provided"))?;
			Ok(AuthUser(user))
		})
	}
}

impl FromRequest for OptionalAuthUser {
	type Error = AppError;
	type Future = Pin<Box<dyn Future<Output = Result<Self, Self::Error>>>>;

	fn from_request(req: &HttpRequest, _payload: &mut Payload) -> Self::Future {
		let req = req.clone();
		Box::pin(async move {
			let Some(state) = req.app_data::<web::Data<AppState>>().cloned() else {
				return Ok(OptionalAuthUser(None));
			};
			let user = resolve_auth_user(&req, &state, false).await?;
			Ok(OptionalAuthUser(user))
		})
	}
}