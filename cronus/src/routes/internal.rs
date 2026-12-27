use crate::{
	state::AppState,
	utils::{downloads::count_cdn_download, security::constant_time_eq},
};
use actix_web::{http::StatusCode, web, HttpRequest, HttpResponse};
use secrecy::ExposeSecret;

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(web::resource("/internal/downloads/count").to(count_download))
		.service(web::resource("/internal/pprof/heap").route(web::get().to(pprof_heap)));
}

async fn count_download(req: HttpRequest, state: web::Data<AppState>) -> HttpResponse {
	match count_cdn_download(&req, &state).await {
		Ok((status, body)) => HttpResponse::build(StatusCode::from_u16(status).unwrap_or(StatusCode::OK)).json(body),
		Err(err) => {
			tracing::error!(error = %err, "Error counting CDN download");
			HttpResponse::InternalServerError().json(serde_json::json!({
				"success": false,
				"counted": false,
				"reason": "internal_error",
				"error": err.to_string(),
			}))
		}
	}
}

async fn pprof_heap(req: HttpRequest, state: web::Data<AppState>) -> HttpResponse {
	let expected = state.config.internal_downloads_secret.expose_secret();
	let provided = req
		.headers()
		.get("x-internal-secret")
		.and_then(|v| v.to_str().ok())
		.unwrap_or("");
	if expected.is_empty() || !constant_time_eq(provided, expected) {
		return HttpResponse::Forbidden().json(serde_json::json!({ "message": "Forbidden" }));
	}

	#[cfg(target_os = "linux")]
	{
		let Some(prof_ctl) = jemalloc_pprof::PROF_CTL.as_ref() else {
			return HttpResponse::ServiceUnavailable().json(serde_json::json!({
				"message": "jemalloc profiler is not enabled"
			}));
		};
		let mut ctl = prof_ctl.lock().await;
		if !ctl.activated() {
			return HttpResponse::ServiceUnavailable().json(serde_json::json!({
				"message": "jemalloc profiler is not activated"
			}));
		}
		match ctl.dump_flamegraph() {
			Ok(svg) => HttpResponse::Ok()
				.content_type("image/svg+xml; charset=utf-8")
				.body(svg),
			Err(err) => HttpResponse::InternalServerError().json(serde_json::json!({
				"message": format!("Failed to dump heap flamegraph: {err}")
			})),
		}
	}

	#[cfg(not(target_os = "linux"))]
	{
		HttpResponse::NotImplemented().json(serde_json::json!({
			"message": "jemalloc heap profiling is only available on Linux"
		}))
	}
}