use super::{
	format_mysql_dt, get_jam_by_slug, get_jam_jury, get_jam_nominations, get_submissions,
	normalize_links, parse_naive_dt, require_jam_owner_or_mod, JamRow, DEFAULT_JAM_AVATAR,
	JAM_SELECT_COLS, PARTICIPANTS_COUNT_SELECT,
};
use crate::{
	clients::db::row_i64,
	clients::storage::StorageScope,
	error::AppError,
	middleware::{
		auth::{AuthUser, OptionalAuthUser},
		project_access::{get_user_role, is_moderator_role, require_moderator},
	},
	state::AppState,
	utils::{
		images::{process_image, store_image, ProcessImageOptions},
		pagination::{normalize_enum, normalize_search, parse_pagination},
		sanitize::{sanitize_markdown_text, sanitize_plain_text},
		slug::{get_slug_validation_message, validate_slug},
	},
};
use actix_multipart::Multipart;
use actix_web::{get, post, put, web, HttpRequest, HttpResponse};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{Duration, Utc};
use futures_util::TryStreamExt;
use rand::RngCore;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

fn generate_id() -> String {
	let mut bytes = [0u8; 6];
	rand::thread_rng().fill_bytes(&mut bytes);
	URL_SAFE_NO_PAD.encode(bytes)
}

fn slugify_title(title: &str) -> String {
	let mut out = String::new();
	let mut last_dash = false;
	for c in title.to_lowercase().chars() {
		if c.is_ascii_alphanumeric() {
			out.push(c);
			last_dash = false;
		} else if (c.is_whitespace() || c == '-') && !last_dash && !out.is_empty() {
			out.push('-');
			last_dash = true;
		}
	}
	out.trim_matches('-').chars().take(80).collect()
}

struct JamFormPayload {
	fields: HashMap<String, Value>,
	avatar_bytes: Option<Vec<u8>>,
	cover_bytes: Option<Vec<u8>>,
}

async fn read_jam_payload(req: &HttpRequest, payload: &mut Multipart) -> Result<JamFormPayload, AppError> {
	let ct = req
		.headers()
		.get("content-type")
		.and_then(|v| v.to_str().ok())
		.unwrap_or("");
	if !ct.to_lowercase().starts_with("multipart/form-data") {
		return Err(AppError::bad_request("Expected multipart/form-data or JSON"));
	}
	let max_bytes = 8 * 1024 * 1024;
	let mut fields: HashMap<String, Value> = HashMap::new();
	let mut avatar_bytes: Option<Vec<u8>> = None;
	let mut cover_bytes: Option<Vec<u8>> = None;

	while let Some(mut field) = payload
		.try_next()
		.await
		.map_err(|e| AppError::bad_request(format!("Invalid multipart payload: {e}")))?
	{
		let name = field.name().unwrap_or("").to_string();
		if name == "avatar" || name == "cover" {
			let mut buf = Vec::new();
			while let Some(chunk) = field
				.try_next()
				.await
				.map_err(|e| AppError::bad_request(format!("Error reading upload: {e}")))?
			{
				if buf.len() + chunk.len() > max_bytes {
					return Err(AppError::status_msg(
						actix_web::http::StatusCode::PAYLOAD_TOO_LARGE,
						"Image exceeds 8 MiB limit",
					));
				}
				buf.extend_from_slice(&chunk);
			}
			if !buf.is_empty() {
				if name == "avatar" {
					avatar_bytes = Some(buf);
				} else {
					cover_bytes = Some(buf);
				}
			}
		} else {
			let mut buf = Vec::new();
			while let Some(chunk) = field
				.try_next()
				.await
				.map_err(|e| AppError::bad_request(format!("Error reading field: {e}")))?
			{
				if buf.len() + chunk.len() > 512 * 1024 {
					return Err(AppError::bad_request("Field value too large"));
				}
				buf.extend_from_slice(&chunk);
			}
			if let Ok(s) = String::from_utf8(buf) {
				fields.insert(name, Value::String(s));
			}
		}
	}

	Ok(JamFormPayload {
		fields,
		avatar_bytes,
		cover_bytes,
	})
}

async fn parse_jam_body(
	req: &HttpRequest,
	body_bytes: web::Bytes,
	payload: Option<Multipart>,
) -> Result<JamFormPayload, AppError> {
	if let Some(mut mp) = payload {
		let ct = req
			.headers()
			.get("content-type")
			.and_then(|v| v.to_str().ok())
			.unwrap_or("");
		if ct.to_lowercase().starts_with("multipart/form-data") {
			return read_jam_payload(req, &mut mp).await;
		}
	}
	let val: Value = serde_json::from_slice(&body_bytes).unwrap_or_else(|_| json!({}));
	let mut fields = HashMap::new();
	if let Some(obj) = val.as_object() {
		for (k, v) in obj {
			fields.insert(k.clone(), v.clone());
		}
	}
	Ok(JamFormPayload {
		fields,
		avatar_bytes: None,
		cover_bytes: None,
	})
}

fn validate_jam_draft_fields(
	title: &str,
	slug: &str,
	summary: &str,
	starts_at: Option<&str>,
	submissions_start_at: Option<&str>,
	submissions_end_at: Option<&str>,
	voting_starts_at: Option<&str>,
	voting_end_at: Option<&str>,
) -> Option<&'static str> {
	if title.is_empty() || slug.is_empty() || summary.is_empty() {
		return Some("Mod jam requires title, slug and summary");
	}
	if summary.chars().count() < 30 || summary.chars().count() > 280 {
		return Some("Summary must be 30-280 characters");
	}
	let s_at = parse_naive_dt(starts_at);
	let sub_s = parse_naive_dt(submissions_start_at.or(starts_at));
	let sub_e = parse_naive_dt(submissions_end_at);
	let v_s = parse_naive_dt(voting_starts_at);
	let v_e = parse_naive_dt(voting_end_at);
	if let (Some(a), Some(b)) = (s_at, sub_s) {
		if a > b {
			return Some("Submissions must open after mod jam starts");
		}
	}
	if let (Some(a), Some(b)) = (sub_s, sub_e) {
		if a >= b {
			return Some("Submissions open date must be before submissions deadline");
		}
	}
	if let (Some(a), Some(b)) = (sub_e, v_s) {
		if a > b {
			return Some("Community voting must open after submissions close");
		}
	}
	if let (Some(a), Some(b)) = (v_s, v_e) {
		if a > b {
			return Some("Winners announcement must be after community voting opens");
		}
	}
	None
}

#[get("/moderation")]
pub async fn moderation_jams(
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	require_moderator(&state, auth.0.id).await?;
	let sql = format!(
		"SELECT {JAM_SELECT_COLS}, 0 AS submissions_count, 0 AS participants_count, 0 AS votes_count \
		 FROM mod_jams mj LEFT JOIN users u ON u.id = mj.owner_user_id \
		 WHERE mj.status = 'pending_review' ORDER BY mj.updated_at ASC"
	);
	let rows = sqlx::query(&sql).fetch_all(&state.db).await?;
	let jams: Vec<Value> = rows
		.iter()
		.map(|r| JamRow::from_row(r).to_json(false))
		.collect();
	Ok(HttpResponse::Ok().json(json!({ "mod_jams": jams })))
}

#[get("/mine")]
pub async fn my_jams(
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let sql = format!(
		"SELECT {JAM_SELECT_COLS}, \
		 (SELECT COUNT(*) FROM mod_jam_submissions mjs WHERE mjs.jam_id = mj.id AND mjs.status = 'submitted') AS submissions_count, \
		 {PARTICIPANTS_COUNT_SELECT} AS participants_count, \
		 (SELECT COALESCE(SUM(COALESCE(mjv.vote_weight, 1)), 0) FROM mod_jam_votes mjv WHERE mjv.jam_id = mj.id) AS votes_count \
		 FROM mod_jams mj LEFT JOIN users u ON u.id = mj.owner_user_id \
		 WHERE mj.owner_user_id = ? ORDER BY mj.updated_at DESC"
	);
	let rows = sqlx::query(&sql).bind(auth.0.id).fetch_all(&state.db).await?;
	let jams: Vec<Value> = rows
		.iter()
		.map(|r| JamRow::from_row(r).to_json(false))
		.collect();
	Ok(HttpResponse::Ok().json(json!({ "mod_jams": jams })))
}

#[derive(Deserialize)]
pub struct ListJamsQuery {
	pub status: Option<String>,
	pub search: Option<String>,
	pub page: Option<String>,
	pub limit: Option<String>,
}

#[get("")]
pub async fn list_jams(
	query: web::Query<ListJamsQuery>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let status = normalize_enum(
		query.status.as_deref(),
		&["active", "completed"],
		"active",
		"status filter",
		true,
	)?;
	let search = normalize_search(query.search.as_deref(), 80);
	let pag = parse_pagination(
		query.limit.as_deref(),
		query.page.as_deref(),
		None,
		None,
		20,
		50,
		false,
	)?;

	let mut where_clause = String::from("WHERE mj.status = 'approved'");
	if status == "active" {
		where_clause.push_str(" AND mj.voting_end_at >= NOW()");
	} else {
		where_clause.push_str(" AND mj.voting_end_at < NOW()");
	}
	let mut prefix_search: Option<String> = None;
	if !search.is_empty() {
		where_clause.push_str(" AND mj.title LIKE ?");
		let escaped = search.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
		prefix_search = Some(format!("{escaped}%"));
	}

	let list_sql = format!(
		"SELECT {JAM_SELECT_COLS}, \
		 (SELECT COUNT(*) FROM mod_jam_submissions mjs WHERE mjs.jam_id = mj.id AND mjs.status = 'submitted') AS submissions_count, \
		 {PARTICIPANTS_COUNT_SELECT} AS participants_count, \
		 (SELECT COALESCE(SUM(COALESCE(mjv.vote_weight, 1)), 0) FROM mod_jam_votes mjv WHERE mjv.jam_id = mj.id) AS votes_count \
		 FROM mod_jams mj LEFT JOIN users u ON u.id = mj.owner_user_id \
		 {where_clause} ORDER BY mj.starts_at DESC, mj.id DESC LIMIT ? OFFSET ?"
	);
	let mut q = sqlx::query(&list_sql);
	if let Some(ref ps) = prefix_search {
		q = q.bind(ps);
	}
	let rows = q.bind(pag.limit).bind(pag.offset).fetch_all(&state.db).await?;

	let count_sql = format!("SELECT COUNT(*) AS total FROM mod_jams mj {where_clause}");
	let mut cq = sqlx::query(&count_sql);
	if let Some(ref ps) = prefix_search {
		cq = cq.bind(ps);
	}
	let total = row_i64(&cq.fetch_one(&state.db).await?, "total");

	let jams: Vec<Value> = rows
		.iter()
		.map(|r| JamRow::from_row(r).to_json(false))
		.collect();

	Ok(HttpResponse::Ok().json(json!({
		"mod_jams": jams,
		"totalPages": ((total as f64) / (pag.limit as f64)).ceil() as i64,
		"currentPage": pag.page,
	})))
}

#[post("")]
pub async fn create_jam(
	req: HttpRequest,
	mut payload: Multipart,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let jam_id = generate_id();
	let ct = req
		.headers()
		.get("content-type")
		.and_then(|v| v.to_str().ok())
		.unwrap_or("")
		.to_lowercase();
	let form = if ct.starts_with("multipart/form-data") {
		read_jam_payload(&req, &mut payload).await?
	} else {
		JamFormPayload {
			fields: HashMap::new(),
			avatar_bytes: None,
			cover_bytes: None,
		}
	};

	let title = sanitize_plain_text(
		form.fields
			.get("title")
			.and_then(|v| v.as_str())
			.unwrap_or(""),
		false,
	);
	let raw_slug = form
		.fields
		.get("slug")
		.and_then(|v| v.as_str())
		.map(str::to_string)
		.unwrap_or_else(|| slugify_title(&title));
	let slug_val = validate_slug(&raw_slug, 4, 80, false);
	if !slug_val.valid || slug_val.normalized.is_empty() {
		return Err(AppError::bad_request(
			get_slug_validation_message(slug_val.reason),
		));
	}
	let slug = slug_val.normalized;

	let existing = sqlx::query("SELECT id FROM mod_jams WHERE slug = ? LIMIT 1")
		.bind(&slug)
		.fetch_optional(&state.db)
		.await?;
	if existing.is_some() {
		return Err(AppError::bad_request("Slug is already taken"));
	}

	let summary = sanitize_plain_text(
		form.fields
			.get("summary")
			.and_then(|v| v.as_str())
			.unwrap_or(""),
		false,
	);
	let description = sanitize_markdown_text(
		form.fields
			.get("description")
			.and_then(|v| v.as_str())
			.unwrap_or(""),
	);
	let rules = sanitize_markdown_text(
		form.fields
			.get("rules")
			.and_then(|v| v.as_str())
			.unwrap_or(""),
	);
	let external_links = form
		.fields
		.get("external_links")
		.map(|v| Value::Object(normalize_links(v)).to_string())
		.unwrap_or_else(|| "{}".to_string());

	let now = Utc::now().naive_utc();
	let resolve_dt = |key: &str, default_days: i64| -> Result<String, AppError> {
		if let Some(v) = form.fields.get(key).and_then(|v| v.as_str()) {
			let dt = parse_naive_dt(Some(v))
				.ok_or_else(|| AppError::bad_request(format!("Invalid {key}")))?;
			Ok(format_mysql_dt(dt))
		} else {
			Ok(format_mysql_dt(now + Duration::days(default_days)))
		}
	};

	let starts_at = resolve_dt("starts_at", 1)?;
	let submissions_start_at = resolve_dt("submissions_start_at", 7)?;
	let submissions_end_at = resolve_dt("submissions_end_at", 14)?;
	let voting_starts_at = resolve_dt("voting_starts_at", 14)?;
	let voting_end_at = resolve_dt("voting_end_at", 21)?;

	let vote_limit = match form.fields.get("vote_limit") {
		Some(v) => {
			let n = v
				.as_i64()
				.or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
				.unwrap_or(0);
			if !(1..=20).contains(&n) {
				return Err(AppError::bad_request(
					"vote_limit must be an integer from 1 to 20",
				));
			}
			n
		}
		None => 1,
	};

	if let Some(err) = validate_jam_draft_fields(
		&title,
		&slug,
		&summary,
		Some(&starts_at),
		Some(&submissions_start_at),
		Some(&submissions_end_at),
		Some(&voting_starts_at),
		Some(&voting_end_at),
	) {
		return Err(AppError::bad_request(err));
	}

	let mut avatar_url = DEFAULT_JAM_AVATAR.to_string();
	let mut color: Option<i64> = None;
	if let Some(bytes) = form.avatar_bytes {
		let img = process_image(
			&bytes,
			ProcessImageOptions {
				keep_webp: true,
				color: true,
				..Default::default()
			},
		)
		.await?;
		color = img.color.map(|c| c as i64);
		let (_k, url) =
			store_image(&state.storage, &format!("mod-jams/{jam_id}/avatar"), &img).await?;
		avatar_url = url;
	}
	let mut cover_url: Option<String> = None;
	if let Some(bytes) = form.cover_bytes {
		let img = process_image(
			&bytes,
			ProcessImageOptions {
				keep_webp: true,
				color: false,
				..Default::default()
			},
		)
		.await?;
		let (_k, url) =
			store_image(&state.storage, &format!("mod-jams/{jam_id}/cover"), &img).await?;
		cover_url = Some(url);
	}

	sqlx::query(
		"INSERT INTO mod_jams \
		 (id, owner_user_id, title, slug, summary, description, rules, avatar_url, cover_url, color, \
		  external_links, starts_at, submissions_start_at, submissions_end_at, voting_starts_at, voting_end_at, vote_limit) \
		 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
	)
	.bind(&jam_id)
	.bind(auth.0.id)
	.bind(&title)
	.bind(&slug)
	.bind(&summary)
	.bind(&description)
	.bind(&rules)
	.bind(&avatar_url)
	.bind(&cover_url)
	.bind(color)
	.bind(&external_links)
	.bind(&starts_at)
	.bind(&submissions_start_at)
	.bind(&submissions_end_at)
	.bind(&voting_starts_at)
	.bind(&voting_end_at)
	.bind(vote_limit)
	.execute(&state.db)
	.await?;

	let created = get_jam_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::internal("Failed to load created mod jam"))?;

	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"mod_jam": created.to_json(false),
	})))
}

#[get("/{slug}")]
pub async fn get_jam(
	path: web::Path<String>,
	auth: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let jam = get_jam_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Mod jam not found"))?;

	let uid = auth.0.as_ref().map(|u| u.id);
	let can_view_draft = if let Some(user_id) = uid {
		if jam.owner_user_id == user_id {
			true
		} else {
			let role = get_user_role(&state.db, user_id).await?;
			is_moderator_role(role.as_deref())
		}
	} else {
		false
	};

	if jam.status != "approved" && !can_view_draft {
		return Err(AppError::not_found("Mod jam not found"));
	}

	let lifecycle = jam.compute_lifecycle();
	let submissions =
		get_submissions(&state.db, &jam.id, uid, lifecycle == "completed").await?;
	let jury = get_jam_jury(&state.db, &jam.id).await?;
	let nominations = get_jam_nominations(&state.db, &jam.id).await?;

	let user_joined = if let Some(user_id) = uid {
		let row = sqlx::query(
			"SELECT EXISTS(SELECT 1 FROM mod_jam_participants WHERE jam_id = ? AND user_id = ?) \
			 OR EXISTS(SELECT 1 FROM mod_jam_submissions WHERE jam_id = ? AND submitter_user_id = ? AND status = 'submitted') AS is_joined",
		)
		.bind(&jam.id)
		.bind(user_id)
		.bind(&jam.id)
		.bind(user_id)
		.fetch_one(&state.db)
		.await?;
		row_i64(&row, "is_joined") != 0
	} else {
		false
	};

	Ok(HttpResponse::Ok().json(json!({
		"mod_jam": jam.to_json(user_joined),
		"submissions": submissions,
		"jury": jury,
		"nominations": nominations,
		"permissions": {
			"can_edit": can_view_draft,
			"can_join": uid.is_some() && lifecycle == "running" && !user_joined,
			"can_submit": uid.is_some() && lifecycle == "submissions_open",
			"can_vote": uid.is_some() && lifecycle == "voting_open",
		}
	})))
}

#[put("/{slug}")]
pub async fn update_jam(
	path: web::Path<String>,
	req: HttpRequest,
	body: web::Payload,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let jam = get_jam_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Mod jam not found"))?;
	require_jam_owner_or_mod(&state.db, &jam, auth.0.id).await?;

	let form = parse_jam_body(&req, web::Bytes::new(), Some(Multipart::new(req.headers(), body))).await?;

	let mut set_clauses: Vec<String> = Vec::new();
	let mut binds: Vec<Value> = Vec::new();

	let next_title = if let Some(v) = form.fields.get("title").and_then(|v| v.as_str()) {
		let t = sanitize_plain_text(v, false);
		set_clauses.push("title = ?".to_string());
		binds.push(json!(t));
		t
	} else {
		jam.title.clone()
	};

	let next_slug = if let Some(v) = form.fields.get("slug").and_then(|v| v.as_str()) {
		let val = validate_slug(v, 4, 80, false);
		if !val.valid {
			return Err(AppError::bad_request(get_slug_validation_message(val.reason)));
		}
		if val.normalized != jam.slug {
			let exists = sqlx::query("SELECT id FROM mod_jams WHERE slug = ? AND id != ? LIMIT 1")
				.bind(&val.normalized)
				.bind(&jam.id)
				.fetch_optional(&state.db)
				.await?;
			if exists.is_some() {
				return Err(AppError::bad_request("Slug is already taken"));
			}
		}
		set_clauses.push("slug = ?".to_string());
		binds.push(json!(val.normalized));
		val.normalized
	} else {
		jam.slug.clone()
	};

	let next_summary = if let Some(v) = form.fields.get("summary").and_then(|v| v.as_str()) {
		let s = sanitize_plain_text(v, false);
		set_clauses.push("summary = ?".to_string());
		binds.push(json!(s));
		s
	} else {
		jam.summary.clone()
	};

	if let Some(v) = form.fields.get("description").and_then(|v| v.as_str()) {
		set_clauses.push("description = ?".to_string());
		binds.push(json!(sanitize_markdown_text(v)));
	}
	if let Some(v) = form.fields.get("rules").and_then(|v| v.as_str()) {
		set_clauses.push("rules = ?".to_string());
		binds.push(json!(sanitize_markdown_text(v)));
	}
	if let Some(v) = form.fields.get("external_links") {
		set_clauses.push("external_links = ?".to_string());
		binds.push(json!(Value::Object(normalize_links(v)).to_string()));
	}

	let mut next_dates: HashMap<&str, Option<String>> = HashMap::from([
		("starts_at", jam.starts_at.clone()),
		("submissions_start_at", jam.submissions_start_at.clone()),
		("submissions_end_at", jam.submissions_end_at.clone()),
		("voting_starts_at", jam.voting_starts_at.clone()),
		("voting_end_at", jam.voting_end_at.clone()),
	]);

	for df in [
		"starts_at",
		"submissions_start_at",
		"submissions_end_at",
		"voting_starts_at",
		"voting_end_at",
	] {
		if let Some(v) = form.fields.get(df).and_then(|v| v.as_str()) {
			let dt = parse_naive_dt(Some(v))
				.ok_or_else(|| AppError::bad_request(format!("Invalid {df}")))?;
			let formatted = format_mysql_dt(dt);
			set_clauses.push(format!("{df} = ?"));
			binds.push(json!(formatted));
			next_dates.insert(df, Some(formatted));
		}
	}

	if let Some(v) = form.fields.get("vote_limit") {
		let n = v
			.as_i64()
			.or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
			.unwrap_or(0);
		if !(1..=20).contains(&n) {
			return Err(AppError::bad_request(
				"vote_limit must be an integer from 1 to 20",
			));
		}
		set_clauses.push("vote_limit = ?".to_string());
		binds.push(json!(n));
	}

	let mut new_avatar_url: Option<String> = None;
	if let Some(bytes) = form.avatar_bytes {
		let img = process_image(
			&bytes,
			ProcessImageOptions {
				keep_webp: true,
				color: true,
				..Default::default()
			},
		)
		.await?;
		let (_k, url) = store_image(
			&state.storage,
			&format!("mod-jams/{}/avatar", jam.id),
			&img,
		)
		.await?;
		set_clauses.push("avatar_url = ?".to_string());
		binds.push(json!(url));
		if let Some(c) = img.color {
			set_clauses.push("color = ?".to_string());
			binds.push(json!(c as i64));
		}
		new_avatar_url = Some(url);
	}

	let mut new_cover_url: Option<String> = None;
	if let Some(bytes) = form.cover_bytes {
		let img = process_image(
			&bytes,
			ProcessImageOptions {
				keep_webp: true,
				color: false,
				..Default::default()
			},
		)
		.await?;
		let (_k, url) = store_image(
			&state.storage,
			&format!("mod-jams/{}/cover", jam.id),
			&img,
		)
		.await?;
		set_clauses.push("cover_url = ?".to_string());
		binds.push(json!(url));
		new_cover_url = Some(url);
	}

	if set_clauses.is_empty() {
		return Err(AppError::bad_request("No data to update"));
	}

	if let Some(err) = validate_jam_draft_fields(
		&next_title,
		&next_slug,
		&next_summary,
		next_dates.get("starts_at").and_then(|o| o.as_deref()),
		next_dates.get("submissions_start_at").and_then(|o| o.as_deref()),
		next_dates.get("submissions_end_at").and_then(|o| o.as_deref()),
		next_dates.get("voting_starts_at").and_then(|o| o.as_deref()),
		next_dates.get("voting_end_at").and_then(|o| o.as_deref()),
	) {
		return Err(AppError::bad_request(err));
	}

	let sql = format!("UPDATE mod_jams SET {} WHERE id = ?", set_clauses.join(", "));
	let mut q = sqlx::query(&sql);
	for b in &binds {
		match b {
			Value::Number(n) => q = q.bind(n.as_i64().unwrap_or(0)),
			Value::String(s) => q = q.bind(s),
			_ => q = q.bind(b.to_string()),
		}
	}
	q.bind(&jam.id).execute(&state.db).await?;

	let prefix = format!("mod-jams/{}/", jam.id);
	if let Some(ref nu) = new_avatar_url {
		if let Some(ref old) = jam.avatar_url {
			if old != nu {
				if let Some(k) = old.strip_prefix("https://cdn.modifold.com/") {
					if k.starts_with(&prefix) {
						let _ = state.storage.delete_object(StorageScope::Public, k).await;
					}
				}
			}
		}
	}
	if let Some(ref nu) = new_cover_url {
		if let Some(ref old) = jam.cover_url {
			if old != nu {
				if let Some(k) = old.strip_prefix("https://cdn.modifold.com/") {
					if k.starts_with(&prefix) {
						let _ = state.storage.delete_object(StorageScope::Public, k).await;
					}
				}
			}
		}
	}

	sqlx::query(
		"INSERT INTO mod_jam_moderation_logs (jam_id, action, moderator_id, reason) VALUES (?, 'edited', NULL, NULL)",
	)
	.bind(&jam.id)
	.execute(&state.db)
	.await?;

	let updated = get_jam_by_slug(&state.db, &next_slug)
		.await?
		.ok_or_else(|| AppError::internal("Failed to load updated mod jam"))?;

	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"mod_jam": updated.to_json(false),
	})))
}

#[post("/{slug}/submit-review")]
pub async fn submit_review(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let jam = get_jam_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Mod jam not found"))?;
	require_jam_owner_or_mod(&state.db, &jam, auth.0.id).await?;

	if jam.title.is_empty()
		|| jam.slug.is_empty()
		|| jam.summary.is_empty()
		|| jam.description.is_empty()
		|| jam.rules.is_empty()
	{
		return Err(AppError::bad_request(
			"Mod jam requires title, slug, summary, description and rules",
		));
	}
	if let Some(err) = validate_jam_draft_fields(
		&jam.title,
		&jam.slug,
		&jam.summary,
		jam.starts_at.as_deref(),
		jam.submissions_start_at.as_deref(),
		jam.submissions_end_at.as_deref(),
		jam.voting_starts_at.as_deref(),
		jam.voting_end_at.as_deref(),
	) {
		return Err(AppError::bad_request(err));
	}
	if parse_naive_dt(jam.starts_at.as_deref()).is_none()
		|| parse_naive_dt(jam.submissions_end_at.as_deref()).is_none()
		|| parse_naive_dt(jam.voting_starts_at.as_deref()).is_none()
		|| parse_naive_dt(jam.voting_end_at.as_deref()).is_none()
	{
		return Err(AppError::bad_request("Dates are required"));
	}

	sqlx::query(
		"UPDATE mod_jams SET status = 'pending_review', rejection_reason = NULL WHERE id = ?",
	)
	.bind(&jam.id)
	.execute(&state.db)
	.await?;

	sqlx::query(
		"INSERT INTO mod_jam_moderation_logs (jam_id, action, moderator_id, reason) VALUES (?, 'submitted', NULL, NULL)",
	)
	.bind(&jam.id)
	.execute(&state.db)
	.await?;

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[post("/{id}/moderate")]
pub async fn moderate_jam(
	path: web::Path<String>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	require_moderator(&state, auth.0.id).await?;
	let jam_id = path.into_inner();
	let status = body.get("status").and_then(|v| v.as_str()).unwrap_or("");
	if !matches!(status, "approved" | "rejected") {
		return Err(AppError::bad_request("Invalid status"));
	}

	let exists = sqlx::query("SELECT id FROM mod_jams WHERE id = ? LIMIT 1")
		.bind(&jam_id)
		.fetch_optional(&state.db)
		.await?;
	if exists.is_none() {
		return Err(AppError::not_found("Mod jam not found"));
	}

	let reason_raw = body.get("reason").and_then(|v| v.as_str());
	let clean_reason = reason_raw.map(|r| sanitize_plain_text(r, true));
	let stored_reason = if status == "rejected" {
		Some(clean_reason.clone().unwrap_or_default())
	} else {
		None
	};

	sqlx::query(
		"UPDATE mod_jams SET status = ?, rejection_reason = ?, reviewed_by = ?, reviewed_at = NOW() WHERE id = ?",
	)
	.bind(status)
	.bind(&stored_reason)
	.bind(auth.0.id)
	.bind(&jam_id)
	.execute(&state.db)
	.await?;

	sqlx::query(
		"INSERT INTO mod_jam_moderation_logs (jam_id, action, moderator_id, reason) VALUES (?, ?, ?, ?)",
	)
	.bind(&jam_id)
	.bind(status)
	.bind(auth.0.id)
	.bind(&clean_reason)
	.execute(&state.db)
	.await?;

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}