use crate::clients::redis::RedisClient;
use serde_json::Value;

pub async fn get_cache_json(redis: &RedisClient, key: &str) -> Option<Value> {
	let raw = redis.get(key).await.ok().flatten()?;
	let val: Value = serde_json::from_str(&raw).ok()?;
	if let Some(obj) = val.as_object() {
		if obj.contains_key("freshUntil")
			&& obj.contains_key("staleUntil")
			&& obj.contains_key("value")
		{
			return obj.get("value").cloned();
		}
	}
	Some(val)
}

pub async fn set_cache_json(redis: &RedisClient, key: &str, value: &Value, ttl_seconds: u64) {
	if let Ok(serialized) = serde_json::to_string(value) {
		let _ = redis
			.set_ex(key, serialized.as_bytes(), ttl_seconds.max(1), false)
			.await;
	}
}

pub async fn get_cache_generation(redis: &RedisClient, namespace: &str) -> String {
	match redis.get(&format!("cache_generation:{namespace}")).await {
		Ok(Some(v)) if !v.is_empty() => v,
		_ => "0".to_string(),
	}
}

pub async fn bump_cache_generation(redis: &RedisClient, namespace: &str) {
	let key = format!("cache_generation:{namespace}");
	let next = chrono::Utc::now().timestamp_millis().to_string();
	let _ = redis.set_ex(&key, next.as_bytes(), 60 * 60 * 24 * 14, false).await;
}

pub async fn delete_cache_by_pattern(redis: &RedisClient, pattern: &str) -> usize {
	redis.scan_and_unlink(pattern, 100).await.unwrap_or(0)
}