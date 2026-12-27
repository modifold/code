pub mod crud;
pub mod members;

use crate::{
	clients::db::{row_i64, row_opt_str, row_str},
	error::AppError,
	utils::organizations::{
		collaborator_permissions, expand_project_permissions, org_permissions,
		parse_permissions_json, ALL_COLLABORATOR_PERMISSIONS,
	},
};
use actix_web::web;
use serde_json::{json, Value};
use sqlx::{MySql, MySqlPool, Transaction};
use std::collections::HashSet;

pub const DEFAULT_ORG_ICON: &str = "https://modifold.com/images/no-project-icon.svg";

pub const DEFAULT_ORG_PROJECT_PERMISSIONS: &[&str] = &[
	collaborator_permissions::UPLOAD_VERSION,
	collaborator_permissions::EDIT_VERSION,
];

pub const ALL_ORG_PERMISSIONS: &[&str] = &[
	org_permissions::EDIT_DETAILS,
	org_permissions::MANAGE_INVITES,
	org_permissions::MANAGE_MEMBERS,
	org_permissions::ADD_PROJECT,
	org_permissions::REMOVE_PROJECT,
	org_permissions::DELETE_ORGANIZATION,
];

pub fn normalize_project_override_permissions(raw: Option<&Value>) -> Vec<String> {
	let Some(arr) = raw.and_then(|v| v.as_array()) else {
		return Vec::new();
	};
	let joined = serde_json::to_string(arr).unwrap_or_default();
	let expanded = expand_project_permissions(Some(&joined));
	let mut seen = HashSet::new();
	ALL_COLLABORATOR_PERMISSIONS
		.iter()
		.filter(|&&p| expanded.contains(p) && seen.insert(p))
		.map(|&p| p.to_string())
		.collect()
}

pub fn normalize_project_override_permissions_str(raw: Option<&str>) -> Vec<String> {
	let expanded = expand_project_permissions(raw);
	let mut seen = HashSet::new();
	ALL_COLLABORATOR_PERMISSIONS
		.iter()
		.filter(|&&p| expanded.contains(p) && seen.insert(p))
		.map(|&p| p.to_string())
		.collect()
}

pub fn get_default_project_permissions(raw: Option<&str>) -> Vec<String> {
	let norm = normalize_project_override_permissions_str(raw);
	if norm.is_empty() {
		DEFAULT_ORG_PROJECT_PERMISSIONS
			.iter()
			.map(|s| (*s).to_string())
			.collect()
	} else {
		norm
	}
}

pub struct OrgRow {
	pub id: String,
	pub slug: String,
	pub name: String,
	pub summary: String,
	pub icon_url: Option<String>,
	pub owner_user_id: i64,
	pub created_at: i64,
	pub updated_at: i64,
	pub discord_url: Option<String>,
	pub website_url: Option<String>,
	pub twitter_url: Option<String>,
	pub bluesky_url: Option<String>,
	pub telegram_url: Option<String>,
	pub youtube_url: Option<String>,
}

impl OrgRow {
	pub fn from_row(r: &sqlx::mysql::MySqlRow) -> Self {
		Self {
			id: row_str(r, "id"),
			slug: row_str(r, "slug"),
			name: row_str(r, "name"),
			summary: row_opt_str(r, "summary").unwrap_or_default(),
			icon_url: row_opt_str(r, "icon_url"),
			owner_user_id: row_i64(r, "owner_user_id"),
			created_at: row_i64(r, "created_at"),
			updated_at: row_i64(r, "updated_at"),
			discord_url: row_opt_str(r, "discord_url"),
			website_url: row_opt_str(r, "website_url"),
			twitter_url: row_opt_str(r, "twitter_url"),
			bluesky_url: row_opt_str(r, "bluesky_url"),
			telegram_url: row_opt_str(r, "telegram_url"),
			youtube_url: row_opt_str(r, "youtube_url"),
		}
	}

	pub fn summary_json(&self) -> Value {
		json!({
			"id": self.id,
			"slug": self.slug,
			"name": self.name,
			"summary": self.summary,
			"icon_url": self.icon_url.as_deref().filter(|s| !s.is_empty()).unwrap_or(DEFAULT_ORG_ICON),
			"discord_url": self.discord_url,
			"website_url": self.website_url,
			"twitter_url": self.twitter_url,
			"bluesky_url": self.bluesky_url,
			"telegram_url": self.telegram_url,
			"youtube_url": self.youtube_url,
		})
	}
}

pub async fn get_organization_by_slug(
	db: &MySqlPool,
	slug: &str,
) -> Result<Option<OrgRow>, AppError> {
	let row = sqlx::query(
		"SELECT id, slug, name, summary, icon_url, owner_user_id, created_at, updated_at, \
		 discord_url, website_url, twitter_url, bluesky_url, telegram_url, youtube_url \
		 FROM organizations WHERE slug = ? LIMIT 1",
	)
	.bind(slug)
	.fetch_optional(db)
	.await?;
	Ok(row.map(|r| OrgRow::from_row(&r)))
}

pub struct OrgMemberAccess {
	pub is_owner: bool,
	pub project_access_mode: String,
	pub member_project_permissions_raw: Option<String>,
	pub project_permissions: HashSet<String>,
	pub organization_permissions: HashSet<String>,
}

impl OrgMemberAccess {
	pub fn has_org_perm(&self, perm: &str) -> bool {
		self.is_owner || self.organization_permissions.contains(perm)
	}
}

pub async fn get_org_member_access(
	db: &MySqlPool,
	org_id: &str,
	owner_user_id: i64,
	user_id: i64,
) -> Result<Option<OrgMemberAccess>, AppError> {
	let row = sqlx::query(
		"SELECT role, status, project_permissions, organization_permissions, project_access_mode \
		 FROM organization_members \
		 WHERE organization_id = ? AND user_id = ? AND status = 'accepted' LIMIT 1",
	)
	.bind(org_id)
	.bind(user_id)
	.fetch_optional(db)
	.await?;

	let is_owner = owner_user_id == user_id;
	let Some(r) = row else {
		if !is_owner {
			return Ok(None);
		}
		return Ok(Some(OrgMemberAccess {
			is_owner: true,
			project_access_mode: "all".to_string(),
			member_project_permissions_raw: None,
			project_permissions: ALL_COLLABORATOR_PERMISSIONS
				.iter()
				.map(|s| (*s).to_string())
				.collect(),
			organization_permissions: ALL_ORG_PERMISSIONS
				.iter()
				.map(|s| (*s).to_string())
				.collect(),
		}));
	};

	let proj_raw = row_opt_str(&r, "project_permissions");
	let org_raw = row_opt_str(&r, "organization_permissions");
	let mode = row_opt_str(&r, "project_access_mode").unwrap_or_else(|| "all".to_string());

	let project_permissions = if is_owner {
		ALL_COLLABORATOR_PERMISSIONS
			.iter()
			.map(|s| (*s).to_string())
			.collect()
	} else {
		expand_project_permissions(proj_raw.as_deref())
	};

	let organization_permissions = if is_owner {
		ALL_ORG_PERMISSIONS
			.iter()
			.map(|s| (*s).to_string())
			.collect()
	} else {
		parse_permissions_json(org_raw.as_deref())
			.into_iter()
			.collect()
	};

	Ok(Some(OrgMemberAccess {
		is_owner,
		project_access_mode: mode,
		member_project_permissions_raw: proj_raw,
		project_permissions,
		organization_permissions,
	}))
}

pub async fn get_org_member_access_tx(
	tx: &mut Transaction<'_, MySql>,
	org_id: &str,
	owner_user_id: i64,
	user_id: i64,
) -> Result<Option<OrgMemberAccess>, AppError> {
	let row = sqlx::query(
		"SELECT role, status, project_permissions, organization_permissions, project_access_mode \
		 FROM organization_members \
		 WHERE organization_id = ? AND user_id = ? AND status = 'accepted' LIMIT 1",
	)
	.bind(org_id)
	.bind(user_id)
	.fetch_optional(&mut **tx)
	.await?;

	let is_owner = owner_user_id == user_id;
	let Some(r) = row else {
		if !is_owner {
			return Ok(None);
		}
		return Ok(Some(OrgMemberAccess {
			is_owner: true,
			project_access_mode: "all".to_string(),
			member_project_permissions_raw: None,
			project_permissions: ALL_COLLABORATOR_PERMISSIONS
				.iter()
				.map(|s| (*s).to_string())
				.collect(),
			organization_permissions: ALL_ORG_PERMISSIONS
				.iter()
				.map(|s| (*s).to_string())
				.collect(),
		}));
	};

	let proj_raw = row_opt_str(&r, "project_permissions");
	let org_raw = row_opt_str(&r, "organization_permissions");
	let mode = row_opt_str(&r, "project_access_mode").unwrap_or_else(|| "all".to_string());

	Ok(Some(OrgMemberAccess {
		is_owner,
		project_access_mode: mode,
		member_project_permissions_raw: proj_raw.clone(),
		project_permissions: if is_owner {
			ALL_COLLABORATOR_PERMISSIONS
				.iter()
				.map(|s| (*s).to_string())
				.collect()
		} else {
			expand_project_permissions(proj_raw.as_deref())
		},
		organization_permissions: if is_owner {
			ALL_ORG_PERMISSIONS
				.iter()
				.map(|s| (*s).to_string())
				.collect()
		} else {
			parse_permissions_json(org_raw.as_deref())
				.into_iter()
				.collect()
		},
	}))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(crud::dashboard_organizations)
		.service(crud::create_organization)
		.service(crud::check_slug_availability)
		.service(members::accept_invite)
		.service(members::decline_invite)
		.service(crud::get_organization)
		.service(crud::get_organization_settings)
		.service(crud::update_organization_settings)
		.service(crud::update_organization_links)
		.service(crud::update_organization_icon)
		.service(members::invite_member)
		.service(members::cancel_invite)
		.service(members::update_member_project_access)
		.service(members::transfer_ownership)
		.service(members::update_member)
		.service(members::remove_member)
		.service(crud::delete_organization);
}