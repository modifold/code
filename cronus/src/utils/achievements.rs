use crate::clients::db::row_i64;
use chrono::Utc;
use sqlx::MySqlPool;

pub mod codes {
	pub const CREATOR: &str = "creator_badge";
	pub const FIRST_PROJECT: &str = "first_project";
	pub const DOWNLOADS_100: &str = "downloads_100";
	pub const DOWNLOADS_500: &str = "downloads_500";
	pub const DOWNLOADS_10000: &str = "downloads_10000";
	pub const HYPIXEL_STAFF: &str = "hypixel_staff";
	pub const HYTALE_MODDING: &str = "hytalemodding";
	pub const HYTALE_LINKED: &str = "hytale_linked";
}

const DOWNLOAD_THRESHOLDS: &[(i64, &str)] = &[
	(100, codes::DOWNLOADS_100),
	(500, codes::DOWNLOADS_500),
	(10_000, codes::DOWNLOADS_10000),
];

fn lock_name(user_id: i64, code: &str) -> String {
	format!("achievement:{user_id}:{code}")
}

pub async fn award_achievement_to_user(
	db: &MySqlPool,
	user_id: i64,
	code: &str,
	context_type: Option<&str>,
	context_id: Option<&str>,
	awarded_by_user_id: Option<i64>,
	note: Option<&str>,
) -> bool {
	if user_id <= 0 || code.is_empty() {
		return false;
	}

	let Ok(mut conn) = db.acquire().await else {
		return false;
	};

	let lname = lock_name(user_id, code);
	let acquired = sqlx::query("SELECT GET_LOCK(?, 5) AS lockAcquired")
		.bind(&lname)
		.fetch_optional(&mut *conn)
		.await
		.ok()
		.flatten()
		.map(|r| row_i64(&r, "lockAcquired") == 1)
		.unwrap_or(false);

	if !acquired {
		return false;
	}

	let now_secs = Utc::now().timestamp();
	let res = sqlx::query(
		"INSERT IGNORE INTO user_achievements \
		 (user_id, achievement_id, awarded_at, awarded_by_user_id, context_type, context_id, note) \
		 SELECT ?, a.id, ?, ?, ?, ?, ? \
		 FROM achievements a \
		 LEFT JOIN user_achievements ua ON ua.user_id = ? AND ua.achievement_id = a.id \
		 WHERE a.code = ? AND a.is_active = 1 AND ua.id IS NULL LIMIT 1",
	)
	.bind(user_id)
	.bind(now_secs)
	.bind(awarded_by_user_id)
	.bind(context_type)
	.bind(context_id)
	.bind(note)
	.bind(user_id)
	.bind(code)
	.execute(&mut *conn)
	.await;

	let _ = sqlx::query("SELECT RELEASE_LOCK(?)")
		.bind(&lname)
		.execute(&mut *conn)
		.await;

	res.map(|r| r.rows_affected() > 0).unwrap_or(false)
}

pub async fn award_first_approved_project_achievement(
	db: &MySqlPool,
	project_id: i64,
	user_id: i64,
	awarded_by_user_id: Option<i64>,
) -> bool {
	if project_id <= 0 || user_id <= 0 {
		return false;
	}
	let count = sqlx::query(
		"SELECT COUNT(*) AS approvedProjects FROM projects WHERE user_id = ? AND status = 'approved'",
	)
	.bind(user_id)
	.fetch_optional(db)
	.await
	.ok()
	.flatten()
	.map(|r| row_i64(&r, "approvedProjects"))
	.unwrap_or(0);

	if count != 1 {
		return false;
	}

	let pid_str = project_id.to_string();
	award_achievement_to_user(
		db,
		user_id,
		codes::FIRST_PROJECT,
		Some("project"),
		Some(&pid_str),
		awarded_by_user_id,
		None,
	)
	.await
}

pub async fn award_project_download_achievements(
	db: &MySqlPool,
	project_id: i64,
	user_id: i64,
	previous_total_downloads: i64,
	total_downloads: i64,
) -> Vec<String> {
	if project_id <= 0 || user_id <= 0 {
		return Vec::new();
	}
	let prev = previous_total_downloads.max(0);
	let total = total_downloads.max(0);
	let pid_str = project_id.to_string();
	let mut awarded = Vec::new();

	for &(min_downloads, code) in DOWNLOAD_THRESHOLDS {
		if prev >= min_downloads || total < min_downloads {
			continue;
		}
		if award_achievement_to_user(
			db,
			user_id,
			code,
			Some("project"),
			Some(&pid_str),
			None,
			None,
		)
		.await
		{
			awarded.push(code.to_string());
		}
	}

	awarded
}