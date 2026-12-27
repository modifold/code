use crate::{
	clients::db::{row_i64, row_opt_str, row_str},
	clients::storage::StorageScope,
	error::AppError,
	middleware::{
		auth::AuthUser,
		project_access::{get_user_role, require_moderator},
	},
	state::AppState,
	utils::{
		achievements::{award_achievement_to_user, codes},
		images::{process_image, store_image, ProcessImageOptions},
		pagination::{normalize_search, parse_pagination},
		profile_badges::get_visible_profile_badge,
		sanitize::sanitize_plain_text,
		slug::validate_slug,
	},
};
use actix_multipart::Multipart;
use actix_web::{get, http::StatusCode, put, web, HttpRequest, HttpResponse};
use futures_util::TryStreamExt;
use serde::Deserialize;
use serde_json::{json, Value};

fn contains_emoji(s: &str) -> bool {
	s.chars().any(|c| {
		let cp = c as u32;
		(0x1F300..=0x1FAFF).contains(&cp) || (0x2600..=0x27BF).contains(&cp)
	})
}

async fn require_admin(state: &AppState, user_id: i64) -> Result<(), AppError> {
	let role = get_user_role(&state.db, user_id).await?;
	if role.as_deref() == Some("admin") {
		Ok(())
	} else {
		Err(AppError::status_json(
			StatusCode::FORBIDDEN,
			json!({ "code": "forbidden", "message": "Unauthorized" }),
		))
	}
}

fn parse_user_id(raw: &str) -> Result<i64, AppError> {
	if raw.is_empty() || !raw.chars().all(|c| c.is_ascii_digit()) {
		return Err(AppError::status_json(
			StatusCode::BAD_REQUEST,
			json!({ "code": "invalidUserId", "message": "Invalid user ID" }),
		));
	}
	let id = raw.parse::<i64>().unwrap_or(0);
	if !(1..=2_147_483_647).contains(&id) {
		return Err(AppError::status_json(
			StatusCode::BAD_REQUEST,
			json!({ "code": "invalidUserId", "message": "Invalid user ID" }),
		));
	}
	Ok(id)
}

#[derive(Deserialize)]
pub struct UsersListQuery {
	pub page: Option<String>,
	pub limit: Option<String>,
	pub search: Option<String>,
}

#[get("")]
pub async fn list_users(
	query: web::Query<UsersListQuery>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	require_moderator(&state, auth.0.id).await?;
	let pag = parse_pagination(
		query.limit.as_deref(),
		query.page.as_deref(),
		None,
		None,
		15,
		50,
		false,
	)?;
	let search = normalize_search(query.search.as_deref(), 100);
	let like = format!(
		"%{}%",
		search
			.replace('!', "!!")
			.replace('%', "!%")
			.replace('_', "!_")
	);
	let where_sql = if search.is_empty() {
		""
	} else {
		" WHERE (username LIKE ? ESCAPE '!' OR slug LIKE ? ESCAPE '!')"
	};

	let list_sql = format!(
		"SELECT id, username, slug, avatar, email, description, created_at, isRole, isVerified, active_profile_badge \
		 FROM users{where_sql} ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?"
	);
	let mut q = sqlx::query(&list_sql);
	if !search.is_empty() {
		q = q.bind(&like).bind(&like);
	}
	let rows = q.bind(pag.limit).bind(pag.offset).fetch_all(&state.db).await?;

	let count_sql = format!("SELECT COUNT(*) AS total FROM users{where_sql}");
	let mut cq = sqlx::query(&count_sql);
	if !search.is_empty() {
		cq = cq.bind(&like).bind(&like);
	}
	let total = row_i64(&cq.fetch_one(&state.db).await?, "total");

	let users: Vec<Value> = rows
		.iter()
		.map(|r| {
			json!({
				"id": row_i64(r, "id"),
				"username": row_str(r, "username"),
				"slug": row_opt_str(r, "slug"),
				"avatar": row_opt_str(r, "avatar"),
				"email": row_opt_str(r, "email"),
				"description": row_opt_str(r, "description"),
				"created_at": row_i64(r, "created_at"),
				"isRole": row_opt_str(r, "isRole"),
				"isVerified": row_i64(r, "isVerified"),
				"activeProfileBadge": row_opt_str(r, "active_profile_badge"),
			})
		})
		.collect();

	Ok(HttpResponse::Ok().json(json!({
		"users": users,
		"totalPages": (((total as f64) / (pag.limit as f64)).ceil() as i64).max(1),
		"currentPage": pag.page,
		"totalUsers": total,
	})))
}

#[get("/{id}/achievements")]
pub async fn get_user_achievements(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	require_admin(&state, auth.0.id).await?;
	let id = parse_user_id(&path.into_inner())?;

	let user = sqlx::query("SELECT id, isVerified FROM users WHERE id = ? LIMIT 1")
		.bind(id)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| {
			AppError::status_json(
				StatusCode::NOT_FOUND,
				json!({ "code": "userNotFound", "message": "User not found" }),
			)
		})?;
	let is_verified = row_i64(&user, "isVerified") == 1;

	let rows = sqlx::query(
		"SELECT a.code, a.name, a.description, a.icon_url, a.is_manual_only, \
		 ua.id AS award_id, ua.awarded_at, issuer.username AS awarded_by \
		 FROM achievements a \
		 LEFT JOIN user_achievements ua ON ua.achievement_id = a.id AND ua.user_id = ? \
		 LEFT JOIN users issuer ON issuer.id = ua.awarded_by_user_id \
		 WHERE a.is_active = 1 ORDER BY a.id",
	)
	.bind(id)
	.fetch_all(&state.db)
	.await?;

	let achievements: Vec<Value> = rows
		.iter()
		.map(|r| {
			let code = row_str(r, "code");
			let award_id = sqlx::Row::try_get::<Option<i64>, _>(r, "award_id")
				.ok()
				.flatten();
			let earned = award_id.is_some() || (code == codes::CREATOR && is_verified);
			json!({
				"code": code,
				"name": row_str(r, "name"),
				"description": row_opt_str(r, "description"),
				"icon_url": row_opt_str(r, "icon_url"),
				"is_manual_only": row_i64(r, "is_manual_only"),
				"earned": earned,
				"awarded_at": award_id.map(|_| row_i64(r, "awarded_at")),
				"awarded_by": row_opt_str(r, "awarded_by"),
			})
		})
		.collect();

	Ok(HttpResponse::Ok().json(json!({ "achievements": achievements })))
}

#[put("/{id}/achievements/{code}")]
pub async fn set_user_achievement(
	path: web::Path<(String, String)>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	require_admin(&state, auth.0.id).await?;
	let (raw_id, code) = path.into_inner();
	let id = parse_user_id(&raw_id)?;
	let earned = body.get("earned").and_then(|v| v.as_bool()).ok_or_else(|| {
		AppError::status_json(
			StatusCode::BAD_REQUEST,
			json!({ "code": "invalidAchievementUpdate", "message": "Invalid achievement update" }),
		)
	})?;
	if code.is_empty()
		|| code.len() > 80
		|| !code.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
	{
		return Err(AppError::status_json(
			StatusCode::BAD_REQUEST,
			json!({ "code": "invalidAchievementUpdate", "message": "Invalid achievement update" }),
		));
	}

	let mut tx = state.db.begin().await?;
	let user = sqlx::query("SELECT id FROM users WHERE id = ? FOR UPDATE")
		.bind(id)
		.fetch_optional(&mut *tx)
		.await?;
	if user.is_none() {
		return Err(AppError::status_json(
			StatusCode::NOT_FOUND,
			json!({ "code": "userNotFound", "message": "User not found" }),
		));
	}

	let ach = sqlx::query("SELECT id FROM achievements WHERE code = ? AND is_active = 1")
		.bind(&code)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or_else(|| {
			AppError::status_json(
				StatusCode::NOT_FOUND,
				json!({ "code": "achievementNotFound", "message": "Achievement not found" }),
			)
		})?;
	let ach_id = row_i64(&ach, "id");

	if earned {
		award_achievement_to_user(
			&state.db,
			id,
			&code,
			Some("moderation"),
			None,
			Some(auth.0.id),
			None,
		)
		.await;
	} else {
		sqlx::query("DELETE FROM user_achievements WHERE user_id = ? AND achievement_id = ?")
			.bind(id)
			.bind(ach_id)
			.execute(&mut *tx)
			.await?;
		sqlx::query("UPDATE users SET active_profile_badge = NULL WHERE id = ? AND active_profile_badge = ?")
			.bind(id)
			.bind(&code)
			.execute(&mut *tx)
			.await?;
	}

	if code == codes::CREATOR {
		sqlx::query("UPDATE users SET isVerified = ? WHERE id = ?")
			.bind(if earned { 1 } else { 0 })
			.bind(id)
			.execute(&mut *tx)
			.await?;
	}

	tx.commit().await?;
	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[put("/{id}")]
pub async fn update_user(
	path: web::Path<String>,
	req: HttpRequest,
	body_payload: web::Payload,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	require_admin(&state, auth.0.id).await?;
	let id = parse_user_id(&path.into_inner())?;

	let ct = req
		.headers()
		.get("content-type")
		.and_then(|v| v.to_str().ok())
		.unwrap_or("")
		.to_lowercase();

	let mut fields: serde_json::Map<String, Value> = serde_json::Map::new();
	let mut avatar_bytes: Option<Vec<u8>> = None;

	if ct.starts_with("multipart/form-data") {
		let mut mp = Multipart::new(req.headers(), body_payload);
		let max_bytes = 20 * 1024 * 1024;
		while let Some(mut field) = mp
			.try_next()
			.await
			.map_err(|e| AppError::bad_request(format!("Invalid multipart payload: {e}")))?
		{
			let name = field.name().unwrap_or("").to_string();
			let mut buf = Vec::new();
			while let Some(chunk) = field
				.try_next()
				.await
				.map_err(|e| AppError::bad_request(format!("Error reading upload: {e}")))?
			{
				if buf.len() + chunk.len() > max_bytes {
					return Err(AppError::status_msg(
						StatusCode::PAYLOAD_TOO_LARGE,
						"File exceeds 20 MiB limit",
					));
				}
				buf.extend_from_slice(&chunk);
			}
			if name == "avatar" {
				if !buf.is_empty() {
					avatar_bytes = Some(buf);
				}
			} else if let Ok(s) = String::from_utf8(buf) {
				fields.insert(name, Value::String(s));
			}
		}
	} else {
		let bytes = body_payload.to_bytes().await.unwrap_or_default();
		if let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&bytes) {
			fields = map;
		}
	}

	let new_avatar_url = if let Some(bytes) = avatar_bytes {
		let img = process_image(&bytes, ProcessImageOptions::default()).await?;
		let (_k, url) = store_image(&state.storage, &format!("users/{id}/avatar"), &img).await?;
		Some(url)
	} else {
		None
	};

	let mut tx = state.db.begin().await?;
	let target = sqlx::query(
		"SELECT id, username, slug, avatar, email, description, created_at, isRole, isVerified, active_profile_badge \
		 FROM users WHERE id = ? FOR UPDATE",
	)
	.bind(id)
	.fetch_optional(&mut *tx)
	.await?
	.ok_or_else(|| {
		AppError::status_json(
			StatusCode::NOT_FOUND,
			json!({ "code": "userNotFound", "message": "User not found" }),
		)
	})?;

	let mut set_clauses: Vec<String> = Vec::new();
	let mut binds: Vec<Option<String>> = Vec::new();

	if let Some(v) = fields.get("username") {
		let raw = v.as_str().unwrap_or("");
		let trimmed = raw.trim();
		if trimmed.is_empty() || raw.len() > 100 {
			return Err(AppError::status_json(
				StatusCode::BAD_REQUEST,
				json!({ "code": "invalidUsername", "message": "Invalid username", "field": "username" }),
			));
		}
		let clean = sanitize_plain_text(trimmed, false);
		if clean.is_empty() || contains_emoji(&clean) {
			return Err(AppError::status_json(
				StatusCode::BAD_REQUEST,
				json!({ "code": "invalidUsername", "message": "Invalid username", "field": "username" }),
			));
		}
		set_clauses.push("username = ?".to_string());
		binds.push(Some(clean));
	}

	if let Some(v) = fields.get("email") {
		let raw = v.as_str().unwrap_or("");
		let trimmed = raw.trim();
		if raw.len() > 255
			|| (!trimmed.is_empty() && (!trimmed.contains('@') || !trimmed.contains('.')))
		{
			return Err(AppError::status_json(
				StatusCode::BAD_REQUEST,
				json!({ "code": "invalidEmail", "message": "Invalid email", "field": "email" }),
			));
		}
		let val = if trimmed.is_empty() {
			None
		} else {
			Some(trimmed.to_lowercase())
		};
		set_clauses.push("email = ?".to_string());
		binds.push(val);
	}

	if let Some(v) = fields.get("slug") {
		let raw = v.as_str().unwrap_or("");
		let cur_slug = row_opt_str(&target, "slug").unwrap_or_default();
		let val = validate_slug(raw, 4, 64, raw == cur_slug);
		if !val.valid || val.normalized != raw.to_lowercase() {
			let (code, msg) = if val.reason == Some("too_short") {
				("slugShort", "Slug must be at least 4 characters")
			} else {
				("invalidSlug", "Invalid slug")
			};
			return Err(AppError::status_json(
				StatusCode::BAD_REQUEST,
				json!({ "code": code, "message": msg, "field": "slug" }),
			));
		}
		let existing = sqlx::query("SELECT id FROM users WHERE slug = ? AND id != ?")
			.bind(&val.normalized)
			.bind(id)
			.fetch_optional(&mut *tx)
			.await?;
		if existing.is_some() {
			return Err(AppError::status_json(
				StatusCode::BAD_REQUEST,
				json!({ "code": "slugTaken", "message": "Slug is already taken", "field": "slug" }),
			));
		}
		set_clauses.push("slug = ?".to_string());
		binds.push(Some(val.normalized));
	}

	if let Some(v) = fields.get("description") {
		let raw = v.as_str().unwrap_or("");
		if raw.len() > 5000 {
			return Err(AppError::status_json(
				StatusCode::BAD_REQUEST,
				json!({ "code": "invalidDescription", "message": "Invalid description", "field": "description" }),
			));
		}
		set_clauses.push("description = ?".to_string());
		binds.push(Some(sanitize_plain_text(raw, true)));
	}

	if let Some(v) = fields.get("isRole") {
		let next_role = v.as_str().unwrap_or("");
		let cur_role = row_opt_str(&target, "isRole").unwrap_or_default();
		if next_role != cur_role {
			if !matches!(next_role, "admin" | "moderator" | "user") {
				return Err(AppError::status_json(
					StatusCode::BAD_REQUEST,
					json!({ "code": "invalidRole", "message": "Invalid role", "field": "isRole" }),
				));
			}
			if id == auth.0.id && next_role != "admin" {
				return Err(AppError::status_json(
					StatusCode::BAD_REQUEST,
					json!({ "code": "ownRole", "message": "Cannot change your own admin role", "field": "isRole" }),
				));
			}
			set_clauses.push("isRole = ?".to_string());
			binds.push(Some(next_role.to_string()));
			if next_role == "user"
				&& row_opt_str(&target, "active_profile_badge").as_deref() == Some("staff")
			{
				let staff_award = sqlx::query(
					"SELECT ua.id FROM user_achievements ua \
					 JOIN achievements a ON a.id = ua.achievement_id \
					 WHERE ua.user_id = ? AND a.code = 'staff' AND a.is_active = 1 LIMIT 1",
				)
				.bind(id)
				.fetch_optional(&mut *tx)
				.await?;
				if staff_award.is_none() {
					set_clauses.push("active_profile_badge = NULL".to_string());
				}
			}
		}
	}

	if let Some(ref url) = new_avatar_url {
		set_clauses.push("avatar = ?".to_string());
		binds.push(Some(url.clone()));
	}

	if set_clauses.is_empty() {
		return Err(AppError::status_json(
			StatusCode::BAD_REQUEST,
			json!({ "code": "emptyUpdate", "message": "No data provided for update" }),
		));
	}

	let sql = format!("UPDATE users SET {} WHERE id = ?", set_clauses.join(", "));
	let mut q = sqlx::query(&sql);
	for b in &binds {
		q = q.bind(b);
	}
	let res = q.bind(id).execute(&mut *tx).await;
	if let Err(err) = res {
		if let Some(db_err) = err.as_database_error() {
			if db_err.code().as_deref() == Some("23000") {
				return Err(AppError::status_json(
					StatusCode::CONFLICT,
					json!({ "code": "slugTaken", "message": "Slug is already taken", "field": "slug" }),
				));
			}
		}
		return Err(err.into());
	}

	tx.commit().await?;

	if let Some(ref url) = new_avatar_url {
		if let Some(ref old) = row_opt_str(&target, "avatar") {
			if old != url {
				if let Some(k) = old.strip_prefix("https://cdn.modifold.com/") {
					if !k.contains('/') || k.starts_with(&format!("users/{id}/avatar/")) {
						let _ = state.storage.delete_object(StorageScope::Public, k).await;
					}
				}
			}
		}
	}

	let updated = sqlx::query(
		"SELECT id, username, slug, avatar, email, description, created_at, isRole, isVerified, active_profile_badge \
		 FROM users WHERE id = ? LIMIT 1",
	)
	.bind(id)
	.fetch_one(&state.db)
	.await?;
	let badge = get_visible_profile_badge(
		&state.db,
		id,
		row_i64(&updated, "isVerified") == 1,
		row_opt_str(&updated, "isRole").as_deref(),
		row_opt_str(&updated, "active_profile_badge").as_deref(),
	)
	.await;

	Ok(HttpResponse::Ok().json(json!({
		"id": row_i64(&updated, "id"),
		"username": row_str(&updated, "username"),
		"slug": row_opt_str(&updated, "slug"),
		"avatar": row_opt_str(&updated, "avatar"),
		"email": row_opt_str(&updated, "email"),
		"description": row_opt_str(&updated, "description"),
		"created_at": row_i64(&updated, "created_at"),
		"isRole": row_opt_str(&updated, "isRole"),
		"isVerified": row_i64(&updated, "isVerified"),
		"activeProfileBadge": badge,
	})))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(list_users)
		.service(get_user_achievements)
		.service(set_user_achievement)
		.service(update_user);
}