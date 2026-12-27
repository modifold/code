use crate::{
	clients::db::{row_bool, row_dt_iso, row_i64, row_json, row_opt_str, row_str},
	error::AppError,
	middleware::auth::AuthUser,
	state::AppState,
	utils::{
		async_jobs::enqueue_job,
		curseforge::{cf_request, parse_curseforge_url, IMPORT_JOB_TYPE},
	},
};
use actix_web::{get, post, web, HttpResponse};
use chrono::{DateTime, Duration, Utc};
use rand::Rng;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use uuid::Uuid;

const MAX_PROJECTS_PER_IMPORT: usize = 25;

fn build_verification_code() -> String {
	const CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
	let mut rng = rand::thread_rng();
	(0..6)
		.map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char)
		.collect()
}

fn hash_verification_code(code: &str) -> String {
	let mut h = Sha256::new();
	h.update(code.trim().to_uppercase().as_bytes());
	hex::encode(h.finalize())
}

async fn load_import_for_user(
	state: &AppState,
	import_id: &str,
	user_id: i64,
) -> Result<(Value, Option<String>, Option<String>, Option<i64>, String, String), AppError> {
	let session = sqlx::query(
		"SELECT * FROM project_imports WHERE id = ? AND user_id = ? LIMIT 1",
	)
	.bind(import_id)
	.bind(user_id)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Import session not found"))?;

	let items_rows = sqlx::query(
		"SELECT * FROM project_import_items WHERE import_id = ? ORDER BY created_at ASC, id ASC",
	)
	.bind(import_id)
	.fetch_all(&state.db)
	.await?;

	let items_json: Vec<Value> = items_rows
		.iter()
		.map(|r| {
			let source_data = row_json(r, "source_data").unwrap_or_else(|| json!({}));
			json!({
				"id": row_str(r, "id"),
				"curseforgeProjectId": row_i64(r, "curseforge_project_id"),
				"name": source_data.get("name").cloned().unwrap_or(Value::Null),
				"summary": source_data.get("summary").cloned().unwrap_or(Value::Null),
				"iconUrl": source_data.get("iconUrl").cloned().unwrap_or(Value::Null),
				"sourceUrl": row_opt_str(r, "source_url"),
				"projectType": source_data.get("projectType").and_then(|v| v.as_str()).unwrap_or("mod"),
				"alreadyImported": source_data.get("alreadyImported").and_then(|v| v.as_bool()).unwrap_or(false),
				"nameConflict": source_data.get("nameConflict").and_then(|v| v.as_bool()).unwrap_or(false),
				"selected": row_bool(r, "selected"),
				"status": row_str(r, "status"),
				"stage": row_opt_str(r, "stage"),
				"progress": row_i64(r, "progress"),
				"projectSlug": row_opt_str(r, "modifold_project_slug"),
				"warningMessage": row_opt_str(r, "warning_message"),
				"errorMessage": row_opt_str(r, "error_message"),
			})
		})
		.collect();

	let exp_secs = row_opt_str(&session, "verification_expires_at")
		.or_else(|| row_dt_iso(&session, "verification_expires_at"))
		.and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
		.map(|dt| {
			let diff = (dt.with_timezone(&Utc) - Utc::now()).num_seconds();
			diff.max(0)
		});

	let status = row_str(&session, "status");
	let method = row_str(&session, "method");
	let ver_hash = row_opt_str(&session, "verification_code_hash");
	let ver_exp = row_dt_iso(&session, "verification_expires_at");
	let ver_proj_id = crate::clients::db::row_opt_i64(&session, "verification_project_id");

	let serialized = json!({
		"id": row_str(&session, "id"),
		"method": method,
		"status": status,
		"profileUrl": row_opt_str(&session, "profile_url"),
		"totalItems": row_i64(&session, "total_items"),
		"completedItems": row_i64(&session, "completed_items"),
		"failedItems": row_i64(&session, "failed_items"),
		"currentStage": row_opt_str(&session, "current_stage"),
		"errorMessage": row_opt_str(&session, "error_message"),
		"expiresInSeconds": exp_secs,
		"items": items_json,
	});

	Ok((serialized, ver_hash, ver_exp, ver_proj_id, status, method))
}

fn map_cf_mod_to_candidate(m: &Value) -> Value {
	let id = m.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
	let name = m.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
	let summary = m.get("summary").and_then(|v| v.as_str()).unwrap_or("").to_string();
	let icon_url = m
		.get("logo")
		.and_then(|l| l.get("thumbnailUrl").or_else(|| l.get("url")))
		.and_then(|v| v.as_str())
		.map(str::to_string);
	let website_url = m
		.get("links")
		.and_then(|l| l.get("websiteUrl"))
		.and_then(|v| v.as_str())
		.unwrap_or("")
		.to_string();

	json!({
		"id": id,
		"name": name,
		"summary": summary,
		"iconUrl": icon_url,
		"websiteUrl": website_url,
		"projectType": "mod",
		"alreadyImported": false,
		"nameConflict": false,
	})
}

#[post("/curseforge/profile")]
pub async fn prepare_profile_import(
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let profile_url = body.get("profile_url").and_then(|v| v.as_str()).unwrap_or("");
	let (username, _, norm_url) = parse_curseforge_url(profile_url, "profile")
		.ok_or_else(|| AppError::bad_request("Invalid CurseForge profile URL"))?;

	let search = cf_request(
		&state.http,
		&state.config,
		"/mods/search",
		&[
			("gameId", state.config.curseforge_hytale_game_id.to_string()),
			("searchFilter", username.clone()),
			("pageSize", "50".to_string()),
		],
	)
	.await?;

	let mods = search
		.get("data")
		.and_then(|d| d.as_array())
		.cloned()
		.unwrap_or_default();
	let candidates: Vec<Value> = mods
		.iter()
		.filter(|m| {
			m.get("authors")
				.and_then(|a| a.as_array())
				.map(|arr| {
					arr.iter().any(|au| {
						au.get("name")
							.and_then(|n| n.as_str())
							.is_some_and(|n| n.eq_ignore_ascii_case(&username))
					})
				})
				.unwrap_or(false)
		})
		.take(MAX_PROJECTS_PER_IMPORT)
		.map(map_cf_mod_to_candidate)
		.collect();

	if candidates.is_empty() {
		return Err(AppError::not_found(
			"No Hytale projects were found for this profile",
		));
	}

	let ver_proj = &candidates[0];
	let ver_proj_id = ver_proj.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
	let ver_code = build_verification_code();
	let ver_hash = hash_verification_code(&ver_code);
	let import_id = Uuid::new_v4().to_string();
	let expires_at = (Utc::now() + Duration::minutes(30)).naive_utc();

	let mut tx = state.db.begin().await?;
	sqlx::query(
		"INSERT INTO project_imports \
		 (id, user_id, method, status, profile_url, verification_code_hash, verification_expires_at, verification_project_id, total_items, current_stage) \
		 VALUES (?, ?, 'profile', 'awaiting_verification', ?, ?, ?, ?, ?, 'verifying')",
	)
	.bind(&import_id)
	.bind(auth.0.id)
	.bind(&norm_url)
	.bind(&ver_hash)
	.bind(expires_at)
	.bind(ver_proj_id)
	.bind(candidates.len() as i64)
	.execute(&mut *tx)
	.await?;

	for c in &candidates {
		let item_id = Uuid::new_v4().to_string();
		let cf_id = c.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
		let src_url = c.get("websiteUrl").and_then(|v| v.as_str()).unwrap_or("");
		sqlx::query(
			"INSERT INTO project_import_items \
			 (id, import_id, curseforge_project_id, source_url, source_data, selected, status) \
			 VALUES (?, ?, ?, ?, ?, 1, 'pending')",
		)
		.bind(&item_id)
		.bind(&import_id)
		.bind(cf_id)
		.bind(src_url)
		.bind(c.to_string())
		.execute(&mut *tx)
		.await?;
	}
	tx.commit().await?;

	let (mut serialized, _, _, _, _, _) = load_import_for_user(&state, &import_id, auth.0.id).await?;
	if let Some(obj) = serialized.as_object_mut() {
		obj.insert("items".to_string(), json!([]));
		obj.insert("verificationCode".to_string(), json!(ver_code));
		obj.insert(
			"verificationProject".to_string(),
			json!({
				"id": ver_proj_id,
				"name": ver_proj.get("name").cloned().unwrap_or(Value::Null),
				"url": ver_proj.get("websiteUrl").cloned().unwrap_or(Value::Null),
			}),
		);
	}

	Ok(HttpResponse::Created().json(serialized))
}

#[post("/curseforge/{importId}/verify")]
pub async fn verify_import(
	path: web::Path<String>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let import_id = path.into_inner();
	let (serialized, ver_hash, ver_exp, ver_proj_id, status, method) =
		load_import_for_user(&state, &import_id, auth.0.id).await?;

	if status != "awaiting_verification" {
		return Err(AppError::conflict("This import is not awaiting verification"));
	}

	let expired = ver_exp
		.as_deref()
		.and_then(|s| DateTime::parse_from_rfc3339(s).ok())
		.map(|dt| dt.with_timezone(&Utc) <= Utc::now())
		.unwrap_or(true);
	if expired {
		return Err(AppError::status_msg(
			actix_web::http::StatusCode::GONE,
			"Verification code expired. Start a new import.",
		));
	}

	let submitted = body
		.get("code")
		.and_then(|v| v.as_str())
		.unwrap_or("")
		.trim()
		.to_uppercase();
	if submitted.is_empty() || ver_hash.as_deref() != Some(hash_verification_code(&submitted).as_str()) {
		return Err(AppError::bad_request("Invalid verification code"));
	}

	if !state.config.curseforge_import_skip_ownership_verification {
		let items = serialized
			.get("items")
			.and_then(|v| v.as_array())
			.cloned()
			.unwrap_or_default();
		let check_ids: Vec<i64> = if method == "profile" {
			ver_proj_id.into_iter().collect()
		} else {
			items
				.iter()
				.filter_map(|i| i.get("curseforgeProjectId").and_then(|v| v.as_i64()))
				.collect()
		};

		let mut unverified = Vec::new();
		for pid in check_ids {
			let desc = cf_request(&state.http, &state.config, &format!("/mods/{pid}/description"), &[])
				.await?
				.get("data")
				.and_then(|v| v.as_str())
				.unwrap_or("")
				.to_uppercase();
			if !desc.contains(&submitted) {
				let name = items
					.iter()
					.find(|i| i.get("curseforgeProjectId").and_then(|v| v.as_i64()) == Some(pid))
					.and_then(|i| i.get("name").and_then(|n| n.as_str()))
					.map(str::to_string)
					.unwrap_or_else(|| pid.to_string());
				unverified.push(name);
			}
		}

		if !unverified.is_empty() {
			return Err(AppError::status_json(
				actix_web::http::StatusCode::CONFLICT,
				json!({
					"message": "The temporary code was not found in every CurseForge project description yet",
					"unverifiedProjects": unverified,
				}),
			));
		}
	}

	sqlx::query(
		"UPDATE project_imports SET status = 'ready', verification_code_hash = NULL, \
		 verification_expires_at = NULL, current_stage = 'selecting' WHERE id = ?",
	)
	.bind(&import_id)
	.execute(&state.db)
	.await?;

	let (updated, _, _, _, _, _) = load_import_for_user(&state, &import_id, auth.0.id).await?;
	Ok(HttpResponse::Ok().json(updated))
}

#[post("/curseforge/projects")]
pub async fn prepare_projects_import(
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let urls: Vec<String> = body
		.get("project_urls")
		.and_then(|v| v.as_array())
		.map(|arr| {
			arr.iter()
				.filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
				.filter(|s| !s.is_empty())
				.collect::<HashSet<_>>()
				.into_iter()
				.collect()
		})
		.unwrap_or_default();

	if urls.is_empty() || urls.len() > MAX_PROJECTS_PER_IMPORT {
		return Err(AppError::bad_request(format!(
			"Provide between 1 and {MAX_PROJECTS_PER_IMPORT} project URLs"
		)));
	}

	let mut candidates = Vec::new();
	let mut rejected = Vec::new();
	let mut seen_ids = HashSet::new();

	for u in urls {
		let Some((slug, _, _)) = parse_curseforge_url(&u, "project") else {
			rejected.push(json!({ "url": u, "message": "Invalid CurseForge project URL" }));
			continue;
		};
		match cf_request(
			&state.http,
			&state.config,
			"/mods/search",
			&[
				("gameId", state.config.curseforge_hytale_game_id.to_string()),
				("slug", slug),
			],
		)
		.await
		{
			Ok(res) => {
				if let Some(m) = res.get("data").and_then(|d| d.as_array()).and_then(|a| a.first()) {
					let id = m.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
					if id > 0 && seen_ids.insert(id) {
						candidates.push(map_cf_mod_to_candidate(m));
					}
				} else {
					rejected.push(json!({ "url": u, "message": "CurseForge project not found" }));
				}
			}
			Err(err) => {
				rejected.push(json!({ "url": u, "message": err.to_string() }));
			}
		}
	}

	if candidates.is_empty() {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({
				"message": "None of the provided Hytale CurseForge project URLs could be resolved",
				"rejected": rejected,
			}),
		));
	}

	let ver_code = build_verification_code();
	let ver_hash = hash_verification_code(&ver_code);
	let import_id = Uuid::new_v4().to_string();
	let expires_at = (Utc::now() + Duration::minutes(30)).naive_utc();

	let mut tx = state.db.begin().await?;
	sqlx::query(
		"INSERT INTO project_imports \
		 (id, user_id, method, status, verification_code_hash, verification_expires_at, total_items, current_stage) \
		 VALUES (?, ?, 'links', 'awaiting_verification', ?, ?, ?, 'verifying')",
	)
	.bind(&import_id)
	.bind(auth.0.id)
	.bind(&ver_hash)
	.bind(expires_at)
	.bind(candidates.len() as i64)
	.execute(&mut *tx)
	.await?;

	for c in &candidates {
		let item_id = Uuid::new_v4().to_string();
		let cf_id = c.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
		let src_url = c.get("websiteUrl").and_then(|v| v.as_str()).unwrap_or("");
		sqlx::query(
			"INSERT INTO project_import_items \
			 (id, import_id, curseforge_project_id, source_url, source_data, selected, status) \
			 VALUES (?, ?, ?, ?, ?, 1, 'pending')",
		)
		.bind(&item_id)
		.bind(&import_id)
		.bind(cf_id)
		.bind(src_url)
		.bind(c.to_string())
		.execute(&mut *tx)
		.await?;
	}
	tx.commit().await?;

	let (mut serialized, _, _, _, _, _) = load_import_for_user(&state, &import_id, auth.0.id).await?;
	if let Some(obj) = serialized.as_object_mut() {
		obj.insert("verificationCode".to_string(), json!(ver_code));
		obj.insert("rejected".to_string(), json!(rejected));
	}
	Ok(HttpResponse::Created().json(serialized))
}

#[post("/curseforge/{importId}/start")]
pub async fn start_import(
	path: web::Path<String>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let import_id = path.into_inner();
	let (_, _, _, _, status, _) = load_import_for_user(&state, &import_id, auth.0.id).await?;
	if status != "ready" {
		return Err(AppError::conflict("Import session is not ready to start"));
	}

	let selected_ids: Option<Vec<i64>> = body
		.get("project_ids")
		.and_then(|v| v.as_array())
		.map(|arr| arr.iter().filter_map(|x| x.as_i64()).collect());

	if let Some(ref ids) = selected_ids {
		if ids.is_empty() {
			return Err(AppError::bad_request("Select at least one project to import"));
		}
		sqlx::query("UPDATE project_import_items SET selected = 0 WHERE import_id = ?")
			.bind(&import_id)
			.execute(&state.db)
			.await?;
		let ph = ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
		let sql = format!(
			"UPDATE project_import_items SET selected = 1 WHERE import_id = ? AND curseforge_project_id IN ({ph})"
		);
		let mut q = sqlx::query(&sql).bind(&import_id);
		for id in ids {
			q = q.bind(*id);
		}
		q.execute(&state.db).await?;
	}

	let items = sqlx::query(
		"SELECT id FROM project_import_items WHERE import_id = ? AND selected = 1",
	)
	.bind(&import_id)
	.fetch_all(&state.db)
	.await?;

	sqlx::query(
		"UPDATE project_imports SET status = 'importing', current_stage = 'queued', total_items = ? WHERE id = ?",
	)
	.bind(items.len() as i64)
	.bind(&import_id)
	.execute(&state.db)
	.await?;

	for item in items {
		let item_id = row_str(&item, "id");
		enqueue_job(
			&state.db,
			IMPORT_JOB_TYPE,
			&format!("cf-import:{import_id}:{item_id}"),
			&json!({ "importId": import_id, "itemId": item_id }),
			5,
			None,
		)
		.await?;
	}

	let (updated, _, _, _, _, _) = load_import_for_user(&state, &import_id, auth.0.id).await?;
	Ok(HttpResponse::Accepted().json(updated))
}

#[post("/curseforge/{importId}/items/{itemId}/retry")]
pub async fn retry_import_item(
	path: web::Path<(String, String)>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (import_id, item_id) = path.into_inner();
	let _ = load_import_for_user(&state, &import_id, auth.0.id).await?;

	let res = sqlx::query(
		"UPDATE project_import_items SET status = 'pending', error_message = NULL \
		 WHERE id = ? AND import_id = ?",
	)
	.bind(&item_id)
	.bind(&import_id)
	.execute(&state.db)
	.await?;

	if res.rows_affected() == 0 {
		return Err(AppError::not_found("Import item not found"));
	}

	enqueue_job(
		&state.db,
		IMPORT_JOB_TYPE,
		&format!("cf-import-retry:{import_id}:{item_id}:{}", Utc::now().timestamp_millis()),
		&json!({ "importId": import_id, "itemId": item_id }),
		5,
		None,
	)
	.await?;

	let (updated, _, _, _, _, _) = load_import_for_user(&state, &import_id, auth.0.id).await?;
	Ok(HttpResponse::Accepted().json(updated))
}

#[get("/curseforge/{importId}")]
pub async fn get_import(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let import_id = path.into_inner();
	let (serialized, _, _, _, _, _) = load_import_for_user(&state, &import_id, auth.0.id).await?;
	Ok(HttpResponse::Ok().json(serialized))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(prepare_profile_import)
		.service(verify_import)
		.service(prepare_projects_import)
		.service(start_import)
		.service(retry_import_item)
		.service(get_import);
}