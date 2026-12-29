use crate::{
	clients::db::{row_i64, row_opt_i64, row_str},
	error::AppError,
	routes::discover::get_weekly_download_counts,
	state::AppState,
	utils::cache::{get_cache_json, set_cache_json},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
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

	let events_fut = sqlx::query(
		"SELECT project_id, \
		   COUNT(seen_at) AS views, \
		   COUNT(IF(seen_at IS NOT NULL, clicked_at, NULL)) AS clicks \
		 FROM recommendation_events \
		 WHERE day_utc >= UTC_DATE() - INTERVAL 14 DAY \
		 GROUP BY project_id",
	)
	.fetch_all(&state.db);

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

	for row in events_res? {
		let pid = row_str(&row, "project_id");
		let entry = map.entry(pid).or_default();
		entry.views_14d = row_i64(&row, "views");
		entry.clicks_14d = row_i64(&row, "clicks");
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