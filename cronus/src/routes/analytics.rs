use crate::{
	clients::clickhouse::ClickHouseClient,
	clients::db::{row_opt_str, row_str},
	error::AppError,
	middleware::auth::AuthUser,
	state::AppState,
	utils::analytics_embed::{normalize_embed_theme, render_project_analytics_embed_svg, EmbedPoint},
};
use actix_web::{get, post, web, HttpResponse};
use chrono::{Duration, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

const DEFAULT_ICON: &str = "https://modifold.com/images/no-project-icon.svg";

fn normalize_project_slug(v: &str) -> String {
	v.trim().to_string()
}

fn to_safe_i64(v: Option<&Value>) -> i64 {
	match v {
		Some(Value::Number(n)) => n
			.as_i64()
			.or_else(|| n.as_f64().map(|f| f as i64))
			.unwrap_or(0),
		Some(Value::String(s)) => s.trim().parse::<f64>().map(|f| f as i64).unwrap_or(0),
		_ => 0,
	}
}

fn escape_ch_str(s: &str) -> String {
	s.replace('\\', "\\\\").replace('\'', "\\'")
}

fn ch_slugs_list(slugs: &[String]) -> String {
	slugs
		.iter()
		.map(|s| format!("'{}'", escape_ch_str(s)))
		.collect::<Vec<_>>()
		.join(", ")
}

fn normalize_analytics_date_bounds(from_raw: Option<&str>, to_raw: Option<&str>) -> (String, String) {
	let today = Utc::now().date_naive();
	let mut end_date = to_raw
		.and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
		.unwrap_or(today);
	let mut start_date = from_raw
		.and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
		.unwrap_or_else(|| end_date - Duration::days(29));

	if start_date > end_date {
		std::mem::swap(&mut start_date, &mut end_date);
	}
	let max_end = start_date + Duration::days(365);
	if end_date > max_end {
		end_date = max_end;
	}
	(
		start_date.format("%Y-%m-%d").to_string(),
		end_date.format("%Y-%m-%d").to_string(),
	)
}

fn build_daily_series_between(from: &str, to: &str) -> Vec<String> {
	let Ok(mut cur) = NaiveDate::parse_from_str(from, "%Y-%m-%d") else {
		return Vec::new();
	};
	let Ok(end) = NaiveDate::parse_from_str(to, "%Y-%m-%d") else {
		return Vec::new();
	};
	let mut out = Vec::new();
	while cur <= end {
		out.push(cur.format("%Y-%m-%d").to_string());
		cur += Duration::days(1);
	}
	out
}

fn to_iso_datetime_or_null(raw: Option<&Value>) -> Option<String> {
	let v = raw?;
	if let Some(n) = v.as_i64() {
		return chrono::DateTime::<Utc>::from_timestamp(n, 0).map(|d| d.to_rfc3339());
	}
	let s = v.as_str()?.trim();
	if s.is_empty() {
		return None;
	}
	let norm = if s.contains('T') {
		s.to_string()
	} else {
		format!("{}Z", s.replace(' ', "T"))
	};
	chrono::DateTime::parse_from_rfc3339(&norm)
		.ok()
		.map(|d| d.with_timezone(&Utc).to_rfc3339())
}

async fn get_event_series_for_slugs(
	ch: &ClickHouseClient,
	slugs: &[String],
	event_type: &str,
	from: &str,
	to: &str,
	split_by_project: bool,
) -> anyhow::Result<(Vec<Value>, HashMap<String, Vec<Value>>)> {
	let days = build_daily_series_between(from, to);
	if slugs.is_empty() {
		let empty: Vec<Value> = days.iter().map(|d| json!({ "date": d, "count": 0 })).collect();
		return Ok((empty, HashMap::new()));
	}

	let slugs_sql = ch_slugs_list(slugs);
	let esc_ev = escape_ch_str(event_type);
	let esc_from = escape_ch_str(from);
	let esc_to = escape_ch_str(to);
	let split_sel = if split_by_project { "project_slug," } else { "" };
	let split_ord = if split_by_project {
		"project_slug ASC,"
	} else {
		""
	};

	let sql = format!(
		"SELECT {split_sel} toDate(created_at, 'UTC') AS date, \
		 countIf(event_id IS NULL OR event_type != 'download') + uniqExactIf(event_id, event_id IS NOT NULL AND event_type = 'download') AS count \
		 FROM project_events \
		 WHERE project_slug IN [{slugs_sql}] AND event_type = '{esc_ev}' \
		 AND created_at >= toDateTime(toDate('{esc_from}'), 'UTC') \
		 AND created_at < toDateTime(addDays(toDate('{esc_to}'), 1), 'UTC') \
		 GROUP BY {split_sel} date ORDER BY {split_ord} date ASC FORMAT JSON"
	);
	let rows = ch.query_json(&sql).await?;

	if !split_by_project {
		let mut by_date: HashMap<String, i64> = HashMap::new();
		for r in rows {
			if let Some(d) = r.get("date").and_then(|v| v.as_str()) {
				by_date.insert(d.to_string(), to_safe_i64(r.get("count")));
			}
		}
		let series = days
			.iter()
			.map(|d| json!({ "date": d, "count": by_date.get(d).copied().unwrap_or(0) }))
			.collect();
		return Ok((series, HashMap::new()));
	}

	let mut by_proj: HashMap<String, HashMap<String, i64>> = HashMap::new();
	for s in slugs {
		by_proj.insert(s.clone(), HashMap::new());
	}
	for r in rows {
		let pslug = r.get("project_slug").and_then(|v| v.as_str()).unwrap_or("");
		let d = r.get("date").and_then(|v| v.as_str()).unwrap_or("");
		if let Some(m) = by_proj.get_mut(pslug) {
			m.insert(d.to_string(), to_safe_i64(r.get("count")));
		}
	}
	let mut split_map = HashMap::new();
	for s in slugs {
		let m = by_proj.get(s);
		let series = days
			.iter()
			.map(|d| json!({ "date": d, "count": m.and_then(|x| x.get(d)).copied().unwrap_or(0) }))
			.collect();
		split_map.insert(s.clone(), series);
	}
	Ok((Vec::new(), split_map))
}

async fn get_download_countries_for_slugs(
	ch: &ClickHouseClient,
	slugs: &[String],
	from: &str,
	to: &str,
) -> anyhow::Result<Vec<Value>> {
	if slugs.is_empty() {
		return Ok(Vec::new());
	}
	let slugs_sql = ch_slugs_list(slugs);
	let esc_from = escape_ch_str(from);
	let esc_to = escape_ch_str(to);
	let sql = format!(
		"SELECT lower(country_code) AS country_code, \
		 countIf(event_id IS NULL) + uniqExactIf(event_id, event_id IS NOT NULL) AS count \
		 FROM project_events \
		 WHERE project_slug IN [{slugs_sql}] AND event_type = 'download' \
		 AND created_at >= toDateTime(toDate('{esc_from}'), 'UTC') \
		 AND created_at < toDateTime(addDays(toDate('{esc_to}'), 1), 'UTC') \
		 AND country_code IS NOT NULL AND country_code != '' \
		 GROUP BY country_code ORDER BY count DESC, country_code ASC LIMIT 50 FORMAT JSON"
	);
	let rows = ch.query_json(&sql).await?;
	Ok(rows
		.into_iter()
		.filter_map(|r| {
			let cc = r
				.get("country_code")
				.and_then(|v| v.as_str())
				.unwrap_or("")
				.to_lowercase();
			if cc.len() == 2 && cc.chars().all(|c| c.is_ascii_lowercase()) {
				Some(json!({ "country_code": cc, "count": to_safe_i64(r.get("count")) }))
			} else {
				None
			}
		})
		.collect())
}

async fn get_online_now_for_slugs(
	ch: &ClickHouseClient,
	slugs: &[String],
) -> anyhow::Result<(i64, i64)> {
	if slugs.is_empty() {
		return Ok((0, 0));
	}
	let slugs_sql = ch_slugs_list(slugs);
	let sql = format!(
		"SELECT COALESCE(SUM(latest_players), 0) AS playersOnlineNow, COUNT() AS activeServersNow \
		 FROM ( \
			SELECT server_uuid, argMax(players_online, event_at) AS latest_players \
			FROM mod_server_updates \
			WHERE project_slug IN [{slugs_sql}] \
			AND event_at >= toUInt32(toUnixTimestamp(now()) - 90) AND event_at <= now() \
			GROUP BY server_uuid \
		 ) FORMAT JSON"
	);
	let rows = ch.query_json(&sql).await?;
	let first = rows.first();
	Ok((
		to_safe_i64(first.and_then(|r| r.get("playersOnlineNow"))).max(0),
		to_safe_i64(first.and_then(|r| r.get("activeServersNow"))).max(0),
	))
}

async fn get_online_series_for_slugs(
	ch: &ClickHouseClient,
	slugs: &[String],
	from: &str,
	to: &str,
) -> anyhow::Result<Vec<Value>> {
	if slugs.is_empty() {
		return Ok(Vec::new());
	}
	let slugs_sql = ch_slugs_list(slugs);
	let esc_from = escape_ch_str(from);
	let esc_to = escape_ch_str(to);
	let sql = format!(
		"WITH per_hour_server AS ( \
			SELECT toStartOfHour(toDateTime(event_at, 'UTC')) AS hour_at, server_uuid, \
			argMax(players_online, event_at) AS players_online \
			FROM mod_server_updates \
			WHERE project_slug IN [{slugs_sql}] \
			AND event_at >= toUnixTimestamp(toDateTime(toDate('{esc_from}'), 'UTC')) \
			AND event_at < toUnixTimestamp(toDateTime(addDays(toDate('{esc_to}'), 1), 'UTC')) \
			AND event_at <= now() \
			GROUP BY hour_at, server_uuid \
		 ) \
		 SELECT hour_at AS day, SUM(players_online) AS players, COUNT() AS servers \
		 FROM per_hour_server GROUP BY day ORDER BY day ASC FORMAT JSON"
	);
	let rows = ch.query_json(&sql).await?;
	Ok(rows
		.into_iter()
		.filter_map(|r| {
			let d = r
				.get("day")
				.and_then(|v| v.as_str())
				.map(|s| s.replace(' ', "T").chars().take(19).collect::<String>())
				.filter(|s| !s.is_empty())?;
			Some(json!({
				"date": d,
				"players": to_safe_i64(r.get("players")).max(0),
				"servers": to_safe_i64(r.get("servers")).max(0),
			}))
		})
		.collect())
}

async fn get_project_online_now(ch: &ClickHouseClient, slug: &str) -> anyhow::Result<(i64, i64)> {
	get_online_now_for_slugs(ch, &[slug.to_string()]).await
}

async fn get_project_online_series(
	ch: &ClickHouseClient,
	slug: &str,
	days: i64,
) -> anyhow::Result<Vec<Value>> {
	let esc_slug = escape_ch_str(slug);
	let sql = format!(
		"WITH per_hour_server AS ( \
			SELECT toStartOfHour(toDateTime(event_at, 'UTC')) AS hour_at, server_uuid, \
			argMax(players_online, event_at) AS players_online \
			FROM mod_server_updates \
			WHERE project_slug = '{esc_slug}' \
			AND event_at >= toUInt32(toUnixTimestamp(now()) - ({days} * 86400)) \
			AND event_at <= now() \
			GROUP BY hour_at, server_uuid \
		 ) \
		 SELECT hour_at AS day, SUM(players_online) AS players, COUNT() AS servers \
		 FROM per_hour_server GROUP BY day ORDER BY day ASC FORMAT JSON"
	);
	let rows = ch.query_json(&sql).await?;
	Ok(rows
		.into_iter()
		.filter_map(|r| {
			let day = to_iso_datetime_or_null(r.get("day"))?;
			Some(json!({
				"day": day,
				"players": to_safe_i64(r.get("players")).max(0),
				"servers": to_safe_i64(r.get("servers")).max(0),
			}))
		})
		.collect())
}

#[derive(Deserialize)]
pub struct UserAnalyticsDashboardQuery {
	pub from: Option<String>,
	pub to: Option<String>,
	pub project_ids: Option<String>,
}

#[get("/user")]
pub async fn get_user_analytics(
	query: web::Query<UserAnalyticsDashboardQuery>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (from, to) = normalize_analytics_date_bounds(query.from.as_deref(), query.to.as_deref());
	let requested_ids: HashSet<String> = query
		.project_ids
		.as_deref()
		.unwrap_or("")
		.split(',')
		.map(str::trim)
		.filter(|s| !s.is_empty())
		.map(str::to_string)
		.collect();

	let proj_rows = sqlx::query(
		"SELECT id, slug, title, color, icon_url, project_type \
		 FROM projects WHERE user_id = ? AND status = 'approved' ORDER BY title ASC, id ASC",
	)
	.bind(auth.0.id)
	.fetch_all(&state.db)
	.await?;

	struct ProjMeta {
		id: String,
		slug: String,
		title: String,
		color: Option<i64>,
		icon_url: Option<String>,
		project_type: Option<String>,
	}

	let all_projects: Vec<ProjMeta> = proj_rows
		.iter()
		.map(|r| ProjMeta {
			id: row_str(r, "id"),
			slug: row_str(r, "slug"),
			title: row_str(r, "title"),
			color: sqlx::Row::try_get::<Option<i64>, _>(r, "color").ok().flatten(),
			icon_url: row_opt_str(r, "icon_url"),
			project_type: row_opt_str(r, "project_type"),
		})
		.collect();

	let selected: Vec<&ProjMeta> = if requested_ids.is_empty() {
		all_projects.iter().collect()
	} else {
		all_projects
			.iter()
			.filter(|p| requested_ids.contains(&p.id))
			.collect()
	};
	let selected_slugs: Vec<String> = selected.iter().map(|p| p.slug.clone()).collect();
	let should_split = selected.len() > 1;

	let empty_series: Vec<Value> = build_daily_series_between(&from, &to)
		.into_iter()
		.map(|d| json!({ "date": d, "count": 0 }))
		.collect();

	let mut downloads = empty_series.clone();
	let mut views = empty_series;
	let mut countries: Vec<Value> = Vec::new();
	let mut downloads_by_project: HashMap<String, Vec<Value>> = HashMap::new();
	let mut views_by_project: HashMap<String, Vec<Value>> = HashMap::new();
	let mut online_now = (0i64, 0i64);
	let mut online_series: Vec<Value> = Vec::new();

	if !selected_slugs.is_empty() {
		if let Some(ref ch) = state.clickhouse {
			if let Ok((dl, _)) =
				get_event_series_for_slugs(ch, &selected_slugs, "download", &from, &to, false).await
			{
				downloads = dl;
			}
			if let Ok((vw, _)) =
				get_event_series_for_slugs(ch, &selected_slugs, "view", &from, &to, false).await
			{
				views = vw;
			}
			if let Ok(c) = get_download_countries_for_slugs(ch, &selected_slugs, &from, &to).await {
				countries = c;
			}
			if let Ok(on) = get_online_now_for_slugs(ch, &selected_slugs).await {
				online_now = on;
			}
			if let Ok(os) = get_online_series_for_slugs(ch, &selected_slugs, &from, &to).await {
				online_series = os;
			}
			if should_split {
				if let Ok((_, map)) =
					get_event_series_for_slugs(ch, &selected_slugs, "download", &from, &to, true)
						.await
				{
					downloads_by_project = map;
				}
				if let Ok((_, map)) =
					get_event_series_for_slugs(ch, &selected_slugs, "view", &from, &to, true).await
				{
					views_by_project = map;
				}
			}
		}
	}

	let map_proj = |p: &ProjMeta| -> Value {
		json!({
			"id": p.id,
			"slug": p.slug,
			"title": p.title,
			"color": p.color,
			"icon_url": p.icon_url.as_deref().filter(|s| !s.is_empty()).unwrap_or(DEFAULT_ICON),
			"project_type": p.project_type,
		})
	};

	let total_dl: i64 = downloads
		.iter()
		.map(|p| p.get("count").and_then(|v| v.as_i64()).unwrap_or(0))
		.sum();
	let total_vw: i64 = views
		.iter()
		.map(|p| p.get("count").and_then(|v| v.as_i64()).unwrap_or(0))
		.sum();
	let total_cc: i64 = countries
		.iter()
		.map(|c| c.get("count").and_then(|v| v.as_i64()).unwrap_or(0))
		.sum();

	Ok(HttpResponse::Ok().json(json!({
		"from": from,
		"to": to,
		"project_ids": selected.iter().map(|p| p.id.clone()).collect::<Vec<_>>(),
		"projects": all_projects.iter().map(map_proj).collect::<Vec<_>>(),
		"selectedProjects": selected.iter().map(|p| map_proj(*p)).collect::<Vec<_>>(),
		"downloads": downloads,
		"views": views,
		"downloadsByProject": downloads_by_project,
		"viewsByProject": views_by_project,
		"countries": countries,
		"onlineSummary": {
			"playersOnlineNow": online_now.0,
			"activeServersNow": online_now.1,
		},
		"onlineSeries": online_series,
		"totals": {
			"downloads": total_dl,
			"views": total_vw,
			"countries": total_cc,
		}
	})))
}

#[post("/{projectSlug}/server/add-plugin")]
pub async fn add_plugin(
	path: web::Path<String>,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> HttpResponse {
	let project_slug = normalize_project_slug(&path.into_inner());
	if project_slug.is_empty() {
		return HttpResponse::BadRequest().json(json!({ "error": "bad_project_slug" }));
	}
	let Some(server_uuid) = body.get("server_uuid").and_then(|v| v.as_str()) else {
		return HttpResponse::BadRequest().json(json!({ "error": "bad_server_uuid" }));
	};
	if server_uuid.is_empty() {
		return HttpResponse::BadRequest().json(json!({ "error": "bad_server_uuid" }));
	}
	let Some(ref ch) = state.clickhouse else {
		return HttpResponse::ServiceUnavailable().json(json!({ "error": "analytics_unavailable" }));
	};

	let plugin_version = body
		.get("plugin_version")
		.and_then(|v| v.as_str())
		.map(str::trim)
		.map(str::to_string);

	let row = json!({
		"project_slug": project_slug,
		"server_uuid": server_uuid,
		"plugin_version": plugin_version,
		"event_at": Utc::now().timestamp(),
	});
	if let Err(err) = ch.insert_json_each_row("mod_plugin_installs", &[row]).await {
		tracing::error!(error = %err, "ClickHouse insert failed");
		return HttpResponse::InternalServerError().json(json!({ "error": "internal_error" }));
	}
	HttpResponse::Ok().json(json!({ "ok": true }))
}

#[post("/{projectSlug}/server/update-server")]
pub async fn update_server(
	path: web::Path<String>,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> HttpResponse {
	let project_slug = normalize_project_slug(&path.into_inner());
	if project_slug.is_empty() {
		return HttpResponse::BadRequest().json(json!({ "error": "bad_project_slug" }));
	}
	let Some(server_uuid) = body.get("server_uuid").and_then(|v| v.as_str()) else {
		return HttpResponse::BadRequest().json(json!({ "error": "bad_server_uuid" }));
	};
	if server_uuid.is_empty() {
		return HttpResponse::BadRequest().json(json!({ "error": "bad_server_uuid" }));
	}
	let Some(ref ch) = state.clickhouse else {
		return HttpResponse::ServiceUnavailable().json(json!({ "error": "analytics_unavailable" }));
	};

	let players = to_safe_i64(body.get("players_online")).max(0);
	let cores = to_safe_i64(body.get("cores")).max(0);
	let row = json!({
		"project_slug": project_slug,
		"server_uuid": server_uuid,
		"players_online": players,
		"os_name": body.get("os_name").and_then(|v| v.as_str()),
		"os_version": body.get("os_version").and_then(|v| v.as_str()),
		"java_version": body.get("java_version").and_then(|v| v.as_str()),
		"cores": cores,
		"event_at": Utc::now().timestamp(),
	});
	if let Err(err) = ch.insert_json_each_row("mod_server_updates", &[row]).await {
		tracing::error!(error = %err, "ClickHouse insert failed");
		return HttpResponse::InternalServerError().json(json!({ "error": "internal_error" }));
	}
	HttpResponse::Ok().json(json!({ "ok": true }))
}

#[get("/{projectSlug}/online-now")]
pub async fn get_online_now(
	path: web::Path<String>,
	state: web::Data<AppState>,
) -> HttpResponse {
	let project_slug = normalize_project_slug(&path.into_inner());
	if project_slug.is_empty() {
		return HttpResponse::BadRequest().json(json!({ "error": "bad_project_slug" }));
	}
	let Some(ref ch) = state.clickhouse else {
		return HttpResponse::ServiceUnavailable().json(json!({ "error": "analytics_unavailable" }));
	};

	match get_project_online_now(ch, &project_slug).await {
		Ok((players, servers)) => HttpResponse::Ok().json(json!({
			"projectSlug": project_slug,
			"onlineNow": players,
			"playersOnlineNow": players,
			"activeServersNow": servers,
		})),
		Err(err) => {
			tracing::error!(error = %err, "ClickHouse query failed");
			HttpResponse::InternalServerError().json(json!({ "error": "internal_error" }))
		}
	}
}

#[derive(Deserialize)]
pub struct EmbedQuery {
	pub theme: Option<String>,
}

#[get("/{projectSlug}/embed")]
pub async fn get_analytics_embed(
	path: web::Path<String>,
	query: web::Query<EmbedQuery>,
	state: web::Data<AppState>,
) -> HttpResponse {
	let project_slug = normalize_project_slug(&path.into_inner());
	if project_slug.is_empty() {
		return HttpResponse::BadRequest().json(json!({ "error": "bad_project_slug" }));
	}
	let Some(ref ch) = state.clickhouse else {
		return HttpResponse::ServiceUnavailable().json(json!({ "error": "analytics_unavailable" }));
	};
	let theme = normalize_embed_theme(query.theme.as_deref());

	let title_row = match sqlx::query("SELECT title FROM projects WHERE slug = ? LIMIT 1")
		.bind(&project_slug)
		.fetch_optional(&state.db)
		.await
	{
		Ok(Some(r)) => row_opt_str(&r, "title").unwrap_or_else(|| project_slug.clone()),
		Ok(None) => return HttpResponse::NotFound().json(json!({ "error": "project_not_found" })),
		Err(err) => {
			tracing::error!(error = %err, "DB error in analytics embed");
			return HttpResponse::InternalServerError().json(json!({ "error": "internal_error" }));
		}
	};

	let Ok((online_res, series_res)) = tokio::try_join!(
		get_project_online_now(ch, &project_slug),
		get_project_online_series(ch, &project_slug, 30)
	) else {
		return HttpResponse::InternalServerError().json(json!({ "error": "internal_error" }));
	};

	let points: Vec<EmbedPoint> = series_res
		.into_iter()
		.filter_map(|v| {
			Some(EmbedPoint {
				day: v.get("day")?.as_str()?.to_string(),
				players: v.get("players")?.as_i64().unwrap_or(0) as f64,
				servers: v.get("servers")?.as_i64().unwrap_or(0) as f64,
			})
		})
		.collect();

	let svg = render_project_analytics_embed_svg(
		&title_row,
		theme,
		&points,
		online_res.0,
		online_res.1,
	);

	HttpResponse::Ok()
		.insert_header(("Content-Type", "image/svg+xml; charset=utf-8"))
		.insert_header(("Cache-Control", "public, max-age=300, stale-while-revalidate=300"))
		.body(svg)
}

#[derive(Deserialize)]
pub struct DailyJoinsQuery {
	pub days: Option<String>,
}

#[get("/{projectSlug}/chart/daily-joins")]
pub async fn get_daily_joins_chart(
	path: web::Path<String>,
	query: web::Query<DailyJoinsQuery>,
	state: web::Data<AppState>,
) -> HttpResponse {
	let project_slug = normalize_project_slug(&path.into_inner());
	if project_slug.is_empty() {
		return HttpResponse::BadRequest().json(json!({ "error": "bad_project_slug" }));
	}
	let Some(ref ch) = state.clickhouse else {
		return HttpResponse::ServiceUnavailable().json(json!({ "error": "analytics_unavailable" }));
	};
	let days = query
		.days
		.as_deref()
		.and_then(|s| s.trim().parse::<i64>().ok())
		.map(|n| n.clamp(1, 90))
		.unwrap_or(7);

	match get_project_online_series(ch, &project_slug, days).await {
		Ok(pts) => {
			let points: Vec<Value> = pts
				.into_iter()
				.map(|mut p| {
					let players = p.get("players").cloned().unwrap_or(json!(0));
					if let Some(obj) = p.as_object_mut() {
						obj.insert("joins".to_string(), players);
					}
					p
				})
				.collect();
			HttpResponse::Ok().json(json!({
				"projectSlug": project_slug,
				"days": days,
				"points": points,
			}))
		}
		Err(err) => {
			tracing::error!(error = %err, "ClickHouse query failed");
			HttpResponse::InternalServerError().json(json!({ "error": "internal_error" }))
		}
	}
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(get_user_analytics)
		.service(add_plugin)
		.service(update_server)
		.service(get_online_now)
		.service(get_analytics_embed)
		.service(get_daily_joins_chart);
}