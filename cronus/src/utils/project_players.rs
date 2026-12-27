use crate::{
	clients::{clickhouse::ClickHouseClient, redis::RedisClient},
	utils::cache,
};
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::collections::{HashMap, HashSet};

pub async fn get_project_players_in_last_days_by_slug(
	clickhouse: Option<&ClickHouseClient>,
	redis: &RedisClient,
	project_slugs: &[String],
	days: i64,
) -> HashMap<String, i64> {
	let mut unique: Vec<String> = project_slugs
		.iter()
		.map(|s| s.trim().to_string())
		.filter(|s| !s.is_empty())
		.collect::<HashSet<_>>()
		.into_iter()
		.collect();
	unique.sort();

	let safe_days = days.max(1);
	let mut counts: HashMap<String, i64> = unique.iter().map(|s| (s.clone(), 0)).collect();
	let Some(ch) = clickhouse else {
		return counts;
	};
	if unique.is_empty() {
		return counts;
	}

	let seed = format!("v3_unique_server:{safe_days}:{}", unique.join(","));
	let mut hasher = Sha1::new();
	hasher.update(seed.as_bytes());
	let cache_key = format!("modifold_project_players_period_{}", hex::encode(hasher.finalize()));

	if let Some(cached) = cache::get_cache_json(redis, &cache_key).await {
		if let Some(obj) = cached.as_object() {
			for slug in &unique {
				let val = obj.get(slug).and_then(|v| v.as_i64()).unwrap_or(0).max(0);
				counts.insert(slug.clone(), val);
			}
			return counts;
		}
	}

	let escaped_slugs = unique
		.iter()
		.map(|s| format!("'{}'", s.replace('\'', "''")))
		.collect::<Vec<_>>()
		.join(", ");

	let sql = format!(
		"SELECT project_slug, count() AS count FROM ( \
		   SELECT project_slug, server_uuid, max(players_online) AS max_players \
		   FROM mod_server_updates \
		   WHERE project_slug IN ({escaped_slugs}) \
		   AND event_at >= toUInt32(toUnixTimestamp(now()) - ({safe_days} * 86400)) \
		   AND event_at <= now() \
		   GROUP BY project_slug, server_uuid \
		   HAVING max_players > 0 \
		 ) GROUP BY project_slug FORMAT JSON"
	);

	match ch.query_json(&sql).await {
		Ok(rows) => {
			for row in rows {
				if let Some(slug) = row.get("project_slug").and_then(|v| v.as_str()) {
					let c = row
						.get("count")
						.and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
						.unwrap_or(0)
						.max(0);
					counts.insert(slug.trim().to_string(), c);
				}
			}
			let val: Value = serde_json::to_value(&counts).unwrap_or(Value::Null);
			cache::set_cache_json(redis, &cache_key, &val, 60 * 5).await;
		}
		Err(err) => {
			tracing::warn!(error = %err, "Failed to fetch project players for period");
		}
	}

	counts
}