use crate::clients::db::row_str;
use sqlx::MySqlPool;
use std::collections::HashSet;

pub const ALL_PROFILE_BADGE_CODES: &[&str] = &[
	"staff",
	"creator_badge",
	"hypixel_staff",
	"first_project",
	"hytalemodjam_2026",
	"hytalemodding",
	"hytale_linked",
	"downloads_100",
	"downloads_500",
	"downloads_10000",
];

pub fn normalize_profile_badge_code(value: Option<&str>) -> Option<String> {
	let s = value?.trim();
	if s.is_empty() {
		return None;
	}
	if ALL_PROFILE_BADGE_CODES.contains(&s) {
		Some(s.to_string())
	} else {
		None
	}
}

pub fn is_staff_role(role: Option<&str>) -> bool {
	matches!(role, Some("admin") | Some("moderator") | Some("staff"))
}

pub async fn get_unlocked_profile_badges(
	db: &MySqlPool,
	user_id: i64,
	is_verified: bool,
	role: Option<&str>,
) -> Vec<String> {
	if user_id <= 0 {
		return Vec::new();
	}
	let mut unlocked = Vec::new();
	if is_verified {
		unlocked.push("creator_badge".to_string());
	}
	if is_staff_role(role) {
		unlocked.push("staff".to_string());
	}

	let rows = sqlx::query(
		"SELECT a.code FROM user_achievements ua \
		 INNER JOIN achievements a ON a.id = ua.achievement_id \
		 WHERE ua.user_id = ? AND a.is_active = 1",
	)
	.bind(user_id)
	.fetch_all(db)
	.await
	.unwrap_or_default();

	let awarded: HashSet<String> = rows.iter().map(|r| row_str(r, "code")).collect();
	for &code in ALL_PROFILE_BADGE_CODES {
		if awarded.contains(code) && !unlocked.iter().any(|c| c == code) {
			unlocked.push(code.to_string());
		}
	}

	unlocked
}

pub async fn get_visible_profile_badge(
	db: &MySqlPool,
	user_id: i64,
	is_verified: bool,
	role: Option<&str>,
	active_profile_badge: Option<&str>,
) -> Option<String> {
	let active = normalize_profile_badge_code(active_profile_badge)?;
	let unlocked = get_unlocked_profile_badges(db, user_id, is_verified, role).await;
	if unlocked.contains(&active) {
		Some(active)
	} else {
		None
	}
}