use crate::{
	clients::db::{row_i64, row_opt_str, row_str},
	clients::storage::{StorageClients, StorageScope},
	config::Config,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::MySqlPool;

pub fn get_artifact_identity(quarantine_key: Option<&str>, file_url: Option<&str>) -> Option<String> {
	let source = quarantine_key.or(file_url)?;
	let mut h = Sha256::new();
	h.update(source.as_bytes());
	Some(hex::encode(h.finalize()))
}

pub fn matches_artifact_identity(
	report: Option<&Value>,
	quarantine_key: Option<&str>,
	file_url: Option<&str>,
) -> bool {
	let identity = report
		.and_then(|v| v.get("artifact_identity"))
		.and_then(|v| v.as_str());
	let versioned = quarantine_key
		.map(|k| k.starts_with("quarantine/projects/") && k.contains("/versions/"))
		.unwrap_or(false);
	match identity {
		Some(id) => get_artifact_identity(quarantine_key, file_url).as_deref() == Some(id),
		None => !versioned,
	}
}

pub fn matches_artifact_bytes(report: Option<&Value>, file_sha256: Option<&str>, file_size: i64) -> bool {
	let Some(sha) = file_sha256 else {
		return true;
	};
	let Some(rep) = report else {
		return false;
	};
	rep.get("sha256").and_then(|v| v.as_str()) == Some(sha)
		&& rep.get("bytes_read").and_then(|v| v.as_i64()) == Some(file_size)
}

pub fn has_obfuscation_policy_finding(report: Option<&Value>) -> bool {
	report
		.and_then(|r| r.get("findings"))
		.and_then(|f| f.as_array())
		.map(|arr| {
			arr.iter()
				.any(|item| item.get("type").and_then(|t| t.as_str()) == Some("obfuscation_policy"))
		})
		.unwrap_or(false)
}

pub fn argus_moderation_status(verdict: &str, notification_failure: bool) -> &'static str {
	if verdict == "error" && !notification_failure {
		"error"
	} else {
		"needs_review"
	}
}

pub fn can_approve_scanned_version(
	status: &str,
	scanned_at: Option<&str>,
	report: Option<&Value>,
) -> bool {
	let is_mock = report
		.and_then(|r| r.get("mock"))
		.and_then(|m| m.as_bool())
		.unwrap_or(false);
	if is_mock || scanned_at.is_none() {
		return false;
	}
	status == "needs_review" || (status == "blocked" && has_obfuscation_policy_finding(report))
}

pub async fn queue_argus_scan(
	db: &MySqlPool,
	storage: &StorageClients,
	http: &reqwest::Client,
	config: &Config,
	version_id: &str,
	project_id: &str,
	project_slug: &str,
	quarantine_key: Option<&str>,
	file_url: Option<&str>,
	file_name: &str,
	file_size: i64,
) {
	if !config.argus_enabled {
		return;
	}
	let argus_base = config.argus_base_url.trim_end_matches('/');
	let argus_secret = secrecy::ExposeSecret::expose_secret(&config.argus_shared_secret);
	if argus_base.is_empty() || argus_secret.is_empty() {
		return;
	}

	let scan_url = match quarantine_key {
		Some(key) => match storage.presign_get_url(StorageScope::Private, key, 6 * 60 * 60, None).await {
			Ok(u) => u,
			Err(err) => {
				record_argus_dispatch_error(db, version_id, quarantine_key, file_url, &err.to_string()).await;
				return;
			}
		},
		None => match file_url {
			Some(u) => u.to_string(),
			None => {
				record_argus_dispatch_error(db, version_id, quarantine_key, file_url, "Version file is unavailable for Argus scan").await;
				return;
			}
		},
	};

	let cb_base = if config.argus_callback_api_base.is_empty() {
		"https://api.modifold.com"
	} else {
		config.argus_callback_api_base.trim_end_matches('/')
	};
	let callback_url = format!("{cb_base}/moderation/argus/versions/{version_id}/report");

	let resp = http
		.post(format!("{argus_base}/scan"))
		.bearer_auth(argus_secret)
		.timeout(std::time::Duration::from_secs(10))
		.json(&json!({
			"version_id": version_id,
			"project_id": project_id,
			"project_slug": project_slug,
			"file_url": scan_url,
			"file_name": file_name,
			"file_size": file_size,
			"artifact_identity": get_artifact_identity(quarantine_key, file_url),
			"callback_url": callback_url,
		}))
		.send()
		.await;

	match resp {
		Ok(r) if r.status().is_success() => {
			let _ = sqlx::query(
				"UPDATE project_versions SET moderation_status = 'scanning', scan_requested_at = NOW() \
				 WHERE id = ? AND moderation_status = 'pending' AND quarantine_key <=> ? AND file_url <=> ?",
			)
			.bind(version_id)
			.bind(quarantine_key)
			.bind(file_url)
			.execute(db)
			.await;
		}
		Ok(r) => {
			let msg = format!("Argus scan request failed: {}", r.status());
			record_argus_dispatch_error(db, version_id, quarantine_key, file_url, &msg).await;
		}
		Err(err) => {
			record_argus_dispatch_error(db, version_id, quarantine_key, file_url, &err.to_string()).await;
		}
	}
}

async fn record_argus_dispatch_error(
	db: &MySqlPool,
	version_id: &str,
	quarantine_key: Option<&str>,
	file_url: Option<&str>,
	err_msg: &str,
) {
	let _ = sqlx::query(
		"UPDATE project_versions SET moderation_reason = ?, scan_requested_at = NOW(), \
		 argus_report = JSON_OBJECT('error', ?, 'source', 'cronus_argus_dispatch') \
		 WHERE id = ? AND moderation_status IN ('pending', 'scanning') \
		 AND quarantine_key <=> ? AND file_url <=> ?",
	)
	.bind("Argus scan could not be started; retry pending.")
	.bind(err_msg)
	.bind(version_id)
	.bind(quarantine_key)
	.bind(file_url)
	.execute(db)
	.await;
}

pub async fn recover_argus_scans(
	db: &MySqlPool,
	storage: &StorageClients,
	http: &reqwest::Client,
	config: &Config,
) {
	if !config.argus_enabled {
		return;
	}
	let Ok(mut tx) = db.begin().await else {
		return;
	};
	let rows = sqlx::query(
		"SELECT id, project_id, quarantine_key, file_url, file_size, \
		 (SELECT p.slug FROM projects p WHERE p.id = v.project_id) AS slug \
		 FROM project_versions v \
		 WHERE moderation_status IN ('pending', 'scanning') \
		 AND (scan_requested_at IS NULL OR scan_requested_at < DATE_SUB(NOW(), INTERVAL 5 MINUTE)) \
		 AND (quarantine_key IS NOT NULL OR file_url IS NOT NULL) \
		 ORDER BY scan_requested_at ASC, id ASC LIMIT 5 FOR UPDATE SKIP LOCKED",
	)
	.fetch_all(&mut *tx)
	.await
	.unwrap_or_default();

	if rows.is_empty() {
		let _ = tx.commit().await;
		return;
	}

	let ids: Vec<String> = rows.iter().map(|r| row_str(r, "id")).collect();
	let ph = ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
	let sql = format!("UPDATE project_versions SET scan_requested_at = NOW() WHERE id IN ({ph})");
	let mut q = sqlx::query(&sql);
	for id in &ids {
		q = q.bind(id);
	}
	let _ = q.execute(&mut *tx).await;
	let _ = tx.commit().await;

	for r in rows {
		let vid = row_str(&r, "id");
		let pid = row_str(&r, "project_id");
		let slug = row_str(&r, "slug");
		let qkey = row_opt_str(&r, "quarantine_key");
		let furl = row_opt_str(&r, "file_url");
		let fsize = row_i64(&r, "file_size");
		let fname = qkey
			.as_deref()
			.or(furl.as_deref())
			.and_then(|s| s.rsplit('/').next())
			.unwrap_or("archive.zip");
		queue_argus_scan(
			db,
			storage,
			http,
			config,
			&vid,
			&pid,
			&slug,
			qkey.as_deref(),
			furl.as_deref(),
			fname,
			fsize,
		)
		.await;
	}
}