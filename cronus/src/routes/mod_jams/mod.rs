pub mod crud;
pub mod entries;

use crate::{
	clients::db::{row_i64, row_opt_str, row_str},
	error::AppError,
	middleware::project_access::{get_user_role, is_moderator_role},
	utils::sanitize::{sanitize_external_url, sanitize_plain_text},
};
use actix_web::web;
use chrono::{NaiveDateTime, Utc};
use serde_json::{json, Value};
use sqlx::{MySqlPool, Row};
use std::collections::HashMap;

pub const DEFAULT_JAM_AVATAR: &str = "https://modifold.com/images/no-project-icon.svg";

pub const PARTICIPANTS_COUNT_SELECT: &str = "(SELECT COUNT(*) FROM mod_jam_participants mjp WHERE mjp.jam_id = mj.id) \
	+ (SELECT COUNT(*) FROM mod_jam_submissions mjsp WHERE mjsp.jam_id = mj.id AND mjsp.status = 'submitted' \
	AND NOT EXISTS (SELECT 1 FROM mod_jam_participants existing_mjp WHERE existing_mjp.jam_id = mjsp.jam_id AND existing_mjp.user_id = mjsp.submitter_user_id))";

pub fn parse_json_object(raw: Option<&str>) -> serde_json::Map<String, Value> {
	let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
		return serde_json::Map::new();
	};
	serde_json::from_str::<Value>(s)
		.ok()
		.and_then(|v| v.as_object().cloned())
		.unwrap_or_default()
}

pub fn normalize_links(val: &Value) -> serde_json::Map<String, Value> {
	let obj = match val {
		Value::Object(m) => m.clone(),
		Value::String(s) => parse_json_object(Some(s)),
		_ => serde_json::Map::new(),
	};
	let mut out = serde_json::Map::new();
	for (k, v) in obj {
		let clean_k: String = sanitize_plain_text(&k, false)
			.to_lowercase()
			.chars()
			.filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
			.take(24)
			.collect();
		let url_raw = v.as_str().unwrap_or("");
		if !clean_k.is_empty() {
			if let Some(safe) = sanitize_external_url(url_raw) {
				out.insert(clean_k, Value::String(safe));
			}
		}
	}
	out
}

pub fn parse_naive_dt(raw: Option<&str>) -> Option<NaiveDateTime> {
	let s = raw?.trim();
	if s.is_empty() {
		return None;
	}
	for fmt in [
		"%Y-%m-%dT%H:%M:%S",
		"%Y-%m-%d %H:%M:%S",
		"%Y-%m-%dT%H:%M",
		"%Y-%m-%d %H:%M",
		"%Y-%m-%dT%H:%M:%SZ",
		"%Y-%m-%dT%H:%M:%S%.fZ",
	] {
		if let Ok(dt) = NaiveDateTime::parse_from_str(s, fmt) {
			return Some(dt);
		}
	}
	if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
		return Some(dt.naive_utc());
	}
	None
}

pub fn format_mysql_dt(dt: NaiveDateTime) -> String {
	dt.format("%Y-%m-%d %H:%M:%S").to_string()
}

pub fn format_response_dt(raw: Option<&str>) -> Option<String> {
	let dt = parse_naive_dt(raw)?;
	Some(dt.format("%Y-%m-%dT%H:%M:%S").to_string())
}

pub struct JamRow {
	pub id: String,
	pub slug: String,
	pub title: String,
	pub summary: String,
	pub description: String,
	pub rules: String,
	pub avatar_url: Option<String>,
	pub cover_url: Option<String>,
	pub color: Option<i64>,
	pub external_links: Option<String>,
	pub status: String,
	pub starts_at: Option<String>,
	pub submissions_start_at: Option<String>,
	pub submissions_end_at: Option<String>,
	pub voting_starts_at: Option<String>,
	pub voting_end_at: Option<String>,
	pub vote_limit: i64,
	pub created_at: Option<String>,
	pub updated_at: Option<String>,
	pub rejection_reason: Option<String>,
	pub owner_user_id: i64,
	pub owner_username: Option<String>,
	pub owner_slug: Option<String>,
	pub owner_avatar: Option<String>,
	pub owner_is_verified: i64,
	pub owner_active_profile_badge: Option<String>,
	pub participants_count: i64,
	pub submissions_count: i64,
	pub votes_count: i64,
}

impl JamRow {
	pub fn from_row(r: &sqlx::mysql::MySqlRow) -> Self {
		let color = r.try_get::<Option<i64>, _>("color").ok().flatten();
		Self {
			id: row_str(r, "id"),
			slug: row_str(r, "slug"),
			title: row_str(r, "title"),
			summary: row_opt_str(r, "summary").unwrap_or_default(),
			description: row_opt_str(r, "description").unwrap_or_default(),
			rules: row_opt_str(r, "rules").unwrap_or_default(),
			avatar_url: row_opt_str(r, "avatar_url"),
			cover_url: row_opt_str(r, "cover_url"),
			color,
			external_links: row_opt_str(r, "external_links"),
			status: row_str(r, "status"),
			starts_at: row_opt_str(r, "starts_at_str"),
			submissions_start_at: row_opt_str(r, "submissions_start_at_str"),
			submissions_end_at: row_opt_str(r, "submissions_end_at_str"),
			voting_starts_at: row_opt_str(r, "voting_starts_at_str"),
			voting_end_at: row_opt_str(r, "voting_end_at_str"),
			vote_limit: row_i64(r, "vote_limit").max(1),
			created_at: row_opt_str(r, "created_at_str"),
			updated_at: row_opt_str(r, "updated_at_str"),
			rejection_reason: row_opt_str(r, "rejection_reason"),
			owner_user_id: row_i64(r, "owner_user_id"),
			owner_username: row_opt_str(r, "owner_username"),
			owner_slug: row_opt_str(r, "owner_slug"),
			owner_avatar: row_opt_str(r, "owner_avatar"),
			owner_is_verified: row_i64(r, "owner_isVerified"),
			owner_active_profile_badge: row_opt_str(r, "owner_activeProfileBadge"),
			participants_count: row_i64(r, "participants_count"),
			submissions_count: row_i64(r, "submissions_count"),
			votes_count: row_i64(r, "votes_count"),
		}
	}

	pub fn compute_lifecycle(&self) -> String {
		if self.status != "approved" {
			return self.status.clone();
		}
		let now = Utc::now().naive_utc();
		let Some(starts_at) = parse_naive_dt(self.starts_at.as_deref()) else {
			return "draft".to_string();
		};
		let subs_start = parse_naive_dt(
			self.submissions_start_at
				.as_deref()
				.or(self.starts_at.as_deref()),
		)
		.unwrap_or(starts_at);
		let Some(subs_end) = parse_naive_dt(self.submissions_end_at.as_deref()) else {
			return "draft".to_string();
		};
		let vote_start = parse_naive_dt(
			self.voting_starts_at
				.as_deref()
				.or(self.submissions_end_at.as_deref()),
		)
		.unwrap_or(subs_end);
		let Some(vote_end) = parse_naive_dt(self.voting_end_at.as_deref()) else {
			return "draft".to_string();
		};

		if now < starts_at {
			"upcoming".to_string()
		} else if now < subs_start {
			"running".to_string()
		} else if now <= subs_end {
			"submissions_open".to_string()
		} else if now < vote_start {
			"voting_pending".to_string()
		} else if now <= vote_end {
			"voting_open".to_string()
		} else {
			"completed".to_string()
		}
	}

	pub fn to_json(&self, user_joined: bool) -> Value {
		let links = Value::Object(parse_json_object(self.external_links.as_deref()));
		let owner = if let Some(ref oslug) = self.owner_slug {
			json!({
				"id": self.owner_user_id,
				"username": self.owner_username,
				"slug": oslug,
				"avatar": self.owner_avatar,
				"isVerified": self.owner_is_verified,
				"activeProfileBadge": self.owner_active_profile_badge,
			})
		} else {
			Value::Null
		};

		json!({
			"id": self.id,
			"slug": self.slug,
			"title": self.title,
			"summary": self.summary,
			"description": self.description,
			"rules": self.rules,
			"avatar_url": self.avatar_url.as_deref().filter(|s| !s.is_empty()).unwrap_or(DEFAULT_JAM_AVATAR),
			"cover_url": self.cover_url,
			"color": self.color,
			"external_links": links,
			"status": self.status,
			"lifecycle": self.compute_lifecycle(),
			"starts_at": format_response_dt(self.starts_at.as_deref()),
			"submissions_start_at": format_response_dt(self.submissions_start_at.as_deref().or(self.starts_at.as_deref())),
			"submissions_end_at": format_response_dt(self.submissions_end_at.as_deref()),
			"voting_starts_at": format_response_dt(self.voting_starts_at.as_deref().or(self.submissions_end_at.as_deref())),
			"voting_end_at": format_response_dt(self.voting_end_at.as_deref()),
			"vote_limit": self.vote_limit,
			"created_at": format_response_dt(self.created_at.as_deref()),
			"updated_at": format_response_dt(self.updated_at.as_deref()),
			"rejection_reason": self.rejection_reason,
			"participants_count": self.participants_count,
			"user_joined": user_joined,
			"owner": owner,
			"submissions_count": self.submissions_count,
			"votes_count": self.votes_count,
		})
	}
}

pub const JAM_SELECT_COLS: &str = "mj.id, mj.slug, mj.title, mj.summary, mj.description, mj.rules, \
	mj.avatar_url, mj.cover_url, mj.color, mj.external_links, mj.status, mj.vote_limit, \
	mj.rejection_reason, mj.owner_user_id, \
	DATE_FORMAT(mj.starts_at, '%Y-%m-%dT%H:%i:%s') AS starts_at_str, \
	DATE_FORMAT(mj.submissions_start_at, '%Y-%m-%dT%H:%i:%s') AS submissions_start_at_str, \
	DATE_FORMAT(mj.submissions_end_at, '%Y-%m-%dT%H:%i:%s') AS submissions_end_at_str, \
	DATE_FORMAT(mj.voting_starts_at, '%Y-%m-%dT%H:%i:%s') AS voting_starts_at_str, \
	DATE_FORMAT(mj.voting_end_at, '%Y-%m-%dT%H:%i:%s') AS voting_end_at_str, \
	DATE_FORMAT(mj.created_at, '%Y-%m-%dT%H:%i:%s') AS created_at_str, \
	DATE_FORMAT(mj.updated_at, '%Y-%m-%dT%H:%i:%s') AS updated_at_str, \
	u.username AS owner_username, u.slug AS owner_slug, u.avatar AS owner_avatar, \
	u.isVerified AS owner_isVerified, u.active_profile_badge AS owner_activeProfileBadge";

pub async fn get_jam_by_slug(db: &MySqlPool, slug: &str) -> Result<Option<JamRow>, AppError> {
	let sql = format!(
		"SELECT {JAM_SELECT_COLS}, \
		 (SELECT COUNT(*) FROM mod_jam_submissions mjs WHERE mjs.jam_id = mj.id AND mjs.status = 'submitted') AS submissions_count, \
		 {PARTICIPANTS_COUNT_SELECT} AS participants_count, \
		 (SELECT COALESCE(SUM(COALESCE(mjv.vote_weight, 1)), 0) FROM mod_jam_votes mjv WHERE mjv.jam_id = mj.id) AS votes_count \
		 FROM mod_jams mj \
		 LEFT JOIN users u ON u.id = mj.owner_user_id \
		 WHERE mj.slug = ? LIMIT 1"
	);
	let row = sqlx::query(&sql).bind(slug).fetch_optional(db).await?;
	Ok(row.map(|r| JamRow::from_row(&r)))
}

pub async fn require_jam_owner_or_mod(
	db: &MySqlPool,
	jam: &JamRow,
	user_id: i64,
) -> Result<(), AppError> {
	if jam.owner_user_id == user_id {
		return Ok(());
	}
	let role = get_user_role(db, user_id).await?;
	if is_moderator_role(role.as_deref()) {
		return Ok(());
	}
	Err(AppError::forbidden("Unauthorized"))
}

pub async fn get_jam_jury(db: &MySqlPool, jam_id: &str) -> Result<Vec<Value>, AppError> {
	let rows = sqlx::query(
		"SELECT mjj.id, mjj.user_id, DATE_FORMAT(mjj.created_at, '%Y-%m-%dT%H:%i:%s') AS created_at_str, \
		 u.username, u.slug, u.avatar, u.isVerified, u.active_profile_badge AS activeProfileBadge \
		 FROM mod_jam_jury mjj LEFT JOIN users u ON u.id = mjj.user_id \
		 WHERE mjj.jam_id = ? ORDER BY mjj.created_at ASC",
	)
	.bind(jam_id)
	.fetch_all(db)
	.await?;

	Ok(rows
		.iter()
		.map(|r| {
			let uid = row_i64(r, "user_id");
			json!({
				"id": row_i64(r, "id"),
				"user_id": uid,
				"created_at": row_opt_str(r, "created_at_str"),
				"user": {
					"id": uid,
					"username": row_opt_str(r, "username"),
					"slug": row_opt_str(r, "slug"),
					"avatar": row_opt_str(r, "avatar"),
					"isVerified": row_i64(r, "isVerified"),
					"activeProfileBadge": row_opt_str(r, "activeProfileBadge"),
				}
			})
		})
		.collect())
}

pub async fn get_jam_nominations(db: &MySqlPool, jam_id: &str) -> Result<Vec<Value>, AppError> {
	let rows = sqlx::query(
		"SELECT id, jam_id, title, description, sort_order, \
		 DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%s') AS created_at_str, \
		 DATE_FORMAT(updated_at, '%Y-%m-%dT%H:%i:%s') AS updated_at_str \
		 FROM mod_jam_nominations WHERE jam_id = ? ORDER BY sort_order ASC, created_at ASC",
	)
	.bind(jam_id)
	.fetch_all(db)
	.await?;

	Ok(rows
		.iter()
		.map(|r| {
			json!({
				"id": row_i64(r, "id"),
				"jam_id": row_str(r, "jam_id"),
				"title": row_str(r, "title"),
				"description": row_opt_str(r, "description").unwrap_or_default(),
				"sort_order": row_i64(r, "sort_order"),
				"created_at": row_opt_str(r, "created_at_str"),
				"updated_at": row_opt_str(r, "updated_at_str"),
			})
		})
		.collect())
}

pub async fn get_submissions(
	db: &MySqlPool,
	jam_id: &str,
	user_id: Option<i64>,
	results_only: bool,
) -> Result<Vec<Value>, AppError> {
	let order = if results_only {
		"votes_count DESC, mjs.created_at ASC"
	} else {
		"mjs.created_at ASC"
	};
	let sql = format!(
		"SELECT mjs.id, mjs.jam_id, mjs.project_id, mjs.submitter_user_id, mjs.status, \
		 DATE_FORMAT(mjs.created_at, '%Y-%m-%dT%H:%i:%s') AS created_at_str, \
		 p.slug AS project_slug, p.title AS project_title, p.summary AS project_summary, p.icon_url AS project_icon_url, \
		 p.downloads AS project_downloads, p.followers AS project_followers, \
		 DATE_FORMAT(p.updated_at, '%Y-%m-%dT%H:%i:%s') AS project_updated_at_str, \
		 p.tags AS project_tags, p.color AS project_color, \
		 u.username AS submitter_username, u.slug AS submitter_slug, u.avatar AS submitter_avatar, \
		 u.isVerified AS submitter_isVerified, u.active_profile_badge AS submitter_activeProfileBadge, \
		 COALESCE(SUM(COALESCE(mjv.vote_weight, 1)), 0) AS votes_count, \
		 (SELECT user_vote.submission_id FROM mod_jam_votes user_vote \
		  WHERE user_vote.jam_id = mjs.jam_id AND user_vote.user_id = ? AND COALESCE(user_vote.nomination_id, 0) = 0 LIMIT 1) AS user_voted_submission_id \
		 FROM mod_jam_submissions mjs \
		 LEFT JOIN projects p ON p.id = mjs.project_id \
		 LEFT JOIN users u ON u.id = mjs.submitter_user_id \
		 LEFT JOIN mod_jam_votes mjv ON mjv.submission_id = mjs.id \
		 WHERE mjs.jam_id = ? AND mjs.status = 'submitted' \
		 GROUP BY mjs.id \
		 ORDER BY {order}"
	);
	let rows = sqlx::query(&sql)
		.bind(user_id)
		.bind(jam_id)
		.fetch_all(db)
		.await?;

	let nom_vote_rows = sqlx::query(
		"SELECT submission_id, COALESCE(nomination_id, 0) AS nomination_id, \
		 COALESCE(SUM(COALESCE(vote_weight, 1)), 0) AS votes_count \
		 FROM mod_jam_votes WHERE jam_id = ? GROUP BY submission_id, COALESCE(nomination_id, 0)",
	)
	.bind(jam_id)
	.fetch_all(db)
	.await?;

	let mut nom_scores: HashMap<i64, serde_json::Map<String, Value>> = HashMap::new();
	for r in nom_vote_rows {
		let sid = row_i64(&r, "submission_id");
		let nid = row_i64(&r, "nomination_id").to_string();
		let cnt = row_i64(&r, "votes_count");
		nom_scores.entry(sid).or_default().insert(nid, json!(cnt));
	}

	let mut user_votes_map: HashMap<i64, Vec<Value>> = HashMap::new();
	if let Some(uid) = user_id {
		let uv_rows = sqlx::query(
			"SELECT submission_id, COALESCE(nomination_id, 0) AS nomination_id \
			 FROM mod_jam_votes WHERE jam_id = ? AND user_id = ?",
		)
		.bind(jam_id)
		.bind(uid)
		.fetch_all(db)
		.await?;
		for r in uv_rows {
			let sid = row_i64(&r, "submission_id");
			let nid = row_i64(&r, "nomination_id");
			user_votes_map
				.entry(sid)
				.or_default()
				.push(json!({ "nomination_id": nid }));
		}
	}
	let has_any_vote = user_id.is_some() && !user_votes_map.is_empty();

	Ok(rows
		.iter()
		.map(|r| {
			let sid = row_i64(r, "id");
			let votes_count = row_i64(r, "votes_count");
			let followers_raw = row_i64(r, "project_followers");
			let user_voted_sid = r
				.try_get::<Option<i64>, _>("user_voted_submission_id")
				.ok()
				.flatten();
			let user_voted_this =
				user_votes_map.contains_key(&sid) || user_voted_sid == Some(sid);
			let tags: Vec<String> = row_opt_str(r, "project_tags")
				.unwrap_or_default()
				.split(',')
				.map(str::trim)
				.filter(|s| !s.is_empty())
				.map(str::to_string)
				.collect();
			let proj_color = r.try_get::<Option<i64>, _>("project_color").ok().flatten();
			json!({
				"id": sid,
				"project_id": row_str(r, "project_id"),
				"project": {
					"id": row_str(r, "project_id"),
					"slug": row_opt_str(r, "project_slug"),
					"title": row_opt_str(r, "project_title"),
					"summary": row_opt_str(r, "project_summary"),
					"icon_url": row_opt_str(r, "project_icon_url").filter(|s| !s.is_empty()).unwrap_or_else(|| DEFAULT_JAM_AVATAR.to_string()),
					"downloads": row_i64(r, "project_downloads"),
					"followers": if followers_raw > 0 { followers_raw } else { votes_count },
					"updated_at": row_opt_str(r, "project_updated_at_str"),
					"tags": tags,
					"color": proj_color,
				},
				"submitter": {
					"id": row_i64(r, "submitter_user_id"),
					"username": row_opt_str(r, "submitter_username"),
					"slug": row_opt_str(r, "submitter_slug"),
					"avatar": row_opt_str(r, "submitter_avatar"),
					"isVerified": row_i64(r, "submitter_isVerified"),
					"activeProfileBadge": row_opt_str(r, "submitter_activeProfileBadge"),
				},
				"votes_count": votes_count,
				"nomination_votes": Value::Object(nom_scores.get(&sid).cloned().unwrap_or_default()),
				"user_voted_submission_id": user_voted_sid,
				"user_votes": user_votes_map.get(&sid).cloned().unwrap_or_default(),
				"user_voted_this_submission": user_voted_this,
				"has_user_vote_in_jam": has_any_vote,
				"created_at": row_opt_str(r, "created_at_str"),
			})
		})
		.collect())
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(crud::moderation_jams)
		.service(crud::my_jams)
		.service(crud::list_jams)
		.service(crud::create_jam)
		.service(crud::get_jam)
		.service(crud::update_jam)
		.service(crud::submit_review)
		.service(crud::moderate_jam)
		.service(entries::add_nomination)
		.service(entries::update_nomination)
		.service(entries::delete_nomination)
		.service(entries::add_jury)
		.service(entries::remove_jury)
		.service(entries::join_jam)
		.service(entries::submit_project)
		.service(entries::withdraw_submission)
		.service(entries::vote_submission)
		.service(entries::delete_vote)
		.service(entries::get_results);
}