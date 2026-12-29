use super::{
	rerank::order_candidates,
	signals::{load_candidates, ViewerContext},
};
use crate::{
	error::AppError,
	state::AppState,
	utils::cache::{get_cache_json, set_cache_json},
};
use serde_json::json;

const SNAPSHOT_TTL_SECS: u64 = 7200;
const HEAD_POINTER_TTL_SECS: u64 = 90;

pub struct Snapshot {
	pub key: String,
	pub ids: Vec<String>,
}

impl Snapshot {
	pub fn page(&self, start: usize, limit: usize) -> (&[String], usize) {
		let end = start.saturating_add(limit).min(self.ids.len());
		(&self.ids[start.min(end)..end], end)
	}
}

pub async fn build_or_load_snapshot(
	state: &AppState,
	scope: &str,
	requested: Option<&str>,
	filters_sql: &str,
	binds: &[String],
	viewer_ctx: &ViewerContext,
	search: &str,
	search_matches: &[String],
) -> Result<Snapshot, AppError> {
	let head = format!("discovery:head:v3:{scope}");
	let key = match requested {
		Some(k) => Some(k.to_string()),
		None => state.redis.get(&head).await.ok().flatten(),
	};
	if let Some(key) = key.filter(|k| uuid::Uuid::parse_str(k).is_ok()) {
		if let Some(data) = get_cache_json(&state.redis, &format!("discovery:v3:{scope}:{key}")).await {
			return Ok(Snapshot {
				key,
				ids: serde_json::from_value(data)?,
			});
		}
	}
	if requested.is_some() {
		return Err(AppError::conflict("Restart recommendation pagination"));
	}

	let candidates = load_candidates(state, filters_sql, binds, viewer_ctx, search, search_matches).await?;
	let ids = order_candidates(candidates, !search.is_empty());
	let key = uuid::Uuid::new_v4().to_string();

	set_cache_json(
		&state.redis,
		&format!("discovery:v3:{scope}:{key}"),
		&json!(ids),
		SNAPSHOT_TTL_SECS,
	)
	.await;
	let _ = state
		.redis
		.set_ex(&head, key.as_bytes(), HEAD_POINTER_TTL_SECS, false)
		.await;

	Ok(Snapshot { key, ids })
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::collections::HashSet;

	#[test]
	fn snapshot_pages_cover_all_ids_without_duplicates() {
		let snapshot = Snapshot {
			key: "test".into(),
			ids: (0..23).map(|i| i.to_string()).collect(),
		};
		let mut collected = Vec::new();
		let mut start = 0;
		while start < snapshot.ids.len() {
			let (slice, end) = snapshot.page(start, 5);
			collected.extend_from_slice(slice);
			start = end;
		}
		assert_eq!(collected, snapshot.ids);
		assert_eq!(collected.iter().collect::<HashSet<_>>().len(), 23);
		assert!(snapshot.page(500, 5).0.is_empty());
	}
}