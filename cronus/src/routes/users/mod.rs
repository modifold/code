pub mod profile;
pub mod relations;

use actix_web::web;

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(profile::update_me)
		.service(profile::delete_me)
		.service(profile::update_profile_badge)
		.service(profile::check_slug_availability)
		.service(profile::get_my_likes)
		.service(profile::search_users)
		.service(relations::get_user_projects)
		.service(relations::get_user_follows)
		.service(relations::get_user_organizations)
		.service(relations::get_user_achievements)
		.service(profile::get_user_support)
		.service(profile::get_user_profile);
}