pub mod analytics;
pub mod api_tokens;
pub mod auth;
pub mod bans;
pub mod discover;
pub mod icon_editor;
pub mod images;
pub mod imports;
pub mod internal;
pub mod launcher;
pub mod media;
pub mod mod_jams;
pub mod moderation;
pub mod notifications;
pub mod organizations;
pub mod prefabs;
pub mod projects;
pub mod recommended;
pub mod reports;
pub mod subscriptions;
pub mod system;
pub mod tags;
pub mod users;
pub mod verification;
pub mod versions;

use crate::{
	config::Config,
	middleware::rate_limit::{RateLimitConfig, RateLimiter},
};
use actix_web::web;

fn configure_api_routes(cfg: &mut web::ServiceConfig, config: &Config) {
	let projects_rl = RateLimitConfig::projects(
		config.rate_limit_projects_rpm,
		config.rate_limit_projects_burst,
	);
	let imports_rl = RateLimitConfig::imports(
		config.rate_limit_imports_rpm,
		config.rate_limit_imports_burst,
	);
	let launcher_rl = RateLimitConfig::launcher(
		config.rate_limit_launcher_rpm,
		config.rate_limit_launcher_burst,
	);

	cfg.service(
		web::scope("/discover")
			.wrap(RateLimiter::new(projects_rl.clone()))
			.configure(discover::configure),
	)
	.service(
		web::scope("/version")
			.wrap(RateLimiter::new(projects_rl.clone()))
			.configure(versions::configure),
	)
	.service(
		web::scope("/image")
			.wrap(RateLimiter::new(projects_rl.clone()))
			.configure(images::configure),
	)
	.service(
		web::scope("/prefabs")
			.wrap(RateLimiter::new(projects_rl.clone()))
			.configure(prefabs::configure),
	)
	.service(
		web::scope("/icon-editor")
			.wrap(RateLimiter::new(projects_rl.clone()))
			.configure(icon_editor::configure),
	)
	.service(
		web::scope("/projects")
			.wrap(RateLimiter::new(projects_rl))
			.configure(projects::configure),
	)
	.service(
		web::scope("/launcher")
			.wrap(RateLimiter::new(launcher_rl))
			.configure(launcher::configure),
	)
	.service(
		web::scope("/imports")
			.wrap(RateLimiter::new(imports_rl))
			.configure(imports::configure),
	)
	.service(web::scope("/auth").configure(auth::configure))
	.service(web::scope("/users").configure(users::configure))
	.service(web::scope("/api-tokens").configure(api_tokens::configure))
	.service(web::scope("/verification").configure(verification::configure))
	.service(web::scope("/bans").configure(bans::configure))
	.service(web::scope("/subscriptions").configure(subscriptions::configure))
	.service(web::scope("/organizations").configure(organizations::configure))
	.service(web::scope("/mod-jams").configure(mod_jams::configure))
	.service(web::scope("/notifications").configure(notifications::configure))
	.service(web::scope("/moderation").configure(moderation::configure))
	.service(web::scope("/reports").configure(reports::configure))
	.service(web::scope("/tags").configure(tags::configure))
	.service(web::scope("/media").configure(media::configure))
	.service(web::scope("/recommended").configure(recommended::configure))
	.service(web::scope("/analytics").configure(analytics::configure));
}

pub fn configure(cfg: &mut web::ServiceConfig, config: &Config) {
	configure_api_routes(cfg, config);
	cfg.service(web::scope("/v2").configure(|c| configure_api_routes(c, config)))
		.service(web::scope("/v1").configure(|c| configure_api_routes(c, config)));
}