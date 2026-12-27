use crate::{
	clients::db::row_opt_str,
	clients::storage::{normalize_object_key, public_cdn_url, StorageClients, StorageScope},
	error::AppError,
	utils::async_jobs::{enqueue_job, enqueue_job_tx, AsyncJob},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::{MySql, MySqlPool, Transaction};

pub const STORAGE_DELETE_JOB: &str = "storage.delete";

fn sha256_hex(input: &str) -> String {
	let mut h = Sha256::new();
	h.update(input.as_bytes());
	hex::encode(h.finalize())
}

pub async fn queue_storage_delete_tx(
	tx: &mut Transaction<'_, MySql>,
	key: &str,
	publicity: &str,
) -> Result<(), AppError> {
	if key.is_empty() {
		return Ok(());
	}
	let object_key = normalize_object_key(key).map_err(AppError::internal)?;
	let digest = sha256_hex(&format!("{publicity}:{object_key}"));
	enqueue_job_tx(
		tx,
		STORAGE_DELETE_JOB,
		&format!("storage:delete:{digest}"),
		&json!({ "key": object_key, "publicity": publicity }),
		10,
		None,
	)
	.await?;
	Ok(())
}

pub async fn queue_storage_prefix_delete_tx(
	tx: &mut Transaction<'_, MySql>,
	prefix: &str,
	publicity: &str,
) -> Result<(), AppError> {
	let object_key = normalize_object_key(prefix).map_err(AppError::internal)?;
	let digest = sha256_hex(&format!("{publicity}:{object_key}"));
	enqueue_job_tx(
		tx,
		STORAGE_DELETE_JOB,
		&format!("storage:prefix-delete:{digest}"),
		&json!({ "key": object_key, "publicity": publicity, "directory": true }),
		10,
		None,
	)
	.await?;
	Ok(())
}

pub async fn queue_unclaimed_version_object(
	db: &MySqlPool,
	version_id: &str,
	key: &str,
	publicity: &str,
) -> Result<(), AppError> {
	let digest = sha256_hex(&format!("{publicity}:{key}"));
	enqueue_job(
		db,
		STORAGE_DELETE_JOB,
		&format!("storage:unclaimed:{digest}"),
		&json!({ "key": key, "publicity": publicity, "checkVersionId": version_id }),
		10,
		Some(10 * 60),
	)
	.await?;
	Ok(())
}

pub async fn delete_queued_storage_object(
	db: &MySqlPool,
	storage: &StorageClients,
	job: &AsyncJob,
) -> Result<(), AppError> {
	let key = job
		.payload
		.get("key")
		.and_then(|v| v.as_str())
		.unwrap_or_default();
	let publicity = job
		.payload
		.get("publicity")
		.and_then(|v| v.as_str())
		.unwrap_or("public");
	let directory = job
		.payload
		.get("directory")
		.and_then(|v| v.as_bool())
		.unwrap_or(false);
	let check_version_id = job
		.payload
		.get("checkVersionId")
		.and_then(|v| v.as_str());

	if let Some(vid) = check_version_id {
		let row = sqlx::query("SELECT quarantine_key, file_url FROM project_versions WHERE id = ? LIMIT 1")
			.bind(vid)
			.fetch_optional(db)
			.await?;
		if let Some(r) = row {
			if publicity == "private" {
				if row_opt_str(&r, "quarantine_key").as_deref() == Some(key) {
					return Ok(());
				}
			} else if row_opt_str(&r, "file_url").as_deref() == Some(public_cdn_url(key).as_str()) {
				return Ok(());
			}
		}
	}

	let scope = if publicity == "private" {
		StorageScope::Private
	} else {
		StorageScope::Public
	};

	if directory {
		let keys = storage
			.list_prefix(scope, key)
			.await
			.map_err(AppError::internal)?;
		storage
			.delete_objects(scope, &keys)
			.await
			.map_err(AppError::internal)?;
	} else {
		storage
			.delete_object(scope, key)
			.await
			.map_err(AppError::internal)?;
	}

	Ok(())
}