pub mod email;
pub mod providers;
pub mod recovery;
pub mod two_factor;

use crate::middleware::rate_limit::{RateLimitConfig, RateLimiter};
use actix_web::web;

pub fn configure(cfg: &mut web::ServiceConfig) {
	let auth_rl = RateLimitConfig::auth_sensitive();
	cfg.service(
		web::scope("")
			.wrap(RateLimiter::new(auth_rl))
			.configure(recovery::configure)
			.configure(email::configure)
			.configure(two_factor::configure)
			.configure(providers::configure),
	);
}