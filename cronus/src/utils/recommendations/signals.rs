use super::base_cache::get_base_signals;
use crate::{
	clients::db::{row_i64, row_str},
	error::AppError,
	state::AppState,
	utils::project_search::PUBLIC_PROJECT_CONDITION,
};
use chrono::Utc;
use std::collections::{HashMap, HashSet};

const VIEWER_LIKES_HISTORY_LIMIT: i64 = 40;
const VIEWER_SUBS_LIMIT: i64 = 200;
const MAX_CLIENT_TAGS: usize = 12;
const MAX_SKIPPED_PROJECTS: usize = 40;
const LIKE_DECAY_DAYS: f64 = 45.0;
const CLIENT_TASTE_SCALE: f64 = 0.7;

#[derive(Clone, Debug, Default)]
pub struct ViewerContext {
	pub viewer_id: i64,
	pub client_tags: Vec<(String, f64)>,
	pub skipped_projects: HashMap<String, u32>,
}

impl ViewerContext {
	pub fn from_params(viewer_id: i64, taste_raw: Option<&str>, skipped_raw: Option<&str>) -> Self {
		let client_tags = parse_client_tags(taste_raw);
		let skipped_projects = parse_skipped_projects(skipped_raw);
		Self {
			viewer_id,
			client_tags,
			skipped_projects,
		}
	}

	pub fn has_personal_signals(&self) -> bool {
		self.viewer_id > 0 || !self.client_tags.is_empty() || !self.skipped_projects.is_empty()
	}

	/*
		short key to separate snapshots for guests and users with different tastes
	*/
	pub fn scope_key(&self) -> String {
		if !self.has_personal_signals() {
			return "anon".to_owned();
		}
		let mut parts = Vec::new();
		if self.viewer_id > 0 {
			parts.push(format!("u:{}", self.viewer_id));
		}
		if !self.client_tags.is_empty() {
			let mut tags: Vec<String> = self
				.client_tags
				.iter()
				.map(|(t, w)| format!("{t}:{}", (w * 10.0).round() as i64))
				.collect();
			tags.sort();
			parts.push(format!("t:{}", tags.join(",")));
		}
		if !self.skipped_projects.is_empty() {
			let mut skips: Vec<String> = self
				.skipped_projects
				.iter()
				.map(|(id, c)| format!("{id}:{c}"))
				.collect();
			skips.sort();
			parts.push(format!("s:{}", skips.join(",")));
		}
		parts.join("|")
	}
}

fn parse_client_tags(raw: Option<&str>) -> Vec<(String, f64)> {
	let Some(raw) = raw else {
		return Vec::new();
	};
	let mut merged: HashMap<String, f64> = HashMap::new();
	for chunk in raw.split(',').take(MAX_CLIENT_TAGS * 2) {
		let trimmed = chunk.trim();
		if trimmed.is_empty() {
			continue;
		}
		let (name, weight) = match trimmed.rsplit_once(':') {
			Some((n, w)) => (n.trim(), w.trim().parse::<f64>().unwrap_or(0.5)),
			None => (trimmed, 0.5),
		};
		if name.is_empty() || name.len() > 64 {
			continue;
		}
		let key = name.to_lowercase();
		let clamped = weight.clamp(0.05, 1.0);
		let entry = merged.entry(key).or_insert(0.0);
		if clamped > *entry {
			*entry = clamped;
		}
		if merged.len() >= MAX_CLIENT_TAGS {
			break;
		}
	}
	merged.into_iter().collect()
}

fn parse_skipped_projects(raw: Option<&str>) -> HashMap<String, u32> {
	let Some(raw) = raw else {
		return HashMap::new();
	};
	let mut map = HashMap::new();
	for chunk in raw.split(',').take(MAX_SKIPPED_PROJECTS * 2) {
		let trimmed = chunk.trim();
		if trimmed.is_empty() {
			continue;
		}
		let (id, count) = match trimmed.rsplit_once(':') {
			Some((id, c)) => (id.trim(), c.trim().parse::<u32>().unwrap_or(1)),
			None => (trimmed, 1),
		};
		if id.is_empty() || id.len() > 64 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
			continue;
		}
		map.insert(id.to_owned(), count.clamp(1, 6));
		if map.len() >= MAX_SKIPPED_PROJECTS {
			break;
		}
	}
	map
}

#[derive(Clone, Debug, Default)]
pub struct ProjectSignals {
	pub age_days: i64,
	pub release_age_days: Option<i64>,
	pub releases_30d: i64,
	pub total_downloads: i64,
	pub weekly_downloads: i64,
	pub likes: i64,
	pub recent_likes_14d: i64,
	pub views_14d: i64,
	pub clicks_14d: i64,
	pub verified_creator: bool,
	pub tag_affinity: f64,
	pub author_affinity: bool,
	pub subscribed_author: bool,
	pub already_liked: bool,
	pub is_own_project: bool,
	pub viewer_skip_count: u32,
}

#[derive(Clone, Debug)]
pub struct CandidateRow {
	pub id: String,
	pub owner_id: i64,
	pub primary_tag: String,
	pub relevance: usize,
	pub signals: ProjectSignals,
}

#[derive(Default)]
pub struct ViewerAffinity {
	tag_weights: HashMap<String, f64>,
	liked_authors: HashSet<i64>,
	subscribed_authors: HashSet<i64>,
	liked_projects: HashSet<String>,
	skipped_projects: HashMap<String, u32>,
}

impl ViewerAffinity {
	pub fn tag_score(&self, tags_csv: &str) -> f64 {
		let mut best = 0.0_f64;
		for tag in tags_csv.split(',').map(str::trim).filter(|s| !s.is_empty()) {
			if let Some(&weight) = self.tag_weights.get(&tag.to_lowercase()) {
				best = best.max(weight);
			}
		}
		best.clamp(0.0, 1.0)
	}

	pub fn likes_author(&self, owner_id: i64) -> bool {
		self.liked_authors.contains(&owner_id)
	}

	pub fn subscribes_author(&self, owner_id: i64) -> bool {
		self.subscribed_authors.contains(&owner_id)
	}

	pub fn liked_project(&self, project_id: &str) -> bool {
		self.liked_projects.contains(project_id)
	}

	pub fn skip_count(&self, project_id: &str) -> u32 {
		self.skipped_projects.get(project_id).copied().unwrap_or(0)
	}
}

pub async fn load_viewer_affinity(
	state: &AppState,
	ctx: &ViewerContext,
) -> Result<ViewerAffinity, AppError> {
	let mut raw_tags: HashMap<String, f64> = HashMap::new();
	let mut liked_authors = HashSet::new();
	let mut subscribed_authors = HashSet::new();
	let mut liked_projects = HashSet::new();

	if ctx.viewer_id > 0 {
		let taste_sql = format!(
			"SELECT p.tags, p.user_id, l.created_at \
			 FROM project_likes l \
			 INNER JOIN projects p ON p.id = l.project_id \
			 WHERE l.user_id = ? AND {PUBLIC_PROJECT_CONDITION} \
			 ORDER BY l.created_at DESC \
			 LIMIT {VIEWER_LIKES_HISTORY_LIMIT}"
		);
		let liked_ids_sql = "SELECT project_id FROM project_likes WHERE user_id = ? LIMIT 500";
		let subs_sql = format!(
			"SELECT userid FROM subs WHERE author_id = ? AND userid <> ? LIMIT {VIEWER_SUBS_LIMIT}"
		);
		let (rows_res, liked_res, subs_res) = tokio::join!(
			sqlx::query(&taste_sql).bind(ctx.viewer_id).fetch_all(&state.db),
			sqlx::query(liked_ids_sql).bind(ctx.viewer_id).fetch_all(&state.db),
			sqlx::query(&subs_sql).bind(ctx.viewer_id).bind(ctx.viewer_id).fetch_all(&state.db),
		);
		let rows = rows_res?;
		liked_projects = liked_res?
			.into_iter()
			.map(|r| row_str(&r, "project_id"))
			.collect();
		subscribed_authors = subs_res?
			.into_iter()
			.map(|r| row_i64(&r, "userid"))
			.filter(|&uid| uid > 0)
			.collect();

		let now_ts = Utc::now().timestamp();
		for row in rows {
			let owner = row_i64(&row, "user_id");
			if owner > 0 && owner != ctx.viewer_id {
				liked_authors.insert(owner);
			}
			let liked_at = row_i64(&row, "created_at");
			let age_days = ((now_ts - liked_at).max(0) as f64) / 86_400.0;
			let decay = (-age_days / LIKE_DECAY_DAYS).exp().max(0.25);
			for tag in row_str(&row, "tags")
				.split(',')
				.map(str::trim)
				.filter(|s| !s.is_empty())
			{
				*raw_tags.entry(tag.to_lowercase()).or_insert(0.0) += decay;
			}
		}
	}

	/*
		blend in recent client-side interests (clicks, views, downloads)
		works for guests and complements likes for signed-in users
	*/
	for (tag, weight) in &ctx.client_tags {
		*raw_tags.entry(tag.to_lowercase()).or_insert(0.0) += weight * CLIENT_TASTE_SCALE;
	}

	let max_weight = raw_tags.values().copied().fold(0.0_f64, f64::max);
	let tag_weights = if max_weight > 0.0 {
		raw_tags
			.into_iter()
			.map(|(tag, w)| (tag, (w / max_weight).sqrt().clamp(0.0, 1.0)))
			.collect()
	} else {
		HashMap::new()
	};

	Ok(ViewerAffinity {
		tag_weights,
		liked_authors,
		subscribed_authors,
		liked_projects,
		skipped_projects: ctx.skipped_projects.clone(),
	})
}

/*
	lightweight query over projects + users without heavy joins on likes or versions
	aggregates come from base_signals cache while viewer affinity loads in parallel
*/
pub async fn load_candidates(
	state: &AppState,
	filters_sql: &str,
	binds: &[String],
	viewer_ctx: &ViewerContext,
	search: &str,
	search_matches: &[String],
) -> Result<Vec<CandidateRow>, AppError> {
	let sql = format!(
		"SELECT p.id, p.user_id, p.tags, COALESCE(p.downloads, 0) AS total_downloads, \
		 LOWER(p.title) = LOWER(?) OR LOWER(p.slug) = LOWER(?) AS exact_match, \
		 LOCATE(LOWER(?), LOWER(p.title)) AS title_match, \
		 DATEDIFF(NOW(), p.created_at) AS age_days, \
		 (u.hytale_sub <> '' AND u.hytale_profile_uuid <> '' AND u.hytale_linked_at > 0) AS linked \
		 FROM projects p \
		 INNER JOIN users u ON u.id = p.user_id \
		 {filters_sql}"
	);

	let mut query = sqlx::query(&sql).bind(search).bind(search).bind(search);
	for v in binds {
		query = query.bind(v);
	}

	let viewer_fut = async {
		if search.is_empty() {
			load_viewer_affinity(state, viewer_ctx).await
		} else {
			Ok(ViewerAffinity::default())
		}
	};

	let (rows_res, base_res, affinity_res) = tokio::join!(
		query.fetch_all(&state.db),
		get_base_signals(state),
		viewer_fut,
	);
	let rows = rows_res?;
	let base_signals = base_res?;
	let affinity = affinity_res?;

	let positions: HashMap<&str, usize> = search_matches
		.iter()
		.enumerate()
		.map(|(i, id)| (id.as_str(), i))
		.collect();

	let mut candidates = Vec::with_capacity(rows.len());
	for row in rows {
		let id = row_str(&row, "id");
		let owner_id = row_i64(&row, "user_id");
		let tags = row_str(&row, "tags");
		let base = base_signals.get(&id);
		let is_browse = search.is_empty();

		let signals = ProjectSignals {
			age_days: row_i64(&row, "age_days"),
			release_age_days: base.and_then(|b| b.release_age_days),
			releases_30d: base.map_or(0, |b| b.releases_30d),
			total_downloads: row_i64(&row, "total_downloads"),
			weekly_downloads: base.map_or(0, |b| b.weekly_downloads),
			likes: base.map_or(0, |b| b.likes),
			recent_likes_14d: base.map_or(0, |b| b.recent_likes_14d),
			views_14d: base.map_or(0, |b| b.views_14d),
			clicks_14d: base.map_or(0, |b| b.clicks_14d),
			verified_creator: row_i64(&row, "linked") == 1,
			tag_affinity: if is_browse { affinity.tag_score(&tags) } else { 0.0 },
			author_affinity: is_browse && affinity.likes_author(owner_id),
			subscribed_author: is_browse && affinity.subscribes_author(owner_id),
			already_liked: is_browse && affinity.liked_project(&id),
			is_own_project: is_browse && viewer_ctx.viewer_id > 0 && owner_id == viewer_ctx.viewer_id,
			viewer_skip_count: if is_browse { affinity.skip_count(&id) } else { 0 },
		};

		let relevance = if is_browse || row_i64(&row, "exact_match") == 1 {
			0
		} else if let Some(&i) = positions.get(id.as_str()) {
			i + 1
		} else {
			match row_i64(&row, "title_match") {
				1 => 1,
				0 => 3,
				_ => 2,
			}
		};

		let primary_tag = tags
			.split(',')
			.map(str::trim)
			.find(|s| !s.is_empty())
			.unwrap_or("")
			.to_owned();

		candidates.push(CandidateRow {
			id,
			owner_id,
			primary_tag,
			relevance,
			signals,
		});
	}

	Ok(candidates)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn parses_and_sanitizes_client_taste_and_skips() {
		let ctx = ViewerContext::from_params(
			0,
			Some("Magic:1.5,Adventure:0.4, ,Decoration:0.01"),
			Some("abc123:2,bad id!:5,xyz-9:99"),
		);
		assert!(ctx.has_personal_signals());
		assert_eq!(ctx.client_tags.len(), 3);
		assert_eq!(ctx.skipped_projects.get("abc123"), Some(&2));
		assert_eq!(ctx.skipped_projects.get("xyz-9"), Some(&6));
		assert!(!ctx.skipped_projects.contains_key("bad id!"));
	}
}