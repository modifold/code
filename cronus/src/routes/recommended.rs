use crate::{
	clients::db::{row_opt_str, row_str},
	error::AppError,
	state::AppState,
	utils::{
		cache::{get_cache_json, set_cache_json},
		project_details::normalize_project_type,
	},
};
use actix_web::{get, http::header, web, HttpResponse};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

const DEFAULT_ICON: &str = "https://modifold.com/images/no-project-icon.svg";
const RECOMMENDED_CACHE_L1_SECS: u64 = 60;
const RECOMMENDED_CACHE_L2_SECS: u64 = 300;

#[derive(Deserialize)]
pub struct RecommendedQuery {
	#[serde(rename = "type")]
	pub project_type: Option<String>,
}

#[get("")]
pub async fn get_recommended(
	query: web::Query<RecommendedQuery>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let normalized_type = match query.project_type.as_deref() {
		Some(t) if !t.is_empty() => {
			Some(normalize_project_type(t).ok_or_else(|| AppError::bad_request("Invalid project type"))?)
		}
		_ => None,
	};

	let cache_key = format!("recommended:{}:v1", normalized_type.unwrap_or("all"));
	if let Some(cached) = state.single_flight.get_cached(&cache_key) {
		return Ok(HttpResponse::Ok()
			.insert_header((header::CACHE_CONTROL, "public, max-age=60, stale-while-revalidate=300"))
			.json(cached));
	}
	if let Some(cached) = get_cache_json(&state.redis, &cache_key).await {
		state
			.single_flight
			.set_cached(&cache_key, cached.clone(), Duration::from_secs(RECOMMENDED_CACHE_L1_SECS));
		return Ok(HttpResponse::Ok()
			.insert_header((header::CACHE_CONTROL, "public, max-age=60, stale-while-revalidate=300"))
			.json(cached));
	}

	let cols = sqlx::query("SHOW COLUMNS FROM recommended")
		.fetch_all(&state.db)
		.await?;
	let mut has_position = false;
	let mut has_id = false;
	let mut has_custom_image = false;
	for c in cols {
		let field = row_str(&c, "Field");
		if field == "position" {
			has_position = true;
		} else if field == "id" {
			has_id = true;
		} else if field == "custom_image_url" {
			has_custom_image = true;
		}
	}

	let custom_image_select = if has_custom_image {
		"r.custom_image_url"
	} else {
		"NULL"
	};
	let order_clause = if has_position && has_id {
		"ORDER BY r.position ASC, r.id ASC"
	} else if has_position {
		"ORDER BY r.position ASC, r.slug ASC"
	} else if has_id {
		"ORDER BY r.id ASC"
	} else {
		"ORDER BY r.slug ASC"
	};

	let mut where_clause = String::from("WHERE p.status = 'approved' AND p.is_archived = 0");
	if normalized_type.is_some() {
		where_clause.push_str(" AND p.project_type = ?");
	}

	let sql = format!(
		"SELECT p.id, p.slug, p.title, p.summary, p.icon_url, \
		 u.username, u.slug AS user_slug, u.avatar AS user_avatar, \
		 u.active_profile_badge AS activeProfileBadge, \
		 o.slug AS organization_slug, o.name AS organization_name, o.icon_url AS organization_icon_url, \
		 {custom_image_select} AS custom_image_url, \
		 (SELECT url FROM project_gallery WHERE project_id = p.id AND featured = 1 LIMIT 1) AS featured_image \
		 FROM recommended r \
		 INNER JOIN projects p ON p.slug COLLATE utf8mb4_unicode_ci = r.slug COLLATE utf8mb4_unicode_ci \
		 LEFT JOIN users u ON p.user_id = u.id \
		 LEFT JOIN organization_projects op ON op.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci \
		 LEFT JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci \
		 {where_clause} {order_clause}"
	);

	let mut q = sqlx::query(&sql);
	if let Some(nt) = normalized_type {
		q = q.bind(nt);
	}
	let rows = q.fetch_all(&state.db).await?;

	let projects: Vec<Value> = rows
		.iter()
		.map(|r| {
			let featured = row_opt_str(r, "featured_image");
			let gallery = match featured {
				Some(url) => vec![json!({ "url": url, "featured": 1 })],
				None => Vec::new(),
			};
			let org_slug = row_opt_str(r, "organization_slug");
			let owner = if let Some(oslug) = org_slug {
				json!({
					"username": row_opt_str(r, "organization_name"),
					"slug": oslug,
					"avatar": row_opt_str(r, "organization_icon_url").filter(|s| !s.is_empty()).unwrap_or_else(|| DEFAULT_ICON.to_string()),
					"profile_url": format!("/organization/{oslug}"),
				})
			} else {
				let uslug = row_opt_str(r, "user_slug").unwrap_or_default();
				json!({
					"username": row_opt_str(r, "username"),
					"slug": uslug,
					"avatar": row_opt_str(r, "user_avatar").filter(|s| !s.is_empty()).unwrap_or_else(|| DEFAULT_ICON.to_string()),
					"activeProfileBadge": row_opt_str(r, "activeProfileBadge"),
					"profile_url": format!("/user/{uslug}"),
				})
			};

			json!({
				"id": row_str(r, "id"),
				"slug": row_str(r, "slug"),
				"title": row_str(r, "title"),
				"summary": row_opt_str(r, "summary"),
				"icon_url": row_opt_str(r, "icon_url").filter(|s| !s.is_empty()).unwrap_or_else(|| DEFAULT_ICON.to_string()),
				"custom_image_url": row_opt_str(r, "custom_image_url"),
				"gallery": gallery,
				"owner": owner,
			})
		})
		.collect();

	let payload = json!({ "projects": projects });
	state
		.single_flight
		.set_cached(&cache_key, payload.clone(), Duration::from_secs(RECOMMENDED_CACHE_L1_SECS));
	set_cache_json(&state.redis, &cache_key, &payload, RECOMMENDED_CACHE_L2_SECS).await;

	Ok(HttpResponse::Ok()
		.insert_header((header::CACHE_CONTROL, "public, max-age=60, stale-while-revalidate=300"))
		.json(payload))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(get_recommended);
}