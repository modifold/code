use crate::{
	clients::db::row_opt_str,
	error::AppError,
	state::AppState,
};
use sqlx::MySqlPool;

pub async fn get_user_role(db: &MySqlPool, user_id: i64) -> Result<Option<String>, AppError> {
	let row = sqlx::query("SELECT isRole FROM users WHERE id = ? LIMIT 1")
		.bind(user_id)
		.fetch_optional(db)
		.await?;
	Ok(row.and_then(|r| row_opt_str(&r, "isRole")))
}

pub fn is_moderator_role(role: Option<&str>) -> bool {
	matches!(role, Some("moderator") | Some("admin"))
}

pub async fn require_moderator(state: &AppState, user_id: i64) -> Result<String, AppError> {
	let role = get_user_role(&state.db, user_id).await?;
	match role.as_deref() {
		Some("moderator") | Some("admin") => Ok(role.unwrap_or_default()),
		_ => Err(AppError::forbidden("Moderator access required")),
	}
}