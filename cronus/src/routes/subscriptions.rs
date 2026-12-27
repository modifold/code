use crate::{
	clients::db::row_i64,
	error::AppError,
	middleware::auth::AuthUser,
	state::AppState,
};
use actix_web::{delete, get, post, web, HttpResponse};
use chrono::Utc;
use serde_json::{json, Value};

#[get("/{userId}")]
pub async fn check_subscription(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let user_id = path.into_inner();
	let row = sqlx::query("SELECT id FROM subs WHERE userid = ? AND author_id = ? LIMIT 1")
		.bind(&user_id)
		.bind(auth.0.id)
		.fetch_optional(&state.db)
		.await?;

	Ok(HttpResponse::Ok().json(json!({
		"isSubscribed": row.is_some(),
		"subscriptionId": row.map(|r| row_i64(&r, "id")),
	})))
}

#[post("")]
pub async fn create_subscription(
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let target_user_id = body
		.get("userId")
		.and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
		.ok_or_else(|| AppError::bad_request("userId is required"))?;
	let subscriber_id = auth.0.id;
	let now = Utc::now().timestamp();

	let mut tx = state.db.begin().await?;
	let sub_row = sqlx::query("SELECT id FROM users WHERE id = ? FOR UPDATE")
		.bind(subscriber_id)
		.fetch_optional(&mut *tx)
		.await?;
	if sub_row.is_none() {
		return Err(AppError::unauthorized("User not found"));
	}

	let existing = sqlx::query("SELECT id FROM subs WHERE userid = ? AND author_id = ? LIMIT 1")
		.bind(target_user_id)
		.bind(subscriber_id)
		.fetch_optional(&mut *tx)
		.await?;
	if existing.is_some() {
		return Err(AppError::bad_request("You are already subscribed"));
	}

	let res = sqlx::query("INSERT INTO subs (userid, author_id, type, date) VALUES (?, ?, 'user', ?)")
		.bind(target_user_id)
		.bind(subscriber_id)
		.bind(now)
		.execute(&mut *tx)
		.await?;

	if target_user_id != subscriber_id {
		sqlx::query(
			"INSERT INTO notification_events \
			 (recipient_user_id, actor_user_id, event_type, object_type, object_id, created_at) \
			 VALUES (?, ?, 'follow', 'user', '', ?) \
			 ON DUPLICATE KEY UPDATE created_at = VALUES(created_at)",
		)
		.bind(target_user_id)
		.bind(subscriber_id)
		.bind(now)
		.execute(&mut *tx)
		.await?;
	}

	tx.commit().await?;
	Ok(HttpResponse::Ok().json(json!({ "subscriptionId": res.last_insert_id() })))
}

#[delete("/{id}")]
pub async fn delete_subscription(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let sub_id = path.into_inner();
	let subscriber_id = auth.0.id;

	let mut tx = state.db.begin().await?;
	let _ = sqlx::query("SELECT id FROM users WHERE id = ? FOR UPDATE")
		.bind(subscriber_id)
		.fetch_optional(&mut *tx)
		.await?;

	let sub = sqlx::query("SELECT userid FROM subs WHERE id = ? AND author_id = ? LIMIT 1")
		.bind(&sub_id)
		.bind(subscriber_id)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or_else(|| AppError::not_found("Subscription not found"))?;
	let target_user_id = row_i64(&sub, "userid");

	sqlx::query("DELETE FROM subs WHERE id = ? AND author_id = ?")
		.bind(&sub_id)
		.bind(subscriber_id)
		.execute(&mut *tx)
		.await?;

	let remaining = sqlx::query("SELECT id FROM subs WHERE userid = ? AND author_id = ? LIMIT 1")
		.bind(target_user_id)
		.bind(subscriber_id)
		.fetch_optional(&mut *tx)
		.await?;

	if remaining.is_none() {
		sqlx::query(
			"DELETE FROM notification_events \
			 WHERE recipient_user_id = ? AND actor_user_id = ? \
			 AND event_type = 'follow' AND object_type = 'user' AND object_id = ''",
		)
		.bind(target_user_id)
		.bind(subscriber_id)
		.execute(&mut *tx)
		.await?;
	}

	tx.commit().await?;
	Ok(HttpResponse::Ok().json(json!({ "message": "Subscription deleted" })))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(check_subscription)
		.service(create_subscription)
		.service(delete_subscription);
}