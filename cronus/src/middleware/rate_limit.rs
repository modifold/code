use crate::{
	middleware::{
		auth::{extract_bearer_token, verify_access_token, TOKEN_PREFIX_API},
		client_ip::get_request_ip,
	},
	state::AppState,
	utils::security::constant_time_eq,
};
use secrecy::ExposeSecret;
use actix_web::{
	body::EitherBody,
	dev::{forward_ready, Service, ServiceRequest, ServiceResponse, Transform},
	http::{
		header::{HeaderName, HeaderValue},
		Method, StatusCode,
	},
	web, Error, HttpResponse,
};
use futures_util::future::LocalBoxFuture;
use serde_json::json;
use std::future::{ready, Ready};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

pub const RATE_LIMIT_SCRIPT: &str = r#"
local key = KEYS[1]
local now_ms = tonumber(ARGV[1])
local emission_interval_ms = tonumber(ARGV[2])
local burst_size = tonumber(ARGV[3])
local expiry_seconds = tonumber(ARGV[4])

local tat_raw = redis.call("GET", key)
local tat = now_ms
if tat_raw then
	tat = tonumber(tat_raw)
end

local increment = emission_interval_ms
local max_tat_delta = increment * burst_size
local allowance = now_ms - tat

if allowance < -max_tat_delta then
	local retry_after_ms = math.max(0, -allowance - max_tat_delta)
	local reset_after_ms = math.max(0, -allowance)
	return {0, 0, reset_after_ms, retry_after_ms}
end

local new_tat = math.max(tat + increment, now_ms)
redis.call("SET", key, tostring(new_tat), "EX", expiry_seconds)

local remaining = math.floor(math.max(0, (max_tat_delta - (new_tat - now_ms)) / increment))
local reset_after_ms = math.max(0, new_tat - now_ms)
return {1, remaining, reset_after_ms, 0}
"#;

#[derive(Clone, Debug)]
pub struct RateLimitConfig {
	pub namespace: &'static str,
	pub requests_per_minute: u64,
	pub burst_size: u64,
	pub expiry_seconds: u64,
	pub by_ip: bool,
	pub fail_closed: bool,
}

impl RateLimitConfig {
	pub fn global(rpm: u64, burst: u64) -> Self {
		Self {
			namespace: "global",
			requests_per_minute: rpm,
			burst_size: burst,
			expiry_seconds: 300,
			by_ip: false,
			fail_closed: false,
		}
	}

	pub fn projects(rpm: u64, burst: u64) -> Self {
		Self {
			namespace: "projects",
			requests_per_minute: rpm,
			burst_size: burst,
			expiry_seconds: 300,
			by_ip: false,
			fail_closed: false,
		}
	}

	pub fn imports(rpm: u64, burst: u64) -> Self {
		Self {
			namespace: "imports",
			requests_per_minute: rpm,
			burst_size: burst,
			expiry_seconds: 300,
			by_ip: false,
			fail_closed: false,
		}
	}

	pub fn launcher(rpm: u64, burst: u64) -> Self {
		Self {
			namespace: "launcher",
			requests_per_minute: rpm,
			burst_size: burst,
			expiry_seconds: 300,
			by_ip: true,
			fail_closed: false,
		}
	}

	pub fn auth_sensitive() -> Self {
		Self {
			namespace: "auth-sensitive",
			requests_per_minute: 20,
			burst_size: 10,
			expiry_seconds: 300,
			by_ip: true,
			fail_closed: true,
		}
	}
}

fn strip_api_version_prefix(path: &str) -> &str {
	for prefix in ["/v2/", "/v1/", "/"] {
		if let Some(rest) = path.strip_prefix(prefix) {
			return rest;
		}
	}
	path
}

pub fn is_icon_editor_file_request(method: &Method, path: &str) -> bool {
	if method != Method::GET {
		return false;
	}
	let Some(rest) = strip_api_version_prefix(path).strip_prefix("icon-editor/") else {
		return false;
	};
	if let Some((_slug, tail)) = rest.split_once('/') {
		return tail == "file";
	}
	false
}

pub fn is_prefab_asset_request(method: &Method, path: &str) -> bool {
	method == Method::GET && strip_api_version_prefix(path).starts_with("prefabs/assets/")
}

pub fn is_sensitive_auth_request(method: &Method, path: &str) -> bool {
	let Some(rest) = strip_api_version_prefix(path).strip_prefix("auth/") else {
		return false;
	};
	if method == Method::POST {
		return matches!(
			rest,
			"email-login"
				| "email-register/start"
				| "email-register/confirm"
				| "github-login"
				| "discord-login"
				| "telegram-login"
				| "2fa/verify-login"
				| "2fa/confirm"
				| "2fa/disable"
				| "password/recovery"
		) || rest.starts_with("password/recovery/");
	}
	if method == Method::GET {
		return matches!(
			rest,
			"github-start" | "discord-start" | "telegram-start" | "hytale-start"
		);
	}
	false
}

fn now_ms() -> i64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map(|d| d.as_millis() as i64)
		.unwrap_or(0)
}

#[derive(Clone)]
pub struct RateLimiter {
	config: RateLimitConfig,
}

impl RateLimiter {
	pub fn new(config: RateLimitConfig) -> Self {
		Self { config }
	}
}

impl<S, B> Transform<S, ServiceRequest> for RateLimiter
where
	S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
	S::Future: 'static,
	B: 'static,
{
	type Response = ServiceResponse<EitherBody<B>>;
	type Error = Error;
	type InitError = ();
	type Transform = RateLimiterMiddleware<S>;
	type Future = Ready<Result<Self::Transform, Self::InitError>>;

	fn new_transform(&self, service: S) -> Self::Future {
		ready(Ok(RateLimiterMiddleware {
			service: Rc::new(service),
			config: self.config.clone(),
		}))
	}
}

pub struct RateLimiterMiddleware<S> {
	service: Rc<S>,
	config: RateLimitConfig,
}

impl<S, B> Service<ServiceRequest> for RateLimiterMiddleware<S>
where
	S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
	S::Future: 'static,
	B: 'static,
{
	type Response = ServiceResponse<EitherBody<B>>;
	type Error = Error;
	type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

	forward_ready!(service);

	fn call(&self, req: ServiceRequest) -> Self::Future {
		let service = Rc::clone(&self.service);
		let rl_cfg = self.config.clone();

		Box::pin(async move {
			let Some(state) = req.app_data::<web::Data<AppState>>().cloned() else {
				let res = service.call(req).await?;
				return Ok(res.map_into_left_body());
			};

			if !state.config.rate_limit_enabled {
				let res = service.call(req).await?;
				return Ok(res.map_into_left_body());
			}

			let path = req.path().to_string();
			let method = req.method().clone();
			if rl_cfg.namespace == "global" && is_icon_editor_file_request(&method, &path) {
				let res = service.call(req).await?;
				return Ok(res.map_into_left_body());
			}
			if rl_cfg.namespace == "projects"
				&& (is_icon_editor_file_request(&method, &path) || is_prefab_asset_request(&method, &path))
			{
				let res = service.call(req).await?;
				return Ok(res.map_into_left_body());
			}
			if rl_cfg.namespace == "auth-sensitive" && !is_sensitive_auth_request(&method, &path) {
				let res = service.call(req).await?;
				return Ok(res.map_into_left_body());
			}

			if let Some(ref ignore_key) = state.config.rate_limit_ignore_key {
				if let Some(provided) = req.headers().get("x-ratelimit-key").and_then(|v| v.to_str().ok()) {
					if constant_time_eq(provided, ignore_key.expose_secret()) {
						let res = service.call(req).await?;
						return Ok(res.map_into_left_body());
					}
				}
			}

			let safe_rpm = rl_cfg.requests_per_minute.max(1) as i64;
			let safe_burst = rl_cfg.burst_size.max(1) as i64;
			let emission_interval_ms = (60_000 / safe_rpm).max(1);

			let user_id = if !rl_cfg.by_ip {
				extract_bearer_token(req.request())
					.filter(|t| !t.starts_with(TOKEN_PREFIX_API))
					.and_then(|t| verify_access_token(&t, state.config.jwt_secret.expose_secret()))
					.map(|(uid, _)| uid)
			} else {
				None
			};

			let identifier = if let Some(uid) = user_id {
				format!("user:{uid}")
			} else {
				let ip = get_request_ip(req.request(), &state.config).unwrap_or_else(|| "unknown".to_string());
				format!("ip:{ip}")
			};

			let key = format!("rl:{}:{identifier}", rl_cfg.namespace);
			let now = now_ms();

			match state
				.redis
				.eval_rate_limit(
					RATE_LIMIT_SCRIPT,
					&key,
					now,
					emission_interval_ms,
					safe_burst,
					rl_cfg.expiry_seconds as i64,
				)
				.await
			{
				Ok(vals) => {
					let allowed = vals.first().copied().unwrap_or(0) == 1;
					let remaining = vals.get(1).copied().unwrap_or(0).max(0);
					let reset_after_ms = vals.get(2).copied().unwrap_or(0).max(0);
					let retry_after_ms = vals.get(3).copied().unwrap_or(0).max(0);

					let reset_secs = ((reset_after_ms + 999) / 1000).to_string();
					let retry_secs = ((retry_after_ms + 999) / 1000).to_string();

					if !allowed {
						let mut resp = HttpResponse::TooManyRequests().json(json!({
							"message": "Rate limit exceeded",
							"retryAfterMs": retry_after_ms,
						}));
						let headers = resp.headers_mut();
						if let Ok(v) = HeaderValue::from_str(&safe_burst.to_string()) {
							headers.insert(HeaderName::from_static("x-ratelimit-limit"), v);
						}
						headers.insert(HeaderName::from_static("x-ratelimit-remaining"), HeaderValue::from_static("0"));
						if let Ok(v) = HeaderValue::from_str(&reset_secs) {
							headers.insert(HeaderName::from_static("x-ratelimit-reset"), v);
						}
						if let Ok(v) = HeaderValue::from_str(&retry_secs) {
							headers.insert(HeaderName::from_static("retry-after"), v);
						}
						return Ok(req.into_response(resp).map_into_right_body());
					}

					let mut res = service.call(req).await?;
					let headers = res.headers_mut();
					if let Ok(v) = HeaderValue::from_str(&safe_burst.to_string()) {
						headers.insert(HeaderName::from_static("x-ratelimit-limit"), v);
					}
					if let Ok(v) = HeaderValue::from_str(&remaining.to_string()) {
						headers.insert(HeaderName::from_static("x-ratelimit-remaining"), v);
					}
					if let Ok(v) = HeaderValue::from_str(&reset_secs) {
						headers.insert(HeaderName::from_static("x-ratelimit-reset"), v);
					}
					Ok(res.map_into_left_body())
				}
				Err(_err) => {
					if rl_cfg.fail_closed {
						let mut resp = HttpResponse::build(StatusCode::SERVICE_UNAVAILABLE).json(json!({
							"message": "Service temporarily unavailable",
							"code": "dependency_unavailable",
						}));
						resp.headers_mut().insert(
							HeaderName::from_static("retry-after"),
							HeaderValue::from_static("1"),
						);
						return Ok(req.into_response(resp).map_into_right_body());
					}
					let mut res = service.call(req).await?;
					let headers = res.headers_mut();
					if let Ok(v) = HeaderValue::from_str(&safe_burst.to_string()) {
						headers.insert(HeaderName::from_static("x-ratelimit-limit"), v);
					}
					headers.insert(HeaderName::from_static("x-ratelimit-remaining"), HeaderValue::from_static("1"));
					headers.insert(HeaderName::from_static("x-ratelimit-reset"), HeaderValue::from_static("60"));
					Ok(res.map_into_left_body())
				}
			}
		})
	}
}