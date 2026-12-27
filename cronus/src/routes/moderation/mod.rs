pub mod analytics;
pub mod projects;
pub mod technical;
pub mod users;

use actix_web::web;

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(web::scope("/users").configure(users::configure))
		.service(web::scope("/project-analytics").configure(analytics::configure_project_analytics))
		.service(technical::argus_version_report)
		.service(technical::list_technical_review)
		.service(technical::decide_technical_review)
		.service(analytics::get_moderation_analytics)
		.service(analytics::get_beszel_analytics)
		.service(projects::list_reports)
		.service(projects::decide_report)
		.service(projects::list_moderation_projects)
		.service(projects::moderate_project);
}