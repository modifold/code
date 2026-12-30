use crate::{
	clients::{
		clickhouse::ClickHouseClient,
		db::{row_i64, row_opt_i64, row_str},
	},
	error::AppError,
	routes::discover::get_weekly_download_counts,
	state::AppState,
	utils::cache::{get_cache_json, set_cache_json},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Duration;

const BASE_SIGNALS_REDIS_KEY: &str = "discovery:base_signals:v1";
const BASE_SIGNALS_REDIS_TTL_SECS: u64 = 10 * 60;
const BASE_SIGNALS_MEMORY_TTL_SECS: u64 = 60;

/*
	base project signals independent of the current viewer
	refreshed by async-worker every couple minutes and cached in redis + memory
*/
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BaseProjectSignals {
	pub likes: i64,
	pub recent_likes_14d: i64,
	pub release_age_days: Option<i64>,
	pub releases_30d: i64,
	pub views_14d: i64,
	pub clicks_14d: i64,
	pub weekly_downloads: i64,
}

fn parse_ch_i64(value: Option<&Value>) -> i64 {
	value
		.and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
		.unwrap_or(0)
		.max(0)
}

/* dedupe per (project_id, day_utc, viewer) so repeated impressions or clicks without a view don't skew ctr */
pub(crate) async fn fetch_recommendation_events_14d(ch: &ClickHouseClient) -> Vec<(String, i64, i64)> {
	let sql = "SELECT \
		  project_id, \
		  countIf(was_seen > 0) AS views, \
		  countIf(was_seen > 0 AND was_clicked > 0) AS clicks \
		FROM ( \
		  SELECT \
		    project_id, \
		    day_utc, \
		    viewer, \
		    max(seen) AS was_seen, \
		    max(clicked) AS was_clicked \
		  FROM recommendation_events \
		  WHERE day_utc >= toDate(now('UTC')) - INTERVAL 14 DAY \
		  GROUP BY project_id, day_utc, viewer \
		) \
		GROUP BY project_id \
		FORMAT JSON";

	match ch.query_json(sql).await {
		Ok(rows) => rows
			.into_iter()
			.filter_map(|r| {
				let pid = r.get("project_id")?.as_str()?.trim().to_string();
				if pid.is_empty() {
					return None;
				}
				let views = parse_ch_i64(r.get("views"));
				let clicks = parse_ch_i64(r.get("clicks"));
				Some((pid, views, clicks))
			})
			.collect(),
		Err(_) => Vec::new(),
	}
}

pub async fn refresh_base_signals(state: &AppState) -> Result<HashMap<String, BaseProjectSignals>, AppError> {
	let likes_fut = sqlx::query(
		"SELECT pl.project_id, \
		   COUNT(DISTINCT pl.user_id) AS likes, \
		   COUNT(DISTINCT IF(pl.created_at >= UNIX_TIMESTAMP() - 14 * 86400, pl.user_id, NULL)) AS recent_likes \
		 FROM project_likes pl \
		 INNER JOIN projects owned ON owned.id = pl.project_id AND owned.user_id <> pl.user_id \
		 WHERE NOT EXISTS (SELECT 1 FROM bans b WHERE b.user_id = pl.user_id) \
		 GROUP BY pl.project_id",
	)
	.fetch_all(&state.db);

	let releases_fut = sqlx::query(
		"SELECT project_id, \
		   DATEDIFF(NOW(), MAX(COALESCE(moderated_at, created_at))) AS release_age, \
		   SUM(COALESCE(moderated_at, created_at) > NOW() - INTERVAL 30 DAY) AS frequency \
		 FROM project_versions \
		 WHERE moderation_status = 'approved' \
		 GROUP BY project_id",
	)
	.fetch_all(&state.db);

	let events_fut = async {
		match state.clickhouse.as_ref() {
			Some(ch) => tokio::time::timeout(
				Duration::from_secs(3),
				fetch_recommendation_events_14d(ch),
			)
			.await
			.unwrap_or_else(|_| {
				tracing::warn!("ClickHouse recommendation_events query timed out");
				Vec::new()
			}),
			None => Vec::new(),
		}
	};

	let slugs_fut = sqlx::query(
		"SELECT id, slug FROM projects WHERE status = 'approved' AND is_archived = 0 AND visibility = 'public'",
	)
	.fetch_all(&state.db);

	let weekly_fut = async {
		tokio::time::timeout(Duration::from_millis(800), get_weekly_download_counts(state, None))
			.await
			.unwrap_or_default()
	};

	let (likes_res, releases_res, events_res, slugs_res, weekly_rows) =
		tokio::join!(likes_fut, releases_fut, events_fut, slugs_fut, weekly_fut);

	let mut map: HashMap<String, BaseProjectSignals> = HashMap::new();

	for row in likes_res? {
		let pid = row_str(&row, "project_id");
		let entry = map.entry(pid).or_default();
		entry.likes = row_i64(&row, "likes");
		entry.recent_likes_14d = row_i64(&row, "recent_likes");
	}

	for row in releases_res? {
		let pid = row_str(&row, "project_id");
		let entry = map.entry(pid).or_default();
		entry.release_age_days = row_opt_i64(&row, "release_age");
		entry.releases_30d = row_i64(&row, "frequency");
	}

	for (pid, views, clicks) in events_res {
		let entry = map.entry(pid).or_default();
		entry.views_14d = views;
		entry.clicks_14d = clicks;
	}

	if !weekly_rows.is_empty() {
		let slug_to_id: HashMap<String, String> = slugs_res?
			.into_iter()
			.map(|r| (row_str(&r, "slug"), row_str(&r, "id")))
			.collect();
		for (slug, count) in weekly_rows {
			if let Some(pid) = slug_to_id.get(&slug) {
				map.entry(pid.clone()).or_default().weekly_downloads = count;
			}
		}
	}

	let serialized = json!(&map);
	set_cache_json(
		&state.redis,
		BASE_SIGNALS_REDIS_KEY,
		&serialized,
		BASE_SIGNALS_REDIS_TTL_SECS,
	)
	.await;
	state.single_flight.set_cached(
		BASE_SIGNALS_REDIS_KEY,
		serialized,
		Duration::from_secs(BASE_SIGNALS_MEMORY_TTL_SECS),
	);

	Ok(map)
}

/*
	check in-memory cache first, then redis
	if async-worker isn't running for any reason, build lazily once and cache it
*/
pub async fn get_base_signals(state: &AppState) -> Result<HashMap<String, BaseProjectSignals>, AppError> {
	if let Some(cached) = state.single_flight.get_cached(BASE_SIGNALS_REDIS_KEY) {
		if let Ok(map) = serde_json::from_value::<HashMap<String, BaseProjectSignals>>(cached) {
			return Ok(map);
		}
	}

	if let Some(cached) = get_cache_json(&state.redis, BASE_SIGNALS_REDIS_KEY).await {
		if let Ok(map) = serde_json::from_value::<HashMap<String, BaseProjectSignals>>(cached.clone()) {
			state.single_flight.set_cached(
				BASE_SIGNALS_REDIS_KEY,
				cached,
				Duration::from_secs(BASE_SIGNALS_MEMORY_TTL_SECS),
			);
			return Ok(map);
		}
	}

	refresh_base_signals(state).await
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn parse_ch_i64_accepts_json_numbers_and_clickhouse_uint64_strings() {
		assert_eq!(parse_ch_i64(Some(&json!(42))), 42);
		assert_eq!(parse_ch_i64(Some(&json!("12345"))), 12345);
		assert_eq!(parse_ch_i64(Some(&json!(-5))), 0);
		assert_eq!(parse_ch_i64(None), 0);
	}
}