use crate::{
	clients::{
		db::{row_opt_str, row_str},
		storage::StorageClients,
	},
	config::Config,
	error::AppError,
	utils::{
		argus::queue_argus_scan,
		game_version_branches::{get_game_version_branch, normalize_game_version_branches},
		organizations::{collaborator_permissions, resolve_project_access},
		sanitize::{sanitize_markdown_text, sanitize_plain_text},
		storage_cleanup::{queue_storage_delete_tx, queue_unclaimed_version_object},
		version_deps::{replace_version_dependencies, resolve_version_dependencies},
	},
};
use serde_json::Value;
use sqlx::{MySql, MySqlPool, Transaction};
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub struct UploadedVersionFile {
	pub object_key: String,
	pub original_name: String,
	pub size: i64,
	pub sha256: String,
}

pub fn parse_json_string_array_val(val: Option<&Value>) -> Vec<String> {
	let Some(v) = val else {
		return Vec::new();
	};
	let raw_list: Vec<String> = if let Some(arr) = v.as_array() {
		arr.iter()
			.filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
			.filter(|s| !s.is_empty())
			.collect()
	} else if let Some(s) = v.as_str() {
		serde_json::from_str::<Vec<Value>>(s)
			.unwrap_or_default()
			.into_iter()
			.filter_map(|x| x.as_str().map(|st| st.trim().to_string()))
			.filter(|st| !st.is_empty())
			.collect()
	} else {
		Vec::new()
	};

	let mut seen = HashSet::new();
	let mut out = Vec::new();
	for item in raw_list {
		if seen.insert(item.clone()) {
			out.push(item);
		}
	}
	out
}

pub async fn validate_game_versions(db: &MySqlPool, versions: &[String]) -> Result<bool, AppError> {
	if versions.is_empty() {
		return Ok(false);
	}
	let rows = sqlx::query("SELECT version FROM game_versions WHERE is_active = 1")
		.fetch_all(db)
		.await?;
	let mut valid = HashSet::new();
	for r in rows {
		let v = row_str(&r, "version");
		valid.insert(get_game_version_branch(&v));
		valid.insert(v);
	}
	Ok(versions.iter().all(|v| valid.contains(v)))
}

async fn lock_project_for_version_mutation(
	tx: &mut Transaction<'_, MySql>,
	db: &MySqlPool,
	project_id: &str,
	user_id: i64,
	permission: &str,
) -> Result<(String, i64, String, String), AppError> {
	let row = sqlx::query("SELECT id, user_id, slug, status FROM projects WHERE id = ? FOR UPDATE")
		.bind(project_id)
		.fetch_optional(&mut **tx)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let pid = row_str(&row, "id");
	let owner_id = crate::clients::db::row_i64(&row, "user_id");
	let slug = row_str(&row, "slug");
	let status = row_str(&row, "status");

	let access = resolve_project_access(db, &pid, Some(owner_id), user_id).await;
	if !access.has_project_permission(permission) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	Ok((pid, owner_id, slug, status))
}

pub async fn create_project_version(
	db: &MySqlPool,
	storage: &StorageClients,
	http: &reqwest::Client,
	config: &Config,
	user_id: i64,
	project_id: &str,
	version_id: &str,
	file: UploadedVersionFile,
	version_number: &str,
	changelog: Option<&str>,
	release_channel: Option<&str>,
	game_versions: &[String],
	dependencies: Option<&Value>,
) -> Result<Value, AppError> {
	let safe_ver = sanitize_plain_text(version_number, false);
	if safe_ver.is_empty() {
		let _ = queue_unclaimed_version_object(db, version_id, &file.object_key, "private").await;
		return Err(AppError::bad_request("Invalid version number"));
	}
	if !validate_game_versions(db, game_versions).await? {
		let _ = queue_unclaimed_version_object(db, version_id, &file.object_key, "private").await;
		return Err(AppError::bad_request("Invalid game versions"));
	}
	let norm_gvs = normalize_game_version_branches(game_versions);
	let gvs_json = serde_json::to_string(&norm_gvs)?;
	let safe_changelog = changelog.map(|c| sanitize_markdown_text(c));
	let channel = release_channel
		.map(str::trim)
		.filter(|s| !s.is_empty())
		.unwrap_or("release");

	let mut tx = db.begin().await?;
	let (pid, _owner_id, slug, proj_status) = lock_project_for_version_mutation(
		&mut tx,
		db,
		project_id,
		user_id,
		collaborator_permissions::UPLOAD_VERSION,
	)
	.await?;

	let mod_status = if proj_status == "draft" { "draft" } else { "pending" };
	let resolved_deps = resolve_version_dependencies(&mut tx, dependencies).await?;

	sqlx::query(
		"INSERT INTO project_versions \
		 (id, project_id, version_number, changelog, release_channel, file_url, quarantine_key, file_size, file_sha256, game_versions, moderation_status, scan_requested_at) \
		 VALUES (?, ?, ?, ?, ?, NULL, ?, ?, ?, ?, ?, IF(? = 'pending', NOW(), NULL))",
	)
	.bind(version_id)
	.bind(&pid)
	.bind(&safe_ver)
	.bind(&safe_changelog)
	.bind(channel)
	.bind(&file.object_key)
	.bind(file.size)
	.bind(&file.sha256)
	.bind(&gvs_json)
	.bind(mod_status)
	.bind(mod_status)
	.execute(&mut *tx)
	.await?;

	replace_version_dependencies(&mut tx, version_id, &resolved_deps).await?;
	tx.commit().await?;

	if mod_status == "pending" {
		let db_c = db.clone();
		let st_c = storage.clone();
		let http_c = http.clone();
		let cfg_c = config.clone();
		let vid = version_id.to_string();
		let pid_c = pid.clone();
		let slug_c = slug.clone();
		let qkey = file.object_key.clone();
		let fname = file.original_name.clone();
		let fsize = file.size;
		tokio::spawn(async move {
			queue_argus_scan(
				&db_c,
				&st_c,
				&http_c,
				&cfg_c,
				&vid,
				&pid_c,
				&slug_c,
				Some(&qkey),
				None,
				&fname,
				fsize,
			)
			.await;
		});
	}

	Ok(serde_json::json!({
		"success": true,
		"versionId": version_id,
		"fileUrl": null,
		"moderation_status": mod_status,
	}))
}

pub async fn delete_project_version(
	db: &MySqlPool,
	project_id: &str,
	version_id: &str,
	user_id: i64,
) -> Result<(), AppError> {
	let mut tx = db.begin().await?;
	let (pid, _, _, _) = lock_project_for_version_mutation(
		&mut tx,
		db,
		project_id,
		user_id,
		collaborator_permissions::DELETE_VERSION,
	)
	.await?;

	let ver = sqlx::query(
		"SELECT id, file_url, quarantine_key, moderation_status FROM project_versions \
		 WHERE id = ? AND project_id = ? FOR UPDATE",
	)
	.bind(version_id)
	.bind(&pid)
	.fetch_optional(&mut *tx)
	.await?
	.ok_or_else(|| AppError::not_found("Version not found"))?;

	let file_url = row_opt_str(&ver, "file_url");
	let qkey = row_opt_str(&ver, "quarantine_key");
	let mod_status = row_str(&ver, "moderation_status");

	if let Some(url) = file_url.as_deref() {
		if let Some(key) = url.strip_prefix("https://cdn.modifold.com/") {
			if key.starts_with(&format!("projects/{pid}/")) {
				queue_storage_delete_tx(&mut tx, key, "public").await?;
			}
		}
	}
	if let Some(key) = qkey.as_deref() {
		queue_storage_delete_tx(&mut tx, key, "private").await?;
	}

	let _ = sqlx::query("DELETE FROM dependencies WHERE version_id = ? OR dependency_version_id = ?")
		.bind(version_id)
		.bind(version_id)
		.execute(&mut *tx)
		.await;

	sqlx::query("DELETE FROM project_versions WHERE id = ?")
		.bind(version_id)
		.execute(&mut *tx)
		.await?;

	sqlx::query(
		"DELETE FROM notification_events \
		 WHERE event_type IN ('project_version_release', 'project_version_approved', 'project_version_rejected') \
		 AND object_type = 'project_version' AND object_id = ?",
	)
	.bind(version_id)
	.execute(&mut *tx)
	.await?;

	if mod_status == "approved" {
		sqlx::query("UPDATE projects SET updated_at = NOW() WHERE id = ?")
			.bind(&pid)
			.execute(&mut *tx)
			.await?;
	}

	tx.commit().await?;
	Ok(())
}