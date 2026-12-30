use crate::{
	clients::db::{row_bool, row_dt_iso, row_i64, row_opt_i64, row_opt_str, row_str},
	error::AppError,
	middleware::auth::{AuthUser, OptionalAuthUser},
	state::AppState,
	utils::{
		cache::{get_cache_generation, get_cache_json, set_cache_json},
		game_version_branches::{get_game_version_branch, normalize_game_version_branches},
		organizations::{org_project_permissions, resolve_project_access},
		pagination::{
			build_boolean_fulltext_search, create_canonical_cache_key, decode_cursor, encode_cursor,
			get_cursor_context, normalize_csv_filter, normalize_enum, normalize_search,
			parse_pagination,
		},
		project_details::{normalize_project_type, parse_json_string_array},
		project_players::get_project_players_in_last_days_by_slug,
		project_search::{search_project_ids, PUBLIC_PROJECT_CONDITION},
	},
};
use actix_web::{get, http::header, put, web, HttpResponse};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;

#[derive(Deserialize)]
pub struct CatalogQuery {
	pub page: Option<String>,
	pub limit: Option<String>,
	#[serde(rename = "type")]
	pub project_type: Option<String>,
	pub sort: Option<String>,
	pub order: Option<String>,
	pub search: Option<String>,
	pub tags: Option<String>,
	pub exclude_tags: Option<String>,
	pub game_versions: Option<String>,
	pub dependency_project: Option<String>,
	pub dependency_type: Option<String>,
	pub cursor: Option<String>,
	pub snapshot: Option<String>,
	pub libraries: Option<String>,
	pub taste: Option<String>,
	pub skipped: Option<String>,
}

#[derive(Deserialize)]
pub struct UserProjectsQuery {
	pub page: Option<String>,
	pub limit: Option<String>,
}

#[get("")]
pub async fn list_projects(
	query: web::Query<CatalogQuery>,
	auth: OptionalAuthUser,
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
	let normalized_type = match query.project_type.as_deref().filter(|s| !s.is_empty()) {
		Some(t) => Some(normalize_project_type(t).ok_or_else(|| AppError::bad_request("Invalid project type"))?),
		None => None,
	};
	let mut sort = normalize_enum(
		query.sort.as_deref(),
		&["recommended", "downloads", "recent", "updated"],
		"recommended",
		"sort",
		false,
	)?;
	let order = normalize_enum(query.order.as_deref(), &["asc", "desc"], "desc", "order", false)?;
	let search = normalize_search(query.search.as_deref(), 80);
	let tags = normalize_csv_filter(query.tags.as_deref(), 8, 64, "tags")?;
	let exclude_tags = normalize_csv_filter(query.exclude_tags.as_deref(), 16, 64, "exclude_tags")?;
	let raw_gvs = normalize_csv_filter(query.game_versions.as_deref(), 128, 64, "game_versions")?;
	let game_versions = normalize_game_version_branches(&raw_gvs);
	let dep_project = normalize_search(query.dependency_project.as_deref(), 120);
	let dep_type = normalize_enum(
		query.dependency_type.as_deref(),
		&["required", "optional", "embedded"],
		"required",
		"dependency type",
		query.dependency_type.is_some(),
	)?;

	let uid = auth.0.map(|u| u.id).unwrap_or(0);
	let viewer_ctx = crate::utils::recommendations::ViewerContext::from_params(
		uid,
		query.taste.as_deref(),
		query.skipped.as_deref(),
	);
	let libraries_only = query.libraries.as_deref() == Some("only");
	let libraries_include = query.libraries.as_deref() == Some("include");
	let has_library_tag = tags.iter().any(|s| s.eq_ignore_ascii_case("library"));
	let excludes_library_tag = exclude_tags.iter().any(|s| s.eq_ignore_ascii_case("library"));
	let mut filters_json = json!({
		"type": normalized_type,
		"search": search,
		"tags": tags,
		"game_versions": game_versions,
		"dependency_project": dep_project,
		"dependency_type": if dep_project.is_empty() { Value::Null } else { json!(dep_type) },
	});
	if !exclude_tags.is_empty() {
		filters_json["exclude_tags"] = json!(exclude_tags);
	}
	if libraries_only {
		filters_json["libraries"] = json!(true);
	} else if libraries_include {
		filters_json["libraries"] = json!("include");
	}
	let secret = secrecy::ExposeSecret::expose_secret(&state.config.jwt_secret);
	// Older clients omitted sort when following the default downloads cursor.
	if query.sort.is_none()
		&& query.cursor.is_some()
		&& decode_cursor(
			query.cursor.as_deref(),
			secret,
			&format!("downloads:{order}"),
			&get_cursor_context(&filters_json),
		)
		.is_ok_and(|c| c.is_some())
	{
		sort = "downloads".into();
	}
	let ranked = sort == "recommended";
	if ranked {
		filters_json["viewer"] = json!(viewer_ctx.scope_key());
	}
	let context = get_cursor_context(&filters_json);
	let sort_key = format!("{sort}:{order}");
	let cursor = decode_cursor(query.cursor.as_deref(), secret, &sort_key, &context)?;

	let (sort_expr, sort_col) = match sort.as_str() {
		"recent" => ("p.created_at", "created_at"),
		"updated" => ("p.updated_at", "updated_at"),
		_ => ("COALESCE(p.downloads, 0)", "downloads"),
	};
	let dir = order.to_uppercase();
	let op = if order == "asc" { ">" } else { "<" };

	let cacheable = !ranked
		&& uid == 0
		&& !libraries_only
		&& !libraries_include
		&& search.is_empty()
		&& tags.is_empty()
		&& exclude_tags.is_empty()
		&& game_versions.is_empty()
		&& dep_project.is_empty();
	let cache_key = if cacheable {
		let gen = get_cache_generation(&state.redis, "projects").await;
		let canonical = json!({
			"type": normalized_type,
			"search": search,
			"tags": tags,
			"game_versions": game_versions,
			"dependency_project": dep_project,
			"dependency_type": Value::Null,
			"sort": sort,
			"order": order,
			"limit": pag.limit,
			"page": if cursor.is_some() { Value::Null } else { json!(pag.page) },
			"cursor": query.cursor,
		});
		Some(create_canonical_cache_key(&format!("modifold_projects_v2_{gen}"), &canonical))
	} else {
		None
	};

	if let Some(ref ck) = cache_key {
		if let Some(cached) = get_cache_json(&state.redis, ck).await {
			return Ok(HttpResponse::Ok()
				.insert_header((header::CACHE_CONTROL, "public, max-age=60, s-maxage=60, stale-while-revalidate=30"))
				.json(cached));
		}
	}

	let mut where_clause = format!(" WHERE {PUBLIC_PROJECT_CONDITION}");
	let mut bind_vals: Vec<String> = Vec::new();

	if let Some(pt) = normalized_type {
		where_clause.push_str(" AND p.project_type = ?");
		bind_vals.push(pt.to_string());
	}

	if libraries_only {
		where_clause.push_str(" AND EXISTS (SELECT 1 FROM project_libraries l WHERE l.project_id=p.id)");
	} else if excludes_library_tag
		|| (!libraries_include && search.is_empty() && dep_project.is_empty() && !has_library_tag)
	{
		where_clause.push_str(" AND NOT EXISTS (SELECT 1 FROM project_libraries l WHERE l.project_id=p.id)");
	}
	let mut matches = Vec::new();
	if !search.is_empty() && !(ranked && (cursor.is_some() || query.snapshot.is_some())) {
		where_clause.push_str(" AND (p.slug=? OR p.title=? OR ");
		bind_vals.extend([search.clone(), search.clone()]);
		if let Some(ids) = search_project_ids(&state.typesense, &search, normalized_type).await {
			if ids.is_empty() {
				where_clause.push_str("1=0");
			} else {
				let ph = vec!["?"; ids.len()].join(",");
				where_clause.push_str(&format!("p.id IN ({ph})"));
				bind_vals.extend(ids.iter().cloned());
				matches = ids;
			}
		} else if let Some(ft) = build_boolean_fulltext_search(Some(&search)) {
			where_clause.push_str("MATCH(p.title, p.summary) AGAINST (? IN BOOLEAN MODE) OR LOCATE(?,p.title)>0");
			bind_vals.extend([ft, search.clone()]);
		} else {
			where_clause.push_str("LOCATE(?,p.title)>0");
			bind_vals.push(search.clone());
		}
		where_clause.push(')');
	}

	if !tags.is_empty() {
		let conds = tags
			.iter()
			.map(|tag| {
				if tag.eq_ignore_ascii_case("library") {
					"(FIND_IN_SET(?, p.tags) OR EXISTS (SELECT 1 FROM project_libraries l WHERE l.project_id=p.id))"
				} else {
					"FIND_IN_SET(?, p.tags)"
				}
			})
			.collect::<Vec<_>>()
			.join(" OR ");
		where_clause.push_str(&format!(" AND ({conds})"));
		bind_vals.extend(tags.clone());
	}

	if !exclude_tags.is_empty() {
		let conds = exclude_tags
			.iter()
			.map(|_| "(p.tags IS NULL OR NOT FIND_IN_SET(?, p.tags))")
			.collect::<Vec<_>>()
			.join(" AND ");
		where_clause.push_str(&format!(" AND {conds}"));
		bind_vals.extend(exclude_tags.clone());
	}

	if !game_versions.is_empty() {
		let known_rows = sqlx::query("SELECT version FROM game_versions")
			.fetch_all(&state.db)
			.await?;
		let known: Vec<String> = known_rows.iter().map(|r| row_str(r, "version")).collect();
		let mut compat_set = HashSet::new();
		for gv in &game_versions {
			if let Some(prefix) = gv.strip_suffix(".x") {
				compat_set.insert(gv.clone());
				compat_set.insert(prefix.to_string());
				for k in &known {
					if &get_game_version_branch(k) == gv {
						compat_set.insert(k.clone());
					}
				}
			} else {
				compat_set.insert(gv.clone());
			}
		}
		let compat_list: Vec<String> = compat_set.into_iter().collect();
		let conds = compat_list
			.iter()
			.map(|_| "JSON_CONTAINS(compatible_version.game_versions, ?)")
			.collect::<Vec<_>>()
			.join(" OR ");
		where_clause.push_str(&format!(
			" AND EXISTS (SELECT 1 FROM project_versions compatible_version \
			 WHERE compatible_version.project_id = p.id AND compatible_version.moderation_status = 'approved' AND ({conds}))"
		));
		for v in compat_list {
			bind_vals.push(serde_json::to_string(&v)?);
		}
	}

	if !dep_project.is_empty() {
		where_clause.push_str(
			" AND EXISTS (SELECT 1 FROM dependencies d INNER JOIN project_versions sv ON sv.id = d.version_id \
			 WHERE sv.project_id = p.id AND sv.moderation_status = 'approved' AND d.project_id = ? AND d.dependency_type = ?)",
		);
		bind_vals.push(dep_project);
		bind_vals.push(dep_type);
	}

	let snapshot = if ranked {
		let key = cursor.as_ref().map(|c| c.id.as_str()).or(query.snapshot.as_deref());
		Some(
			crate::utils::recommendations::build_or_load_snapshot(
				&state,
				&context,
				key,
				&where_clause,
				&bind_vals,
				&viewer_ctx,
				&search,
				&matches,
			)
			.await?,
		)
	} else {
		None
	};
	let count_sql = format!("SELECT COUNT(*) AS total FROM projects p{where_clause}");
	let mut list_sql = format!(
		"SELECT p.id, p.slug, p.title, p.summary, p.icon_url, p.color, COALESCE(p.downloads, 0) AS downloads, \
		 p.followers, p.created_at, p.updated_at, p.project_type, p.tags, p.license_id, p.license_name, p.show_players_last_14d, \
		 u.username, u.slug AS user_slug, u.avatar, u.id AS user_id, u.isVerified, u.active_profile_badge AS activeProfileBadge, \
		 o.id AS organization_id, o.slug AS organization_slug, o.name AS organization_name, \
		 o.icon_url AS organization_icon_url, o.summary AS organization_summary, \
		 (SELECT dv.game_versions FROM project_versions dv WHERE dv.project_id = p.id AND dv.moderation_status = 'approved' ORDER BY dv.created_at DESC, dv.id DESC LIMIT 1) AS game_versions, \
		 (SELECT url FROM project_gallery WHERE project_id = p.id AND featured = 1 ORDER BY id ASC LIMIT 1) AS featured_image \
		 FROM projects p \
		 LEFT JOIN users u ON p.user_id = u.id \
		 LEFT JOIN organization_projects op ON op.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci \
		 LEFT JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci \
		 {where_clause}"
	);

	let (rows, total, has_more, next_cursor) = if let Some(ref snap) = snapshot {
		let start = cursor
			.as_ref()
			.and_then(|c| c.value.as_u64())
			.unwrap_or(pag.offset as u64) as usize;
		let (ids, end) = snap.page(start, pag.limit as usize);
		let mut rows = Vec::new();
		if !ids.is_empty() {
			let ph = vec!["?"; ids.len()].join(",");
			list_sql.push_str(&format!(" AND p.id IN ({ph}) ORDER BY FIELD(p.id,{ph})"));
			let mut q = sqlx::query(&list_sql);
			for v in bind_vals.iter().chain(ids).chain(ids) {
				q = q.bind(v);
			}
			rows = q.fetch_all(&state.db).await?;
		}
		let more = end < snap.ids.len();
		let next = if more {
			Some(encode_cursor(&sort_key, json!(end), &snap.key, &context, secret)?)
		} else {
			None
		};
		(rows, snap.ids.len() as i64, more, next)
	} else {
		if cursor.is_some() {
			list_sql.push_str(&format!(
				" AND ({sort_expr} {op} ? OR ({sort_expr} = ? AND p.id {op} ?))"
			));
		}
		list_sql.push_str(&format!(" ORDER BY {sort_expr} {dir}, p.id {dir} LIMIT ?"));
		if cursor.is_none() {
			list_sql.push_str(" OFFSET ?");
		}

		let mut cq = sqlx::query(&count_sql);
		let mut lq = sqlx::query(&list_sql);
		for v in &bind_vals {
			cq = cq.bind(v);
			lq = lq.bind(v);
		}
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

		let (rows, count_row) = tokio::try_join!(lq.fetch_all(&state.db), cq.fetch_one(&state.db))?;
		let total = row_i64(&count_row, "total");
		let has_more = rows.len() > pag.limit as usize;
		let items = &rows[..rows.len().min(pag.limit as usize)];

		let next_cursor = if has_more {
			items.last().and_then(|last| {
				let val = if sort_col == "downloads" {
					json!(row_i64(last, "downloads"))
				} else {
					json!(row_dt_iso(last, sort_col).unwrap_or_default())
				};
				encode_cursor(&sort_key, val, &row_str(last, "id"), &context, secret).ok()
			})
		} else {
			None
		};

		(rows, total, has_more, next_cursor)
	};
	let items = &rows[..rows.len().min(pag.limit as usize)];

	let slugs_14d: Vec<String> = items
		.iter()
		.filter(|r| row_i64(r, "show_players_last_14d") == 1)
		.map(|r| row_str(r, "slug"))
		.filter(|s| !s.is_empty())
		.collect();
	let item_ids: Vec<String> = items.iter().map(|r| row_str(r, "id")).collect();
	let liked_fut = async {
		let mut liked = HashSet::new();
		if uid > 0 && !item_ids.is_empty() {
			let ph = vec!["?"; item_ids.len()].join(",");
			let sql = format!("SELECT project_id FROM project_likes WHERE user_id = ? AND project_id IN ({ph})");
			let mut q = sqlx::query(&sql).bind(uid);
			for id in &item_ids {
				q = q.bind(id);
			}
			if let Ok(rows) = q.fetch_all(&state.db).await {
				for r in rows {
					liked.insert(row_str(&r, "project_id"));
				}
			}
		}
		liked
	};
	let (players_map, liked_set) = tokio::join!(
		get_project_players_in_last_days_by_slug(
			state.clickhouse.as_ref(),
			&state.redis,
			&slugs_14d,
			14,
		),
		liked_fut,
	);

	let projects: Vec<Value> = items
		.iter()
		.map(|r| {
			let id = row_str(r, "id");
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
			let tags_vec: Vec<String> = row_opt_str(r, "tags")
				.unwrap_or_default()
				.split(',')
				.map(|t| t.trim().to_string())
				.filter(|t| !t.is_empty())
				.collect();
			let gvs = normalize_game_version_branches(&parse_json_string_array(
				row_opt_str(r, "game_versions").as_deref(),
			));
			let gallery = match row_opt_str(r, "featured_image") {
				Some(u) => json!([{ "url": u, "featured": 1 }]),
				None => json!([]),
			};

			json!({
				"id": id,
				"recommendation": if ranked && search.is_empty() {
					encode_cursor("impression", json!(chrono::Utc::now().timestamp() + 7200), &id, "catalog", secret).ok()
				} else { None },
				"slug": slug,
				"title": row_str(r, "title"),
				"summary": row_opt_str(r, "summary"),
				"icon_url": row_opt_str(r, "icon_url").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
				"color": row_opt_i64(r, "color"),
				"downloads": row_i64(r, "downloads"),
				"show_players_last_14d": row_i64(r, "show_players_last_14d") == 1,
				"players_last_14d": players_map.get(&slug).copied().unwrap_or(0),
				"followers": row_i64(r, "followers"),
				"is_liked": liked_set.contains(&id),
				"user_id": row_i64(r, "user_id"),
				"created_at": row_dt_iso(r, "created_at"),
				"updated_at": row_dt_iso(r, "updated_at"),
				"project_type": row_str(r, "project_type"),
				"license": {
					"id": row_opt_str(r, "license_id"),
					"name": row_opt_str(r, "license_name"),
				},
				"tags": tags_vec,
				"game_versions": gvs,
				"gallery": gallery,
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
			"snapshot": snapshot.map(|s| s.key),
		},
	});

	if let Some(ref ck) = cache_key {
		set_cache_json(&state.redis, ck, &resp, 60).await;
	}

	Ok(HttpResponse::Ok()
		.insert_header((header::CACHE_CONTROL, if ranked || uid > 0 { "private, no-store" } else { "public, max-age=60, s-maxage=60, stale-while-revalidate=30" }))
		.json(resp))
}

#[put("/{slug}/tags")]
pub async fn update_project_tags(
	path: web::Path<String>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let tags: Vec<String> = body
		.get("tags")
		.and_then(|v| v.as_array())
		.map(|arr| {
			arr.iter()
				.filter_map(|x| x.as_str().map(str::to_string))
				.collect()
		})
		.ok_or_else(|| AppError::bad_request("Tags must be an array with a maximum of 3 tags"))?;

	let proj = sqlx::query("SELECT id, user_id, project_type FROM projects WHERE slug = ?")
		.bind(&slug)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let pid = row_str(&proj, "id");
	let owner_id = row_i64(&proj, "user_id");
	let ptype = row_str(&proj, "project_type");

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(org_project_permissions::EDIT_DETAILS) {
		return Err(AppError::forbidden("Unauthorized or project not found"));
	}

	let valid_rows = sqlx::query("SELECT name FROM project_tags WHERE project_type = ? AND is_active = 1")
		.bind(&ptype)
		.fetch_all(&state.db)
		.await?;
	let valid: HashSet<String> = valid_rows.iter().map(|r| row_str(r, "name")).collect();
	if tags.iter().any(|t| !valid.contains(t)) {
		return Err(AppError::bad_request("Invalid tags for project type"));
	}

	sqlx::query("UPDATE projects SET tags = ? WHERE slug = ?")
		.bind(tags.join(","))
		.bind(&slug)
		.execute(&state.db)
		.await?;

	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"message": "Tags updated",
		"tags": tags,
	})))
}

#[get("/user/projects")]
pub async fn get_my_projects(
	auth: AuthUser,
	query: web::Query<UserProjectsQuery>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let pag = parse_pagination(
		query.limit.as_deref(),
		query.page.as_deref(),
		None,
		None,
		20,
		100,
		false,
	)?;
	let uid = auth.0.id;

	let rows = sqlx::query(
		"SELECT DISTINCT p.id, p.slug, p.title, p.summary, p.icon_url, p.downloads, p.created_at, p.updated_at, \
		 p.project_type, p.tags, p.user_id, p.is_archived, \
		 u.username, u.slug AS user_slug, u.avatar, u.isVerified, u.active_profile_badge AS activeProfileBadge, \
		 o.id AS organization_id, o.slug AS organization_slug, o.name AS organization_name, \
		 o.icon_url AS organization_icon_url, o.summary AS organization_summary \
		 FROM projects p \
		 LEFT JOIN users u ON u.id = p.user_id \
		 LEFT JOIN project_members pm ON pm.project_id = p.id AND pm.user_id = ? AND pm.status IN ('accept', 'accepted') \
		 LEFT JOIN organization_projects op ON op.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci \
		 LEFT JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci \
		 LEFT JOIN organization_members om ON om.organization_id COLLATE utf8mb4_unicode_ci = o.id COLLATE utf8mb4_unicode_ci AND om.user_id = ? AND om.status = 'accepted' \
		 LEFT JOIN organization_member_project_overrides ompo ON ompo.organization_id = om.organization_id AND ompo.user_id = om.user_id AND ompo.project_id = p.id \
		 WHERE p.user_id = ? OR pm.user_id = ? OR (om.user_id = ? AND (om.project_access_mode = 'all' OR ompo.id IS NOT NULL)) \
		 ORDER BY p.updated_at DESC LIMIT ? OFFSET ?",
	)
	.bind(uid)
	.bind(uid)
	.bind(uid)
	.bind(uid)
	.bind(uid)
	.bind(pag.limit)
	.bind(pag.offset)
	.fetch_all(&state.db)
	.await?;

	let count_row = sqlx::query(
		"SELECT COUNT(DISTINCT p.id) AS total \
		 FROM projects p \
		 LEFT JOIN project_members pm ON pm.project_id = p.id AND pm.user_id = ? AND pm.status IN ('accept', 'accepted') \
		 LEFT JOIN organization_projects op ON op.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci \
		 LEFT JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci \
		 LEFT JOIN organization_members om ON om.organization_id COLLATE utf8mb4_unicode_ci = o.id COLLATE utf8mb4_unicode_ci AND om.user_id = ? AND om.status = 'accepted' \
		 LEFT JOIN organization_member_project_overrides ompo ON ompo.organization_id = om.organization_id AND ompo.user_id = om.user_id AND ompo.project_id = p.id \
		 WHERE p.user_id = ? OR pm.user_id = ? OR (om.user_id = ? AND (om.project_access_mode = 'all' OR ompo.id IS NOT NULL))",
	)
	.bind(uid)
	.bind(uid)
	.bind(uid)
	.bind(uid)
	.bind(uid)
	.fetch_one(&state.db)
	.await?;

	let total = row_i64(&count_row, "total");
	let mut mapped = Vec::with_capacity(rows.len());

	for r in rows {
		let pid = row_str(&r, "id");
		let owner_id = row_i64(&r, "user_id");
		let access = resolve_project_access(&state.db, &pid, Some(owner_id), uid).await;
		let org_slug = row_opt_str(&r, "organization_slug");
		let owner = if let Some(ref oslug) = org_slug {
			json!({
				"id": row_opt_str(&r, "organization_id"),
				"username": row_opt_str(&r, "organization_name"),
				"slug": oslug,
				"avatar": row_opt_str(&r, "organization_icon_url").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
				"summary": row_opt_str(&r, "organization_summary").unwrap_or_default(),
				"type": "organization",
				"profile_url": format!("/organization/{oslug}"),
				"isVerified": 0,
			})
		} else {
			let uslug = row_str(&r, "user_slug");
			json!({
				"username": row_str(&r, "username"),
				"slug": uslug,
				"avatar": row_opt_str(&r, "avatar"),
				"isVerified": row_i64(&r, "isVerified"),
				"activeProfileBadge": row_opt_str(&r, "activeProfileBadge"),
				"type": "user",
				"profile_url": format!("/user/{uslug}"),
			})
		};
		let tags: Vec<String> = row_opt_str(&r, "tags")
			.unwrap_or_default()
			.split(',')
			.map(|t| t.trim().to_string())
			.filter(|t| !t.is_empty())
			.collect();
		let can_edit = access.has_project_permission(org_project_permissions::EDIT_DETAILS)
			|| access.has_project_permission(org_project_permissions::EDIT_BODY)
			|| access.has_project_permission(org_project_permissions::EDIT_GALLERY)
			|| access.has_project_permission(org_project_permissions::MANAGE_VERSIONS);

		mapped.push(json!({
			"id": pid,
			"slug": row_str(&r, "slug"),
			"title": row_str(&r, "title"),
			"summary": row_opt_str(&r, "summary"),
			"icon_url": row_opt_str(&r, "icon_url").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
			"downloads": row_i64(&r, "downloads"),
			"created_at": row_dt_iso(&r, "created_at"),
			"updated_at": row_dt_iso(&r, "updated_at"),
			"project_type": row_str(&r, "project_type"),
			"is_archived": row_bool(&r, "is_archived"),
			"tags": tags,
			"owner": owner,
			"permissions": { "can_edit": can_edit },
		}));
	}

	Ok(HttpResponse::Ok().json(json!({
		"projects": mapped,
		"totalPages": (total + pag.limit - 1) / pag.limit,
		"currentPage": pag.page,
	})))
}