use crate::{
	clients::clickhouse::ClickHouseClient,
	clients::db::{row_i64, row_opt_str, row_str},
	error::AppError,
	middleware::{auth::AuthUser, project_access::require_moderator},
	state::AppState,
	utils::{
		moderation_analytics_dates::{day_series, get_analytics_period},
		pagination::normalize_enum,
	},
};
use actix_web::{get, web, HttpRequest, HttpResponse};
use chrono::{Duration, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

fn to_safe_i64(v: Option<&Value>) -> i64 {
	match v {
		Some(Value::Number(n)) => n
			.as_i64()
			.or_else(|| n.as_f64().map(|f| f as i64))
			.unwrap_or(0),
		Some(Value::String(s)) => s.trim().parse::<f64>().map(|f| f as i64).unwrap_or(0),
		_ => 0,
	}
	.max(0)
}

fn escape_ch_str(s: &str) -> String {
	s.replace('\\', "\\\\").replace('\'', "\\'")
}

fn shift_day(ymd: &str, delta_days: i64) -> String {
	NaiveDate::parse_from_str(ymd, "%Y-%m-%d")
		.map(|d| (d + Duration::days(delta_days)).format("%Y-%m-%d").to_string())
		.unwrap_or_else(|_| ymd.to_string())
}

fn to_iso_utc(raw: Option<String>) -> Option<String> {
	let s = raw?;
	if s.is_empty() {
		return None;
	}
	let norm = if s.contains('T') {
		if s.ends_with('Z') {
			s
		} else {
			format!("{s}Z")
		}
	} else {
		format!("{}Z", s.replace(' ', "T"))
	};
	Some(norm)
}

#[derive(Deserialize)]
pub struct ProjectReportQuery {
	pub from: Option<String>,
	pub to: Option<String>,
	pub time_range: Option<String>,
}

#[get("/projects/{project}/report")]
pub async fn get_project_analytics_report(
	path: web::Path<String>,
	query: web::Query<ProjectReportQuery>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	require_moderator(&state, auth.0.id).await?;
	let proj_param = path.into_inner();

	let (from, to, prev_from, prev_to, _days) = if query.from.is_some() || query.to.is_some() {
		get_analytics_period(query.from.as_deref(), query.to.as_deref())?
	} else {
		let days = match query.time_range.as_deref() {
			Some("7d") => 7,
			Some("90d") => 90,
			Some("1y") => 365,
			_ => 30,
		};
		let today = Utc::now().date_naive();
		let from_d = today - Duration::days(days - 1);
		get_analytics_period(
			Some(&from_d.format("%Y-%m-%d").to_string()),
			Some(&today.format("%Y-%m-%d").to_string()),
		)?
	};

	let proj_row = sqlx::query(
		"SELECT p.id, p.slug, p.title, p.icon_url, p.project_type, p.status, p.visibility, \
		 p.is_archived, DATE_FORMAT(p.created_at, '%Y-%m-%dT%H:%i:%sZ') AS created_at, \
		 DATE_FORMAT(p.updated_at, '%Y-%m-%dT%H:%i:%sZ') AS updated_at, \
		 u.username AS owner_name, u.slug AS owner_slug \
		 FROM projects p LEFT JOIN users u ON u.id = p.user_id \
		 WHERE BINARY p.id = BINARY ? OR p.slug = ? \
		 ORDER BY (BINARY p.id = BINARY ?) DESC LIMIT 1",
	)
	.bind(&proj_param)
	.bind(&proj_param)
	.bind(&proj_param)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("project_not_found"))?;

	let pid = row_str(&proj_row, "id");
	let pslug = row_str(&proj_row, "slug");

	let version_rows = sqlx::query(
		"SELECT id, version_number, DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%sZ') AS created_at \
		 FROM project_versions WHERE project_id = ? AND moderation_status = 'approved' \
		 ORDER BY created_at DESC, id DESC",
	)
	.bind(&pid)
	.fetch_all(&state.db)
	.await?;

	let esc_slug = escape_ch_str(&pslug);
	let start_dt = format!("{prev_from} 00:00:00");
	let from_dt = format!("{from} 00:00:00");
	let end_dt = format!("{} 00:00:00", shift_day(&to, 1));
	let count_expr = "countIf(event_id IS NULL OR event_type != 'download') + uniqExactIf(event_id, event_id IS NOT NULL AND event_type = 'download')";

	let (events_res, breakdown_res, coverage_res) = if let Some(ref ch) = state.clickhouse {
		let q1 = format!(
			"SELECT toDate(created_at, 'UTC') AS date, event_type, {count_expr} AS count \
			 FROM project_events WHERE project_slug = '{esc_slug}' \
			 AND created_at >= toDateTime('{start_dt}', 'UTC') AND created_at < toDateTime('{end_dt}', 'UTC') \
			 AND event_type IN ('view', 'download') GROUP BY date, event_type ORDER BY date FORMAT JSON"
		);
		let q2 = format!(
			"SELECT if(match(lower(ifNull(country_code, '')), '^[a-z]{{2}}$') \
			 AND lower(ifNull(country_code, '')) NOT IN ('xx', 'zz'), lower(ifNull(country_code, '')), '') AS country, \
			 ifNull(version_id, '') AS version_id, {count_expr} AS count \
			 FROM project_events WHERE project_slug = '{esc_slug}' AND event_type = 'download' \
			 AND created_at >= toDateTime('{from_dt}', 'UTC') AND created_at < toDateTime('{end_dt}', 'UTC') \
			 GROUP BY country, version_id FORMAT JSON"
		);
		let q3 = "SELECT event_type, toDate(min(created_at), 'UTC') AS first_day FROM project_events \
			 WHERE event_type IN ('view', 'download') GROUP BY event_type FORMAT JSON";
		tokio::join!(ch.query_json(&q1), ch.query_json(&q2), ch.query_json(q3))
	} else {
		(
			Err(anyhow::anyhow!("analytics_unavailable")),
			Err(anyhow::anyhow!("analytics_unavailable")),
			Err(anyhow::anyhow!("analytics_unavailable")),
		)
	};

	let available = events_res.is_ok() && coverage_res.is_ok();
	let breakdown_available = breakdown_res.is_ok();

	let mut coverage_dl: Option<String> = None;
	let mut coverage_vw: Option<String> = None;
	if let Ok(cov_rows) = coverage_res {
		for r in cov_rows {
			let et = r.get("event_type").and_then(|v| v.as_str()).unwrap_or("");
			let fd = r
				.get("first_day")
				.and_then(|v| v.as_str())
				.map(str::to_string);
			if et == "download" {
				coverage_dl = fd;
			} else if et == "view" {
				coverage_vw = fd;
			}
		}
	}

	let mut counts_map: HashMap<String, i64> = HashMap::new();
	if let Ok(ev_rows) = events_res {
		for r in ev_rows {
			let d = r.get("date").and_then(|v| v.as_str()).unwrap_or("");
			let et = r.get("event_type").and_then(|v| v.as_str()).unwrap_or("");
			counts_map.insert(format!("{d}:{et}"), to_safe_i64(r.get("count")));
		}
	}

	let make_series = |f: &str, t: &str| -> Vec<Value> {
		day_series(f, t)
			.into_iter()
			.map(|day| {
				let dl = coverage_dl
					.as_ref()
					.filter(|c| day.as_str() >= c.as_str())
					.map(|_| counts_map.get(&format!("{day}:download")).copied().unwrap_or(0));
				let vw = coverage_vw
					.as_ref()
					.filter(|c| day.as_str() >= c.as_str())
					.map(|_| counts_map.get(&format!("{day}:view")).copied().unwrap_or(0));
				json!({ "date": day, "download": dl, "view": vw })
			})
			.collect()
	};

	let series = if available {
		make_series(&from, &to)
	} else {
		Vec::new()
	};
	let previous_series = if available {
		make_series(&prev_from, &prev_to)
	} else {
		Vec::new()
	};

	let mut countries_map: HashMap<String, i64> = HashMap::new();
	let mut version_counts: HashMap<String, i64> = HashMap::new();
	if let Ok(bd_rows) = breakdown_res {
		for r in bd_rows {
			let country = r
				.get("country")
				.and_then(|v| v.as_str())
				.unwrap_or("")
				.to_string();
			let vid = r
				.get("version_id")
				.and_then(|v| v.as_str())
				.unwrap_or("")
				.to_string();
			let cnt = to_safe_i64(r.get("count"));
			*countries_map.entry(country).or_insert(0) += cnt;
			*version_counts.entry(vid).or_insert(0) += cnt;
		}
	}

	let sum_metric = |key: &str| -> Option<i64> {
		if series
			.iter()
			.any(|p| p.get(key).map(|v| !v.is_null()).unwrap_or(false))
		{
			Some(
				series
					.iter()
					.map(|p| p.get(key).and_then(|v| v.as_i64()).unwrap_or(0))
					.sum(),
			)
		} else {
			None
		}
	};

	let dl_covered = breakdown_available
		&& coverage_dl
			.as_ref()
			.map(|c| c.as_str() <= to.as_str())
			.unwrap_or(false);

	let versions: Vec<Value> = version_rows
		.iter()
		.map(|r| {
			let vid = row_str(r, "id");
			let dls = if dl_covered {
				Some(version_counts.get(&vid).copied().unwrap_or(0))
			} else {
				None
			};
			json!({
				"id": vid,
				"version_number": row_opt_str(r, "version_number"),
				"uploaded_at": row_opt_str(r, "created_at"),
				"downloads": dls,
			})
		})
		.collect();

	let new_versions = versions
		.iter()
		.filter(|v| {
			let d = v
				.get("uploaded_at")
				.and_then(|x| x.as_str())
				.unwrap_or("")
				.get(..10)
				.unwrap_or("");
			d >= from.as_str() && d <= to.as_str()
		})
		.count();

	let mut countries: Vec<Value> = countries_map
		.into_iter()
		.map(|(cc, count)| json!({ "country_code": cc, "count": count }))
		.collect();
	countries.sort_by(|a, b| {
		let ca = a.get("count").and_then(|v| v.as_i64()).unwrap_or(0);
		let cb = b.get("count").and_then(|v| v.as_i64()).unwrap_or(0);
		cb.cmp(&ca)
	});

	Ok(HttpResponse::Ok()
		.insert_header(("Cache-Control", "private, no-store"))
		.json(json!({
			"project": {
				"id": pid,
				"slug": pslug,
				"title": row_str(&proj_row, "title"),
				"icon_url": row_opt_str(&proj_row, "icon_url"),
				"project_type": row_opt_str(&proj_row, "project_type"),
				"status": row_str(&proj_row, "status"),
				"visibility": row_str(&proj_row, "visibility"),
				"is_archived": row_i64(&proj_row, "is_archived"),
				"created_at": row_opt_str(&proj_row, "created_at"),
				"updated_at": row_opt_str(&proj_row, "updated_at"),
				"owner_name": row_opt_str(&proj_row, "owner_name"),
				"owner_slug": row_opt_str(&proj_row, "owner_slug"),
			},
			"available": available,
			"breakdownAvailable": breakdown_available,
			"series": series,
			"previousSeries": previous_series,
			"totals": {
				"view": sum_metric("view"),
				"download": sum_metric("download"),
			},
			"newVersions": new_versions,
			"versions": versions,
			"countries": countries,
		})))
}

pub fn configure_project_analytics(cfg: &mut web::ServiceConfig) {
	cfg.service(get_project_analytics_report);
}

#[derive(Deserialize)]
pub struct GlobalAnalyticsQuery {
	pub time_range: Option<String>,
}

async fn get_global_online_now(ch: &ClickHouseClient) -> anyhow::Result<(i64, i64)> {
	let sql = "SELECT COALESCE(SUM(latest_players), 0) AS playersOnlineNow, COUNT() AS activeServersNow \
		FROM (SELECT project_slug, server_uuid, argMax(players_online, event_at) AS latest_players \
		FROM mod_server_updates \
		WHERE event_at >= toUInt32(toUnixTimestamp(now()) - 90) AND event_at <= now() \
		GROUP BY project_slug, server_uuid) FORMAT JSON";
	let rows = ch.query_json(sql).await?;
	let first = rows.first();
	Ok((
		to_safe_i64(first.and_then(|r| r.get("playersOnlineNow"))),
		to_safe_i64(first.and_then(|r| r.get("activeServersNow"))),
	))
}

async fn get_global_online_series(ch: &ClickHouseClient, days: i64) -> anyhow::Result<Vec<Value>> {
	let sql = format!(
		"WITH per_hour_server AS ( \
			SELECT toStartOfHour(toDateTime(event_at)) AS hour_at, project_slug, server_uuid, \
			argMax(players_online, event_at) AS players_online \
			FROM mod_server_updates \
			WHERE event_at >= toUInt32(toUnixTimestamp(now()) - ({days} * 86400)) AND event_at <= now() \
			GROUP BY hour_at, project_slug, server_uuid \
		 ) \
		 SELECT hour_at AS day, SUM(players_online) AS players, COUNT() AS servers \
		 FROM per_hour_server GROUP BY day ORDER BY day ASC FORMAT JSON"
	);
	let rows = ch.query_json(&sql).await?;
	Ok(rows
		.into_iter()
		.filter_map(|r| {
			let d = to_iso_utc(r.get("day").and_then(|v| v.as_str()).map(str::to_string))?;
			Some(json!({
				"day": d,
				"players": to_safe_i64(r.get("players")),
				"servers": to_safe_i64(r.get("servers")),
			}))
		})
		.collect())
}

async fn send_moderation_analytics(
	state: &AppState,
	time_range_raw: Option<&str>,
	beszel_report: bool,
) -> Result<HttpResponse, AppError> {
	let fallback = if beszel_report { "7d" } else { "30d" };
	let time_range = normalize_enum(
		time_range_raw,
		&["7d", "30d", "90d", "1y"],
		fallback,
		"time_range",
		true,
	)?;
	let days: i64 = match time_range.as_str() {
		"7d" => 7,
		"90d" => 90,
		"1y" => 365,
		_ => 30,
	};

	let today = Utc::now().date_naive();
	let end_date = today + Duration::days(1);
	let start_date = end_date - Duration::days(days);
	let prev_start_date = start_date - Duration::days(days);

	let from = start_date.format("%Y-%m-%d").to_string();
	let prev_from = prev_start_date.format("%Y-%m-%d").to_string();
	let to_exclusive = end_date.format("%Y-%m-%d").to_string();

	let build_activity = |rows: &[sqlx::mysql::MySqlRow]| -> (i64, i64, Vec<Value>) {
		let mut map = HashMap::new();
		for r in rows {
			let d = row_str(r, "date");
			map.insert(d, row_i64(r, "count"));
		}
		build_activity_from_map(&map, prev_start_date, start_date, end_date)
	};

	let (approved_rows, pending_rows, user_reg_rows, version_rows) = tokio::try_join!(
		sqlx::query(
			"SELECT DATE_FORMAT(created_at, '%Y-%m-%d') AS date, COUNT(*) AS count \
			 FROM projects WHERE created_at >= ? AND created_at < ? AND status = 'approved' \
			 GROUP BY DATE_FORMAT(created_at, '%Y-%m-%d') ORDER BY date",
		)
		.bind(&prev_from)
		.bind(&to_exclusive)
		.fetch_all(&state.db),
		sqlx::query(
			"SELECT DATE_FORMAT(created_at, '%Y-%m-%d') AS date, COUNT(*) AS count \
			 FROM projects WHERE created_at >= ? AND created_at < ? AND status IN ('queued', 'pending') \
			 GROUP BY DATE_FORMAT(created_at, '%Y-%m-%d') ORDER BY date",
		)
		.bind(&from)
		.bind(&to_exclusive)
		.fetch_all(&state.db),
		sqlx::query(
			"SELECT DATE_FORMAT(FROM_UNIXTIME(created_at / 1000), '%Y-%m-%d') AS date, COUNT(*) AS count \
			 FROM users WHERE created_at >= ? AND created_at < ? \
			 GROUP BY DATE_FORMAT(FROM_UNIXTIME(created_at / 1000), '%Y-%m-%d') ORDER BY date",
		)
		.bind(prev_start_date.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp_millis())
		.bind(end_date.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp_millis())
		.fetch_all(&state.db),
		sqlx::query(
			"SELECT DATE_FORMAT(v.created_at, '%Y-%m-%d') AS date, COUNT(*) AS count \
			 FROM project_versions v JOIN projects p ON p.id = v.project_id \
			 WHERE v.created_at >= ? AND v.created_at < ? \
			 AND v.moderation_status = 'approved' AND p.status = 'approved' \
			 GROUP BY DATE_FORMAT(v.created_at, '%Y-%m-%d') ORDER BY date",
		)
		.bind(&prev_from)
		.bind(&to_exclusive)
		.fetch_all(&state.db),
	)?;

	let proj_act = build_activity(&approved_rows);
	let user_act = build_activity(&user_reg_rows);
	let ver_act = build_activity(&version_rows);

	let mut download_act: Option<(i64, i64, Vec<Value>)> = None;
	let mut download_countries: Option<Vec<Value>> = None;
	let mut download_projects: Option<Vec<Value>> = None;
	let mut online_available = state.clickhouse.is_some();

	if let Some(ref ch) = state.clickhouse {
		let daily_sql = format!(
			"SELECT toDate(created_at, 'UTC') AS date, \
			 countIf(event_id IS NULL) + uniqExactIf(event_id, event_id IS NOT NULL) AS count \
			 FROM project_events WHERE event_type = 'download' \
			 AND created_at >= toDateTime('{prev_from}', 'UTC') AND created_at < toDateTime('{to_exclusive}', 'UTC') \
			 GROUP BY date ORDER BY date FORMAT JSON"
		);
		let countries_sql = format!(
			"SELECT if(match(lower(ifNull(country_code, '')), '^[a-z]{{2}}$') AND lower(ifNull(country_code, '')) NOT IN ('xx', 'zz'), \
			 lower(ifNull(country_code, '')), '') AS country, \
			 countIf(event_id IS NULL) + uniqExactIf(event_id, event_id IS NOT NULL) AS count \
			 FROM project_events WHERE event_type = 'download' \
			 AND created_at >= toDateTime('{from}', 'UTC') AND created_at < toDateTime('{to_exclusive}', 'UTC') \
			 GROUP BY country ORDER BY count DESC, country ASC FORMAT JSON"
		);
		let projects_sql = if beszel_report {
			format!(
				"SELECT project_slug, toUInt8(created_at >= toDateTime('{from}', 'UTC')) AS current_period, \
				 countIf(event_id IS NULL) + uniqExactIf(event_id, event_id IS NOT NULL) AS count \
				 FROM project_events WHERE event_type = 'download' \
				 AND created_at >= toDateTime('{prev_from}', 'UTC') AND created_at < toDateTime('{to_exclusive}', 'UTC') \
				 GROUP BY project_slug, current_period FORMAT JSON"
			)
		} else {
			format!(
				"SELECT project_slug, \
				 countIf(event_id IS NULL) + uniqExactIf(event_id, event_id IS NOT NULL) AS count \
				 FROM project_events WHERE event_type = 'download' \
				 AND created_at >= toDateTime('{from}', 'UTC') AND created_at < toDateTime('{to_exclusive}', 'UTC') \
				 GROUP BY project_slug ORDER BY count DESC, project_slug ASC FORMAT JSON"
			)
		};

		let (daily_res, countries_res, projects_res) = tokio::join!(
			ch.query_json(&daily_sql),
			ch.query_json(&countries_sql),
			ch.query_json(&projects_sql)
		);

		if let Ok(drows) = daily_res {
			let mut map = HashMap::new();
			for r in drows {
				if let Some(d) = r.get("date").and_then(|v| v.as_str()) {
					map.insert(d.to_string(), to_safe_i64(r.get("count")));
				}
			}
			download_act = Some(build_activity_from_map(
				&map,
				prev_start_date,
				start_date,
				end_date,
			));
		}
		if let Ok(crows) = countries_res {
			download_countries = Some(
				crows
					.into_iter()
					.map(|r| {
						json!({
							"country_code": r.get("country").and_then(|v| v.as_str()).unwrap_or(""),
							"count": to_safe_i64(r.get("count")),
						})
					})
					.collect(),
			);
		}
		if let Ok(prows) = projects_res {
			let mut order: Vec<String> = Vec::new();
			let mut counts_by_slug: HashMap<String, (i64, i64)> = HashMap::new();
			for r in prows {
				let slug = r
					.get("project_slug")
					.and_then(|v| v.as_str())
					.unwrap_or("")
					.to_string();
				if slug.is_empty() {
					continue;
				}
				if !counts_by_slug.contains_key(&slug) {
					order.push(slug.clone());
				}
				let entry = counts_by_slug.entry(slug).or_insert((0, 0));
				let cnt = to_safe_i64(r.get("count"));
				if beszel_report && to_safe_i64(r.get("current_period")) == 0 {
					entry.1 = cnt;
				} else {
					entry.0 = cnt;
				}
			}

			let mut proj_meta: HashMap<String, (String, Option<String>, Option<String>)> =
				HashMap::new();
			if !order.is_empty() {
				let ph = order.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
				let sql = format!(
					"SELECT slug, title, icon_url, project_type FROM projects WHERE slug IN ({ph})"
				);
				let mut q = sqlx::query(&sql);
				for s in &order {
					q = q.bind(s);
				}
				if let Ok(meta_rows) = q.fetch_all(&state.db).await {
					for r in meta_rows {
						proj_meta.insert(
							row_str(&r, "slug"),
							(
								row_str(&r, "title"),
								row_opt_str(&r, "icon_url"),
								row_opt_str(&r, "project_type"),
							),
						);
					}
				}
			}

			download_projects = Some(
				order
					.into_iter()
					.map(|slug| {
						let (cnt, prev_cnt) = counts_by_slug.get(&slug).copied().unwrap_or((0, 0));
						let meta = proj_meta.get(&slug);
						let mut obj = json!({
							"slug": slug,
							"title": meta.map(|m| m.0.as_str()).unwrap_or(&slug),
							"icon_url": meta.and_then(|m| m.1.clone()),
							"project_type": meta.and_then(|m| m.2.clone()),
							"available": meta.is_some(),
							"count": cnt,
						});
						if beszel_report {
							if let Some(m) = obj.as_object_mut() {
								m.insert("previousCount".to_string(), json!(prev_cnt));
							}
						}
						obj
					})
					.collect(),
			);
		}
	}

	let total_users = row_i64(
		&sqlx::query("SELECT COUNT(*) AS total FROM users")
			.fetch_one(&state.db)
			.await?,
		"total",
	);
	let total_downloads = row_i64(
		&sqlx::query("SELECT COALESCE(SUM(downloads), 0) AS total FROM projects")
			.fetch_one(&state.db)
			.await?,
		"total",
	);

	if beszel_report {
		return Ok(HttpResponse::Ok()
			.insert_header(("Cache-Control", "private, no-store"))
			.json(json!({
				"from": from,
				"toExclusive": to_exclusive,
				"previousFrom": prev_from,
				"totalUsers": total_users,
				"totalProjectDownloads": total_downloads,
				"activity": {
					"users": { "current": user_act.0, "previous": user_act.1 },
					"projects": { "current": proj_act.0, "previous": proj_act.1 },
					"versions": { "current": ver_act.0, "previous": ver_act.1 },
					"downloads": download_act.as_ref().map(|d| json!({ "current": d.0, "previous": d.1 })),
				},
				"userRegistrations": user_act.2,
				"approvedProjects": proj_act.2,
				"publishedVersions": ver_act.2,
				"projectDownloads": download_act.as_ref().map(|d| d.2.clone()),
				"downloadCountries": download_countries,
				"downloadProjects": download_projects,
			})));
	}

	let total_approved = row_i64(
		&sqlx::query("SELECT COUNT(*) AS total FROM projects WHERE status = 'approved'")
			.fetch_one(&state.db)
			.await?,
		"total",
	);
	let total_pending = row_i64(
		&sqlx::query(
			"SELECT COUNT(*) AS total FROM projects WHERE status IN ('queued', 'pending')",
		)
		.fetch_one(&state.db)
		.await?,
		"total",
	);
	let total_versions = row_i64(
		&sqlx::query("SELECT COUNT(*) AS total FROM project_versions")
			.fetch_one(&state.db)
			.await?,
		"total",
	);
	let total_published_versions = row_i64(
		&sqlx::query(
			"SELECT COUNT(*) AS total FROM project_versions v JOIN projects p ON p.id = v.project_id \
			 WHERE v.moderation_status = 'approved' AND p.status = 'approved'",
		)
		.fetch_one(&state.db)
		.await?,
		"total",
	);
	let total_unpublished = row_i64(
		&sqlx::query("SELECT COUNT(*) AS total FROM projects WHERE status <> 'approved'")
			.fetch_one(&state.db)
			.await?,
		"total",
	);

	let mut online_now = (0i64, 0i64);
	let mut global_online_series = Vec::new();
	if let Some(ref ch) = state.clickhouse {
		match tokio::try_join!(
			get_global_online_now(ch),
			get_global_online_series(ch, days)
		) {
			Ok((on, ser)) => {
				online_now = on;
				global_online_series = ser;
			}
			Err(_) => {
				online_available = false;
			}
		}
	}

	let pending_series: Vec<Value> = pending_rows
		.iter()
		.map(|r| json!({ "date": row_str(r, "date"), "count": row_i64(r, "count") }))
		.collect();

	Ok(HttpResponse::Ok().json(json!({
		"timeRange": time_range,
		"activity": {
			"users": { "current": user_act.0, "previous": user_act.1 },
			"projects": { "current": proj_act.0, "previous": proj_act.1 },
			"versions": { "current": ver_act.0, "previous": ver_act.1 },
			"downloads": download_act.as_ref().map(|d| json!({ "current": d.0, "previous": d.1 })),
		},
		"approvedProjects": proj_act.2,
		"pendingProjects": pending_series,
		"userRegistrations": user_act.2,
		"projectDownloads": download_act.as_ref().map(|d| d.2.clone()).unwrap_or_default(),
		"downloadCountries": download_countries,
		"downloadProjects": download_projects,
		"downloadsAvailable": download_act.is_some(),
		"totalApproved": total_approved,
		"totalPending": total_pending,
		"totalUsers": total_users,
		"totalProjectVersions": total_versions,
		"totalPublishedVersions": total_published_versions,
		"totalProjectDownloads": total_downloads,
		"totalUnpublishedProjects": total_unpublished,
		"totalPlayersOnlineNow": online_now.0,
		"totalActiveServersNow": online_now.1,
		"onlineSummary": {
			"playersOnlineNow": online_now.0,
			"activeServersNow": online_now.1,
		},
		"globalOnlineSeries": global_online_series,
		"onlineAvailable": online_available,
	})))
}

fn build_activity_from_map(
	map: &HashMap<String, i64>,
	prev_start: NaiveDate,
	start: NaiveDate,
	end: NaiveDate,
) -> (i64, i64, Vec<Value>) {
	let mut current = 0i64;
	let mut previous = 0i64;
	let mut series = Vec::new();
	let mut d = prev_start;
	while d < end {
		let key = d.format("%Y-%m-%d").to_string();
		let cnt = map.get(&key).copied().unwrap_or(0);
		if d < start {
			previous += cnt;
		} else {
			current += cnt;
			series.push(json!({ "date": key, "count": cnt }));
		}
		d += Duration::days(1);
	}
	(current, previous, series)
}

#[get("/analytics")]
pub async fn get_moderation_analytics(
	query: web::Query<GlobalAnalyticsQuery>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	require_moderator(&state, auth.0.id).await?;
	send_moderation_analytics(&state, query.time_range.as_deref(), false).await
}

#[get("/analytics/beszel")]
pub async fn get_beszel_analytics(
	req: HttpRequest,
	query: web::Query<GlobalAnalyticsQuery>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let secret = secrecy::ExposeSecret::expose_secret(&state.config.beszel_analytics_token).trim();
	let auth_header = req
		.headers()
		.get("authorization")
		.and_then(|v| v.to_str().ok())
		.unwrap_or("");
	let expected = format!("Bearer {secret}");
	let eq = crate::utils::security::constant_time_eq(auth_header, &expected);
	if secret.is_empty() || !eq {
		return Ok(HttpResponse::Unauthorized()
			.insert_header(("Cache-Control", "private, no-store"))
			.json(json!({ "message": "Unauthorized" })));
	}
	send_moderation_analytics(&state, query.time_range.as_deref(), true).await
}