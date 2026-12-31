use crate::{
	clients::db::{row_bool, row_dt_iso, row_i64, row_json, row_opt_str, row_str},
	error::AppError,
	middleware::auth::AuthUser,
	state::AppState,
	utils::{
		async_jobs::enqueue_job_tx,
		curseforge::{cf_request, parse_curseforge_url, project_type, IMPORT_JOB_TYPE},
		sanitize::sanitize_plain_text,
	},
};
use actix_web::{get, post, web, HttpResponse};
use chrono::{DateTime, Duration, Utc};
use rand::Rng;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{MySql, MySqlExecutor, QueryBuilder};
use std::collections::HashSet;
use uuid::Uuid;

const MAX_PROJECTS_PER_IMPORT: usize = 25;
const SEARCH_PAGE_SIZE: usize = 50;
const SEARCH_RESULT_LIMIT: usize = 10_000;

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

async fn search_curseforge(state: &AppState, filter: (&str, String), index: usize) -> Result<Value, AppError> {
	cf_request(
		&state.http,
		&state.config,
		"/mods/search",
		&[
			("gameId", state.config.curseforge_hytale_game_id.to_string()),
			("pageSize", SEARCH_PAGE_SIZE.to_string()),
			("index", index.to_string()),
			filter,
		],
	)
	.await
}

fn search_results(response: &Value) -> &[Value] {
	response["data"].as_array().map(Vec::as_slice).unwrap_or_default()
}

async fn imported_source_ids<'e>(
	connection: impl MySqlExecutor<'e>,
	source_ids: impl Iterator<Item = i64>,
) -> Result<HashSet<String>, AppError> {
	let mut query = QueryBuilder::<MySql>::new(
		"SELECT source_project_id FROM projects WHERE source_platform = 'curseforge' AND source_project_id IN (",
	);
	let mut ids = query.separated(", ");
	for source_id in source_ids {
		ids.push_bind(source_id.to_string());
	}
	query.push(")");
	let imported = query.build_query_scalar::<String>().fetch_all(connection).await?;
	Ok(imported.into_iter().collect())
}

fn comparable_title(title: &str) -> String {
	sanitize_plain_text(title, false).chars().take(70).collect::<String>().to_lowercase()
}

async fn annotate_candidate_conflicts(state: &AppState, user_id: i64, items: &mut [Value]) -> Result<(), AppError> {
	let imported = imported_source_ids(&state.db, items.iter().filter_map(|item| item["curseforgeProjectId"].as_i64())).await?;
	let titles: Vec<_> = items.iter().map(|item| comparable_title(item["name"].as_str().unwrap_or(""))).collect();
	let unique_titles: HashSet<_> = titles.iter().filter(|title| !title.is_empty()).collect();
	let owned_titles: HashSet<_> = if unique_titles.is_empty() {
		HashSet::new()
	} else {
		let mut query = QueryBuilder::<MySql>::new("SELECT title FROM projects WHERE user_id = ");
		query.push_bind(user_id).push(" AND title IN (");
		let mut names = query.separated(", ");
		for title in unique_titles {
			names.push_bind(title);
		}
		query.push(")");
		query.build_query_scalar::<String>().fetch_all(&state.db).await?
			.iter().map(|title| comparable_title(title)).collect()
	};

	for (item, title) in items.iter_mut().zip(titles) {
		let already_imported = imported.contains(&item["curseforgeProjectId"].to_string());
		item["alreadyImported"] = json!(already_imported);
		item["nameConflict"] = json!(!already_imported && owned_titles.contains(&title));
	}
	Ok(())
}

async fn load_import_for_user(
	state: &AppState,
	import_id: &str,
	user_id: i64,
) -> Result<(Value, Option<String>, Option<String>, Option<i64>, String, String), AppError> {
	let session = sqlx::query(
		"SELECT * FROM project_imports WHERE id = ? AND user_id = ? AND provider = 'curseforge' LIMIT 1",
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

	let status = row_str(&session, "status");
	let mut items_json: Vec<Value> = items_rows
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
	if matches!(status.as_str(), "awaiting_verification" | "ready") && !items_json.is_empty() {
		annotate_candidate_conflicts(state, user_id, &mut items_json).await?;
	}

	let exp_secs = row_opt_str(&session, "verification_expires_at")
		.or_else(|| row_dt_iso(&session, "verification_expires_at"))
		.and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
		.map(|dt| {
			let diff = (dt.with_timezone(&Utc) - Utc::now()).num_seconds();
			diff.max(0)
		});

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
		"projectType": project_type(&website_url),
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

	let discovery = search_curseforge(&state, ("searchFilter", username.clone()), 0).await?;
	let no_projects = || AppError::not_found("No Hytale projects were found for this profile");
	let author_id = search_results(&discovery)
		.iter()
		.flat_map(|project| project["authors"].as_array().into_iter().flatten())
		.find_map(|author| {
			let (author_username, _, _) = parse_curseforge_url(author["url"].as_str()?, "profile")?;
			author["id"].as_u64().filter(|id| *id > 0 && author_username.eq_ignore_ascii_case(&username))
		})
		.ok_or_else(no_projects)?;
	let mut candidates = Vec::new();
	let mut seen_ids = HashSet::new();
	for index in (0..SEARCH_RESULT_LIMIT).step_by(SEARCH_PAGE_SIZE) {
		let page = search_curseforge(&state, ("primaryAuthorId", author_id.to_string()), index).await?;
		let projects = search_results(&page);
		for project in projects {
			let valid_url = project["links"]["websiteUrl"].as_str()
				.and_then(|url| parse_curseforge_url(url, "project"))
				.is_some();
			let project_id = project["id"].as_i64().unwrap_or_default();
			if valid_url && project_id > 0 && seen_ids.insert(project_id) {
				candidates.push(map_cf_mod_to_candidate(project));
			}
		}
		if projects.len() < SEARCH_PAGE_SIZE {
			break;
		}
	}
	if candidates.is_empty() {
		return Err(no_projects());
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
		 (id, user_id, provider, method, status, profile_url, verification_code_hash, verification_expires_at, verification_project_id, total_items, current_stage) \
		 VALUES (?, ?, 'curseforge', 'profile', 'awaiting_verification', ?, ?, ?, ?, ?, 'verifying')",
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

	let result = sqlx::query(
		"UPDATE project_imports SET status = 'ready', verification_code_hash = NULL, \
		 verification_expires_at = NULL, current_stage = 'selecting' WHERE id = ? AND status = 'awaiting_verification'",
	)
	.bind(&import_id)
	.execute(&state.db)
	.await?;
	if result.rows_affected() == 0 {
		return Err(AppError::conflict("This import is not awaiting verification"));
	}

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
		let Some((slug, class, _)) = parse_curseforge_url(&u, "project") else {
			rejected.push(json!({ "url": u, "message": "Invalid CurseForge project URL" }));
			continue;
		};
		match search_curseforge(&state, ("slug", slug.clone()), 0).await {
			Ok(res) => {
				let matched = search_results(&res).iter().find_map(|project| {
					let (candidate_slug, candidate_class, _) =
						parse_curseforge_url(project["links"]["websiteUrl"].as_str()?, "project")?;
					let id = project["id"].as_i64()?;
					(id > 0 && candidate_slug == slug && candidate_class == class).then_some((project, id))
				});
				if let Some((project, id)) = matched {
					if seen_ids.insert(id) {
						candidates.push(map_cf_mod_to_candidate(project));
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
		 (id, user_id, provider, method, status, verification_code_hash, verification_expires_at, total_items, current_stage) \
		 VALUES (?, ?, 'curseforge', 'links', 'awaiting_verification', ?, ?, ?, 'verifying')",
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
	let mut tx = state.db.begin().await?;
	let session = sqlx::query(
		"SELECT status FROM project_imports WHERE id = ? AND user_id = ? AND provider = 'curseforge' FOR UPDATE",
	)
	.bind(&import_id)
	.bind(auth.0.id)
	.fetch_optional(&mut *tx)
	.await?
	.ok_or_else(|| AppError::not_found("Import session not found"))?;
	if row_str(&session, "status") != "ready" {
		return Err(AppError::conflict("Import session is not ready to start"));
	}

	let selected_ids: Option<HashSet<i64>> = body
		.get("project_ids")
		.and_then(|v| v.as_array())
		.map(|arr| arr.iter().filter_map(|x| x.as_i64()).collect());

	let items = sqlx::query(
		"SELECT id, curseforge_project_id, selected FROM project_import_items WHERE import_id = ?",
	)
	.bind(&import_id)
	.fetch_all(&mut *tx)
	.await?;
	let selected_items: Vec<_> = items.iter().filter(|item| {
		selected_ids.as_ref().map_or_else(
			|| row_bool(item, "selected"),
			|ids| ids.contains(&row_i64(item, "curseforge_project_id")),
		)
	}).collect();
	if selected_items.is_empty() || selected_ids.is_some_and(|ids| ids.len() != selected_items.len()) {
		return Err(AppError::bad_request("Select at least one project from this import"));
	}
	if selected_items.len() > MAX_PROJECTS_PER_IMPORT {
		return Err(AppError::bad_request(format!("An import is limited to {MAX_PROJECTS_PER_IMPORT} projects")));
	}
	let source_ids = selected_items.iter().map(|item| row_i64(item, "curseforge_project_id"));
	if !imported_source_ids(&mut *tx, source_ids).await?.is_empty() {
		return Err(AppError::conflict("One or more selected CurseForge projects have already been imported"));
	}

	sqlx::query(
		"UPDATE project_imports SET status = 'queued', current_stage = 'queued', total_items = ? WHERE id = ?",
	)
	.bind(selected_items.len() as i64)
	.bind(&import_id)
	.execute(&mut *tx)
	.await?;
	sqlx::query(
		"UPDATE project_import_items SET selected = 0, status = 'skipped', stage = 'skipped', progress = 100 WHERE import_id = ?",
	)
	.bind(&import_id)
	.execute(&mut *tx)
	.await?;

	for item in selected_items {
		let item_id = row_str(item, "id");
		sqlx::query("UPDATE project_import_items SET selected = 1, status = 'pending', stage = 'queued', progress = 0 WHERE id = ?")
			.bind(&item_id)
			.execute(&mut *tx)
			.await?;
		enqueue_job_tx(
			&mut tx,
			IMPORT_JOB_TYPE,
			&format!("cf-import:{import_id}:{item_id}"),
			&json!({ "importId": import_id, "itemId": item_id }),
			5,
			None,
		)
		.await?;
	}
	tx.commit().await?;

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
	let mut tx = state.db.begin().await?;
	sqlx::query("SELECT id FROM project_imports WHERE id = ? AND user_id = ? AND provider = 'curseforge' FOR UPDATE")
		.bind(&import_id)
		.bind(auth.0.id)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or_else(|| AppError::not_found("Import session not found"))?;
	let item = sqlx::query("SELECT status FROM project_import_items WHERE id = ? AND import_id = ? AND selected = 1 FOR UPDATE")
		.bind(&item_id)
		.bind(&import_id)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or_else(|| AppError::not_found("Import item not found"))?;
	if row_str(&item, "status") != "failed" {
		return Err(AppError::conflict("Only a failed import item can be retried"));
	}

	sqlx::query(
		"UPDATE project_import_items SET status = 'pending', stage = 'queued', progress = 0, error_message = NULL WHERE id = ?",
	)
	.bind(&item_id)
	.execute(&mut *tx)
	.await?;
	sqlx::query(
		"UPDATE project_imports SET status = 'queued', current_stage = 'queued', completed_at = NULL, \
		 failed_items = GREATEST(CAST(failed_items AS SIGNED) - 1, 0) WHERE id = ?",
	)
	.bind(&import_id)
	.execute(&mut *tx)
	.await?;
	enqueue_job_tx(
		&mut tx,
		IMPORT_JOB_TYPE,
		&format!("cf-import-retry:{import_id}:{item_id}:{}", Utc::now().timestamp_millis()),
		&json!({ "importId": import_id, "itemId": item_id }),
		5,
		None,
	)
	.await?;
	tx.commit().await?;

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