#![recursion_limit = "256"]

pub mod clients;
pub mod config;
pub mod error;
pub mod middleware;
pub mod routes;
pub mod state;
pub mod utils;
pub mod worker;

use crate::{
	clients::{
		clickhouse::ClickHouseClient, db::create_mysql_pool, mail::Mailer, redis::RedisClient,
		storage::StorageClients, typesense::TypesenseClient,
	},
	config::Config,
	middleware::{
		observability::RequestObservability,
		rate_limit::{RateLimitConfig, RateLimiter},
	},
	state::AppState,
	utils::telemetry::TelemetrySink,
};
use actix_cors::Cors;
use actix_web::{
	error::{JsonPayloadError, PathError, QueryPayloadError},
	http::{header, Method, StatusCode},
	middleware::NormalizePath,
	web, App, HttpResponse, HttpServer,
};
use actix_web_prom::PrometheusMetricsBuilder;
use prometheus::Registry;
use secrecy::ExposeSecret;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use tracing_subscriber::{fmt, EnvFilter};

pub fn init_tracing(default_filter: &str, log_format: &str) {
	let filter = EnvFilter::try_from_default_env()
		.or_else(|_| EnvFilter::try_new(default_filter))
		.unwrap_or_else(|_| EnvFilter::new("info"));

	if log_format.eq_ignore_ascii_case("json") {
		let _ = fmt()
			.with_env_filter(filter)
			.with_target(true)
			.with_file(true)
			.with_line_number(true)
			.json()
			.try_init();
	} else {
		let _ = fmt()
			.with_env_filter(filter)
			.with_target(true)
			.with_file(true)
			.with_line_number(true)
			.try_init();
	}
}

pub async fn build_app_state(config: Arc<Config>) -> anyhow::Result<AppState> {
	let http = reqwest::Client::builder()
		.timeout(Duration::from_secs(30))
		.user_agent("ModifoldCronusRust/0.1")
		.build()?;

	let db = create_mysql_pool(&config).await?;
	let redis = RedisClient::connect(config.redis_url.expose_secret(), config.redis_prefix.clone()).await;

	let clickhouse = if config.has_clickhouse() {
		Some(ClickHouseClient::new(
			http.clone(),
			config.clickhouse_url.clone().unwrap(),
			config.clickhouse_db.clone().unwrap(),
			config.clickhouse_user.clone().unwrap(),
			config.clickhouse_password.as_ref().unwrap().expose_secret().to_string(),
		))
	} else {
		None
	};

	let typesense = TypesenseClient::new(
		http.clone(),
		config.typesense_url.clone(),
		config.typesense_api_key.as_ref().map(|s| s.expose_secret().to_string()),
	);

	let storage = StorageClients::from_config(&config);
	let mailer = Mailer::from_config(&config);
	let metrics_registry = Registry::new();
	let telemetry = TelemetrySink::start(clickhouse.clone(), db.clone(), &metrics_registry);

	Ok(AppState::new(
		config,
		db,
		redis,
		clickhouse,
		typesense,
		storage,
		mailer,
		http,
		telemetry,
		metrics_registry,
	))
}

pub fn build_cors(config: &Config) -> Cors {
	let mut credential_origins: HashSet<String> = [
		"https://modifold.com",
		"https://www.modifold.com",
		"http://localhost:3000",
		"http://127.0.0.1:3000",
	]
	.into_iter()
	.map(str::to_string)
	.collect();

	for part in config.frontend_base_raw.split(',') {
		let trimmed = part.trim().trim_end_matches('/');
		if !trimmed.is_empty() {
			credential_origins.insert(trimmed.to_string());
		}
	}

	let origins = Arc::new(credential_origins);
	Cors::default()
		.allowed_origin_fn(move |origin, _req_head| {
			let _ = &origins;
			let _ = origin;
			true
		})
		.allowed_methods(vec![
			Method::GET,
			Method::POST,
			Method::OPTIONS,
			Method::PATCH,
			Method::DELETE,
			Method::PUT,
		])
		.allowed_headers(vec![
			header::HeaderName::from_static("dnt"),
			header::USER_AGENT,
			header::HeaderName::from_static("x-requested-with"),
			header::IF_MODIFIED_SINCE,
			header::CACHE_CONTROL,
			header::CONTENT_TYPE,
			header::RANGE,
			header::AUTHORIZATION,
			header::HeaderName::from_static("x-request-id"),
		])
		.expose_headers(vec![
			header::CONTENT_LENGTH,
			header::CONTENT_RANGE,
			header::RETRY_AFTER,
			header::HeaderName::from_static("x-request-id"),
		])
		.supports_credentials()
		.max_age(3600)
}

pub async fn run_server(state: AppState) -> std::io::Result<()> {
	let port = state.config.server_port;
	let workers = state.config.actix_workers;
	let body_limit = state.config.max_body_bytes;
	let global_rl = RateLimitConfig::global(state.config.rate_limit_rpm, state.config.rate_limit_burst);
	let prometheus = PrometheusMetricsBuilder::new("cronus")
		.registry(state.metrics_registry.clone())
		.endpoint("/metrics")
		.exclude("/metrics")
		.exclude("/health")
		.exclude("/ready")
		.build()
		.map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
	let server_cfg = Arc::clone(&state.config);
	let shared_state = web::Data::new(state);

	let mut server = HttpServer::new(move || {
		let cfg = &shared_state.config;
		let cors = build_cors(cfg);

		App::new()
			.app_data(shared_state.clone())
			.app_data(
				web::JsonConfig::default()
					.limit(body_limit)
					.error_handler(|err, _req| {
						let msg = err.to_string();
						let status = if matches!(
							&err,
							JsonPayloadError::Overflow { .. }
								| JsonPayloadError::Payload(actix_web::error::PayloadError::Overflow)
						) || msg.contains("larger than allowed")
						{
							StatusCode::PAYLOAD_TOO_LARGE
						} else {
							StatusCode::BAD_REQUEST
						};
						actix_web::error::InternalError::from_response(
							err,
							HttpResponse::build(status)
								.json(serde_json::json!({ "message": msg })),
						)
						.into()
					}),
			)
			.app_data(web::QueryConfig::default().error_handler(|err: QueryPayloadError, _req| {
				let msg = err.to_string();
				actix_web::error::InternalError::from_response(
					err,
					HttpResponse::BadRequest().json(serde_json::json!({ "message": msg })),
				)
				.into()
			}))
			.app_data(web::PathConfig::default().error_handler(|err: PathError, _req| {
				let msg = err.to_string();
				actix_web::error::InternalError::from_response(
					err,
					HttpResponse::BadRequest().json(serde_json::json!({ "message": msg })),
				)
				.into()
			}))
			.app_data(web::PayloadConfig::default().limit(body_limit))
			.wrap(NormalizePath::trim())
			.wrap(RateLimiter::new(global_rl.clone()))
			.wrap(cors)
			.wrap(RequestObservability)
			.wrap(prometheus.clone())
			.wrap(sentry_actix::Sentry::new())
			.service(routes::system::health)
			.service(routes::system::ready)
			.configure(routes::internal::configure)
			.configure(|c| routes::configure(c, &server_cfg))
	})
	.keep_alive(Duration::from_secs(65))
	.client_request_timeout(Duration::from_secs(600))
	.bind(("0.0.0.0", port))?;

	if let Some(w) = workers {
		server = server.workers(w);
	}

	tracing::info!(port, "cronus-rust HTTP server listening");
	server.run().await
}