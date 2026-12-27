use super::{
	get_jam_by_slug, get_jam_jury, get_jam_nominations, get_submissions,
	require_jam_owner_or_mod, PARTICIPANTS_COUNT_SELECT,
};
use crate::{
	clients::db::{row_i64, row_str},
	error::AppError,
	middleware::auth::{AuthUser, OptionalAuthUser},
	state::AppState,
	utils::{project_cache::bump_project_cache_version, sanitize::sanitize_plain_text},
};
use actix_web::{delete, get, http::StatusCode, post, put, web, HttpResponse};
use serde_json::{json, Value};

#[post("/{slug}/nominations")]
pub async fn add_nomination(
	path: web::Path<String>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let jam = get_jam_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Mod jam not found"))?;
	require_jam_owner_or_mod(&state.db, &jam, auth.0.id).await?;

	let title = sanitize_plain_text(
		body.get("title").and_then(|v| v.as_str()).unwrap_or(""),
		false,
	);
	let description = sanitize_plain_text(
		body.get("description").and_then(|v| v.as_str()).unwrap_or(""),
		true,
	);
	if title.chars().count() < 3 || title.chars().count() > 80 {
		return Err(AppError::bad_request(
			"Nomination title must be 3-80 characters",
		));
	}
	if description.chars().count() > 280 {
		return Err(AppError::bad_request(
			"Nomination description must be less than 280 characters",
		));
	}

	let next_row = sqlx::query(
		"SELECT COALESCE(MAX(sort_order), 0) + 1 AS next_order FROM mod_jam_nominations WHERE jam_id = ?",
	)
	.bind(&jam.id)
	.fetch_one(&state.db)
	.await?;
	let next_order = row_i64(&next_row, "next_order").max(1);

	let desc_opt = if description.is_empty() {
		None
	} else {
		Some(description.as_str())
	};
	let res = sqlx::query(
		"INSERT INTO mod_jam_nominations (jam_id, title, description, sort_order) VALUES (?, ?, ?, ?)",
	)
	.bind(&jam.id)
	.bind(&title)
	.bind(desc_opt)
	.bind(next_order)
	.execute(&state.db)
	.await;

	if let Err(err) = res {
		if let Some(db_err) = err.as_database_error() {
			if db_err.code().as_deref() == Some("23000") {
				return Err(AppError::bad_request("Nomination already exists"));
			}
		}
		return Err(err.into());
	}

	let nominations = get_jam_nominations(&state.db, &jam.id).await?;
	Ok(HttpResponse::Ok().json(json!({ "success": true, "nominations": nominations })))
}

#[put("/{slug}/nominations/{nominationId}")]
pub async fn update_nomination(
	path: web::Path<(String, i64)>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, nomination_id) = path.into_inner();
	let jam = get_jam_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Mod jam not found"))?;
	require_jam_owner_or_mod(&state.db, &jam, auth.0.id).await?;

	let title = sanitize_plain_text(
		body.get("title").and_then(|v| v.as_str()).unwrap_or(""),
		false,
	);
	let description = sanitize_plain_text(
		body.get("description").and_then(|v| v.as_str()).unwrap_or(""),
		true,
	);
	if title.chars().count() < 3 || title.chars().count() > 80 {
		return Err(AppError::bad_request(
			"Nomination title must be 3-80 characters",
		));
	}
	if description.chars().count() > 280 {
		return Err(AppError::bad_request(
			"Nomination description must be less than 280 characters",
		));
	}

	let desc_opt = if description.is_empty() {
		None
	} else {
		Some(description.as_str())
	};
	let res = sqlx::query(
		"UPDATE mod_jam_nominations SET title = ?, description = ? WHERE id = ? AND jam_id = ?",
	)
	.bind(&title)
	.bind(desc_opt)
	.bind(nomination_id)
	.bind(&jam.id)
	.execute(&state.db)
	.await;

	let updated = match res {
		Ok(r) => r,
		Err(err) => {
			if let Some(db_err) = err.as_database_error() {
				if db_err.code().as_deref() == Some("23000") {
					return Err(AppError::bad_request("Nomination already exists"));
				}
			}
			return Err(err.into());
		}
	};

	if updated.rows_affected() == 0 {
		return Err(AppError::not_found("Nomination not found"));
	}

	let nominations = get_jam_nominations(&state.db, &jam.id).await?;
	Ok(HttpResponse::Ok().json(json!({ "success": true, "nominations": nominations })))
}

#[delete("/{slug}/nominations/{nominationId}")]
pub async fn delete_nomination(
	path: web::Path<(String, i64)>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, nomination_id) = path.into_inner();
	let jam = get_jam_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Mod jam not found"))?;
	require_jam_owner_or_mod(&state.db, &jam, auth.0.id).await?;

	let has_votes = sqlx::query(
		"SELECT id FROM mod_jam_votes WHERE jam_id = ? AND nomination_id = ? LIMIT 1",
	)
	.bind(&jam.id)
	.bind(nomination_id)
	.fetch_optional(&state.db)
	.await?;
	if has_votes.is_some() {
		return Err(AppError::bad_request("Nomination already has votes"));
	}

	sqlx::query("DELETE FROM mod_jam_nominations WHERE id = ? AND jam_id = ?")
		.bind(nomination_id)
		.bind(&jam.id)
		.execute(&state.db)
		.await?;

	let nominations = get_jam_nominations(&state.db, &jam.id).await?;
	Ok(HttpResponse::Ok().json(json!({ "success": true, "nominations": nominations })))
}

#[post("/{slug}/jury")]
pub async fn add_jury(
	path: web::Path<String>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let jam = get_jam_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Mod jam not found"))?;
	require_jam_owner_or_mod(&state.db, &jam, auth.0.id).await?;

	let user_slug = sanitize_plain_text(
		body.get("user_slug")
			.and_then(|v| v.as_str())
			.unwrap_or(""),
		false,
	)
	.to_lowercase();
	if user_slug.is_empty() {
		return Err(AppError::not_found("User not found"));
	}
	let user = sqlx::query("SELECT id FROM users WHERE slug = ? LIMIT 1")
		.bind(&user_slug)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("User not found"))?;
	let target_uid = row_i64(&user, "id");

	if target_uid == jam.owner_user_id {
		return Err(AppError::bad_request(
			"Organizer is already shown on the jury panel",
		));
	}

	let res = sqlx::query(
		"INSERT INTO mod_jam_jury (jam_id, user_id, created_by) VALUES (?, ?, ?)",
	)
	.bind(&jam.id)
	.bind(target_uid)
	.bind(auth.0.id)
	.execute(&state.db)
	.await;
	if let Err(err) = res {
		if let Some(db_err) = err.as_database_error() {
			if db_err.code().as_deref() == Some("23000") {
				return Err(AppError::bad_request("User is already a jury member"));
			}
		}
		return Err(err.into());
	}

	let jury = get_jam_jury(&state.db, &jam.id).await?;
	Ok(HttpResponse::Ok().json(json!({ "success": true, "jury": jury })))
}

#[delete("/{slug}/jury/{userId}")]
pub async fn remove_jury(
	path: web::Path<(String, i64)>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, target_uid) = path.into_inner();
	let jam = get_jam_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Mod jam not found"))?;
	require_jam_owner_or_mod(&state.db, &jam, auth.0.id).await?;

	sqlx::query("DELETE FROM mod_jam_jury WHERE jam_id = ? AND user_id = ?")
		.bind(&jam.id)
		.bind(target_uid)
		.execute(&state.db)
		.await?;

	let jury = get_jam_jury(&state.db, &jam.id).await?;
	Ok(HttpResponse::Ok().json(json!({ "success": true, "jury": jury })))
}

#[post("/{slug}/participants")]
pub async fn join_jam(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let jam = get_jam_by_slug(&state.db, &slug)
		.await?
		.filter(|j| j.status == "approved")
		.ok_or_else(|| AppError::not_found("Mod jam not found"))?;

	if jam.compute_lifecycle() != "running" {
		return Err(AppError::bad_request("Joining is closed"));
	}

	sqlx::query("INSERT IGNORE INTO mod_jam_participants (jam_id, user_id) VALUES (?, ?)")
		.bind(&jam.id)
		.bind(auth.0.id)
		.execute(&state.db)
		.await?;

	let sql = format!("SELECT {PARTICIPANTS_COUNT_SELECT} AS participants_count FROM mod_jams mj WHERE mj.id = ?");
	let row = sqlx::query(&sql).bind(&jam.id).fetch_one(&state.db).await?;
	let count = row_i64(&row, "participants_count");

	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"user_joined": true,
		"participants_count": count,
	})))
}

#[post("/{slug}/submissions")]
pub async fn submit_project(
	path: web::Path<String>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let jam = get_jam_by_slug(&state.db, &slug)
		.await?
		.filter(|j| j.status == "approved")
		.ok_or_else(|| AppError::not_found("Mod jam not found"))?;

	if jam.compute_lifecycle() != "submissions_open" {
		return Err(AppError::bad_request("Submissions are closed"));
	}

	let proj_id_param = body.get("project_id").and_then(|v| v.as_str());
	let proj_slug_param = body.get("project_slug").and_then(|v| v.as_str());
	let (lookup_col, lookup_val) = if let Some(pid) = proj_id_param.filter(|s| !s.is_empty()) {
		("p.id = ?", pid)
	} else if let Some(ps) = proj_slug_param.filter(|s| !s.is_empty()) {
		("p.slug = ?", ps)
	} else {
		return Err(AppError::bad_request("Approved mod owned by you is required"));
	};

	let proj_sql = format!(
		"SELECT p.id FROM projects p \
		 LEFT JOIN project_members pm ON pm.project_id = p.id AND pm.user_id = ? AND pm.status IN ('accept', 'accepted') \
		 WHERE {lookup_col} AND p.project_type = 'mod' AND p.status = 'approved' AND p.is_archived = 0 \
		 AND (p.user_id = ? OR pm.user_id IS NOT NULL) LIMIT 1"
	);
	let proj = sqlx::query(&proj_sql)
		.bind(auth.0.id)
		.bind(lookup_val)
		.bind(auth.0.id)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::bad_request("Approved mod owned by you is required"))?;
	let pid = row_str(&proj, "id");

	let existing = sqlx::query(
		"SELECT id FROM mod_jam_submissions WHERE jam_id = ? AND submitter_user_id = ? AND status = 'submitted' LIMIT 1",
	)
	.bind(&jam.id)
	.bind(auth.0.id)
	.fetch_optional(&state.db)
	.await?;
	if existing.is_some() {
		return Err(AppError::bad_request(
			"You already submitted a project to this mod jam",
		));
	}

	sqlx::query(
		"INSERT INTO mod_jam_submissions (jam_id, project_id, submitter_user_id, status) VALUES (?, ?, ?, 'submitted')",
	)
	.bind(&jam.id)
	.bind(&pid)
	.bind(auth.0.id)
	.execute(&state.db)
	.await?;

	sqlx::query("INSERT IGNORE INTO mod_jam_participants (jam_id, user_id) VALUES (?, ?)")
		.bind(&jam.id)
		.bind(auth.0.id)
		.execute(&state.db)
		.await?;

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[delete("/{slug}/submissions/me")]
pub async fn withdraw_submission(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let jam = get_jam_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Mod jam not found"))?;

	if jam.compute_lifecycle() != "submissions_open" {
		return Err(AppError::bad_request("Submissions are closed"));
	}

	sqlx::query(
		"UPDATE mod_jam_submissions SET status = 'withdrawn', updated_at = NOW() \
		 WHERE jam_id = ? AND submitter_user_id = ?",
	)
	.bind(&jam.id)
	.bind(auth.0.id)
	.execute(&state.db)
	.await?;

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[post("/{slug}/votes")]
pub async fn vote_submission(
	path: web::Path<String>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let jam = get_jam_by_slug(&state.db, &slug)
		.await?
		.filter(|j| j.status == "approved")
		.ok_or_else(|| AppError::not_found("Mod jam not found"))?;

	if jam.compute_lifecycle() != "voting_open" {
		return Err(AppError::bad_request("Voting is closed"));
	}

	let submission_id = body
		.get("submission_id")
		.and_then(|v| v.as_i64())
		.ok_or_else(|| AppError::bad_request("submission_id is required"))?;

	let sub = sqlx::query(
		"SELECT id, project_id, submitter_user_id FROM mod_jam_submissions \
		 WHERE id = ? AND jam_id = ? AND status = 'submitted' LIMIT 1",
	)
	.bind(submission_id)
	.bind(&jam.id)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Submission not found"))?;

	if row_i64(&sub, "submitter_user_id") == auth.0.id {
		return Err(AppError::bad_request(
			"You cannot vote for your own submission",
		));
	}

	let nominations = get_jam_nominations(&state.db, &jam.id).await?;
	let nomination_id = if !nominations.is_empty() {
		let nid = body
			.get("nomination_id")
			.and_then(|v| v.as_i64())
			.unwrap_or(0);
		if nid <= 0
			|| !nominations
				.iter()
				.any(|n| n.get("id").and_then(|v| v.as_i64()) == Some(nid))
		{
			return Err(AppError::bad_request("Valid nomination_id is required"));
		}
		nid
	} else {
		0
	};

	let existing = sqlx::query(
		"SELECT submission_id FROM mod_jam_votes \
		 WHERE jam_id = ? AND user_id = ? AND COALESCE(nomination_id, 0) = ? LIMIT 1",
	)
	.bind(&jam.id)
	.bind(auth.0.id)
	.bind(nomination_id)
	.fetch_optional(&state.db)
	.await?;
	if existing.is_some() {
		let msg = if !nominations.is_empty() {
			"You already voted in this nomination"
		} else {
			"You already voted in this mod jam"
		};
		return Err(AppError::bad_request(msg));
	}

	let jury_row = sqlx::query("SELECT user_id FROM mod_jam_jury WHERE jam_id = ? AND user_id = ? LIMIT 1")
		.bind(&jam.id)
		.bind(auth.0.id)
		.fetch_optional(&state.db)
		.await?;
	let vote_weight: i64 = if jury_row.is_some() { 3 } else { 1 };

	let res = sqlx::query(
		"INSERT INTO mod_jam_votes (jam_id, submission_id, user_id, nomination_id, vote_weight, created_at) \
		 VALUES (?, ?, ?, ?, ?, NOW())",
	)
	.bind(&jam.id)
	.bind(submission_id)
	.bind(auth.0.id)
	.bind(nomination_id)
	.bind(vote_weight)
	.execute(&state.db)
	.await;

	if let Err(err) = res {
		if let Some(db_err) = err.as_database_error() {
			if db_err.code().as_deref() == Some("23000") {
				return Err(AppError::bad_request("You already voted in this mod jam"));
			}
		}
		return Err(err.into());
	}

	let pid = row_str(&sub, "project_id");
	if let Ok(Some(prow)) = sqlx::query("SELECT slug FROM projects WHERE id = ? LIMIT 1")
		.bind(&pid)
		.fetch_optional(&state.db)
		.await
	{
		let pslug = row_str(&prow, "slug");
		bump_project_cache_version(&state.redis, &pslug).await;
	}

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[delete("/{slug}/votes/{submissionId}")]
pub async fn delete_vote(_auth: AuthUser) -> Result<HttpResponse, AppError> {
	Err(AppError::status_msg(
		StatusCode::METHOD_NOT_ALLOWED,
		"Votes cannot be removed",
	))
}

#[get("/{slug}/results")]
pub async fn get_results(
	path: web::Path<String>,
	auth: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let jam = get_jam_by_slug(&state.db, &slug)
		.await?
		.filter(|j| j.status == "approved")
		.ok_or_else(|| AppError::not_found("Mod jam not found"))?;

	if jam.compute_lifecycle() != "completed" {
		return Err(AppError::bad_request(
			"Results are available after voting ends",
		));
	}

	let uid = auth.0.as_ref().map(|u| u.id);
	let results = get_submissions(&state.db, &jam.id, uid, true).await?;

	Ok(HttpResponse::Ok().json(json!({
		"mod_jam": jam.to_json(false),
		"results": results,
	})))
}