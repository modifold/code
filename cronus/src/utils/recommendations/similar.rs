use super::{
	base_cache::get_base_signals,
	scoring::score_project,
	signals::ProjectSignals,
};
use crate::{
	clients::db::{row_dt_iso, row_i64, row_opt_i64, row_opt_str, row_str},
	error::AppError,
	state::AppState,
	utils::{
		cache::{get_cache_json, set_cache_json},
		project_search::PUBLIC_PROJECT_CONDITION,
	},
};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

const SIMILAR_CACHE_TTL_SECS: u64 = 5 * 60;
const MAX_PER_AUTHOR: usize = 2;

fn parse_tags_set(raw: Option<&str>) -> Vec<String> {
	raw.unwrap_or("")
		.split(',')
		.map(|s| s.trim().to_string())
		.filter(|s| !s.is_empty())
		.collect()
}

/*
	jaccard tag overlap plus a small bonus when the primary tag matches
*/
pub fn tag_similarity(source: &[String], candidate: &[String]) -> f64 {
	if source.is_empty() || candidate.is_empty() {
		return 0.0;
	}
	let src: HashSet<String> = source.iter().map(|s| s.to_lowercase()).collect();
	let cand: HashSet<String> = candidate.iter().map(|s| s.to_lowercase()).collect();
	let overlap = src.intersection(&cand).count() as f64;
	if overlap == 0.0 {
		return 0.0;
	}
	let union = src.union(&cand).count().max(1) as f64;
	let primary_match = source
		.first()
		.zip(candidate.first())
		.map_or(0.0, |(a, b)| if a.eq_ignore_ascii_case(b) { 0.15 } else { 0.0 });
	(overlap / union + primary_match).clamp(0.0, 1.0)
}

/* pick diverse authors first (up to MAX_PER_AUTHOR each), then backfill remaining slots if fewer authors exist */
fn select_diverse_ids(scored: Vec<(String, i64, bool, f64)>, limit: usize) -> Vec<String> {
	let mut selected_ids = Vec::with_capacity(limit);
	let mut overflow_ids = Vec::new();
	let mut author_counts: HashMap<i64, usize> = HashMap::new();

	for (id, owner, _, _) in scored {
		let count = author_counts.entry(owner).or_insert(0);
		if *count < MAX_PER_AUTHOR {
			*count += 1;
			selected_ids.push(id);
			if selected_ids.len() >= limit {
				break;
			}
		} else {
			overflow_ids.push(id);
		}
	}

	if selected_ids.len() < limit {
		selected_ids.extend(overflow_ids.into_iter().take(limit - selected_ids.len()));
	}

	selected_ids
}

pub async fn get_similar_projects(
	state: &AppState,
	slug_or_id: &str,
	limit: usize,
) -> Result<Vec<Value>, AppError> {
	let safe_limit = limit.clamp(1, 12);
	let source_sql = format!(
		"SELECT p.id, p.user_id, p.project_type, p.tags \
		 FROM projects p \
		 WHERE (BINARY p.id = BINARY ? OR p.slug = ?) AND {PUBLIC_PROJECT_CONDITION} \
		 ORDER BY (BINARY p.id = BINARY ?) DESC LIMIT 1"
	);
	let Some(source) = sqlx::query(&source_sql)
		.bind(slug_or_id)
		.bind(slug_or_id)
		.bind(slug_or_id)
		.fetch_optional(&state.db)
		.await?
	else {
		return Ok(Vec::new());
	};

	let source_id = row_str(&source, "id");
	let source_owner = row_i64(&source, "user_id");
	let project_type = row_str(&source, "project_type");
	let source_tags = parse_tags_set(row_opt_str(&source, "tags").as_deref());

	let cache_key = format!("discovery:similar:v2:{source_id}:{safe_limit}");
	if let Some(cached) = state.single_flight.get_cached(&cache_key) {
		if let Ok(list) = serde_json::from_value::<Vec<Value>>(cached) {
			return Ok(list);
		}
	}
	if let Some(cached) = get_cache_json(&state.redis, &cache_key).await {
		if let Ok(list) = serde_json::from_value::<Vec<Value>>(cached.clone()) {
			state.single_flight.set_cached(
				&cache_key,
				cached,
				Duration::from_secs(SIMILAR_CACHE_TTL_SECS),
			);
			return Ok(list);
		}
	}

	let cand_sql = format!(
		"SELECT p.id, p.user_id, p.tags, COALESCE(p.downloads, 0) AS total_downloads, \
		 DATEDIFF(NOW(), p.created_at) AS age_days, \
		 (u.hytale_sub <> '' AND u.hytale_profile_uuid <> '' AND u.hytale_linked_at > 0) AS linked \
		 FROM projects p \
		 INNER JOIN users u ON u.id = p.user_id \
		 WHERE {PUBLIC_PROJECT_CONDITION} \
		 AND p.project_type = ? \
		 AND p.id <> ? \
		 AND NOT EXISTS (SELECT 1 FROM project_libraries l WHERE l.project_id = p.id)"
	);

	let (rows_res, base_res) = tokio::join!(
		sqlx::query(&cand_sql)
			.bind(&project_type)
			.bind(&source_id)
			.fetch_all(&state.db),
		get_base_signals(state),
	);
	let rows = rows_res?;
	let base_signals = base_res?;

	let mut scored: Vec<(String, i64, bool, f64)> = Vec::with_capacity(rows.len());
	for r in rows {
		let id = row_str(&r, "id");
		let owner = row_i64(&r, "user_id");
		let cand_tags = parse_tags_set(row_opt_str(&r, "tags").as_deref());
		let base = base_signals.get(&id);

		let signals = ProjectSignals {
			age_days: row_i64(&r, "age_days"),
			release_age_days: base.and_then(|b| b.release_age_days),
			releases_30d: base.map_or(0, |b| b.releases_30d),
			total_downloads: row_i64(&r, "total_downloads"),
			weekly_downloads: base.map_or(0, |b| b.weekly_downloads),
			likes: base.map_or(0, |b| b.likes),
			recent_likes_14d: base.map_or(0, |b| b.recent_likes_14d),
			views_14d: base.map_or(0, |b| b.views_14d),
			clicks_14d: base.map_or(0, |b| b.clicks_14d),
			verified_creator: row_i64(&r, "linked") == 1,
			..Default::default()
		};

		let sim = tag_similarity(&source_tags, &cand_tags);
		let quality = score_project(&signals);
		let same_owner_penalty = if owner == source_owner { 0.08 } else { 0.0 };
		let combined = if source_tags.is_empty() {
			quality - same_owner_penalty
		} else {
			0.62 * sim + 0.38 * quality - same_owner_penalty
		};
		scored.push((id, owner, sim > 0.0, combined));
	}

	/* prefer projects with real category overlap first, then backfill with top same-type projects if short */
	scored.sort_by(|a, b| {
		b.2.cmp(&a.2)
			.then(b.3.total_cmp(&a.3))
			.then(a.0.cmp(&b.0))
	});

	let selected_ids = select_diverse_ids(scored, safe_limit);

	if selected_ids.is_empty() {
		return Ok(Vec::new());
	}

	let ph = vec!["?"; selected_ids.len()].join(",");
	let detail_sql = format!(
		"SELECT p.id, p.slug, p.title, p.summary, p.icon_url, p.color, p.downloads, p.followers, \
		 p.created_at, p.updated_at, p.project_type, p.tags, \
		 u.id AS user_id, u.username, u.slug AS user_slug, u.avatar AS user_avatar, \
		 u.isVerified, u.active_profile_badge AS activeProfileBadge, \
		 o.id AS organization_id, o.slug AS organization_slug, o.name AS organization_name, \
		 o.icon_url AS organization_icon_url, o.summary AS organization_summary, \
		 cover.url AS cover_url, cover.featured AS cover_featured \
		 FROM projects p \
		 LEFT JOIN users u ON p.user_id = u.id \
		 LEFT JOIN organization_projects op ON op.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci \
		 LEFT JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci \
		 LEFT JOIN LATERAL ( \
		   SELECT pg.url, pg.featured FROM project_gallery pg \
		   WHERE pg.project_id = p.id AND pg.media_type = 'image' \
		   ORDER BY pg.ordering ASC, pg.id ASC LIMIT 1 \
		 ) cover ON TRUE \
		 WHERE p.id IN ({ph}) \
		 ORDER BY FIELD(p.id, {ph})"
	);
	let mut q = sqlx::query(&detail_sql);
	for id in selected_ids.iter().chain(selected_ids.iter()) {
		q = q.bind(id);
	}
	let detail_rows = q.fetch_all(&state.db).await?;

	let list: Vec<Value> = detail_rows
		.iter()
		.map(|r| {
			let org_slug = row_opt_str(r, "organization_slug");
			let owner = if let Some(oslug) = org_slug {
				json!({
					"id": row_opt_str(r, "organization_id"),
					"username": row_opt_str(r, "organization_name"),
					"slug": oslug,
					"avatar": row_opt_str(r, "organization_icon_url").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
					"summary": row_opt_str(r, "organization_summary").unwrap_or_default(),
					"isVerified": 0,
					"type": "organization",
					"profile_url": format!("/organization/{oslug}"),
				})
			} else {
				let uslug = row_str(r, "user_slug");
				json!({
					"id": row_i64(r, "user_id"),
					"username": row_str(r, "username"),
					"slug": uslug,
					"avatar": row_opt_str(r, "user_avatar").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
					"isVerified": row_i64(r, "isVerified"),
					"activeProfileBadge": row_opt_str(r, "activeProfileBadge"),
					"type": "user",
					"profile_url": format!("/user/{uslug}"),
				})
			};
			let gallery = match row_opt_str(r, "cover_url") {
				Some(u) => json!([{ "url": u, "featured": row_i64(r, "cover_featured") }]),
				None => json!([]),
			};
			json!({
				"id": row_str(r, "id"),
				"slug": row_str(r, "slug"),
				"title": row_str(r, "title"),
				"summary": row_opt_str(r, "summary").unwrap_or_default(),
				"icon_url": row_opt_str(r, "icon_url").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
				"color": row_opt_i64(r, "color"),
				"downloads": row_i64(r, "downloads"),
				"followers": row_i64(r, "followers"),
				"created_at": row_dt_iso(r, "created_at"),
				"updated_at": row_dt_iso(r, "updated_at"),
				"project_type": row_str(r, "project_type"),
				"tags": parse_tags_set(row_opt_str(r, "tags").as_deref()),
				"gallery": gallery,
				"owner": owner,
			})
		})
		.collect();

	let val = json!(&list);
	set_cache_json(&state.redis, &cache_key, &val, SIMILAR_CACHE_TTL_SECS).await;
	state.single_flight.set_cached(
		&cache_key,
		val,
		Duration::from_secs(SIMILAR_CACHE_TTL_SECS),
	);

	Ok(list)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn tag_similarity_prefers_more_overlap_and_primary_match() {
		let src = vec!["Magic".into(), "Adventure".into()];
		let exact = vec!["Magic".into(), "Adventure".into()];
		let partial = vec!["Adventure".into(), "Utility".into()];
		let none = vec!["Decoration".into()];

		assert_eq!(tag_similarity(&src, &none), 0.0);
		assert!(tag_similarity(&src, &exact) > tag_similarity(&src, &partial));
		assert!(tag_similarity(&src, &partial) > 0.0);
	}

	#[test]
	fn select_diverse_ids_caps_authors_then_backfills_to_limit() {
		let scored = vec![
			("shit1".into(), 1, true, 0.9),
			("shit2".into(), 1, true, 0.8),
			("shit3".into(), 1, true, 0.7),
			("shit4".into(), 1, true, 0.6),
			("poo".into(), 2, true, 0.5),
		];
		assert_eq!(
			select_diverse_ids(scored, 4),
			vec!["shit1", "shit2", "poo", "shit3"]
		);
	}
}