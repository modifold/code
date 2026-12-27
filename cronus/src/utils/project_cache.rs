use crate::{clients::db::row_opt_str, clients::redis::RedisClient};
use rand::Rng;
use sqlx::MySqlPool;
use std::time::{SystemTime, UNIX_EPOCH};

const PROJECT_CACHE_VERSION_TTL_SECONDS: u64 = 60 * 60 * 24 * 14;

pub async fn get_project_cache_version(redis: &RedisClient, slug: &str) -> String {
	let key = format!("modifold_project_cache_v_{slug}");
	match redis.get(&key).await {
		Ok(Some(v)) if !v.is_empty() => v,
		_ => "1".to_string(),
	}
}

pub async fn bump_project_cache_version(redis: &RedisClient, slug: &str) {
	if slug.is_empty() {
		return;
	}
	let key = format!("modifold_project_cache_v_{slug}");
	let ms = SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map(|d| d.as_millis())
		.unwrap_or(0);
	let rnd: u32 = rand::thread_rng().gen();
	let next_ver = format!("{ms:x}_{rnd:x}");
	if let Err(err) = redis
		.set_ex(&key, next_ver.as_bytes(), PROJECT_CACHE_VERSION_TTL_SECONDS, false)
		.await
	{
		tracing::warn!(key = %key, error = %err, "Redis cache version write failed");
	}
}

pub async fn bump_project_cache_version_by_id(db: &MySqlPool, redis: &RedisClient, project_id: i64) {
	if project_id <= 0 {
		return;
	}
	if let Ok(Some(row)) = sqlx::query("SELECT slug FROM projects WHERE id = ? LIMIT 1")
		.bind(project_id)
		.fetch_optional(db)
		.await
	{
		if let Some(slug) = row_opt_str(&row, "slug") {
			bump_project_cache_version(redis, &slug).await;
		}
	}
}