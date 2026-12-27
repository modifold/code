use crate::{
	middleware::client_ip::{get_request_country_code, get_request_ip},
	state::AppState,
	utils::telemetry::HttpRequestLogRow,
};
use actix_web::{
	dev::{forward_ready, Service, ServiceRequest, ServiceResponse, Transform},
	http::header::{HeaderName, HeaderValue},
	web, Error, HttpMessage,
};
use chrono::Utc;
use futures_util::future::LocalBoxFuture;
use once_cell::sync::Lazy;
use regex::Regex;
use std::future::{ready, Ready};
use std::rc::Rc;
use std::time::Instant;
use uuid::Uuid;

static REQUEST_ID_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Za-z0-9._:-]{1,128}$").unwrap());

#[derive(Clone, Debug)]
pub struct RequestId(pub String);

pub struct RequestObservability;

impl<S, B> Transform<S, ServiceRequest> for RequestObservability
where
	S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
	S::Future: 'static,
	B: 'static,
{
	type Response = ServiceResponse<B>;
	type Error = Error;
	type InitError = ();
	type Transform = RequestObservabilityMiddleware<S>;
	type Future = Ready<Result<Self::Transform, Self::InitError>>;

	fn new_transform(&self, service: S) -> Self::Future {
		ready(Ok(RequestObservabilityMiddleware {
			service: Rc::new(service),
		}))
	}
}

pub struct RequestObservabilityMiddleware<S> {
	service: Rc<S>,
}

impl<S, B> Service<ServiceRequest> for RequestObservabilityMiddleware<S>
where
	S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
	S::Future: 'static,
	B: 'static,
{
	type Response = ServiceResponse<B>;
	type Error = Error;
	type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

	forward_ready!(service);

	fn call(&self, req: ServiceRequest) -> Self::Future {
		let service = Rc::clone(&self.service);
		let request_id = req
			.headers()
			.get("x-request-id")
			.and_then(|v| v.to_str().ok())
			.filter(|s| REQUEST_ID_RE.is_match(s))
			.map(str::to_string)
			.unwrap_or_else(|| Uuid::new_v4().to_string());

		req.extensions_mut().insert(RequestId(request_id.clone()));
		let method = req.method().to_string();
		let path = req.path().to_string();
		let route = req.match_pattern().unwrap_or_else(|| path.clone());
		let user_agent = req
			.headers()
			.get("user-agent")
			.and_then(|v| v.to_str().ok())
			.unwrap_or("")
			.chars()
			.take(256)
			.collect::<String>();
		let referer = req
			.headers()
			.get("referer")
			.and_then(|v| v.to_str().ok())
			.unwrap_or("")
			.chars()
			.take(256)
			.collect::<String>();
		let state = req.app_data::<web::Data<AppState>>().cloned();
		let (client_ip, country) = if let Some(ref st) = state {
			(
				get_request_ip(req.request(), &st.config).unwrap_or_default(),
				get_request_country_code(req.request(), &st.config).unwrap_or_default(),
			)
		} else {
			(String::new(), String::new())
		};
		let started = Instant::now();

		Box::pin(async move {
			let mut res = service.call(req).await?;
			let duration_ms = started.elapsed().as_secs_f64() * 1000.0;
			let status = res.status().as_u16();

			if let Ok(val) = HeaderValue::from_str(&request_id) {
				res.headers_mut().insert(HeaderName::from_static("x-request-id"), val);
			}

			if let Some(ref st) = state {
				if !matches!(path.as_str(), "/metrics" | "/health" | "/ready") {
					st.telemetry.record_http_request(HttpRequestLogRow {
						ts: Utc::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
						request_id: request_id.clone(),
						method: method.clone(),
						route: route.clone(),
						path: path.clone(),
						status,
						duration_ms,
						country: country.clone(),
						client_ip: client_ip.clone(),
						user_agent,
						referer,
					});
				}
			}

			if status >= 500 {
				tracing::error!(
					request_id = %request_id,
					method = %method,
					path = %path,
					status,
					country = %country,
					duration_ms = format_args!("{duration_ms:.2}"),
					"HTTP request completed"
				);
				sentry::with_scope(
					|scope| {
						scope.set_tag("request_id", &request_id);
						scope.set_tag("method", &method);
						scope.set_tag("route", &route);
						scope.set_tag("status", status.to_string());
						if !country.is_empty() {
							scope.set_tag("country", &country);
						}
					},
					|| {
						sentry::capture_message(
							&format!("HTTP {status} on {method} {route}"),
							sentry::Level::Error,
						);
					},
				);
			} else if status >= 400 {
				tracing::debug!(
					request_id = %request_id,
					method = %method,
					path = %path,
					status,
					duration_ms = format_args!("{duration_ms:.2}"),
					"HTTP client error"
				);
			}

			Ok(res)
		})
	}
}