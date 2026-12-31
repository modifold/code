use crate::{
	clients::db::{row_dt_iso, row_i64, row_json, row_opt_i64, row_opt_str, row_str},
	clients::storage::StorageScope,
	error::AppError,
	middleware::auth::{AuthUser, OptionalAuthUser},
	state::AppState,
	utils::{
		author_support::{get_author_support_recipient, normalize_support_username},
		cache::{get_cache_generation, get_cache_json, set_cache_json},
		images::{process_image, store_image, ProcessImageOptions},
		pagination::{
			build_boolean_fulltext_search, create_canonical_cache_key, decode_cursor, encode_cursor,
			get_cursor_context, normalize_search, parse_pagination,
		},
		profile_badges::{
			get_unlocked_profile_badges, get_visible_profile_badge, normalize_profile_badge_code,
		},
		project_deletion::delete_projects_tx,
		project_players::get_project_players_in_last_days_by_slug,
		sanitize::{contains_emoji_like, sanitize_plain_text, sanitize_social_links},
		slug::{get_slug_validation_message, normalize_slug_input, validate_slug},
		storage_cleanup::{queue_storage_delete_tx, queue_storage_prefix_delete_tx},
	},
};
use actix_multipart::Multipart;
use actix_web::{delete, get, http::header, put, web, HttpResponse};
use futures_util::TryStreamExt;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;

#[derive(Deserialize)]
pub struct LikesQuery {
	pub page: Option<String>,
	pub limit: Option<String>,
	pub cursor: Option<String>,
}

#[derive(Deserialize)]
pub struct SearchQuery {
	pub q: Option<String>,
}

#[put("/me")]
pub async fn update_me(
	auth: AuthUser,
	req: actix_web::HttpRequest,
	body_payload: web::Payload,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let mut fields: HashMap<String, String> = HashMap::new();
	let mut avatar_bytes: Option<Vec<u8>> = None;
	let mut cover_bytes: Option<Vec<u8>> = None;

	let ct = req
		.headers()
		.get("content-type")
		.and_then(|v| v.to_str().ok())
		.unwrap_or("")
		.to_lowercase();

	if ct.starts_with("multipart/form-data") {
		let mut payload = Multipart::new(req.headers(), body_payload);
		while let Some(mut field) = payload.try_next().await.map_err(|e| AppError::bad_request(e.to_string()))? {
			let name = field
				.content_disposition()
				.and_then(|cd| cd.get_name())
				.unwrap_or("")
				.to_string();

			let mut buf = Vec::new();
			while let Some(chunk) = field.try_next().await.map_err(|e| AppError::bad_request(e.to_string()))? {
				if buf.len() + chunk.len() > MAX_IMAGE_BYTES {
					return Err(AppError::status_msg(
						actix_web::http::StatusCode::PAYLOAD_TOO_LARGE,
						"Image must be 10 MB or smaller",
					));
				}
				buf.extend_from_slice(&chunk);
			}

			match name.as_str() {
				"avatar" if !buf.is_empty() => avatar_bytes = Some(buf),
				"cover" if !buf.is_empty() => cover_bytes = Some(buf),
				_ => {
					if let Ok(text) = String::from_utf8(buf) {
						fields.insert(name, text);
					}
				}
			}
		}
	} else {
		let bytes = body_payload
			.to_bytes()
			.await
			.map_err(|e| AppError::bad_request(e.to_string()))?;
		if let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&bytes) {
			for (k, v) in map {
				if let Some(s) = v.as_str() {
					fields.insert(k, s.to_string());
				} else if !v.is_null() {
					fields.insert(k, v.to_string());
				}
			}
		}
	}

	let bmc_raw = fields.get("buy_me_a_coffee").map(String::as_str);
	let kofi_raw = fields.get("ko_fi").map(String::as_str);
	let updates_bmc = bmc_raw.is_some();
	let updates_kofi = kofi_raw.is_some();

	let bmc_username = if updates_bmc {
		match normalize_support_username("buy_me_a_coffee", bmc_raw) {
			Some(v) => v,
			None => {
				return Err(AppError::status_json(
					actix_web::http::StatusCode::BAD_REQUEST,
					json!({ "code": "invalid_buy_me_a_coffee", "message": "Invalid Buy Me a Coffee profile" }),
				));
			}
		}
	} else {
		None
	};

	let kofi_username = if updates_kofi {
		match normalize_support_username("ko_fi", kofi_raw) {
			Some(v) => v,
			None => {
				return Err(AppError::status_json(
					actix_web::http::StatusCode::BAD_REQUEST,
					json!({ "code": "invalid_ko_fi", "message": "Invalid Ko-fi profile" }),
				));
			}
		}
	} else {
		None
	};

	if bmc_username.is_some() && kofi_username.is_some() {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "code": "multiple_support_providers", "message": "Choose one support provider" }),
		));
	}

	let current = sqlx::query("SELECT slug, avatar, cover FROM users WHERE id = ? LIMIT 1")
		.bind(auth.0.id)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("User not found"))?;

	let current_slug = row_str(&current, "slug").to_lowercase();
	let old_avatar = row_opt_str(&current, "avatar");
	let old_cover = row_opt_str(&current, "cover");

	let mut set_clauses: Vec<String> = Vec::new();
	let mut bind_vals: Vec<Option<String>> = Vec::new();

	if let Some(uname) = fields.get("username").filter(|s| !s.is_empty()) {
		let clean = sanitize_plain_text(uname, false);
		if contains_emoji_like(&clean) {
			return Err(AppError::status_json(
				actix_web::http::StatusCode::BAD_REQUEST,
				json!({ "code": "name_emoji", "message": "Names cannot contain emoji" }),
			));
		}
		set_clauses.push("username = ?".to_string());
		bind_vals.push(Some(clean));
	}

	let mut new_avatar_url = None;
	if let Some(raw) = avatar_bytes {
		let img = process_image(&raw, ProcessImageOptions::default()).await?;
		let (_, url) = store_image(&state.storage, &format!("users/{}/avatar", auth.0.id), &img).await?;
		new_avatar_url = Some(url.clone());
		set_clauses.push("avatar = ?".to_string());
		bind_vals.push(Some(url));
	}

	let mut new_cover_url = None;
	if let Some(raw) = cover_bytes {
		let img = process_image(&raw, ProcessImageOptions::default()).await?;
		let (_, url) = store_image(&state.storage, &format!("users/{}/cover", auth.0.id), &img).await?;
		new_cover_url = Some(url.clone());
		set_clauses.push("cover = ?".to_string());
		bind_vals.push(Some(url));
	}

	if let Some(desc) = fields.get("description") {
		let clean = if desc.is_empty() {
			String::new()
		} else {
			sanitize_plain_text(desc, true)
		};
		set_clauses.push("description = ?".to_string());
		bind_vals.push(Some(clean));
	}

	if let Some(raw_slug) = fields.get("slug") {
		let norm = normalize_slug_input(raw_slug, 30);
		if norm != current_slug {
			let v = validate_slug(&norm, 4, 30, false);
			if !v.valid {
				return Err(AppError::status_json(
					actix_web::http::StatusCode::BAD_REQUEST,
					json!({
						"message": get_slug_validation_message(v.reason),
						"code": v.reason,
					}),
				));
			}
			let exists = sqlx::query("SELECT 1 FROM users WHERE slug = ? AND id <> ? LIMIT 1")
				.bind(&v.normalized)
				.bind(auth.0.id)
				.fetch_optional(&state.db)
				.await?;
			if exists.is_some() {
				return Err(AppError::status_json(
					actix_web::http::StatusCode::BAD_REQUEST,
					json!({ "message": "This URL is already taken", "code": "slug_taken" }),
				));
			}
			set_clauses.push("slug = ?".to_string());
			bind_vals.push(Some(v.normalized));
		}
	}

	let social_links_raw = fields.get("social_links").map(String::as_str);
	let has_social_update = social_links_raw.is_some() || updates_bmc || updates_kofi;

	if set_clauses.is_empty() && !has_social_update {
		return Err(AppError::bad_request("No data available for update"));
	}

	if !set_clauses.is_empty() {
		let sql = format!("UPDATE users SET {} WHERE id = ?", set_clauses.join(", "));
		let mut q = sqlx::query(&sql);
		for val in &bind_vals {
			q = q.bind(val);
		}
		q = q.bind(auth.0.id);
		q.execute(&state.db).await?;
	}

	if has_social_update {
		let mut parsed_links = Map::new();
		if let Some(raw_sl) = social_links_raw {
			if let Ok(val) = serde_json::from_str::<Value>(raw_sl) {
				parsed_links = sanitize_social_links(&val);
				parsed_links.remove("buy_me_a_coffee");
				parsed_links.remove("ko_fi");
			}
		}
		let current_links_row = sqlx::query("SELECT social_links FROM users WHERE id = ? LIMIT 1")
			.bind(auth.0.id)
			.fetch_optional(&state.db)
			.await?;
		let mut merged = current_links_row
			.and_then(|r| row_json(&r, "social_links"))
			.and_then(|v| v.as_object().cloned())
			.unwrap_or_default();

		if social_links_raw.is_some() {
			let old_bmc = merged.get("buy_me_a_coffee").cloned();
			let old_kofi = merged.get("ko_fi").cloned();
			merged = parsed_links;
			if let Some(v) = old_bmc {
				merged.insert("buy_me_a_coffee".to_string(), v);
			}
			if let Some(v) = old_kofi {
				merged.insert("ko_fi".to_string(), v);
			}
		}
		let has_bmc = bmc_username.is_some();
		let has_kofi = kofi_username.is_some();
		if updates_bmc || has_kofi {
			match bmc_username {
				Some(v) => {
					merged.insert("buy_me_a_coffee".to_string(), Value::String(v));
				}
				None => {
					merged.remove("buy_me_a_coffee");
				}
			}
		}
		if updates_kofi || has_bmc {
			match kofi_username {
				Some(v) => {
					merged.insert("ko_fi".to_string(), Value::String(v));
				}
				None => {
					merged.remove("ko_fi");
				}
			}
		}
		sqlx::query("UPDATE users SET social_links = ? WHERE id = ?")
			.bind(Value::Object(merged).to_string())
			.bind(auth.0.id)
			.execute(&state.db)
			.await?;
	}

	if let (Some(new_url), Some(old_url)) = (new_avatar_url, old_avatar) {
		if new_url != old_url {
			if let Some(key) = old_url.strip_prefix("https://cdn.modifold.com/") {
				if !key.contains('/') || key.starts_with(&format!("users/{}/", auth.0.id)) {
					let _ = state.storage.delete_object(StorageScope::Public, key).await;
				}
			}
		}
	}
	if let (Some(new_url), Some(old_url)) = (new_cover_url, old_cover) {
		if new_url != old_url {
			if let Some(key) = old_url.strip_prefix("https://cdn.modifold.com/") {
				if !key.contains('/') || key.starts_with(&format!("users/{}/", auth.0.id)) {
					let _ = state.storage.delete_object(StorageScope::Public, key).await;
				}
			}
		}
	}

	let u = sqlx::query(
		"SELECT id, username, slug, avatar, cover, description, created_at, isVerified, isRole, \
		 active_profile_badge, hytale_profile_uuid, hytale_profile_username, hytale_linked_at, social_links \
		 FROM users WHERE id = ?",
	)
	.bind(auth.0.id)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("User not found"))?;

	let uid = row_i64(&u, "id");
	let role = row_opt_str(&u, "isRole");
	let active_raw = row_opt_str(&u, "active_profile_badge");
	let active_badge = get_visible_profile_badge(
		&state.db,
		uid,
		row_i64(&u, "isVerified") == 1,
		role.as_deref(),
		active_raw.as_deref(),
	)
	.await;

	Ok(HttpResponse::Ok().json(json!({
		"id": uid,
		"username": row_str(&u, "username"),
		"slug": row_str(&u, "slug"),
		"avatar": row_opt_str(&u, "avatar"),
		"cover": row_opt_str(&u, "cover"),
		"description": row_opt_str(&u, "description"),
		"created_at": row_opt_i64(&u, "created_at"),
		"isVerified": row_i64(&u, "isVerified"),
		"isRole": role,
		"activeProfileBadge": active_badge,
		"hytale_profile_uuid": row_opt_str(&u, "hytale_profile_uuid"),
		"hytale_profile_username": row_opt_str(&u, "hytale_profile_username"),
		"hytale_linked_at": row_opt_i64(&u, "hytale_linked_at"),
		"social_links": row_json(&u, "social_links").unwrap_or_else(|| json!({})),
	})))
}

#[put("/me/profile-badge")]
pub async fn update_profile_badge(
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let raw_badge = body.get("badge").and_then(|v| v.as_str());
	let has_val = raw_badge.is_some_and(|s| !s.trim().is_empty());
	let next_badge = normalize_profile_badge_code(raw_badge);

	if has_val && next_badge.is_none() {
		return Err(AppError::bad_request("Invalid profile badge"));
	}

	let u = sqlx::query(
		"SELECT id, username, slug, avatar, cover, description, created_at, isVerified, isRole, \
		 active_profile_badge, hytale_profile_uuid, hytale_profile_username, hytale_linked_at, social_links \
		 FROM users WHERE id = ? LIMIT 1",
	)
	.bind(auth.0.id)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("User not found"))?;

	let uid = row_i64(&u, "id");
	let is_verified = row_i64(&u, "isVerified") == 1;
	let role = row_opt_str(&u, "isRole");

	if let Some(ref badge) = next_badge {
		let unlocked = get_unlocked_profile_badges(&state.db, uid, is_verified, role.as_deref()).await;
		if !unlocked.contains(badge) {
			return Err(AppError::forbidden("Profile badge is not available"));
		}
	}

	sqlx::query("UPDATE users SET active_profile_badge = ? WHERE id = ?")
		.bind(&next_badge)
		.bind(uid)
		.execute(&state.db)
		.await?;

	Ok(HttpResponse::Ok().json(json!({
		"id": uid,
		"username": row_str(&u, "username"),
		"slug": row_str(&u, "slug"),
		"avatar": row_opt_str(&u, "avatar"),
		"cover": row_opt_str(&u, "cover"),
		"description": row_opt_str(&u, "description"),
		"created_at": row_opt_i64(&u, "created_at"),
		"isVerified": row_i64(&u, "isVerified"),
		"isRole": role,
		"activeProfileBadge": next_badge,
		"hytale_profile_uuid": row_opt_str(&u, "hytale_profile_uuid"),
		"hytale_profile_username": row_opt_str(&u, "hytale_profile_username"),
		"hytale_linked_at": row_opt_i64(&u, "hytale_linked_at"),
		"social_links": row_json(&u, "social_links").unwrap_or_else(|| json!({})),
	})))
}

#[get("/slug-availability/{slug}")]
pub async fn check_slug_availability(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let candidate = normalize_slug_input(&path.into_inner(), 30);
	let row = sqlx::query("SELECT slug FROM users WHERE id = ? LIMIT 1")
		.bind(auth.0.id)
		.fetch_optional(&state.db)
		.await?;
	let current_slug = row.map(|r| row_str(&r, "slug").to_lowercase()).unwrap_or_default();
	let allow_legacy = !candidate.is_empty() && candidate == current_slug;
	let v = validate_slug(&candidate, 4, 30, allow_legacy);

	if !v.valid {
		return Ok(HttpResponse::Ok()
			.insert_header((header::CACHE_CONTROL, "no-store"))
			.json(json!({
				"available": false,
				"normalized": v.normalized,
				"reason": v.reason,
				"message": get_slug_validation_message(v.reason),
			})));
	}

	if v.normalized == current_slug {
		return Ok(HttpResponse::Ok()
			.insert_header((header::CACHE_CONTROL, "no-store"))
			.json(json!({
				"available": true,
				"normalized": v.normalized,
				"reason": null,
				"message": null,
			})));
	}

	let taken = sqlx::query("SELECT 1 FROM users WHERE slug = ? AND id <> ? LIMIT 1")
		.bind(&v.normalized)
		.bind(auth.0.id)
		.fetch_optional(&state.db)
		.await?
		.is_some();

	Ok(HttpResponse::Ok()
		.insert_header((header::CACHE_CONTROL, "no-store"))
		.json(json!({
			"available": !taken,
			"normalized": v.normalized,
			"reason": if taken { Some("slug_taken") } else { None },
			"message": if taken { Some("This URL is already taken") } else { None },
		})))
}

#[get("/me/likes")]
pub async fn get_my_likes(
	auth: AuthUser,
	query: web::Query<LikesQuery>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let pag = parse_pagination(
		query.limit.as_deref(),
		query.page.as_deref(),
		None,
		query.cursor.as_deref(),
		20,
		50,
		false,
	)?;
	let uid = auth.0.id;
	let context = get_cursor_context(&json!({ "userId": uid }));
	let cursor = decode_cursor(
		query.cursor.as_deref(),
		secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret),
		"liked:desc",
		&context,
	)?;

	let u_ns = format!("user_likes:{uid}");
	let (g_gen, u_gen) = tokio::join!(
		get_cache_generation(&state.redis, "user_likes"),
		get_cache_generation(&state.redis, &u_ns)
	);
	let cache_key = create_canonical_cache_key(
		&format!("user_likes_{g_gen}_{u_gen}_{uid}"),
		&json!({
			"page": if cursor.is_some() { Value::Null } else { json!(pag.page) },
			"limit": pag.limit,
			"cursor": query.cursor,
		}),
	);
	if let Some(cached) = get_cache_json(&state.redis, &cache_key).await {
		return Ok(HttpResponse::Ok().json(cached));
	}

	let mut sql = "SELECT p.id, p.user_id, p.slug, p.title, p.summary, p.icon_url, p.downloads, p.followers, p.project_type, \
		 p.tags, p.updated_at, p.created_at, p.show_players_last_14d, pl.created_at AS liked_at, \
		 u.username, u.slug AS user_slug, u.avatar, u.isVerified, u.active_profile_badge AS activeProfileBadge, \
		 ANY_VALUE(o.id) AS organization_id, ANY_VALUE(o.slug) AS organization_slug, \
		 ANY_VALUE(o.name) AS organization_name, ANY_VALUE(o.icon_url) AS organization_icon_url, \
		 ANY_VALUE(o.summary) AS organization_summary \
		 FROM project_likes pl \
		 INNER JOIN projects p ON p.id = pl.project_id \
		 LEFT JOIN users u ON p.user_id = u.id \
		 LEFT JOIN organization_projects op ON op.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci \
		 LEFT JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci \
		 WHERE pl.user_id = ? AND p.status = 'approved'"
		.to_string();

	if cursor.is_some() {
		sql.push_str(" AND (pl.created_at < ? OR (pl.created_at = ? AND p.id < ?))");
	}
	sql.push_str(" GROUP BY p.id, pl.created_at ORDER BY pl.created_at DESC, p.id DESC LIMIT ?");
	if cursor.is_none() {
		sql.push_str(" OFFSET ?");
	}

	let mut q = sqlx::query(&sql).bind(uid);
	if let Some(ref c) = cursor {
		let c_val = c.value.as_str().unwrap_or("").to_string();
		q = q.bind(c_val.clone()).bind(c_val).bind(&c.id);
	}
	q = q.bind(pag.limit + 1);
	if cursor.is_none() {
		q = q.bind(pag.offset);
	}

	let rows = q.fetch_all(&state.db).await?;
	let has_more = rows.len() > pag.limit as usize;
	let items = if has_more { &rows[..pag.limit as usize] } else { &rows[..] };

	let next_cursor = if has_more {
		items.last().and_then(|last| {
			let val = row_dt_iso(last, "liked_at").unwrap_or_default();
			encode_cursor(
				"liked:desc",
				json!(val),
				&row_str(last, "id"),
				&context,
				secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret),
			)
			.ok()
		})
	} else {
		None
	};

	let slugs_14d: Vec<String> = items
		.iter()
		.filter(|r| row_i64(r, "show_players_last_14d") == 1)
		.map(|r| row_str(r, "slug"))
		.filter(|s| !s.is_empty())
		.collect();
	let players_map = get_project_players_in_last_days_by_slug(
		state.clickhouse.as_ref(),
		&state.redis,
		&slugs_14d,
		14,
	)
	.await;

	let count_row = sqlx::query(
		"SELECT COUNT(*) AS total FROM project_likes pl INNER JOIN projects p ON p.id = pl.project_id WHERE pl.user_id = ? AND p.status = 'approved'",
	)
	.bind(uid)
	.fetch_one(&state.db)
	.await?;
	let total = row_i64(&count_row, "total");

	let projects: Vec<Value> = items
		.iter()
		.map(|r| {
			let slug = row_str(r, "slug");
			let org_slug = row_opt_str(r, "organization_slug");
			let owner = if let Some(oslug) = org_slug {
				json!({
					"id": row_opt_str(r, "organization_id"),
					"username": row_opt_str(r, "organization_name"),
					"slug": oslug,
					"avatar": row_opt_str(r, "organization_icon_url").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
					"summary": row_opt_str(r, "organization_summary").unwrap_or_default(),
					"isVerified": 0,
					"type": "organization",
					"profile_url": format!("/organization/{oslug}"),
				})
			} else {
				let uslug = row_str(r, "user_slug");
				json!({
					"username": row_str(r, "username"),
					"slug": uslug,
					"avatar": row_opt_str(r, "avatar"),
					"isVerified": row_i64(r, "isVerified"),
					"activeProfileBadge": row_opt_str(r, "activeProfileBadge"),
					"type": "user",
					"profile_url": format!("/user/{uslug}"),
				})
			};
			let tags: Vec<String> = row_opt_str(r, "tags")
				.unwrap_or_default()
				.split(',')
				.map(|t| t.trim().to_string())
				.filter(|t| !t.is_empty())
				.collect();

			json!({
				"id": row_str(r, "id"),
				"user_id": row_i64(r, "user_id"),
				"slug": slug,
				"title": row_str(r, "title"),
				"summary": row_opt_str(r, "summary").unwrap_or_default(),
				"icon_url": row_opt_str(r, "icon_url").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
				"downloads": row_i64(r, "downloads"),
				"followers": row_i64(r, "followers"),
				"is_liked": true,
				"project_type": row_str(r, "project_type"),
				"tags": tags,
				"created_at": row_dt_iso(r, "created_at"),
				"updated_at": row_dt_iso(r, "updated_at"),
				"liked_at": row_dt_iso(r, "liked_at"),
				"players_last_14d": players_map.get(&slug).copied(),
				"show_players_last_14d": row_i64(r, "show_players_last_14d") == 1,
				"owner": owner,
			})
		})
		.collect();

	let resp = json!({
		"projects": projects,
		"totalPages": (total + pag.limit - 1) / pag.limit,
		"currentPage": pag.page,
		"pagination": {
			"mode": if cursor.is_some() { "cursor" } else { "offset" },
			"limit": pag.limit,
			"hasMore": has_more,
			"nextCursor": next_cursor,
		},
	});
	set_cache_json(&state.redis, &cache_key, &resp, 60).await;
	Ok(HttpResponse::Ok().json(resp))
}

#[get("/search")]
pub async fn search_users(
	auth: AuthUser,
	query: web::Query<SearchQuery>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let q_str = normalize_search(query.q.as_deref(), 64);
	if q_str.chars().count() < 2 {
		return Ok(HttpResponse::Ok().json(json!({ "users": [] })));
	}
	let escaped = q_str.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
	let prefix = format!("{escaped}%");
	let ft = build_boolean_fulltext_search(Some(&q_str));
	let pred = if ft.is_some() {
		"MATCH(username) AGAINST (? IN BOOLEAN MODE) OR slug LIKE ?"
	} else {
		"username LIKE ? OR slug LIKE ?"
	};

	let sql = format!(
		"SELECT id, username, slug, avatar, isVerified, active_profile_badge AS activeProfileBadge \
		 FROM users WHERE id <> ? AND ({pred}) \
		 ORDER BY CASE WHEN username = ? OR slug = ? THEN 0 WHEN username LIKE ? OR slug LIKE ? THEN 1 ELSE 2 END, \
		 username ASC, id ASC LIMIT 8"
	);
	let rows = sqlx::query(&sql)
		.bind(auth.0.id)
		.bind(ft.as_deref().unwrap_or(&prefix))
		.bind(&prefix)
		.bind(&q_str)
		.bind(&q_str)
		.bind(&prefix)
		.bind(&prefix)
		.fetch_all(&state.db)
		.await?;

	let users: Vec<Value> = rows
		.iter()
		.map(|r| {
			json!({
				"id": row_i64(r, "id"),
				"username": row_str(r, "username"),
				"slug": row_str(r, "slug"),
				"avatar": row_opt_str(r, "avatar"),
				"isVerified": row_i64(r, "isVerified"),
				"activeProfileBadge": row_opt_str(r, "activeProfileBadge"),
			})
		})
		.collect();

	Ok(HttpResponse::Ok().json(json!({ "users": users })))
}

#[get("/{username}/support")]
pub async fn get_user_support(
	path: web::Path<String>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let username = path.into_inner();
	let row = sqlx::query("SELECT username, social_links FROM users WHERE slug = ? LIMIT 1")
		.bind(&username)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("User not found"))?;

	let links = row_json(&row, "social_links");
	let recipient = get_author_support_recipient(&row_str(&row, "username"), links.as_ref());
	Ok(HttpResponse::Ok()
		.insert_header((header::CACHE_CONTROL, "no-store"))
		.json(json!({ "recipient": recipient })))
}

#[get("/{username}")]
pub async fn get_user_profile(
	path: web::Path<String>,
	auth: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let username = path.into_inner();
	let row = sqlx::query(
		"SELECT id, username, slug, description, avatar, cover, created_at, isVerified, isRole, \
		 active_profile_badge, hytale_profile_uuid, hytale_profile_username, hytale_linked_at, social_links \
		 FROM users WHERE slug = ?",
	)
	.bind(&username)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("User not found"))?;

	let uid = row_i64(&row, "id");
	let is_owner = auth.0.map_or(false, |u| u.id == uid);
	let (subs_row, user_subs_row, exp_data) = tokio::try_join!(
		async {
			sqlx::query("SELECT COUNT(*) as count FROM subs WHERE userid = ?")
				.bind(uid)
				.fetch_one(&state.db)
				.await
				.map_err(AppError::from)
		},
		async {
			sqlx::query("SELECT COUNT(*) as count FROM subs WHERE author_id = ?")
				.bind(uid)
				.fetch_one(&state.db)
				.await
				.map_err(AppError::from)
		},
		crate::utils::experience::get_user_experience(&state, uid, is_owner),
	)?;

	let is_verified = row_i64(&row, "isVerified") == 1;
	let role = row_opt_str(&row, "isRole");
	let active_raw = row_opt_str(&row, "active_profile_badge");
	let active_badge = get_visible_profile_badge(
		&state.db,
		uid,
		is_verified,
		role.as_deref(),
		active_raw.as_deref(),
	)
	.await;

	Ok(HttpResponse::Ok().json(json!({
		"id": uid,
		"experience": exp_data,
		"username": row_str(&row, "username"),
		"slug": row_str(&row, "slug"),
		"description": row_opt_str(&row, "description"),
		"avatar": row_opt_str(&row, "avatar"),
		"cover": row_opt_str(&row, "cover"),
		"created_at": row_opt_i64(&row, "created_at"),
		"isVerified": row_i64(&row, "isVerified"),
		"isRole": role,
		"activeProfileBadge": active_badge,
		"hytale_profile_uuid": row_opt_str(&row, "hytale_profile_uuid"),
		"hytale_profile_username": row_opt_str(&row, "hytale_profile_username"),
		"hytale_linked_at": row_opt_i64(&row, "hytale_linked_at"),
		"subscribers": row_i64(&subs_row, "count"),
		"subscriptions": row_i64(&user_subs_row, "count"),
		"social_links": row_json(&row, "social_links").unwrap_or_else(|| json!({})),
	})))
}

#[delete("/me")]
pub async fn delete_me(
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let uid = auth.0.id;
	let mut tx = state.db.begin().await?;
	let user = sqlx::query("SELECT avatar, cover FROM users WHERE id = ? FOR UPDATE")
		.bind(uid)
		.fetch_optional(&mut *tx)
		.await?;

	if let Some(u) = user {
		let proj_rows = sqlx::query("SELECT id, slug FROM projects WHERE user_id = ? ORDER BY id FOR UPDATE")
			.bind(uid)
			.fetch_all(&mut *tx)
			.await?;
		let projects: Vec<(String, String)> = proj_rows
			.iter()
			.map(|r| (row_str(r, "id"), row_str(r, "slug")))
			.collect();
		delete_projects_tx(&mut tx, state.clickhouse.is_some(), &projects).await?;

		queue_storage_prefix_delete_tx(&mut tx, &format!("users/{uid}"), "public").await?;
		for media_url in [row_opt_str(&u, "avatar"), row_opt_str(&u, "cover")].into_iter().flatten() {
			if let Some(key) = media_url.strip_prefix("https://cdn.modifold.com/") {
				if !key.contains('/') {
					queue_storage_delete_tx(&mut tx, key, "public").await?;
				}
			}
		}

		sqlx::query("DELETE FROM api_tokens WHERE user_id = ?")
			.bind(uid)
			.execute(&mut *tx)
			.await?;
		sqlx::query("DELETE FROM users WHERE id = ?")
			.bind(uid)
			.execute(&mut *tx)
			.await?;
	}
	tx.commit().await?;
	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"message": "Account deleted and related data cleanup queued",
	})))
}