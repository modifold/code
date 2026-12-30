use crate::{
	clients::db::{row_i64, row_str},
	error::AppError,
	middleware::auth::AuthUser,
	state::AppState,
	utils::{cache::bump_cache_generation, project_cache::bump_project_cache_version},
};
use actix_web::{delete, post, web, HttpResponse};
use chrono::Utc;
use serde_json::json;

#[post("/{slug}/like")]
pub async fn like_project(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let ident = path.into_inner();
	let uid = auth.0.id;

	let proj = sqlx::query(
		"SELECT id, slug, user_id FROM projects WHERE (BINARY id = BINARY ? OR slug = ?) AND status = 'approved' LIMIT 1",
	)
	.bind(&ident)
	.bind(&ident)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Project not found"))?;

	let pid = row_str(&proj, "id");
	let pslug = row_str(&proj, "slug");
	let owner_id = row_i64(&proj, "user_id");

	let exists = sqlx::query("SELECT 1 FROM project_likes WHERE project_id = ? AND user_id = ? LIMIT 1")
		.bind(&pid)
		.bind(uid)
		.fetch_optional(&state.db)
		.await?
		.is_some();
	if exists {
		return Err(AppError::bad_request("You have already liked this project"));
	}

	let now = Utc::now().timestamp();
	sqlx::query("INSERT INTO project_likes (project_id, user_id, created_at) VALUES (?, ?, ?)")
		.bind(&pid)
		.bind(uid)
		.bind(now)
		.execute(&state.db)
		.await?;

	bump_cache_generation(&state.redis, "projects").await;
	bump_cache_generation(&state.redis, &format!("user_likes:{uid}")).await;
	sqlx::query("UPDATE projects SET followers = GREATEST(COALESCE(followers, 0), 0) + 1 WHERE id = ?")
		.bind(&pid)
		.execute(&state.db)
		.await?;

	if owner_id > 0 && owner_id != uid {
		sqlx::query(
			"INSERT INTO notification_events \
			 (recipient_user_id, actor_user_id, event_type, object_type, object_id, created_at) \
			 VALUES (?, ?, 'project_like', 'project', ?, ?) \
			 ON DUPLICATE KEY UPDATE created_at = VALUES(created_at)",
		)
		.bind(owner_id)
		.bind(uid)
		.bind(&pid)
		.bind(now)
		.execute(&state.db)
		.await?;
	}

	let count_row = sqlx::query("SELECT GREATEST(COALESCE(followers, 0), 0) AS followers FROM projects WHERE id = ?")
		.bind(&pid)
		.fetch_one(&state.db)
		.await?;
	let followers = row_i64(&count_row, "followers");

	bump_project_cache_version(&state.redis, &pslug).await;
	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"message": "Project liked",
		"followers": followers,
		"is_liked": true,
	})))
}

#[delete("/{slug}/like")]
pub async fn unlike_project(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let ident = path.into_inner();
	let uid = auth.0.id;

	let proj = sqlx::query(
		"SELECT id, slug, user_id FROM projects WHERE (BINARY id = BINARY ? OR slug = ?) AND status = 'approved' LIMIT 1",
	)
	.bind(&ident)
	.bind(&ident)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Project not found"))?;

	let pid = row_str(&proj, "id");
	let pslug = row_str(&proj, "slug");
	let owner_id = row_i64(&proj, "user_id");

	let exists = sqlx::query("SELECT 1 FROM project_likes WHERE project_id = ? AND user_id = ? LIMIT 1")
		.bind(&pid)
		.bind(uid)
		.fetch_optional(&state.db)
		.await?
		.is_some();
	if !exists {
		return Err(AppError::bad_request("You have not liked this project"));
	}

	let deleted = sqlx::query("DELETE FROM project_likes WHERE project_id = ? AND user_id = ?")
		.bind(&pid)
		.bind(uid)
		.execute(&state.db)
		.await?
		.rows_affected();

	bump_cache_generation(&state.redis, "projects").await;
	bump_cache_generation(&state.redis, &format!("user_likes:{uid}")).await;
	if deleted > 0 {
		sqlx::query("UPDATE projects SET followers = GREATEST(COALESCE(followers, 0) - 1, 0) WHERE id = ?")
			.bind(&pid)
			.execute(&state.db)
			.await?;
	}

	if owner_id > 0 && owner_id != uid {
		sqlx::query(
			"DELETE FROM notification_events \
			 WHERE recipient_user_id = ? AND actor_user_id = ? \
			 AND event_type = 'project_like' AND object_type = 'project' AND object_id = ?",
		)
		.bind(owner_id)
		.bind(uid)
		.bind(&pid)
		.execute(&state.db)
		.await?;
	}

	let count_row = sqlx::query("SELECT GREATEST(COALESCE(followers, 0), 0) AS followers FROM projects WHERE id = ?")
		.bind(&pid)
		.fetch_one(&state.db)
		.await?;
	let followers = row_i64(&count_row, "followers");

	bump_project_cache_version(&state.redis, &pslug).await;
	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"message": "Project unliked",
		"followers": followers,
		"is_liked": false,
	})))
}