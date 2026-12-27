use crate::{error::AppError, utils::async_jobs::enqueue_job_tx};
use serde_json::json;
use sqlx::{MySql, MySqlPool, Transaction};

pub async fn insert_notification_row(
	db: &MySqlPool,
	recipient_user_id: i64,
	actor_user_id: i64,
	event_type: &str,
	object_type: &str,
	object_id: &str,
	created_at: i64,
) -> Result<(), AppError> {
	sqlx::query(
		"INSERT INTO notification_events \
		 (recipient_user_id, actor_user_id, event_type, object_type, object_id, created_at) \
		 VALUES (?, ?, ?, ?, ?, ?) \
		 ON DUPLICATE KEY UPDATE created_at = VALUES(created_at), read_at = NULL",
	)
	.bind(recipient_user_id)
	.bind(actor_user_id)
	.bind(event_type)
	.bind(object_type)
	.bind(object_id)
	.bind(created_at)
	.execute(db)
	.await?;
	Ok(())
}

pub async fn fanout_version_release_notifications_tx(
	tx: &mut Transaction<'_, MySql>,
	actor_user_id: i64,
	project_id: &str,
	version_id: &str,
	created_at: i64,
) -> Result<(), AppError> {
	if actor_user_id <= 0 || project_id.is_empty() || version_id.is_empty() {
		return Ok(());
	}
	enqueue_job_tx(
		tx,
		"notification.version_release",
		&format!("notification:version-release:{version_id}:{created_at}"),
		&json!({
			"actorUserId": actor_user_id.to_string(),
			"projectId": project_id,
			"versionId": version_id,
			"createdAt": created_at,
		}),
		10,
		None,
	)
	.await?;
	Ok(())
}

pub async fn fanout_project_release_notifications_tx(
	tx: &mut Transaction<'_, MySql>,
	project_owner_user_id: i64,
	actor_user_id: i64,
	project_id: &str,
	created_at: i64,
) -> Result<(), AppError> {
	if project_owner_user_id <= 0 || actor_user_id <= 0 || project_id.is_empty() {
		return Ok(());
	}
	enqueue_job_tx(
		tx,
		"notification.project_release",
		&format!("notification:project-release:{project_id}:{created_at}"),
		&json!({
			"projectOwnerUserId": project_owner_user_id.to_string(),
			"actorUserId": actor_user_id.to_string(),
			"projectId": project_id,
			"createdAt": created_at,
		}),
		10,
		None,
	)
	.await?;
	Ok(())
}

pub async fn send_project_moderation_owner_notification(
	db: &MySqlPool,
	project_owner_user_id: i64,
	actor_user_id: i64,
	project_id: &str,
	approved: bool,
	created_at: i64,
) -> Result<(), AppError> {
	if project_owner_user_id <= 0 || actor_user_id <= 0 || project_id.is_empty() {
		return Ok(());
	}
	let event_type = if approved { "project_approved" } else { "project_rejected" };
	insert_notification_row(
		db,
		project_owner_user_id,
		actor_user_id,
		event_type,
		"project",
		project_id,
		created_at,
	)
	.await
}

pub async fn send_version_moderation_owner_notification(
	db: &MySqlPool,
	project_owner_user_id: i64,
	actor_user_id: i64,
	version_id: &str,
	approved: bool,
	created_at: i64,
) -> Result<(), AppError> {
	if project_owner_user_id <= 0 || actor_user_id <= 0 || version_id.is_empty() {
		return Ok(());
	}
	let event_type = if approved {
		"project_version_approved"
	} else {
		"project_version_rejected"
	};
	insert_notification_row(
		db,
		project_owner_user_id,
		actor_user_id,
		event_type,
		"project_version",
		version_id,
		created_at,
	)
	.await
}