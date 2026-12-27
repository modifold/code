use crate::{
	clients::db::{row_i64, row_str},
	error::AppError,
	middleware::{
		auth::AuthUser,
		client_ip::{get_request_country_code, get_request_ip},
		project_access::get_user_role,
	},
	state::AppState,
	utils::{
		cache::{get_cache_json, set_cache_json},
		organizations::{collaborator_permissions, resolve_project_access},
		project_cache::bump_project_cache_version,
		project_details::get_project_by_slug,
	},
};
use actix_web::{get, post, web, HttpRequest, HttpResponse};
use chrono::{Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

#[derive(Deserialize)]
pub struct UserAnalyticsQuery {
	pub time_range: Option<String>,
	pub project_id: Option<String>,
}

#[derive(Deserialize)]
pub struct ProjectAnalyticsQuery {
	pub time_range: Option<String>,
}

#[post("/{slug}/view")]
pub async fn track_project_view(
	path: web::Path<String>,
	req: HttpRequest,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let proj = sqlx::query("SELECT id, slug FROM projects WHERE slug = ? LIMIT 1")
		.bind(&slug)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let pid = row_str(&proj, "id");
	let pslug = row_str(&proj, "slug");
	let ip = get_request_ip(&req, &state.config);
	let country = get_request_country_code(&req, &state.config);
	let window_minutes = 360i64;
	let mut counted = false;

	if let (Some(ref ch), Some(ref ip_addr)) = (&state.clickhouse, &ip) {
		let esc_slug = pslug.replace('\'', "''");
		let esc_ip = ip_addr.replace('\'', "''");
		let check_sql = format!(
			"SELECT 1 AS has_recent FROM project_events \
			 WHERE project_slug = '{esc_slug}' AND event_type = 'view' AND ip_address = '{esc_ip}' \
			 AND created_at >= now() - toIntervalMinute({window_minutes}) LIMIT 1 FORMAT JSON"
		);
		let has_recent = ch
			.query_json(&check_sql)
			.await
			.map(|rows| !rows.is_empty())
			.unwrap_or(false);

		if !has_recent {
			let row = json!({
				"project_slug": pslug,
				"version_id": Value::Null,
				"event_type": "view",
				"ip_address": ip_addr,
				"country_code": country,
			});
			ch.insert_json_each_row("project_events", &[row])
				.await
				.map_err(AppError::internal)?;
			sqlx::query("UPDATE projects SET views = views + 1 WHERE id = ?")
				.bind(&pid)
				.execute(&state.db)
				.await?;
			bump_project_cache_version(&state.redis, &pslug).await;
			counted = true;
		}
	}

	let row = sqlx::query("SELECT views AS totalViews FROM projects WHERE id = ?")
		.bind(&pid)
		.fetch_one(&state.db)
		.await?;

	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"counted": counted,
		"windowMinutes": window_minutes,
		"totalViews": row_i64(&row, "totalViews"),
	})))
}

#[get("/user/projects/analytics")]
pub async fn get_user_projects_analytics(
	auth: AuthUser,
	query: web::Query<UserAnalyticsQuery>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let Some(ref ch) = state.clickhouse else {
		return Err(AppError::internal("ClickHouse is not configured"));
	};

	let time_range = query.time_range.as_deref().unwrap_or("30d");
	let interval = match time_range {
		"3d" => "INTERVAL 3 DAY",
		"7d" => "INTERVAL 7 DAY",
		"1y" => "INTERVAL 1 YEAR",
		_ => "INTERVAL 30 DAY",
	};

	let mut sql = "SELECT p.id, p.slug, p.title FROM projects p WHERE p.user_id = ? AND p.status = 'approved'".to_string();
	if query.project_id.is_some() {
		sql.push_str(" AND p.id = ?");
	}
	sql.push_str(" ORDER BY p.id ASC");

	let mut q = sqlx::query(&sql).bind(auth.0.id);
	if let Some(ref pid) = query.project_id {
		q = q.bind(pid);
	}
	let rows = q.fetch_all(&state.db).await?;

	let mut map: HashMap<String, Value> = HashMap::new();
	let mut slug_to_id: HashMap<String, String> = HashMap::new();
	let mut ordered_ids: Vec<String> = Vec::new();

	for r in &rows {
		let id = row_str(r, "id");
		let slug = row_str(r, "slug");
		let title = row_str(r, "title");
		slug_to_id.insert(slug.clone(), id.clone());
		ordered_ids.push(id.clone());
		map.insert(
			id.clone(),
			json!({
				"id": id,
				"slug": slug,
				"title": title,
				"data": [],
			}),
		);
	}

	if !rows.is_empty() {
		let slugs_sql = rows
			.iter()
			.map(|r| format!("'{}'", row_str(r, "slug").replace('\'', "''")))
			.collect::<Vec<_>>()
			.join(", ");
		let ch_sql = format!(
			"SELECT project_slug, toDate(created_at, 'UTC') AS date, event_type, \
			 countIf(event_id IS NULL OR event_type != 'download') + uniqExactIf(event_id, event_id IS NOT NULL AND event_type = 'download') AS count \
			 FROM project_events WHERE project_slug IN ({slugs_sql}) AND created_at >= now() - {interval} \
			 GROUP BY project_slug, event_type, date ORDER BY project_slug ASC, date ASC FORMAT JSON"
		);
		let ch_rows = ch.query_json(&ch_sql).await.map_err(AppError::internal)?;
		for r in ch_rows {
			if let Some(pslug) = r.get("project_slug").and_then(|v| v.as_str()) {
				if let Some(pid) = slug_to_id.get(pslug) {
					if let Some(entry) = map.get_mut(pid) {
						if let Some(arr) = entry.get_mut("data").and_then(|v| v.as_array_mut()) {
							let cnt = r
								.get("count")
								.and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
								.unwrap_or(0);
							arr.push(json!({
								"date": r.get("date").cloned().unwrap_or(Value::Null),
								"type": r.get("event_type").cloned().unwrap_or(Value::Null),
								"count": cnt,
							}));
						}
					}
				}
			}
		}
	}

	let analytics: Vec<Value> = ordered_ids.into_iter().filter_map(|id| map.remove(&id)).collect();
	Ok(HttpResponse::Ok().json(json!({ "analytics": analytics })))
}

#[get("/{slug}/analytics")]
pub async fn get_project_analytics(
	path: web::Path<String>,
	query: web::Query<ProjectAnalyticsQuery>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let range = match query.time_range.as_deref().unwrap_or("7d") {
		"3d" => ("3d", 3i64),
		"30d" => ("30d", 30i64),
		"90d" => ("90d", 90i64),
		_ => ("7d", 7i64),
	};

	let (pid, owner_id, pslug, _, _, _) = get_project_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let (access, role) = tokio::join!(
		resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id),
		get_user_role(&state.db, auth.0.id)
	);
	let is_mod = matches!(role.ok().flatten().as_deref(), Some("admin") | Some("moderator"));
	if !is_mod && !access.has_project_permission(collaborator_permissions::VIEW_ANALYTICS) {
		return Err(AppError::forbidden(
			"Access denied. You do not have permissions to view this project analytics.",
		));
	}

	let cache_key = format!("modifold_project_settings_analytics_{pslug}_{}", range.0);
	if let Some(cached) = get_cache_json(&state.redis, &cache_key).await {
		return Ok(HttpResponse::Ok().json(cached));
	}

	let Some(ref ch) = state.clickhouse else {
		return Err(AppError::internal("ClickHouse is not configured"));
	};

	let esc_slug = pslug.replace('\'', "''");
	let days = range.1;

	let series_sql = |event_type: &str| {
		format!(
			"SELECT toDate(created_at, 'UTC') AS date, \
			 countIf(event_id IS NULL) + uniqExactIf(event_id, event_id IS NOT NULL) AS count \
			 FROM project_events WHERE project_slug = '{esc_slug}' AND event_type = '{event_type}' \
			 AND created_at >= now() - toIntervalDay({days}) GROUP BY date ORDER BY date ASC FORMAT JSON"
		)
	};
	let countries_sql = format!(
		"SELECT lower(country_code) AS country_code, \
		 countIf(event_id IS NULL OR event_type != 'download') + uniqExactIf(event_id, event_id IS NOT NULL AND event_type = 'download') AS count \
		 FROM project_events WHERE project_slug = '{esc_slug}' AND event_type = 'download' \
		 AND created_at >= now() - toIntervalDay({days}) AND country_code IS NOT NULL AND country_code != '' \
		 GROUP BY country_code ORDER BY count DESC, country_code ASC LIMIT 50 FORMAT JSON"
	);

	let dl_sql = series_sql("download");
	let view_sql = series_sql("view");
	let (dl_rows, view_rows, country_rows) = tokio::try_join!(
		ch.query_json(&dl_sql),
		ch.query_json(&view_sql),
		ch.query_json(&countries_sql)
	)
	.map_err(AppError::internal)?;

	let build_series = |rows: Vec<Value>| -> Vec<Value> {
		let mut map = HashMap::new();
		for r in rows {
			if let Some(d) = r.get("date").and_then(|v| v.as_str()) {
				let c = r
					.get("count")
					.and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
					.unwrap_or(0);
				map.insert(d.to_string(), c);
			}
		}
		let today = Utc::now().date_naive();
		(0..days)
			.rev()
			.map(|offset| {
				let d = (today - Duration::days(offset)).format("%Y-%m-%d").to_string();
				let count = map.get(&d).copied().unwrap_or(0);
				json!({ "date": d, "count": count })
			})
			.collect()
	};

	let downloads = build_series(dl_rows);
	let views = build_series(view_rows);
	let countries: Vec<Value> = country_rows
		.into_iter()
		.filter_map(|r| {
			let code = r.get("country_code")?.as_str()?.trim().to_lowercase();
			if code.len() == 2 && code.chars().all(|c| c.is_ascii_lowercase()) {
				let count = r
					.get("count")
					.and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
					.unwrap_or(0);
				Some(json!({ "country_code": code, "count": count }))
			} else {
				None
			}
		})
		.collect();

	let sum_counts = |arr: &[Value]| -> i64 {
		arr.iter()
			.map(|v| v.get("count").and_then(|c| c.as_i64()).unwrap_or(0))
			.sum()
	};

	let resp = json!({
		"slug": pslug,
		"time_range": range.0,
		"downloads": downloads,
		"views": views,
		"countries": countries,
		"totals": {
			"downloads": sum_counts(&downloads),
			"views": sum_counts(&views),
			"countries": sum_counts(&countries),
		}
	});

	set_cache_json(&state.redis, &cache_key, &resp, 60 * 5).await;
	Ok(HttpResponse::Ok().json(resp))
}