use crate::clients::db::{row_i64, row_opt_str, row_str};
use serde_json::Value;
use sqlx::MySqlPool;
use std::collections::HashSet;

pub mod org_project_permissions {
	pub const EDIT_DETAILS: &str = "project_edit_details";
	pub const EDIT_BODY: &str = "project_edit_body";
	pub const EDIT_GALLERY: &str = "project_edit_gallery";
	pub const MANAGE_VERSIONS: &str = "project_manage_versions";
	pub const DELETE_PROJECT: &str = "project_delete";
}

pub mod org_permissions {
	pub const EDIT_DETAILS: &str = "organization_edit_details";
	pub const MANAGE_INVITES: &str = "organization_manage_invites";
	pub const MANAGE_MEMBERS: &str = "organization_manage_members";
	pub const ADD_PROJECT: &str = "organization_add_project";
	pub const REMOVE_PROJECT: &str = "organization_remove_project";
	pub const DELETE_ORGANIZATION: &str = "organization_delete";
}

pub mod collaborator_permissions {
	pub const EDIT_DETAILS: &str = "project_edit_details";
	pub const EDIT_BODY: &str = "project_edit_body";
	pub const EDIT_GALLERY: &str = "project_edit_gallery";
	pub const UPLOAD_VERSION: &str = "project_upload_version";
	pub const EDIT_VERSION: &str = "project_edit_version";
	pub const DELETE_VERSION: &str = "project_delete_version";
	pub const VIEW_ANALYTICS: &str = "project_view_analytics";
	pub const MANAGE_INVITES: &str = "project_manage_invites";
	pub const EDIT_MEMBERS: &str = "project_edit_members";
	pub const REMOVE_MEMBERS: &str = "project_remove_members";
	pub const DELETE_PROJECT: &str = "project_delete";
}

pub const ALL_COLLABORATOR_PERMISSIONS: &[&str] = &[
	collaborator_permissions::UPLOAD_VERSION,
	collaborator_permissions::EDIT_VERSION,
	collaborator_permissions::DELETE_VERSION,
	collaborator_permissions::EDIT_DETAILS,
	collaborator_permissions::EDIT_BODY,
	collaborator_permissions::EDIT_GALLERY,
	collaborator_permissions::VIEW_ANALYTICS,
	collaborator_permissions::MANAGE_INVITES,
	collaborator_permissions::REMOVE_MEMBERS,
	collaborator_permissions::EDIT_MEMBERS,
	collaborator_permissions::DELETE_PROJECT,
];

pub const DEFAULT_ORG_PROJECT_PERMISSIONS: &[&str] = &[
	collaborator_permissions::UPLOAD_VERSION,
	collaborator_permissions::EDIT_VERSION,
	collaborator_permissions::EDIT_BODY,
];

#[derive(Clone, Debug, Default)]
pub struct ProjectAccess {
	pub is_owner: bool,
	pub has_direct_access: bool,
	pub has_organization_access: bool,
	pub organization_id: Option<String>,
	pub organization_slug: Option<String>,
	pub organization_name: Option<String>,
	pub project_permissions: HashSet<String>,
	pub organization_permissions: HashSet<String>,
}

impl ProjectAccess {
	pub fn has_project_permission(&self, perm: &str) -> bool {
		if self.is_owner {
			return true;
		}
		if self.project_permissions.contains(perm) {
			return true;
		}
		match perm {
			collaborator_permissions::UPLOAD_VERSION
			| collaborator_permissions::EDIT_VERSION
			| collaborator_permissions::DELETE_VERSION => {
				self.project_permissions.contains(org_project_permissions::MANAGE_VERSIONS)
			}
			collaborator_permissions::VIEW_ANALYTICS => {
				self.project_permissions.contains(org_project_permissions::EDIT_DETAILS)
			}
			org_project_permissions::MANAGE_VERSIONS => {
				self.project_permissions.contains(collaborator_permissions::UPLOAD_VERSION)
					|| self.project_permissions.contains(collaborator_permissions::EDIT_VERSION)
					|| self.project_permissions.contains(collaborator_permissions::DELETE_VERSION)
			}
			_ => false,
		}
	}

	pub fn has_org_permission(&self, perm: &str) -> bool {
		self.is_owner || self.organization_permissions.contains(perm)
	}
}

pub fn parse_permissions_json(raw: Option<&str>) -> Vec<String> {
	let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
		return Vec::new();
	};
	serde_json::from_str::<Vec<String>>(s)
		.unwrap_or_default()
		.into_iter()
		.filter(|p| !p.is_empty())
		.collect()
}

pub fn expand_project_permissions(raw: Option<&str>) -> HashSet<String> {
	let mut set: HashSet<String> = parse_permissions_json(raw).into_iter().collect();
	if set.contains(org_project_permissions::MANAGE_VERSIONS) {
		set.insert(collaborator_permissions::UPLOAD_VERSION.to_string());
		set.insert(collaborator_permissions::EDIT_VERSION.to_string());
		set.insert(collaborator_permissions::DELETE_VERSION.to_string());
	}
	set
}

fn is_valid_project_access_perm(p: &str) -> bool {
	ALL_COLLABORATOR_PERMISSIONS.contains(&p) || p == org_project_permissions::MANAGE_VERSIONS
}

pub async fn log_organization_audit(
	db: &MySqlPool,
	organization_id: &str,
	actor_user_id: i64,
	action: &str,
	target_type: Option<&str>,
	target_id: Option<&str>,
	metadata: Option<&Value>,
) {
	if organization_id.is_empty() || actor_user_id <= 0 || action.is_empty() {
		return;
	}
	let meta_str = metadata.map(|m| m.to_string());
	let now = chrono::Utc::now().timestamp();
	if let Err(err) = sqlx::query(
		"INSERT INTO organization_audit_logs \
		 (organization_id, actor_user_id, action, target_type, target_id, metadata, created_at) \
		 VALUES (?, ?, ?, ?, ?, ?, ?)",
	)
	.bind(organization_id)
	.bind(actor_user_id)
	.bind(action)
	.bind(target_type)
	.bind(target_id)
	.bind(meta_str)
	.bind(now)
	.execute(db)
	.await
	{
		tracing::error!(error = %err, "Failed to write organization audit log");
	}
}

pub async fn resolve_project_access(
	db: &MySqlPool,
	project_id: &str,
	owner_user_id: Option<i64>,
	user_id: i64,
) -> ProjectAccess {
	if project_id.is_empty() || user_id <= 0 {
		return ProjectAccess::default();
	}

	let actual_owner_id = match owner_user_id {
		Some(id) => id,
		None => {
			let row = sqlx::query("SELECT user_id FROM projects WHERE id = ? LIMIT 1")
				.bind(project_id)
				.fetch_optional(db)
				.await
				.ok()
				.flatten();
			match row {
				Some(r) => row_i64(&r, "user_id"),
				None => return ProjectAccess::default(),
			}
		}
	};

	if actual_owner_id == user_id {
		return ProjectAccess {
			is_owner: true,
			project_permissions: ALL_COLLABORATOR_PERMISSIONS.iter().map(|s| s.to_string()).collect(),
			organization_permissions: [
				org_permissions::EDIT_DETAILS,
				org_permissions::MANAGE_INVITES,
				org_permissions::MANAGE_MEMBERS,
				org_permissions::ADD_PROJECT,
				org_permissions::REMOVE_PROJECT,
				org_permissions::DELETE_ORGANIZATION,
			]
			.into_iter()
			.map(str::to_string)
			.collect(),
			..Default::default()
		};
	}

	let row = sqlx::query(
		"SELECT \
		 direct_member.id AS direct_member_id, \
		 direct_member.permissions AS direct_permissions, \
		 o.id AS organization_id, \
		 o.slug AS organization_slug, \
		 o.name AS organization_name, \
		 o.owner_user_id AS organization_owner_user_id, \
		 organization_member.id AS organization_member_id, \
		 organization_member.project_permissions AS organization_member_project_permissions, \
		 organization_member.organization_permissions AS organization_member_permissions, \
		 organization_member.project_access_mode AS organization_project_access_mode, \
		 project_override.id AS project_override_id, \
		 project_override.project_permissions AS project_override_permissions \
		 FROM (SELECT 1 AS anchor) request_scope \
		 LEFT JOIN project_members direct_member \
		   ON direct_member.project_id = ? AND direct_member.user_id = ? AND direct_member.status IN ('accept', 'accepted') \
		 LEFT JOIN organization_projects organization_project \
		   ON organization_project.project_id = ? \
		 LEFT JOIN organizations o \
		   ON o.id COLLATE utf8mb4_unicode_ci = organization_project.organization_id COLLATE utf8mb4_unicode_ci \
		 LEFT JOIN organization_members organization_member \
		   ON organization_member.organization_id COLLATE utf8mb4_unicode_ci = o.id COLLATE utf8mb4_unicode_ci \
		   AND organization_member.user_id = ? AND organization_member.status = 'accepted' \
		 LEFT JOIN organization_member_project_overrides project_override \
		   ON project_override.organization_id COLLATE utf8mb4_unicode_ci = o.id COLLATE utf8mb4_unicode_ci \
		   AND project_override.user_id = ? AND project_override.project_id COLLATE utf8mb4_unicode_ci = ? \
		 LIMIT 1",
	)
	.bind(project_id)
	.bind(user_id)
	.bind(project_id)
	.bind(user_id)
	.bind(user_id)
	.bind(project_id)
	.fetch_optional(db)
	.await
	.ok()
	.flatten();

	let Some(row) = row else {
		return ProjectAccess::default();
	};

	let has_direct_access = row_opt_str(&row, "direct_member_id").is_some() || row_i64(&row, "direct_member_id") > 0;
	let direct_perms: HashSet<String> = expand_project_permissions(row_opt_str(&row, "direct_permissions").as_deref())
		.into_iter()
		.filter(|p| is_valid_project_access_perm(p))
		.collect();

	let org_id = row_opt_str(&row, "organization_id");
	let Some(org_id_val) = org_id.clone() else {
		return ProjectAccess {
			has_direct_access,
			project_permissions: direct_perms,
			..Default::default()
		};
	};

	let has_org_member = row_opt_str(&row, "organization_member_id").is_some() || row_i64(&row, "organization_member_id") > 0;
	if !has_org_member {
		return ProjectAccess {
			has_direct_access,
			organization_id: Some(org_id_val),
			organization_slug: row_opt_str(&row, "organization_slug"),
			organization_name: row_opt_str(&row, "organization_name"),
			project_permissions: direct_perms,
			..Default::default()
		};
	}

	let is_org_owner = row_i64(&row, "organization_owner_user_id") == user_id;
	let has_override = row_opt_str(&row, "project_override_id").is_some() || row_i64(&row, "project_override_id") > 0;
	let access_mode = row_str(&row, "organization_project_access_mode");
	let has_org_project_access = is_org_owner || has_override || access_mode != "selected";

	let mut project_permissions = direct_perms;
	if has_org_project_access {
		if is_org_owner {
			for p in ALL_COLLABORATOR_PERMISSIONS {
				project_permissions.insert((*p).to_string());
			}
		} else if let Some(override_perms) = row_opt_str(&row, "project_override_permissions") {
			for p in expand_project_permissions(Some(&override_perms)) {
				if is_valid_project_access_perm(&p) {
					project_permissions.insert(p);
				}
			}
		} else {
			let legacy: Vec<String> = expand_project_permissions(
				row_opt_str(&row, "organization_member_project_permissions").as_deref(),
			)
			.into_iter()
			.filter(|p| is_valid_project_access_perm(p))
			.collect();
			if legacy.is_empty() {
				for p in DEFAULT_ORG_PROJECT_PERMISSIONS {
					project_permissions.insert((*p).to_string());
				}
			} else {
				project_permissions.extend(legacy);
			}
		}
	}

	let organization_permissions: HashSet<String> = if is_org_owner {
		[
			org_permissions::EDIT_DETAILS,
			org_permissions::MANAGE_INVITES,
			org_permissions::MANAGE_MEMBERS,
			org_permissions::ADD_PROJECT,
			org_permissions::REMOVE_PROJECT,
			org_permissions::DELETE_ORGANIZATION,
		]
		.into_iter()
		.map(str::to_string)
		.collect()
	} else {
		parse_permissions_json(row_opt_str(&row, "organization_member_permissions").as_deref())
			.into_iter()
			.collect()
	};

	ProjectAccess {
		is_owner: false,
		has_direct_access,
		has_organization_access: has_org_project_access,
		organization_id: Some(org_id_val),
		organization_slug: row_opt_str(&row, "organization_slug"),
		organization_name: row_opt_str(&row, "organization_name"),
		project_permissions,
		organization_permissions,
	}
}