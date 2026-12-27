use crate::{state::AppState, utils::sanitize::sanitize_external_url};
use actix_web::{get, http::StatusCode, web, HttpResponse};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

#[derive(Deserialize)]
pub struct MarkdownImageQuery {
	pub url: Option<String>,
}

#[get("/markdown-image")]
pub async fn proxy_markdown_image(
	query: web::Query<MarkdownImageQuery>,
	state: web::Data<AppState>,
) -> HttpResponse {
	let Some(target_url) = query.url.as_deref().and_then(sanitize_external_url) else {
		return HttpResponse::BadRequest().json(json!({ "error": "invalid_image_url" }));
	};

	let encoded: String =
		url::form_urlencoded::byte_serialize(target_url.as_bytes()).collect();
	let proxy_url = format!("https://wsrv.nl/?url={encoded}");

	let resp = match state
		.http
		.get(&proxy_url)
		.header("Accept", "image/*")
		.header("User-Agent", "ModifoldMediaProxy/1.0")
		.timeout(Duration::from_secs(10))
		.send()
		.await
	{
		Ok(r) => r,
		Err(err) => {
			let status = if err.is_timeout() {
				StatusCode::GATEWAY_TIMEOUT
			} else {
				StatusCode::BAD_GATEWAY
			};
			return HttpResponse::build(status).json(json!({ "error": "image_proxy_unavailable" }));
		}
	};

	if !resp.status().is_success() {
		let st = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
		return HttpResponse::build(st).json(json!({ "error": "image_proxy_failed" }));
	}

	let ct = resp
		.headers()
		.get("content-type")
		.and_then(|v| v.to_str().ok())
		.unwrap_or("")
		.to_string();
	let ct_lower = ct.to_lowercase();
	let is_supported = ct_lower.starts_with("image/gif")
		|| ct_lower.starts_with("image/jpeg")
		|| ct_lower.starts_with("image/png")
		|| ct_lower.starts_with("image/webp")
		|| ct_lower.starts_with("image/avif");
	if !is_supported {
		return HttpResponse::UnsupportedMediaType()
			.json(json!({ "error": "unsupported_content_type" }));
	}

	let cache_control = resp
		.headers()
		.get("cache-control")
		.and_then(|v| v.to_str().ok())
		.unwrap_or("public, max-age=300, s-maxage=3600")
		.to_string();
	let etag = resp
		.headers()
		.get("etag")
		.and_then(|v| v.to_str().ok())
		.map(str::to_string);
	let last_modified = resp
		.headers()
		.get("last-modified")
		.and_then(|v| v.to_str().ok())
		.map(str::to_string);

	let bytes = match resp.bytes().await {
		Ok(b) => b,
		Err(_) => {
			return HttpResponse::BadGateway().json(json!({ "error": "image_proxy_unavailable" }))
		}
	};
	if bytes.len() > 20 * 1024 * 1024 {
		return HttpResponse::BadGateway().json(json!({ "error": "image_proxy_unavailable" }));
	}

	let mut builder = HttpResponse::Ok();
	builder.insert_header(("Content-Type", ct));
	builder.insert_header(("Cache-Control", cache_control));
	builder.insert_header(("X-Content-Type-Options", "nosniff"));
	if let Some(e) = etag {
		builder.insert_header(("ETag", e));
	}
	if let Some(lm) = last_modified {
		builder.insert_header(("Last-Modified", lm));
	}
	builder.body(bytes)
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(proxy_markdown_image);
}