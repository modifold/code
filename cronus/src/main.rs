use cronus_rust::{build_app_state, config::Config, init_tracing, run_server};
use std::sync::Arc;

#[cfg(target_os = "linux")]
#[global_allocator]
static ALLOC: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

#[cfg(target_os = "linux")]
#[export_name = "malloc_conf"]
pub static MALLOC_CONF: &std::ffi::CStr = c"prof:true,prof_active:true,lg_prof_sample:19";

#[actix_web::main]
async fn main() -> anyhow::Result<()> {
	let config = Arc::new(Config::from_env());
	init_tracing(&config.rust_log);

	let state = build_app_state(config).await?;
	if let Err(err) = state.storage.validate_public() {
		tracing::warn!(error = %err, "Public S3 storage is not configured");
	}
	cronus_rust::routes::discover::initialize_discover(&state).await;

	run_server(state).await?;
	Ok(())
}