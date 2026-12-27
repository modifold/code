use actix_web::{
	dev::{forward_ready, Service, ServiceRequest, ServiceResponse, Transform},
	http::header::{HeaderName, HeaderValue},
	Error, HttpMessage,
};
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
		let started = Instant::now();

		Box::pin(async move {
			let mut res = service.call(req).await?;
			let duration_ms = started.elapsed().as_secs_f64() * 1000.0;
			let status = res.status().as_u16();

			if let Ok(val) = HeaderValue::from_str(&request_id) {
				res.headers_mut().insert(HeaderName::from_static("x-request-id"), val);
			}

			if status >= 500 {
				tracing::error!(
					request_id = %request_id,
					method = %method,
					path = %path,
					status,
					duration_ms = format_args!("{duration_ms:.2}"),
					"HTTP request completed"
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