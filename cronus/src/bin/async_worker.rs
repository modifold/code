use actix_web::{get, web, App, HttpResponse, HttpServer};
use cronus_rust::{
	build_app_state, config::Config, init_tracing, state::AppState,
	utils::telemetry::init_sentry, worker::run_worker,
};
use std::sync::{
	atomic::{AtomicBool, Ordering},
	Arc,
};

#[cfg(target_os = "linux")]
#[global_allocator]
static ALLOC: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

#[cfg(target_os = "linux")]
#[export_name = "malloc_conf"]
pub static MALLOC_CONF: &std::ffi::CStr = c"prof:true,prof_active:true,lg_prof_sample:19";

struct WorkerHealthState {
	app: Arc<AppState>,
	stopping: Arc<AtomicBool>,
}

#[get("/ready")]
async fn worker_ready(data: web::Data<WorkerHealthState>) -> HttpResponse {
	if data.stopping.load(Ordering::Relaxed) {
		return HttpResponse::ServiceUnavailable().finish();
	}
	
	match sqlx::query("SELECT id FROM async_jobs LIMIT 1")
		.fetch_optional(&data.app.db)
		.await
	{
		Ok(_) => HttpResponse::Ok().finish(),
		Err(_) => HttpResponse::ServiceUnavailable().finish(),
	}
}

#[get("/health")]
async fn worker_health(data: web::Data<WorkerHealthState>) -> HttpResponse {
	if data.stopping.load(Ordering::Relaxed) {
		HttpResponse::ServiceUnavailable().finish()
	} else {
		HttpResponse::Ok().finish()
	}
}

fn main() -> anyhow::Result<()> {
	let config = Arc::new(Config::from_env());
	init_tracing(&config.rust_log, &config.log_format);
	let _sentry_guard = init_sentry(&config);

	actix_web::rt::System::new().block_on(async move {
		let state = Arc::new(build_app_state(Arc::clone(&config)).await?);
		sqlx::query("SELECT id FROM async_jobs LIMIT 1")
			.fetch_optional(&state.db)
			.await?;

		let stopping = Arc::new(AtomicBool::new(false));
		let stopping_sig = Arc::clone(&stopping);

		tokio::spawn(async move {
			let _ = tokio::signal::ctrl_c().await;
			tracing::info!("[async-worker] received shutdown signal, stopping");
			stopping_sig.store(true, Ordering::Relaxed);
		});

		if let Ok(port_str) = std::env::var("WORKER_HEALTH_PORT") {
			if let Ok(port) = port_str.trim().parse::<u16>() {
				if port > 0 {
					let hs = web::Data::new(WorkerHealthState {
						app: Arc::clone(&state),
						stopping: Arc::clone(&stopping),
					});
					let server = HttpServer::new(move || {
						App::new()
							.app_data(hs.clone())
							.service(worker_ready)
							.service(worker_health)
					})
					.bind(("127.0.0.1", port))?
					.workers(1)
					.run();
					tokio::spawn(server);
				}
			}
		}

		tracing::info!("[async-worker] started");
		run_worker(Arc::clone(&state), Arc::clone(&stopping)).await;
		tracing::info!("[async-worker] stopped");
		Ok(())
	})
}