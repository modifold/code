use crate::{
	clients::db::{row_dt_iso, row_i64, row_opt_str, row_str},
	error::AppError,
	middleware::auth::OptionalAuthUser,
	state::AppState,
	utils::{
		cache::{get_cache_json, set_cache_json},
		pagination::{
			create_canonical_cache_key, decode_cursor, encode_cursor, get_cursor_context,
			normalize_enum, parse_pagination,
		},
	},
};
use actix_web::{get, web, HttpResponse};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;

#[derive(Deserialize)]
pub struct UserProjectsQuery {
	pub page: Option<String>,
	pub limit: Option<String>,
	pub sort: Option<String>,
	pub order: Option<String>,
	pub cursor: Option<String>,
}

#[derive(Deserialize)]
pub struct FollowsQuery {
	#[serde(rename = "type")]
	pub follow_type: Option<String>,
	pub limit: Option<String>,
	pub offset: Option<String>,
	pub cursor: Option<String>,
}

#[get("/{username}/projects")]
pub async fn get_user_projects(
	path: web::Path<String>,
	query: web::Query<UserProjectsQuery>,
	auth: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let username = path.into_inner();
	let pag = parse_pagination(
		query.limit.as_deref(),
		query.page.as_deref(),
		None,
		query.cursor.as_deref(),
		20,
		50,
		false,
	)?;
	let sort = normalize_enum(query.sort.as_deref(), &["downloads", "recent", "updated"], "downloads", "sort", false)?;
	let order = normalize_enum(query.order.as_deref(), &["asc", "desc"], "desc", "order", false)?;
	let (sort_expr, sort_col) = match sort.as_str() {
		"recent" => ("p.created_at", "created_at"),
		"updated" => ("p.updated_at", "updated_at"),
		_ => ("COALESCE(p.downloads, 0)", "downloads"),
	};

	let context = get_cursor_context(&json!({ "username": username, "sort": sort, "order": order }));
	let sort_key = format!("{sort}:{order}");
	let cursor = decode_cursor(
		query.cursor.as_deref(),
		secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret),
		&sort_key,
		&context,
	)?;
	let dir = order.to_uppercase();
	let op = if order == "asc" { ">" } else { "<" };

	let where_owner = "(u.slug = ? \
		OR EXISTS (SELECT 1 FROM project_members pm INNER JOIN users mu ON mu.id = pm.user_id \
		  WHERE pm.project_id = p.id AND mu.slug = ? AND pm.status IN ('accept', 'accepted')) \
		OR EXISTS (SELECT 1 FROM organization_projects mop \
		  INNER JOIN organization_members om ON om.organization_id COLLATE utf8mb4_unicode_ci = mop.organization_id COLLATE utf8mb4_unicode_ci \
		  INNER JOIN users omu ON omu.id = om.user_id \
		  LEFT JOIN organization_member_project_overrides po ON po.organization_id = om.organization_id \
		    AND po.user_id = om.user_id AND po.project_id COLLATE utf8mb4_unicode_ci = mop.project_id COLLATE utf8mb4_unicode_ci \
		  WHERE mop.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci \
		    AND omu.slug = ? AND om.status = 'accepted' AND (om.project_access_mode = 'all' OR po.id IS NOT NULL)))";

	let mut list_sql = format!(
		"SELECT p.id, p.user_id, p.slug, p.title, p.summary, p.icon_url, p.downloads, p.followers, p.created_at, p.updated_at, \
		 p.project_type, p.tags, u.username, u.slug AS user_slug, u.avatar, u.isVerified, \
		 u.active_profile_badge AS activeProfileBadge, \
		 o.id AS organization_id, o.slug AS organization_slug, o.name AS organization_name, \
		 o.icon_url AS organization_icon_url, o.summary AS organization_summary, \
		 (SELECT url FROM project_gallery WHERE project_id = p.id AND featured = 1 LIMIT 1) AS featured_image \
		 FROM projects p \
		 LEFT JOIN users u ON p.user_id = u.id \
		 LEFT JOIN organization_projects op ON op.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci \
		 LEFT JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci \
		 WHERE p.status = 'approved' AND {where_owner}"
	);
	if cursor.is_some() {
		list_sql.push_str(&format!(
			" AND ({sort_expr} {op} ? OR ({sort_expr} = ? AND p.id {op} ?))"
		));
	}
	list_sql.push_str(&format!(" ORDER BY {sort_expr} {dir}, p.id {dir} LIMIT ?"));
	if cursor.is_none() {
		list_sql.push_str(" OFFSET ?");
	}

	let stats_sql = format!(
		"SELECT COUNT(DISTINCT p.id) AS total, COALESCE(SUM(p.downloads), 0) AS totalDownloads \
		 FROM projects p LEFT JOIN users u ON p.user_id = u.id WHERE p.status = 'approved' AND {where_owner}"
	);

	let mut lq = sqlx::query(&list_sql).bind(&username).bind(&username).bind(&username);
	if let Some(ref c) = cursor {
		let v_str = c
			.value
			.as_str()
			.map(str::to_string)
			.unwrap_or_else(|| c.value.to_string());
		lq = lq.bind(v_str.clone()).bind(v_str).bind(&c.id);
	}
	lq = lq.bind(pag.limit + 1);
	if cursor.is_none() {
		lq = lq.bind(pag.offset);
	}

	let sq = sqlx::query(&stats_sql).bind(&username).bind(&username).bind(&username);
	let (rows, stats_row) = tokio::try_join!(lq.fetch_all(&state.db), sq.fetch_one(&state.db))?;

	let total = row_i64(&stats_row, "total");
	let total_downloads = row_i64(&stats_row, "totalDownloads");
	let has_more = rows.len() > pag.limit as usize;
	let items = if has_more { &rows[..pag.limit as usize] } else { &rows[..] };

	let next_cursor = if has_more {
		items.last().and_then(|last| {
			let val = if sort_col == "downloads" {
				json!(row_i64(last, "downloads"))
			} else {
				json!(row_dt_iso(last, sort_col).unwrap_or_default())
			};
			encode_cursor(
				&sort_key,
				val,
				&row_str(last, "id"),
				&context,
				secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret),
			)
			.ok()
		})
	} else {
		None
	};

	let viewer_id = auth.0.as_ref().map(|u| u.id).unwrap_or(0);
	let mut liked_set = HashSet::new();
	if viewer_id > 0 && !items.is_empty() {
		let item_ids: Vec<String> = items.iter().map(|r| row_str(r, "id")).collect();
		let ph = vec!["?"; item_ids.len()].join(",");
		let sql = format!("SELECT project_id FROM project_likes WHERE user_id = ? AND project_id IN ({ph})");
		let mut q = sqlx::query(&sql).bind(viewer_id);
		for id in &item_ids {
			q = q.bind(id);
		}
		if let Ok(liked_rows) = q.fetch_all(&state.db).await {
			for r in liked_rows {
				liked_set.insert(row_str(&r, "project_id"));
			}
		}
	}

	let projects: Vec<Value> = items
		.iter()
		.map(|r| {
			let id = row_str(r, "id");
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
			let gallery = match row_opt_str(r, "featured_image") {
				Some(u) => json!([{ "url": u, "featured": 1 }]),
				None => json!([]),
			};
			json!({
				"id": id,
				"user_id": row_i64(r, "user_id"),
				"slug": row_str(r, "slug"),
				"title": row_str(r, "title"),
				"summary": row_opt_str(r, "summary"),
				"icon_url": row_opt_str(r, "icon_url").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
				"downloads": row_i64(r, "downloads"),
				"followers": row_i64(r, "followers"),
				"is_liked": liked_set.contains(&id),
				"created_at": row_dt_iso(r, "created_at"),
				"updated_at": row_dt_iso(r, "updated_at"),
				"project_type": row_str(r, "project_type"),
				"tags": tags,
				"gallery": gallery,
				"owner": owner,
			})
		})
		.collect();

	Ok(HttpResponse::Ok().json(json!({
		"projects": projects,
		"totalPages": (total + pag.limit - 1) / pag.limit,
		"totalProjects": total,
		"totalDownloads": total_downloads,
		"currentPage": pag.page,
		"sort": sort,
		"pagination": {
			"mode": if cursor.is_some() { "cursor" } else { "offset" },
			"limit": pag.limit,
			"hasMore": has_more,
			"nextCursor": next_cursor,
		},
	})))
}

#[get("/{username}/follows")]
pub async fn get_user_follows(
	path: web::Path<String>,
	query: web::Query<FollowsQuery>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let username = path.into_inner();
	let follow_type = normalize_enum(
		query.follow_type.as_deref(),
		&["subscriptions", "subscribers"],
		"subscribers",
		"type",
		false,
	)?;
	let pag = parse_pagination(
		query.limit.as_deref(),
		None,
		query.offset.as_deref(),
		query.cursor.as_deref(),
		15,
		15,
		true,
	)?;
	let context = get_cursor_context(&json!({ "username": username, "type": follow_type }));
	let cursor = decode_cursor(
		query.cursor.as_deref(),
		secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret),
		"follows:desc",
		&context,
	)?;
	let cache_key = create_canonical_cache_key(
		"modifold_user_follows",
		&json!({
			"username": username,
			"type": follow_type,
			"limit": pag.limit,
			"offset": if cursor.is_some() { Value::Null } else { json!(pag.offset) },
			"cursor": query.cursor,
		}),
	);
	if let Some(cached) = get_cache_json(&state.redis, &cache_key).await {
		return Ok(HttpResponse::Ok().json(cached));
	}

	let user_row = sqlx::query("SELECT id FROM users WHERE slug = ? LIMIT 1")
		.bind(&username)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("User not found"))?;
	let profile_uid = row_i64(&user_row, "id");

	let (join_col, where_col) = if follow_type == "subscribers" {
		("s.author_id", "s.userid")
	} else {
		("s.userid", "s.author_id")
	};

	let mut sql = format!(
		"SELECT u.id, u.username, u.slug, u.avatar, u.isVerified, u.active_profile_badge AS activeProfileBadge, \
		 s.date AS cursor_sort, s.id AS cursor_id \
		 FROM subs s INNER JOIN users u ON u.id = {join_col} \
		 WHERE {where_col} = ? AND s.type = 'user'"
	);
	if cursor.is_some() {
		sql.push_str(" AND (s.date < ? OR (s.date = ? AND s.id < ?))");
	}
	sql.push_str(" ORDER BY s.date DESC, s.id DESC LIMIT ?");
	if cursor.is_none() {
		sql.push_str(" OFFSET ?");
	}

	let mut q = sqlx::query(&sql).bind(profile_uid);
	if let Some(ref c) = cursor {
		let c_val = c.value.as_i64().unwrap_or(0);
		let c_id = c.id.parse::<i64>().unwrap_or(0);
		q = q.bind(c_val).bind(c_val).bind(c_id);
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
			encode_cursor(
				"follows:desc",
				json!(row_i64(last, "cursor_sort")),
				&row_i64(last, "cursor_id").to_string(),
				&context,
				secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret),
			)
			.ok()
		})
	} else {
		None
	};

	let users: Vec<Value> = items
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

	let resp = json!({
		"type": follow_type,
		"users": users,
		"pagination": {
			"limit": pag.limit,
			"offset": pag.offset,
			"nextOffset": pag.offset + items.len() as i64,
			"hasMore": has_more,
			"nextCursor": next_cursor,
		},
	});
	set_cache_json(&state.redis, &cache_key, &resp, 30).await;
	Ok(HttpResponse::Ok().json(resp))
}

#[get("/{username}/organizations")]
pub async fn get_user_organizations(
	path: web::Path<String>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let username = path.into_inner();
	let user_row = sqlx::query("SELECT id FROM users WHERE slug = ? LIMIT 1")
		.bind(&username)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("User not found"))?;
	let uid = row_i64(&user_row, "id");

	let rows = sqlx::query(
		"SELECT o.id, o.slug, o.name, o.summary, o.icon_url, \
		 (SELECT COUNT(*) FROM organization_members om2 WHERE om2.organization_id COLLATE utf8mb4_unicode_ci = o.id COLLATE utf8mb4_unicode_ci AND om2.status = 'accepted') AS members_count \
		 FROM organization_members om \
		 INNER JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = om.organization_id COLLATE utf8mb4_unicode_ci \
		 WHERE om.user_id = ? AND om.status = 'accepted' ORDER BY o.updated_at DESC",
	)
	.bind(uid)
	.fetch_all(&state.db)
	.await?;

	let orgs: Vec<Value> = rows
		.iter()
		.map(|r| {
			json!({
				"id": row_str(r, "id"),
				"slug": row_str(r, "slug"),
				"name": row_str(r, "name"),
				"summary": row_opt_str(r, "summary").unwrap_or_default(),
				"icon_url": row_opt_str(r, "icon_url").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
				"members_count": row_i64(r, "members_count"),
			})
		})
		.collect();

	Ok(HttpResponse::Ok().json(json!({ "organizations": orgs })))
}

#[get("/{username}/achievements")]
pub async fn get_user_achievements(
	path: web::Path<String>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let username = path.into_inner();
	let user_row = sqlx::query("SELECT id FROM users WHERE slug = ? LIMIT 1")
		.bind(&username)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("User not found"))?;
	let uid = row_i64(&user_row, "id");

	let rows = sqlx::query(
		"SELECT ua.id, ua.awarded_at, ua.context_type, ua.context_id, ua.note, \
		 a.code, a.name, a.description, a.icon_url \
		 FROM user_achievements ua \
		 INNER JOIN achievements a ON a.id = ua.achievement_id \
		 WHERE ua.user_id = ? AND a.is_active = 1 ORDER BY ua.id ASC",
	)
	.bind(uid)
	.fetch_all(&state.db)
	.await?;

	let achievements: Vec<Value> = rows
		.iter()
		.map(|r| {
			json!({
				"id": row_i64(r, "id"),
				"code": row_str(r, "code"),
				"name": row_str(r, "name"),
				"description": row_opt_str(r, "description"),
				"icon_url": row_opt_str(r, "icon_url"),
				"awarded_at": row_i64(r, "awarded_at"),
				"context_type": row_opt_str(r, "context_type"),
				"context_id": row_opt_str(r, "context_id"),
				"note": row_opt_str(r, "note"),
			})
		})
		.collect();

	Ok(HttpResponse::Ok().json(json!({ "achievements": achievements })))
}