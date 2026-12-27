use crate::{
	middleware::project_access::get_user_role,
	utils::organizations::{resolve_project_access, ProjectAccess},
};
use sqlx::MySqlPool;

pub const VISIBLE_VERSION_STATUSES: &[&str] = &["approved"];
pub const PRIVATE_VERSION_STATUSES: &[&str] = &[
	"draft",
	"pending",
	"scanning",
	"needs_review",
	"blocked",
	"error",
];

pub fn is_privileged_user_role(role: Option<&str>) -> bool {
	matches!(
		role.map(|r| r.to_lowercase()).as_deref(),
		Some("admin") | Some("moderator")
	)
}

pub fn can_access_restricted_project(
	status: &str,
	visibility: &str,
	user_id: Option<i64>,
	user_role: Option<&str>,
	access: Option<&ProjectAccess>,
) -> bool {
	let is_approved = status.eq_ignore_ascii_case("approved");
	let is_private = visibility.eq_ignore_ascii_case("private");
	if is_approved && !is_private {
		return true;
	}
	if user_id.is_none() {
		return false;
	}
	is_privileged_user_role(user_role)
		|| access.map(|a| a.is_owner || a.has_direct_access || a.has_organization_access).unwrap_or(false)
}

pub async fn can_read_project(
	db: &MySqlPool,
	project_id: &str,
	owner_user_id: i64,
	status: &str,
	visibility: &str,
	user_id: Option<i64>,
) -> bool {
	if can_access_restricted_project(status, visibility, None, None, None) {
		return true;
	}
	let Some(uid) = user_id else {
		return false;
	};
	let (role, access) = tokio::join!(
		get_user_role(db, uid),
		resolve_project_access(db, project_id, Some(owner_user_id), uid)
	);
	can_access_restricted_project(
		status,
		visibility,
		Some(uid),
		role.ok().flatten().as_deref(),
		Some(&access),
	)
}

pub fn can_view_private_project_versions(
	user_id: Option<i64>,
	user_role: Option<&str>,
	access: Option<&ProjectAccess>,
	has_manage_versions: bool,
) -> bool {
	if user_id.is_none() {
		return false;
	}
	is_privileged_user_role(user_role)
		|| access.map(|a| a.is_owner).unwrap_or(false)
		|| has_manage_versions
}