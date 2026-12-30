use crate::{
	clients::db::{row_dt_iso, row_i64, row_opt_str, row_str},
	error::AppError,
	middleware::auth::OptionalAuthUser,
	state::AppState,
	utils::{
		cache::{get_cache_generation, get_cache_json, set_cache_json},
		project_details::normalize_project_type,
		project_search::PUBLIC_PROJECT_CONDITION,
		recommendations::{
			rerank::order_candidates,
			scoring::trending_score,
			signals::{load_candidates, ViewerContext},
		},
	},
};
use actix_web::{get, http::header, web, HttpResponse};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use sqlx::mysql::MySqlRow;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const DISCOVER_CACHE_TTL_SECS: u64 = 60 * 5;
const DISCOVER_CACHE_STALE_SECS: u64 = 60 * 30;
const NEW_PROJECT_WINDOW_DAYS: i64 = 7;

#[derive(Deserialize)]
pub struct DiscoverQuery {
	pub taste: Option<String>,
	pub skipped: Option<String>,
}

static HAS_POSITION_COL: AtomicBool = AtomicBool::new(false);
static HAS_ID_COL: AtomicBool = AtomicBool::new(false);
static HAS_CUSTOM_IMAGE_COL: AtomicBool = AtomicBool::new(false);

pub async fn initialize_discover(state: &AppState) {
	if let Ok(rows) = sqlx::query("SHOW COLUMNS FROM recommended").fetch_all(&state.db).await {
		for r in rows {
			let field = row_str(&r, "Field");
			match field.as_str() {
				"position" => HAS_POSITION_COL.store(true, Ordering::Relaxed),
				"id" => HAS_ID_COL.store(true, Ordering::Relaxed),
				"custom_image_url" => HAS_CUSTOM_IMAGE_COL.store(true, Ordering::Relaxed),
				_ => {}
			}
		}
	}
}

fn get_discover_tags(project_type: &str) -> &'static [&'static str] {
	match project_type {
		"mod" => &["Decoration", "Adventure", "Game Mechanics", "Minigame"],
		"modpack" => &["Adventure", "Multiplayer", "Magic", "Optimization"],
		"world" => &["Adventure", "Survival", "Parkour", "Puzzle"],
		"prefab" => &["Decoration", "Landscapes", "Buildings", "Dungeons"],
		_ => &[],
	}
}

fn parse_tags(raw: Option<&str>) -> Vec<String> {
	raw.unwrap_or("")
		.split(',')
		.map(|t| t.trim().to_string())
		.filter(|t| !t.is_empty())
		.collect()
}

fn project_select_sql(extra_select: &str, updated_at_expr: &str) -> String {
	format!(
		"SELECT p.id, p.slug, p.title, p.summary, p.icon_url, p.color, p.downloads, p.followers, \
		 p.created_at, {updated_at_expr} AS updated_at, p.project_type, p.tags, {extra_select} \
		 u.id AS user_id, u.username, u.slug AS user_slug, u.avatar AS user_avatar, \
		 u.isVerified, u.active_profile_badge AS activeProfileBadge, \
		 o.id AS organization_id, o.slug AS organization_slug, o.name AS organization_name, \
		 o.icon_url AS organization_icon_url, o.summary AS organization_summary, \
		 cover.url AS cover_url, cover.featured AS cover_featured \
		 FROM projects p \
		 LEFT JOIN users u ON p.user_id = u.id \
		 LEFT JOIN organization_projects op ON op.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci \
		 LEFT JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci \
		 LEFT JOIN LATERAL ( \
		   SELECT pg.url, pg.featured FROM project_gallery pg \
		   WHERE pg.project_id = p.id AND pg.media_type = 'image' \
		   ORDER BY pg.ordering ASC, pg.id ASC LIMIT 1 \
		 ) cover ON TRUE"
	)
}

fn format_project_row(r: &MySqlRow, weekly_downloads: &HashMap<String, i64>) -> Value {
	let slug = row_str(r, "slug");
	let weekly = weekly_downloads
		.get(&slug)
		.copied()
		.unwrap_or_else(|| row_i64(r, "weekly_downloads"));
	let org_slug = row_opt_str(r, "organization_slug");
	let cover_url = row_opt_str(r, "cover_url");

	let gallery = match cover_url {
		Some(u) => json!([{ "url": u, "featured": row_i64(r, "cover_featured") }]),
		None => json!([]),
	};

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
			"id": row_i64(r, "user_id"),
			"username": row_str(r, "username"),
			"slug": uslug,
			"avatar": row_opt_str(r, "user_avatar").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
			"isVerified": row_i64(r, "isVerified"),
			"activeProfileBadge": row_opt_str(r, "activeProfileBadge"),
			"type": "user",
			"profile_url": format!("/user/{uslug}"),
		})
	};

	json!({
		"id": row_str(r, "id"),
		"slug": slug,
		"title": row_str(r, "title"),
		"summary": row_opt_str(r, "summary").unwrap_or_default(),
		"icon_url": row_opt_str(r, "icon_url").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
		"color": crate::clients::db::row_opt_i64(r, "color"),
		"downloads": row_i64(r, "downloads"),
		"weekly_downloads": weekly,
		"followers": row_i64(r, "followers"),
		"created_at": row_dt_iso(r, "created_at"),
		"updated_at": row_dt_iso(r, "updated_at"),
		"project_type": row_str(r, "project_type"),
		"tags": parse_tags(row_opt_str(r, "tags").as_deref()),
		"custom_image_url": row_opt_str(r, "custom_image_url"),
		"gallery": gallery,
		"owner": owner,
	})
}

pub(crate) async fn get_weekly_download_counts(state: &AppState, limit: Option<usize>) -> Vec<(String, i64)> {
	let Some(ref ch) = state.clickhouse else {
		return Vec::new();
	};
	let order = limit.map(|n| format!(" ORDER BY count DESC, project_slug ASC LIMIT {n}")).unwrap_or_default();
	let sql = format!("SELECT project_slug, \
	           countIf(event_id IS NULL) + uniqExactIf(event_id, event_id IS NOT NULL) AS count \
	           FROM project_events \
	           WHERE event_type = 'download' AND created_at >= now() - toIntervalDay(7) \
	           GROUP BY project_slug{order} FORMAT JSON");

	match ch.query_json(&sql).await {
		Ok(rows) => rows
			.into_iter()
			.filter_map(|r| {
				let slug = r.get("project_slug")?.as_str()?.trim().to_string();
				if slug.is_empty() {
					return None;
				}
				let c = r
					.get("count")
					.and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
					.unwrap_or(0)
					.max(0);
				Some((slug, c))
			})
			.collect(),
		Err(_) => Vec::new(),
	}
}

async fn build_discover_data(
	state: &AppState,
	project_type: &str,
	include_category_sections: bool,
	ranked_downloads: &[(String, i64)],
) -> Result<Value, AppError> {
	let tags = get_discover_tags(project_type);
	let weekly_map: HashMap<String, i64> = ranked_downloads.iter().cloned().collect();

	let custom_img_col = if HAS_CUSTOM_IMAGE_COL.load(Ordering::Relaxed) {
		"r.custom_image_url AS custom_image_url,"
	} else {
		"NULL AS custom_image_url,"
	};
	let order_clause = match (
		HAS_POSITION_COL.load(Ordering::Relaxed),
		HAS_ID_COL.load(Ordering::Relaxed),
	) {
		(true, true) => "r.position ASC, r.id ASC",
		(true, false) => "r.position ASC, r.slug ASC",
		(false, true) => "r.id ASC",
		(false, false) => "r.slug ASC",
	};

	let rec_sql = format!(
		"{} INNER JOIN recommended r ON p.slug COLLATE utf8mb4_unicode_ci = r.slug COLLATE utf8mb4_unicode_ci \
		 WHERE p.status = 'approved' AND p.is_archived = 0 AND p.visibility = 'public' \
		 AND NOT EXISTS (SELECT 1 FROM project_libraries l WHERE l.project_id = p.id) AND p.project_type = ? \
		 ORDER BY {order_clause} LIMIT 8",
		project_select_sql(custom_img_col, "p.updated_at")
	);
	let featured_rows = sqlx::query(&rec_sql)
		.bind(project_type)
		.fetch_all(&state.db)
		.await?;

	let latest_sql = format!(
		"{} WHERE p.status = 'approved' AND p.is_archived = 0 AND p.visibility = 'public' \
		 AND NOT EXISTS (SELECT 1 FROM project_libraries l WHERE l.project_id = p.id) AND p.project_type = ? \
		 ORDER BY p.created_at DESC, p.id DESC LIMIT 12",
		project_select_sql("", "p.updated_at")
	);
	let latest_rows = sqlx::query(&latest_sql)
		.bind(project_type)
		.fetch_all(&state.db)
		.await?;

	let recent_sql = format!(
		"{} INNER JOIN ( \
		   SELECT project_id, MAX(COALESCE(moderated_at, created_at)) AS updated_at \
		   FROM project_versions WHERE moderation_status = 'approved' \
		   GROUP BY project_id HAVING COUNT(*) > 1 \
		 ) latest_approved_version ON latest_approved_version.project_id = p.id \
		 WHERE p.status = 'approved' AND p.is_archived = 0 AND p.visibility = 'public' \
		 AND NOT EXISTS (SELECT 1 FROM project_libraries l WHERE l.project_id = p.id) AND p.project_type = ? \
		 ORDER BY latest_approved_version.updated_at DESC, p.id DESC LIMIT 10",
		project_select_sql("", "latest_approved_version.updated_at")
	);
	let recent_rows = sqlx::query(&recent_sql)
		.bind(project_type)
		.fetch_all(&state.db)
		.await?;

	let tag_rows = sqlx::query(
		"SELECT p.tags FROM projects p \
		 WHERE p.status = 'approved' AND p.is_archived = 0 AND p.visibility = 'public' \
		 AND NOT EXISTS (SELECT 1 FROM project_libraries l WHERE l.project_id = p.id) \
		 AND p.project_type = ? AND p.tags IS NOT NULL AND p.tags != ''",
	)
	.bind(project_type)
	.fetch_all(&state.db)
	.await?;

	let mut tag_counts: HashMap<String, i64> = HashMap::new();
	for r in tag_rows {
		for t in parse_tags(row_opt_str(&r, "tags").as_deref()) {
			*tag_counts.entry(t).or_insert(0) += 1;
		}
	}

	let mut pop_tags: Vec<(String, i64)> = tag_counts.iter().map(|(k, v)| (k.clone(), *v)).collect();
	pop_tags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
	let popular_categories: Vec<Value> = pop_tags
		.into_iter()
		.take(6)
		.map(|(name, count)| json!({ "name": name, "count": count }))
		.collect();

	// Weekly popular + new
	let mut weekly_popular: Vec<Value> = Vec::new();
	let mut weekly_new: Vec<Value> = Vec::new();

	if !ranked_downloads.is_empty() {
		let slugs: Vec<&str> = ranked_downloads.iter().map(|(s, _)| s.as_str()).collect();
		let ph = slugs.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
		let extra = format!(
			"p.created_at >= DATE_SUB(NOW(), INTERVAL {NEW_PROJECT_WINDOW_DAYS} DAY) AS is_new_project,"
		);
		let sql = format!(
			"{} WHERE p.status = 'approved' AND p.is_archived = 0 AND p.visibility = 'public' \
			 AND NOT EXISTS (SELECT 1 FROM project_libraries l WHERE l.project_id = p.id) \
			 AND p.project_type = ? AND p.slug IN ({ph})",
			project_select_sql(&extra, "p.updated_at")
		);
		let mut q = sqlx::query(&sql).bind(project_type);
		for s in &slugs {
			q = q.bind(*s);
		}
		let mut ranked_rows = q.fetch_all(&state.db).await?;
		let order_map: HashMap<&str, usize> = slugs
			.iter()
			.enumerate()
			.map(|(i, s)| (*s, i))
			.collect();
		ranked_rows.sort_by_key(|r| {
			let s = row_str(r, "slug");
			*order_map.get(s.as_str()).unwrap_or(&9999)
		});

		for r in &ranked_rows {
			let formatted = format_project_row(r, &weekly_map);
			if weekly_popular.len() < 10 {
				weekly_popular.push(formatted.clone());
			}
			if row_i64(r, "is_new_project") == 1 && weekly_new.len() < 10 {
				weekly_new.push(formatted);
			}
		}
	}

	if weekly_popular.is_empty() {
		let fb_sql = format!(
			"{} WHERE p.status = 'approved' AND p.is_archived = 0 AND p.visibility = 'public' \
			 AND NOT EXISTS (SELECT 1 FROM project_libraries l WHERE l.project_id = p.id) \
			 AND p.project_type = ? ORDER BY p.downloads DESC, p.updated_at DESC LIMIT 10",
			project_select_sql("", "p.updated_at")
		);
		for r in sqlx::query(&fb_sql).bind(project_type).fetch_all(&state.db).await? {
			weekly_popular.push(format_project_row(&r, &weekly_map));
		}
	}

	if weekly_new.len() < 10 {
		let needed = (10 - weekly_new.len()) as i64;
		let fb_sql = format!(
			"{} WHERE p.status = 'approved' AND p.is_archived = 0 AND p.visibility = 'public' \
			 AND NOT EXISTS (SELECT 1 FROM project_libraries l WHERE l.project_id = p.id) \
			 AND p.project_type = ? AND p.created_at >= DATE_SUB(NOW(), INTERVAL {NEW_PROJECT_WINDOW_DAYS} DAY) \
			 ORDER BY p.downloads DESC, p.created_at DESC, p.id DESC LIMIT ?",
			project_select_sql("", "p.updated_at")
		);
		let existing: HashSet<String> = weekly_new
			.iter()
			.filter_map(|v| v.get("slug").and_then(|s| s.as_str()).map(str::to_string))
			.collect();
		for r in sqlx::query(&fb_sql)
			.bind(project_type)
			.bind(needed + existing.len() as i64)
			.fetch_all(&state.db)
			.await?
		{
			if weekly_new.len() >= 10 {
				break;
			}
			let s = row_str(&r, "slug");
			if !existing.contains(&s) {
				weekly_new.push(format_project_row(&r, &weekly_map));
			}
		}
	}

	let mut category_sections = Vec::new();
	if include_category_sections {
		for &tag in tags {
			let cat_sql = format!(
				"{} WHERE p.status = 'approved' AND p.is_archived = 0 AND p.visibility = 'public' \
				 AND NOT EXISTS (SELECT 1 FROM project_libraries l WHERE l.project_id = p.id) \
				 AND p.project_type = ? AND FIND_IN_SET(?, p.tags) \
				 ORDER BY p.downloads DESC, p.updated_at DESC, p.id DESC LIMIT 10",
				project_select_sql("", "p.updated_at")
			);
			let rows = sqlx::query(&cat_sql)
				.bind(project_type)
				.bind(tag)
				.fetch_all(&state.db)
				.await?;
			let projs: Vec<Value> = rows
				.iter()
				.map(|r| format_project_row(r, &weekly_map))
				.collect();
			category_sections.push(json!({
				"tag": tag,
				"count": tag_counts.get(tag).copied().unwrap_or(0),
				"projects": projs,
			}));
		}
	}

	Ok(json!({
		"type": project_type,
		"featured": featured_rows.iter().map(|r| format_project_row(r, &weekly_map)).collect::<Vec<_>>(),
		"weeklyPopular": weekly_popular,
		"weeklyNewPopular": weekly_new,
		"recentlyUpdated": recent_rows.iter().map(|r| format_project_row(r, &weekly_map)).collect::<Vec<_>>(),
		"categorySections": category_sections,
		"popularCategories": popular_categories,
		"latest": latest_rows.iter().map(|r| format_project_row(r, &weekly_map)).collect::<Vec<_>>(),
		"generatedAt": Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
	}))
}

fn cache_header_value() -> String {
	format!(
		"public, max-age={DISCOVER_CACHE_TTL_SECS}, s-maxage={DISCOVER_CACHE_TTL_SECS}, \
		 stale-while-revalidate={DISCOVER_CACHE_STALE_SECS}, stale-if-error={DISCOVER_CACHE_STALE_SECS}"
	)
}

async fn get_discover_cache_key(state: &AppState, scope: &Value) -> String {
	let gen = get_cache_generation(&state.redis, "discover").await;
	let mut hasher = Sha1::new();
	hasher.update(scope.to_string().as_bytes());
	format!("modifold_discover_v2_{gen}_{}", hex::encode(hasher.finalize()))
}

fn combine_projects(groups: &[Vec<Value>], limit: usize) -> Vec<Value> {
	let mut out = Vec::new();
	let mut seen = HashSet::new();
	let max_len = groups.iter().map(|g| g.len()).max().unwrap_or(0);
	for i in 0..max_len {
		for g in groups {
			if out.len() >= limit {
				return out;
			}
			if let Some(p) = g.get(i) {
				let key = p
					.get("id")
					.and_then(|v| v.as_str())
					.unwrap_or_default()
					.to_string();
				if seen.insert(key) {
					out.push(p.clone());
				}
			}
		}
	}
	out
}

fn merge_unique(groups: &[Vec<Value>], sort_by: &str, limit: usize) -> Vec<Value> {
	let mut map: HashMap<String, Value> = HashMap::new();
	for g in groups {
		for p in g {
			if let Some(id) = p.get("id").and_then(|v| v.as_str()) {
				map.entry(id.to_string()).or_insert_with(|| p.clone());
			}
		}
	}
	let mut list: Vec<Value> = map.into_values().collect();
	list.sort_by(|a, b| match sort_by {
		"weekly" => {
			let wa = a.get("weekly_downloads").and_then(|v| v.as_i64()).unwrap_or(0);
			let wb = b.get("weekly_downloads").and_then(|v| v.as_i64()).unwrap_or(0);
			wb.cmp(&wa).then_with(|| {
				let da = a.get("downloads").and_then(|v| v.as_i64()).unwrap_or(0);
				let db = b.get("downloads").and_then(|v| v.as_i64()).unwrap_or(0);
				db.cmp(&da)
			})
		}
		"updated" => {
			let ua = a.get("updated_at").and_then(|v| v.as_str()).unwrap_or("");
			let ub = b.get("updated_at").and_then(|v| v.as_str()).unwrap_or("");
			ub.cmp(ua)
		}
		_ => {
			let ca = a.get("created_at").and_then(|v| v.as_str()).unwrap_or("");
			let cb = b.get("created_at").and_then(|v| v.as_str()).unwrap_or("");
			cb.cmp(ca)
		}
	});
	list.truncate(limit);
	list
}

async fn fetch_formatted_by_ids(
	state: &AppState,
	ids: &[String],
	weekly_map: &HashMap<String, i64>,
) -> Result<Vec<Value>, AppError> {
	if ids.is_empty() {
		return Ok(Vec::new());
	}
	let ph = vec!["?"; ids.len()].join(",");
	let sql = format!(
		"{} WHERE p.id IN ({ph}) ORDER BY FIELD(p.id, {ph})",
		project_select_sql("", "p.updated_at")
	);
	let mut q = sqlx::query(&sql);
	for id in ids.iter().chain(ids.iter()) {
		q = q.bind(id);
	}
	let rows = q.fetch_all(&state.db).await?;
	Ok(rows.iter().map(|r| format_project_row(r, weekly_map)).collect())
}

/*
	builds recommended and trending rails using the new recommendation engine
*/
async fn build_engine_rails(
	state: &AppState,
	project_type: Option<&str>,
	viewer_ctx: &ViewerContext,
	limit: usize,
	include_trending: bool,
	weekly_map: &HashMap<String, i64>,
) -> Result<(Vec<Value>, Vec<Value>), AppError> {
	let mut filters = format!(
		" WHERE {PUBLIC_PROJECT_CONDITION} AND NOT EXISTS (SELECT 1 FROM project_libraries l WHERE l.project_id = p.id)"
	);
	let mut binds = Vec::new();
	if let Some(pt) = project_type {
		filters.push_str(" AND p.project_type = ?");
		binds.push(pt.to_string());
	} else {
		filters.push_str(" AND p.project_type IN ('mod', 'world', 'prefab')");
	}

	let candidates = load_candidates(state, &filters, &binds, viewer_ctx, "", &[]).await?;

	let trending_ids: Vec<String> = if include_trending {
		let mut scored: Vec<(String, f64)> = candidates
			.iter()
			.map(|c| (c.id.clone(), trending_score(&c.signals)))
			.collect();
		scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
		scored.into_iter().take(limit).map(|(id, _)| id).collect()
	} else {
		Vec::new()
	};

	let recommended_ids: Vec<String> = order_candidates(candidates, false)
		.into_iter()
		.take(limit)
		.collect();

	let (recommended, trending) = tokio::try_join!(
		fetch_formatted_by_ids(state, &recommended_ids, weekly_map),
		fetch_formatted_by_ids(state, &trending_ids, weekly_map),
	)?;

	Ok((recommended, trending))
}

/*
	attaches is_liked to every project in discover rails for signed-in viewers
*/
async fn attach_liked_flags(state: &AppState, viewer_id: i64, resp: &mut Value) {
	if viewer_id <= 0 {
		return;
	}
	let mut ids: HashSet<String> = HashSet::new();
	fn collect_ids(node: &Value, ids: &mut HashSet<String>) {
		match node {
			Value::Array(arr) => {
				for item in arr {
					collect_ids(item, ids);
				}
			}
			Value::Object(map) => {
				if map.contains_key("slug") && map.contains_key("project_type") {
					if let Some(id) = map.get("id").and_then(|v| v.as_str()) {
						if !id.is_empty() {
							ids.insert(id.to_owned());
						}
					}
				} else {
					for v in map.values() {
						collect_ids(v, ids);
					}
				}
			}
			_ => {}
		}
	}
	collect_ids(resp, &mut ids);
	if ids.is_empty() {
		return;
	}

	let id_list: Vec<String> = ids.into_iter().collect();
	let ph = vec!["?"; id_list.len()].join(",");
	let sql = format!("SELECT project_id FROM project_likes WHERE user_id = ? AND project_id IN ({ph})");
	let mut q = sqlx::query(&sql).bind(viewer_id);
	for id in &id_list {
		q = q.bind(id);
	}
	let mut liked = HashSet::new();
	if let Ok(rows) = q.fetch_all(&state.db).await {
		for r in rows {
			liked.insert(row_str(&r, "project_id"));
		}
	}

	fn apply_flags(node: &mut Value, liked: &HashSet<String>) {
		match node {
			Value::Array(arr) => {
				for item in arr {
					apply_flags(item, liked);
				}
			}
			Value::Object(map) => {
				if map.contains_key("slug") && map.contains_key("project_type") {
					if let Some(id) = map.get("id").and_then(|v| v.as_str()) {
						let is_liked = liked.contains(id);
						map.insert("is_liked".to_string(), json!(is_liked));
					}
				} else {
					for v in map.values_mut() {
						apply_flags(v, liked);
					}
				}
			}
			_ => {}
		}
	}
	apply_flags(resp, &liked);
}

#[get("")]
pub async fn get_unified_discover(
	query: web::Query<DiscoverQuery>,
	auth: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let viewer_id = auth.0.map(|u| u.id).unwrap_or(0);
	let viewer_ctx = ViewerContext::from_params(
		viewer_id,
		query.taste.as_deref(),
		query.skipped.as_deref(),
	);
	let anon_ctx = ViewerContext::default();
	let cache_key = get_discover_cache_key(
		&state,
		&json!({ "types": ["mod", "world", "prefab"], "version": 8 }),
	)
	.await;

	let mut base_resp = if let Some(cached) = state.single_flight.get_cached(&cache_key) {
		Some((cached, "HIT"))
	} else if let Some(cached) = get_cache_json(&state.redis, &cache_key).await {
		state
			.single_flight
			.set_cached(&cache_key, cached.clone(), Duration::from_secs(DISCOVER_CACHE_TTL_SECS));
		Some((cached, "HIT"))
	} else {
		None
	};

	if base_resp.is_none() {
		let ranked = get_weekly_download_counts(&state, Some(120)).await;
		let weekly_map: HashMap<String, i64> = ranked.iter().cloned().collect();
		let (mods, worlds, prefabs, engine_rails) = tokio::try_join!(
			build_discover_data(&state, "mod", false, &ranked),
			build_discover_data(&state, "world", false, &ranked),
			build_discover_data(&state, "prefab", false, &ranked),
			build_engine_rails(&state, None, &anon_ctx, 10, true, &weekly_map),
		)?;
		let (recommended_rail, trending_rail) = engine_rails;

		let arr = |v: &Value, k: &str| -> Vec<Value> {
			v.get(k).and_then(|x| x.as_array()).cloned().unwrap_or_default()
		};

		let mut pop_cats_map: HashMap<String, Value> = HashMap::new();
		for (src, pt) in [(&mods, "mod"), (&worlds, "world"), (&prefabs, "prefab")] {
			for cat in arr(src, "popularCategories") {
				if let Some(name) = cat.get("name").and_then(|v| v.as_str()) {
					let c = cat.get("count").and_then(|v| v.as_i64()).unwrap_or(0);
					let prev_c = pop_cats_map
						.get(name)
						.and_then(|v| v.get("count"))
						.and_then(|v| v.as_i64())
						.unwrap_or(-1);
					if c > prev_c {
						pop_cats_map.insert(
							name.to_string(),
							json!({ "name": name, "count": c, "project_type": pt }),
						);
					}
				}
			}
		}
		let mut pop_cats: Vec<Value> = pop_cats_map.into_values().collect();
		pop_cats.sort_by(|a, b| {
			let ca = a.get("count").and_then(|v| v.as_i64()).unwrap_or(0);
			let cb = b.get("count").and_then(|v| v.as_i64()).unwrap_or(0);
			cb.cmp(&ca)
		});
		pop_cats.truncate(6);

		let resp = json!({
			"types": ["mod", "world", "prefab"],
			"featured": combine_projects(&[arr(&mods, "featured"), arr(&worlds, "featured"), arr(&prefabs, "featured")], 5),
			"recommended": recommended_rail,
			"trending": trending_rail,
			"weeklyPopular": merge_unique(&[arr(&mods, "weeklyPopular"), arr(&worlds, "weeklyPopular"), arr(&prefabs, "weeklyPopular")], "weekly", 10),
			"weeklyNewPopular": merge_unique(&[arr(&mods, "weeklyNewPopular"), arr(&worlds, "weeklyNewPopular"), arr(&prefabs, "weeklyNewPopular")], "weekly", 10),
			"recentlyUpdated": merge_unique(&[arr(&mods, "recentlyUpdated"), arr(&worlds, "recentlyUpdated"), arr(&prefabs, "recentlyUpdated")], "updated", 10),
			"popularCategories": pop_cats,
			"latest": merge_unique(&[arr(&mods, "latest"), arr(&worlds, "latest"), arr(&prefabs, "latest")], "created", 6),
			"generatedAt": Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
		});

		set_cache_json(&state.redis, &cache_key, &resp, DISCOVER_CACHE_TTL_SECS).await;
		state
			.single_flight
			.set_cached(&cache_key, resp.clone(), Duration::from_secs(DISCOVER_CACHE_TTL_SECS));
		base_resp = Some((resp, "MISS"));
	}

	let (mut resp, cache_status) = base_resp.unwrap();
	if viewer_ctx.has_personal_signals() {
		let empty_weekly = HashMap::new();
		if let Ok((personal_rec, _)) = build_engine_rails(&state, None, &viewer_ctx, 10, false, &empty_weekly).await {
			if let Some(obj) = resp.as_object_mut() {
				obj.insert("recommended".to_string(), json!(personal_rec));
			}
		}
		attach_liked_flags(&state, viewer_id, &mut resp).await;
		return Ok(HttpResponse::Ok()
			.insert_header((header::CACHE_CONTROL, "private, no-store"))
			.insert_header(("X-Discover-Cache", cache_status))
			.json(resp));
	}

	Ok(HttpResponse::Ok()
		.insert_header((header::CACHE_CONTROL, cache_header_value()))
		.insert_header(("X-Discover-Cache", cache_status))
		.json(resp))
}

#[get("/{type}")]
pub async fn get_typed_discover(
	path: web::Path<String>,
	query: web::Query<DiscoverQuery>,
	auth: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let raw_type = path.into_inner();
	let project_type = normalize_project_type(&raw_type)
		.ok_or_else(|| AppError::bad_request("Invalid project type"))?;
	let viewer_id = auth.0.map(|u| u.id).unwrap_or(0);
	let viewer_ctx = ViewerContext::from_params(
		viewer_id,
		query.taste.as_deref(),
		query.skipped.as_deref(),
	);
	let anon_ctx = ViewerContext::default();

	let cache_key = get_discover_cache_key(
		&state,
		&json!({ "type": project_type, "version": 8 }),
	)
	.await;

	let mut base_resp = if let Some(cached) = state.single_flight.get_cached(&cache_key) {
		Some((cached, "HIT"))
	} else if let Some(cached) = get_cache_json(&state.redis, &cache_key).await {
		state
			.single_flight
			.set_cached(&cache_key, cached.clone(), Duration::from_secs(DISCOVER_CACHE_TTL_SECS));
		Some((cached, "HIT"))
	} else {
		None
	};

	if base_resp.is_none() {
		let ranked = get_weekly_download_counts(&state, Some(120)).await;
		let weekly_map: HashMap<String, i64> = ranked.iter().cloned().collect();
		let (mut resp, engine_rails) = tokio::try_join!(
			build_discover_data(&state, project_type, true, &ranked),
			build_engine_rails(&state, Some(project_type), &anon_ctx, 10, true, &weekly_map),
		)?;
		let (recommended_rail, trending_rail) = engine_rails;
		if let Some(obj) = resp.as_object_mut() {
			obj.insert("recommended".to_string(), json!(recommended_rail));
			obj.insert("trending".to_string(), json!(trending_rail));
		}

		set_cache_json(&state.redis, &cache_key, &resp, DISCOVER_CACHE_TTL_SECS).await;
		state
			.single_flight
			.set_cached(&cache_key, resp.clone(), Duration::from_secs(DISCOVER_CACHE_TTL_SECS));
		base_resp = Some((resp, "MISS"));
	}

	let (mut resp, cache_status) = base_resp.unwrap();
	if viewer_ctx.has_personal_signals() {
		let empty_weekly = HashMap::new();
		if let Ok((personal_rec, _)) =
			build_engine_rails(&state, Some(project_type), &viewer_ctx, 10, false, &empty_weekly).await
		{
			if let Some(obj) = resp.as_object_mut() {
				obj.insert("recommended".to_string(), json!(personal_rec));
			}
		}
		attach_liked_flags(&state, viewer_id, &mut resp).await;
		return Ok(HttpResponse::Ok()
			.insert_header((header::CACHE_CONTROL, "private, no-store"))
			.insert_header(("X-Discover-Cache", cache_status))
			.json(resp));
	}

	Ok(HttpResponse::Ok()
		.insert_header((header::CACHE_CONTROL, cache_header_value()))
		.insert_header(("X-Discover-Cache", cache_status))
		.json(resp))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(get_unified_discover).service(get_typed_discover);
}