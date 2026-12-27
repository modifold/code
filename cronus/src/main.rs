use cronus_rust::{
	build_app_state, config::Config, init_tracing, run_server, utils::telemetry::init_sentry,
};
use std::sync::Arc;

#[cfg(target_os = "linux")]
#[global_allocator]
static ALLOC: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

#[cfg(target_os = "linux")]
#[export_name = "malloc_conf"]
pub static MALLOC_CONF: &std::ffi::CStr = c"prof:true,prof_active:true,lg_prof_sample:19";

fn main() -> anyhow::Result<()> {
	let config = Arc::new(Config::from_env());
	init_tracing(&config.rust_log, &config.log_format);
	let _sentry_guard = init_sentry(&config);

	actix_web::rt::System::new().block_on(async move {
		let state = build_app_state(config).await?;
		if let Err(err) = state.storage.validate_public() {
			tracing::warn!(error = %err, "Public S3 storage is not configured");
		}
		cronus_rust::routes::discover::initialize_discover(&state).await;

		run_server(state).await?;
		Ok(())
	})
}