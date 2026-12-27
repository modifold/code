use crate::{
	clients::db::row_i64,
	error::AppError,
	middleware::auth::AuthUser,
	state::AppState,
	utils::achievements::{award_achievement_to_user, codes},
};
use actix_web::{get, post, web, HttpResponse};
use serde_json::{json, Value};

const VERIFICATION_MIN_DOWNLOADS: i64 = 500;
const VERIFICATION_MIN_PROJECTS: i64 = 3;

async fn get_eligibility(db: &sqlx::MySqlPool, user_id: i64) -> Result<(bool, Value), AppError> {
	let rows = sqlx::query(
		"SELECT downloads FROM projects WHERE user_id = ? AND status = 'approved'",
	)
	.bind(user_id)
	.fetch_all(db)
	.await?;

	let published = rows.len() as i64;
	let total_downloads: i64 = rows
		.iter()
		.map(|r| row_i64(r, "downloads").max(0))
		.sum();
	let has_projects = published >= VERIFICATION_MIN_PROJECTS;
	let has_downloads = total_downloads >= VERIFICATION_MIN_DOWNLOADS;
	let eligible = has_projects && has_downloads;

	Ok((
		eligible,
		json!({
			"publishedProjects": published,
			"totalDownloads": total_downloads,
			"requirements": {
				"minProjects": VERIFICATION_MIN_PROJECTS,
				"minDownloads": VERIFICATION_MIN_DOWNLOADS,
			},
			"checks": {
				"projects": has_projects,
				"downloads": has_downloads,
			},
			"eligible": eligible,
		}),
	))
}

#[get("/me")]
pub async fn get_my_verification(
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let row = sqlx::query("SELECT id, isVerified FROM users WHERE id = ?")
		.bind(auth.0.id)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("User not found"))?;

	let (_, eligibility) = get_eligibility(&state.db, auth.0.id).await?;
	let is_verified = if row_i64(&row, "isVerified") == 1 { 1 } else { 0 };

	Ok(HttpResponse::Ok().json(json!({
		"isVerified": is_verified,
		"request": null,
		"eligibility": eligibility,
	})))
}

#[post("/request")]
pub async fn request_verification(
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let mut tx = state.db.begin().await?;
	let user = sqlx::query("SELECT id, isVerified FROM users WHERE id = ? FOR UPDATE")
		.bind(auth.0.id)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or_else(|| AppError::not_found("User not found"))?;

	if row_i64(&user, "isVerified") == 1 {
		return Err(AppError::bad_request("User already verified"));
	}

	let (eligible, eligibility) = get_eligibility(&state.db, auth.0.id).await?;
	if !eligible {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "message": "Requirements not met", "eligibility": eligibility }),
		));
	}

	award_achievement_to_user(
		&state.db,
		auth.0.id,
		codes::CREATOR,
		None,
		None,
		None,
		None,
	)
	.await;

	let awards = sqlx::query(
		"SELECT ua.id FROM user_achievements ua \
		 INNER JOIN achievements a ON a.id = ua.achievement_id \
		 WHERE ua.user_id = ? AND a.code = ? AND a.is_active = 1",
	)
	.bind(auth.0.id)
	.bind(codes::CREATOR)
	.fetch_all(&mut *tx)
	.await?;

	if awards.is_empty() {
		return Err(AppError::internal(
			"Creator achievement is missing; apply migration 008_creator_badge_achievement.sql",
		));
	}

	sqlx::query("UPDATE users SET isVerified = 1 WHERE id = ?")
		.bind(auth.0.id)
		.execute(&mut *tx)
		.await?;
	tx.commit().await?;

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(get_my_verification).service(request_verification);
}