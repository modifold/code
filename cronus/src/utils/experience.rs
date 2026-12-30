use crate::{
	clients::db::{row_i64, row_opt_i64, row_opt_str, row_str},
	error::AppError,
	state::AppState,
	utils::{
		cache::{get_cache_json, set_cache_json},
		project_search::PUBLIC_PROJECT_CONDITION,
	},
};
use chrono::{Datelike, DateTime, Duration as ChronoDuration, NaiveTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

pub const VIEW_XP: i64 = 1;
pub const DOWNLOAD_XP: i64 = 1;
pub const LIKE_XP: i64 = 5;
pub const PROJECT_XP: i64 = 5;
pub const SUBSCRIBER_XP: i64 = 3;

const LIVE_EXPERIENCE_CACHE_TTL_SECS: u64 = 60;
const LIVE_VIEWS_TIMEOUT: Duration = Duration::from_millis(400);
const SETTLE_VIEWS_TIMEOUT: Duration = Duration::from_secs(5);
const SETTLE_BATCH_SIZE: i64 = 200;

/*
	xp threshold per level starting from 0
	0 -> 0, 1 -> 100, 2 -> 300, 3 -> 600, ..., 100 -> 505_000
*/
pub fn xp_for_level(level: i64) -> i64 {
	let l = level.max(0);
	50 * l * (l + 1)
}

pub fn level_for_xp(xp: i64) -> i64 {
	let clamped = xp.max(0) as f64;
	let approx = ((-1.0 + (1.0 + clamped / 12.5).sqrt()) / 2.0).floor() as i64;
	let mut lvl = approx.max(0);
	while xp_for_level(lvl + 1) <= xp.max(0) {
		lvl += 1;
	}
	while lvl > 0 && xp_for_level(lvl) > xp.max(0) {
		lvl -= 1;
	}
	lvl
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct XpBreakdown {
	pub views: i64,
	pub downloads: i64,
	pub likes: i64,
	pub projects: i64,
	pub subscribers: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CachedExperience {
	live_xp: i64,
	breakdown: XpBreakdown,
}

impl XpBreakdown {
	pub fn total_xp(&self) -> i64 {
		self.views.max(0) * VIEW_XP
			+ self.downloads.max(0) * DOWNLOAD_XP
			+ self.likes.max(0) * LIKE_XP
			+ self.projects.max(0) * PROJECT_XP
			+ self.subscribers.max(0) * SUBSCRIBER_XP
	}
}

fn current_week_bounds(now: DateTime<Utc>) -> (DateTime<Utc>, DateTime<Utc>, String) {
	let days_since_mon = now.weekday().num_days_from_monday() as i64;
	let monday_date = now.date_naive() - ChronoDuration::days(days_since_mon);
	let start = DateTime::<Utc>::from_naive_utc_and_offset(
		monday_date.and_time(NaiveTime::MIN),
		Utc,
	);
	let next = start + ChronoDuration::days(7);
	let iso = now.iso_week();
	let key = format!("{}-W{:02}", iso.year(), iso.week());
	(start, next, key)
}

pub fn format_experience_payload(
	settled_xp: i64,
	live_xp: i64,
	breakdown: &XpBreakdown,
	next_update_at: DateTime<Utc>,
	include_pending: bool,
) -> Value {
	let current_xp = settled_xp.max(0);
	let target_xp = if include_pending { live_xp.max(0) } else { current_xp };
	let level = level_for_xp(current_xp);
	let start = xp_for_level(level);
	let next = xp_for_level(level + 1);
	let pending_delta = if include_pending { target_xp - current_xp } else { 0 };

	json!({
		"xp": current_xp,
		"live_xp": target_xp,
		"pending_delta": pending_delta,
		"level": level,
		"next_level": level + 1,
		"start": start,
		"next": next,
		"next_update_at": next_update_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
		"rates": {
			"view": VIEW_XP,
			"download": DOWNLOAD_XP,
			"like": LIKE_XP,
			"project": PROJECT_XP,
			"subscriber": SUBSCRIBER_XP,
		},
		"breakdown": {
			"views": breakdown.views.max(0),
			"downloads": breakdown.downloads.max(0),
			"likes": breakdown.likes.max(0),
			"projects": breakdown.projects.max(0),
			"subscribers": breakdown.subscribers.max(0),
		},
	})
}

async fn query_project_views(
	state: &AppState,
	slugs: &[String],
	timeout: Duration,
) -> Option<i64> {
	let Some(ref ch) = state.clickhouse else {
		return Some(0);
	};
	if slugs.is_empty() {
		return Some(0);
	}
	let escaped = slugs
		.iter()
		.map(|s| format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'")))
		.collect::<Vec<_>>()
		.join(", ");
	let sql = format!(
		"SELECT count() AS total_views FROM project_events \
		 WHERE event_type = 'view' AND project_slug IN ({escaped}) FORMAT JSON"
	);
	let rows = tokio::time::timeout(timeout, ch.query_json(&sql))
		.await
		.ok()?
		.ok()?;
	let first = rows.first()?;
	first
		.get("total_views")
		.and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
		.map(|v| v.max(0))
}

/*
	collects raw counters for an author, returns none when views could not be loaded
	so callers never persist an undercounted total
*/
async fn collect_breakdown(
	state: &AppState,
	uid: i64,
	views_timeout: Duration,
) -> Result<Option<XpBreakdown>, AppError> {
	let projects_sql = format!(
		"SELECT p.slug, COALESCE(p.downloads, 0) AS downloads, \
		 (SELECT COUNT(DISTINCT l.user_id) FROM project_likes l \
		   WHERE l.project_id = p.id AND l.user_id <> p.user_id \
		   AND NOT EXISTS (SELECT 1 FROM bans b WHERE b.user_id = l.user_id)) AS likes_total \
		 FROM projects p \
		 WHERE p.user_id = ? AND {PUBLIC_PROJECT_CONDITION}"
	);
	let subs_sql = "SELECT COUNT(DISTINCT s.author_id) AS subs_total \
		 FROM subs s \
		 WHERE s.userid = ? AND s.author_id <> ? \
		 AND NOT EXISTS (SELECT 1 FROM bans b WHERE b.user_id = s.author_id)";

	let (proj_res, subs_res) = tokio::join!(
		sqlx::query(&projects_sql).bind(uid).fetch_all(&state.db),
		sqlx::query(subs_sql).bind(uid).bind(uid).fetch_one(&state.db),
	);
	let proj_rows = proj_res?;
	let subs_row = subs_res?;

	let mut slugs = Vec::with_capacity(proj_rows.len());
	let mut breakdown = XpBreakdown::default();
	for row in &proj_rows {
		slugs.push(row_str(row, "slug"));
		breakdown.projects += 1;
		breakdown.downloads += row_i64(row, "downloads").max(0);
		breakdown.likes += row_i64(row, "likes_total").max(0);
	}
	breakdown.subscribers = row_i64(&subs_row, "subs_total").max(0);

	let Some(views) = query_project_views(state, &slugs, views_timeout).await else {
		return Ok(None);
	};
	breakdown.views = views;
	Ok(Some(breakdown))
}

async fn store_settled(
	state: &AppState,
	uid: i64,
	breakdown: &XpBreakdown,
	now: DateTime<Utc>,
) -> Result<(), AppError> {
	let raw = serde_json::to_string(breakdown).unwrap_or_else(|_| "{}".to_string());
	sqlx::query("UPDATE users SET xp_settled = ?, xp_breakdown = ?, xp_settled_at = ? WHERE id = ?")
		.bind(breakdown.total_xp())
		.bind(raw)
		.bind(now.timestamp())
		.bind(uid)
		.execute(&state.db)
		.await?;
	Ok(())
}

/*
	reads the settled xp stored in users, only the owner gets a live estimate
	live numbers are cached for 60s so we don't hit clickhouse on every profile view
	authors that were never settled are seeded on first read
*/
pub async fn get_user_experience(
	state: &AppState,
	uid: i64,
	include_pending: bool,
) -> Result<Value, AppError> {
	let now = Utc::now();
	let (_, next_update, week_key) = current_week_bounds(now);

	let stored = sqlx::query("SELECT xp_settled, xp_breakdown, xp_settled_at FROM users WHERE id = ?")
		.bind(uid)
		.fetch_optional(&state.db)
		.await?;
	let (settled_xp, stored_breakdown, is_settled) = match &stored {
		Some(row) => (
			row_i64(row, "xp_settled").max(0),
			row_opt_str(row, "xp_breakdown")
				.and_then(|raw| serde_json::from_str::<XpBreakdown>(&raw).ok())
				.unwrap_or_default(),
			row_opt_i64(row, "xp_settled_at").is_some(),
		),
		None => (0, XpBreakdown::default(), true),
	};

	if is_settled && !include_pending {
		return Ok(format_experience_payload(
			settled_xp,
			settled_xp,
			&stored_breakdown,
			next_update,
			false,
		));
	}

	let live_cache_key = format!("xp_live:v2:{week_key}:{uid}");
	if is_settled {
		if let Some(cached) = get_cache_json(&state.redis, &live_cache_key).await {
			if let Ok(entry) = serde_json::from_value::<CachedExperience>(cached) {
				return Ok(format_experience_payload(
					settled_xp,
					entry.live_xp,
					&entry.breakdown,
					next_update,
					true,
				));
			}
		}
	}

	let Some(breakdown) = collect_breakdown(state, uid, LIVE_VIEWS_TIMEOUT).await? else {
		return Ok(format_experience_payload(
			settled_xp,
			settled_xp,
			&stored_breakdown,
			next_update,
			false,
		));
	};
	let live_xp = breakdown.total_xp();

	if !is_settled {
		store_settled(state, uid, &breakdown, now).await?;
		return Ok(format_experience_payload(live_xp, live_xp, &breakdown, next_update, include_pending));
	}

	let cached_entry = CachedExperience { live_xp, breakdown: breakdown.clone() };
	if let Ok(val) = serde_json::to_value(&cached_entry) {
		set_cache_json(&state.redis, &live_cache_key, &val, LIVE_EXPERIENCE_CACHE_TTL_SECS).await;
	}
	Ok(format_experience_payload(settled_xp, live_xp, &breakdown, next_update, true))
}

/*
	weekly job: settles xp for authors whose snapshot is older than the current week
	stops on the first clickhouse failure so xp is never settled with missing views
*/
pub async fn refresh_settled_experience(state: &AppState) -> Result<(), AppError> {
	let mut conn = state.db.acquire().await?;
	let lock_row = sqlx::query("SELECT GET_LOCK('modifold:async-worker:xp-settle', 0) AS acquired")
		.fetch_optional(&mut *conn)
		.await?;
	if lock_row.map(|r| row_i64(&r, "acquired") == 1) != Some(true) {
		return Ok(());
	}

	let res = async {
		let (week_start, _, _) = current_week_bounds(Utc::now());
		let stale_sql = format!(
			"SELECT u.id FROM users u \
			 WHERE (u.xp_settled_at IS NULL OR u.xp_settled_at < ?) \
			 AND EXISTS (SELECT 1 FROM projects p WHERE p.user_id = u.id AND {PUBLIC_PROJECT_CONDITION}) \
			 ORDER BY u.id ASC LIMIT ?"
		);
		loop {
			let rows = sqlx::query(&stale_sql)
				.bind(week_start.timestamp())
				.bind(SETTLE_BATCH_SIZE)
				.fetch_all(&state.db)
				.await?;
			if rows.is_empty() {
				return Ok::<(), AppError>(());
			}
			for row in &rows {
				let uid = row_i64(row, "id");
				let Some(breakdown) = collect_breakdown(state, uid, SETTLE_VIEWS_TIMEOUT).await? else {
					tracing::warn!(uid, "[async-worker] xp settle paused, views unavailable");
					return Ok(());
				};
				store_settled(state, uid, &breakdown, Utc::now()).await?;
			}
		}
	}
	.await;

	let _ = sqlx::query("SELECT RELEASE_LOCK('modifold:async-worker:xp-settle')")
		.execute(&mut *conn)
		.await;
	res
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn levels_start_at_zero_and_scale_past_100() {
		assert_eq!(level_for_xp(-5), 0);
		assert_eq!(level_for_xp(0), 0);
		assert_eq!(level_for_xp(99), 0);
		assert_eq!(level_for_xp(100), 1);
		assert_eq!(level_for_xp(299), 1);
		assert_eq!(level_for_xp(300), 2);
		assert_eq!(level_for_xp(xp_for_level(100)), 100);
		assert_eq!(level_for_xp(xp_for_level(100) - 1), 99);
	}

	#[test]
	fn breakdown_totals_and_owner_only_pending_delta() {
		let b = XpBreakdown {
			views: 10,
			downloads: 20,
			likes: 4,
			projects: 2,
			subscribers: 3,
		};
		/*
			10*1 + 20*1 + 4*5 + 2*5 + 3*3 = 10 + 20 + 20 + 10 + 9 = 69
		*/
		assert_eq!(b.total_xp(), 69);

		let owner_payload = format_experience_payload(120, 69, &b, Utc::now(), true);
		assert_eq!(owner_payload["level"], 1);
		assert_eq!(owner_payload["next_level"], 2);
		assert_eq!(owner_payload["xp"], 120);
		assert_eq!(owner_payload["live_xp"], 69);
		assert_eq!(owner_payload["pending_delta"], -51);

		let guest_payload = format_experience_payload(120, 69, &b, Utc::now(), false);
		assert_eq!(guest_payload["xp"], 120);
		assert_eq!(guest_payload["live_xp"], 120);
		assert_eq!(guest_payload["pending_delta"], 0);
	}
}