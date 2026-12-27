use super::{
	get_org_member_access, get_org_member_access_tx, get_organization_by_slug,
	normalize_project_override_permissions, ALL_ORG_PERMISSIONS, DEFAULT_ORG_ICON,
	DEFAULT_ORG_PROJECT_PERMISSIONS,
};
use crate::{
	clients::db::{row_bool, row_i64, row_opt_str, row_str},
	error::AppError,
	middleware::auth::AuthUser,
	state::AppState,
	utils::{
		organizations::{log_organization_audit, org_permissions, ALL_COLLABORATOR_PERMISSIONS},
		sanitize::sanitize_plain_text,
		two_factor::verify_totp_code,
	},
};
use actix_web::{delete, http::StatusCode, post, put, web, HttpResponse};
use chrono::Utc;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

#[post("/{slug}/invites")]
pub async fn invite_member(
	path: web::Path<String>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let org = get_organization_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Organization not found"))?;

	let access = get_org_member_access(&state.db, &org.id, org.owner_user_id, auth.0.id)
		.await?
		.filter(|a| a.has_org_perm(org_permissions::MANAGE_INVITES))
		.ok_or_else(|| AppError::forbidden("Access denied"))?;
	let _ = access;

	let invited_slug = sanitize_plain_text(
		body.get("slug").and_then(|v| v.as_str()).unwrap_or(""),
		false,
	);
	if invited_slug.is_empty() {
		return Err(AppError::bad_request("User slug is required"));
	}

	let invited_user = sqlx::query("SELECT id, username, slug FROM users WHERE slug = ? LIMIT 1")
		.bind(&invited_slug)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("User not found"))?;
	let invited_uid = row_i64(&invited_user, "id");
	if invited_uid == auth.0.id {
		return Err(AppError::bad_request("Cannot invite yourself"));
	}

	let existing_member = sqlx::query(
		"SELECT status FROM organization_members WHERE organization_id = ? AND user_id = ? LIMIT 1",
	)
	.bind(&org.id)
	.bind(invited_uid)
	.fetch_optional(&state.db)
	.await?;
	if existing_member
		.as_ref()
		.and_then(|r| row_opt_str(r, "status"))
		.as_deref()
		== Some("accepted")
	{
		return Err(AppError::bad_request("User is already a member"));
	}

	let now = Utc::now().timestamp();
	let role = {
		let r = sanitize_plain_text(
			body.get("role")
				.and_then(|v| v.as_str())
				.unwrap_or("Member"),
			false,
		);
		if r.is_empty() {
			"Member".to_string()
		} else {
			r
		}
	};
	let org_perms: Vec<String> = body
		.get("organization_permissions")
		.and_then(|v| v.as_array())
		.map(|arr| {
			arr.iter()
				.filter_map(|x| x.as_str().map(str::to_string))
				.collect()
		})
		.unwrap_or_default();
	let org_perms_json = serde_json::to_string(&org_perms).unwrap_or_else(|_| "[]".to_string());

	sqlx::query(
		"INSERT INTO organization_invitations \
		 (organization_id, invited_user_id, invited_by_user_id, role, project_permissions, organization_permissions, status, created_at, updated_at) \
		 VALUES (?, ?, ?, ?, '[]', ?, 'pending', ?, ?) \
		 ON DUPLICATE KEY UPDATE \
		 invited_by_user_id = VALUES(invited_by_user_id), \
		 role = VALUES(role), \
		 project_permissions = VALUES(project_permissions), \
		 organization_permissions = VALUES(organization_permissions), \
		 updated_at = VALUES(updated_at), \
		 status = 'pending'",
	)
	.bind(&org.id)
	.bind(invited_uid)
	.bind(auth.0.id)
	.bind(&role)
	.bind(&org_perms_json)
	.bind(now)
	.bind(now)
	.execute(&state.db)
	.await?;

	sqlx::query(
		"INSERT INTO notification_events \
		 (recipient_user_id, actor_user_id, event_type, object_type, object_id, created_at) \
		 VALUES (?, ?, 'organization_invite', 'organization', ?, ?) \
		 ON DUPLICATE KEY UPDATE created_at = VALUES(created_at), read_at = NULL",
	)
	.bind(invited_uid)
	.bind(auth.0.id)
	.bind(&org.id)
	.bind(now)
	.execute(&state.db)
	.await?;

	log_organization_audit(
		&state.db,
		&org.id,
		auth.0.id,
		"organization_member_invited",
		Some("user"),
		Some(&invited_uid.to_string()),
		Some(&json!({
			"role": role,
			"project_permissions": [],
			"organization_permissions": org_perms,
		})),
	)
	.await;

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[delete("/{slug}/invites/{userId}")]
pub async fn cancel_invite(
	path: web::Path<(String, i64)>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, invited_uid) = path.into_inner();
	if invited_uid <= 0 {
		return Err(AppError::bad_request("Invalid invited user"));
	}
	let org = get_organization_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Organization not found"))?;

	let access = get_org_member_access(&state.db, &org.id, org.owner_user_id, auth.0.id)
		.await?
		.filter(|a| a.has_org_perm(org_permissions::MANAGE_INVITES))
		.ok_or_else(|| AppError::forbidden("Access denied"))?;
	let _ = access;

	let now = Utc::now().timestamp();
	let res = sqlx::query(
		"UPDATE organization_invitations SET status = 'declined', updated_at = ? \
		 WHERE organization_id = ? AND invited_user_id = ? AND status = 'pending'",
	)
	.bind(now)
	.bind(&org.id)
	.bind(invited_uid)
	.execute(&state.db)
	.await?;

	if res.rows_affected() == 0 {
		return Err(AppError::not_found("Invitation not found"));
	}

	sqlx::query(
		"DELETE FROM notification_events \
		 WHERE recipient_user_id = ? AND event_type = 'organization_invite' \
		 AND object_type = 'organization' AND object_id = ?",
	)
	.bind(invited_uid)
	.bind(&org.id)
	.execute(&state.db)
	.await?;

	log_organization_audit(
		&state.db,
		&org.id,
		auth.0.id,
		"organization_invite_cancelled",
		Some("user"),
		Some(&invited_uid.to_string()),
		None,
	)
	.await;

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[put("/{slug}/members/{userId}/project-access")]
pub async fn update_member_project_access(
	path: web::Path<(String, i64)>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, target_uid) = path.into_inner();
	if target_uid <= 0 {
		return Err(AppError::status_json(
			StatusCode::BAD_REQUEST,
			json!({ "code": "INVALID_MEMBER", "message": "Invalid organization member" }),
		));
	}

	let requested_projects = body
		.get("projects")
		.and_then(|v| v.as_array())
		.filter(|arr| arr.len() <= 500)
		.ok_or_else(|| {
			AppError::status_json(
				StatusCode::BAD_REQUEST,
				json!({ "code": "INVALID_PROJECT_ACCESS", "message": "Invalid project access settings" }),
			)
		})?;

	let mut tx = state.db.begin().await?;
	let org_row = sqlx::query(
		"SELECT id, owner_user_id FROM organizations WHERE slug = ? LIMIT 1 FOR UPDATE",
	)
	.bind(&slug)
	.fetch_optional(&mut *tx)
	.await?
	.ok_or_else(|| {
		AppError::status_json(
			StatusCode::NOT_FOUND,
			json!({ "code": "ORGANIZATION_NOT_FOUND", "message": "Organization not found" }),
		)
	})?;

	let org_id = row_str(&org_row, "id");
	let owner_uid = row_i64(&org_row, "owner_user_id");

	let actor_access = get_org_member_access_tx(&mut tx, &org_id, owner_uid, auth.0.id)
		.await?
		.filter(|a| a.has_org_perm(org_permissions::MANAGE_MEMBERS))
		.ok_or_else(|| {
			AppError::status_json(
				StatusCode::FORBIDDEN,
				json!({ "code": "ACCESS_DENIED", "message": "You do not have permission to manage project access" }),
			)
		})?;

	if owner_uid == target_uid {
		return Err(AppError::status_json(
			StatusCode::BAD_REQUEST,
			json!({ "code": "OWNER_ACCESS_FIXED", "message": "The organization owner always has access to every project" }),
		));
	}
	if !actor_access.is_owner && auth.0.id == target_uid {
		return Err(AppError::status_json(
			StatusCode::FORBIDDEN,
			json!({ "code": "SELF_ACCESS_FIXED", "message": "Members cannot change their own project access" }),
		));
	}

	let member_row = sqlx::query(
		"SELECT user_id, status FROM organization_members \
		 WHERE organization_id = ? AND user_id = ? LIMIT 1 FOR UPDATE",
	)
	.bind(&org_id)
	.bind(target_uid)
	.fetch_optional(&mut *tx)
	.await?;
	if member_row
		.as_ref()
		.and_then(|r| row_opt_str(r, "status"))
		.as_deref()
		!= Some("accepted")
	{
		return Err(AppError::status_json(
			StatusCode::BAD_REQUEST,
			json!({ "code": "MEMBER_NOT_ACCEPTED", "message": "Project access can only be changed for accepted members" }),
		));
	}

	let org_proj_rows = sqlx::query(
		"SELECT project_id FROM organization_projects WHERE organization_id = ?",
	)
	.bind(&org_id)
	.fetch_all(&mut *tx)
	.await?;
	let org_proj_ids: Vec<String> = org_proj_rows.iter().map(|r| row_str(r, "project_id")).collect();
	let org_proj_set: HashSet<&str> = org_proj_ids.iter().map(String::as_str).collect();

	let mut settings_by_proj: HashMap<String, &Value> = HashMap::new();
	for item in requested_projects {
		let pid = item.get("project_id").and_then(|v| v.as_str()).unwrap_or("");
		if !org_proj_set.contains(pid) || settings_by_proj.contains_key(pid) {
			return Err(AppError::status_json(
				StatusCode::BAD_REQUEST,
				json!({ "code": "PROJECT_NOT_IN_ORGANIZATION", "message": "Every project must belong to the organization and appear once" }),
			));
		}
		settings_by_proj.insert(pid.to_string(), item);
	}
	if settings_by_proj.len() != org_proj_ids.len() {
		return Err(AppError::status_json(
			StatusCode::BAD_REQUEST,
			json!({ "code": "INVALID_PROJECT_ACCESS", "message": "Access settings are required for every organization project" }),
		));
	}

	let mut normalized_overrides: Vec<(String, Vec<String>)> = Vec::new();
	for pid in &org_proj_ids {
		let s = settings_by_proj.get(pid).copied();
		if s.and_then(|v| v.get("has_access")).and_then(|v| v.as_bool()) == Some(false) {
			continue;
		}
		let perms = if s.and_then(|v| v.get("permissions")).and_then(|v| v.as_array()).is_some() {
			normalize_project_override_permissions(s.and_then(|v| v.get("permissions")))
		} else {
			DEFAULT_ORG_PROJECT_PERMISSIONS
				.iter()
				.map(|p| (*p).to_string())
				.collect()
		};
		normalized_overrides.push((pid.clone(), perms));
	}

	let now = Utc::now().timestamp();
	sqlx::query(
		"UPDATE organization_members \
		 SET project_access_mode = 'selected', project_permissions = '[]', updated_at = ? \
		 WHERE organization_id = ? AND user_id = ?",
	)
	.bind(now)
	.bind(&org_id)
	.bind(target_uid)
	.execute(&mut *tx)
	.await?;

	sqlx::query(
		"DELETE FROM organization_member_project_overrides WHERE organization_id = ? AND user_id = ?",
	)
	.bind(&org_id)
	.bind(target_uid)
	.execute(&mut *tx)
	.await?;

	for (pid, perms) in &normalized_overrides {
		let perms_json = serde_json::to_string(perms).unwrap_or_else(|_| "[]".to_string());
		sqlx::query(
			"INSERT INTO organization_member_project_overrides \
			 (organization_id, user_id, project_id, role, project_permissions, created_at, updated_at) \
			 VALUES (?, ?, ?, NULL, ?, ?, ?)",
		)
		.bind(&org_id)
		.bind(target_uid)
		.bind(pid)
		.bind(&perms_json)
		.bind(now)
		.bind(now)
		.execute(&mut *tx)
		.await?;
	}

	tx.commit().await?;

	log_organization_audit(
		&state.db,
		&org_id,
		auth.0.id,
		"organization_member_project_access_updated",
		Some("user"),
		Some(&target_uid.to_string()),
		Some(&json!({
			"projects_count": org_proj_ids.len(),
			"accessible_projects_count": normalized_overrides.len(),
		})),
	)
	.await;

	let overrides_json: Vec<Value> = normalized_overrides
		.into_iter()
		.map(|(pid, perms)| {
			json!({
				"project_id": pid,
				"project_permissions": perms,
			})
		})
		.collect();

	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"project_access_mode": "selected",
		"project_overrides": overrides_json,
	})))
}

#[post("/{slug}/transfer-ownership")]
pub async fn transfer_ownership(
	path: web::Path<String>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let target_uid = body
		.get("new_owner_user_id")
		.and_then(|v| v.as_i64())
		.filter(|&id| id > 0)
		.ok_or_else(|| {
			AppError::status_json(
				StatusCode::BAD_REQUEST,
				json!({ "code": "INVALID_TARGET", "message": "A valid new owner is required" }),
			)
		})?;
	let confirmation = body
		.get("confirmation")
		.and_then(|v| v.as_str())
		.map(str::trim)
		.unwrap_or("");
	let two_factor_code: String = body
		.get("two_factor_code")
		.and_then(|v| v.as_str())
		.unwrap_or("")
		.chars()
		.filter(|c| !c.is_whitespace())
		.collect();

	if auth.0.via_api_token {
		return Err(AppError::status_json(
			StatusCode::FORBIDDEN,
			json!({ "code": "INTERACTIVE_AUTH_REQUIRED", "message": "Ownership transfer requires an interactive session" }),
		));
	}

	let mut tx = state.db.begin().await?;
	let org_row = sqlx::query(
		"SELECT o.id, o.slug, o.name, o.summary, o.icon_url, o.owner_user_id, \
		 u.username AS owner_username, u.slug AS owner_slug, u.avatar AS owner_avatar, \
		 u.isVerified AS owner_isVerified, u.active_profile_badge AS owner_activeProfileBadge \
		 FROM organizations o INNER JOIN users u ON u.id = o.owner_user_id \
		 WHERE o.slug = ? LIMIT 1 FOR UPDATE",
	)
	.bind(&slug)
	.fetch_optional(&mut *tx)
	.await?
	.ok_or_else(|| {
		AppError::status_json(
			StatusCode::NOT_FOUND,
			json!({ "code": "ORGANIZATION_NOT_FOUND", "message": "Organization not found" }),
		)
	})?;

	let org_id = row_str(&org_row, "id");
	let owner_uid = row_i64(&org_row, "owner_user_id");
	if owner_uid != auth.0.id {
		return Err(AppError::status_json(
			StatusCode::FORBIDDEN,
			json!({ "code": "OWNER_ONLY", "message": "Only the organization owner can transfer ownership" }),
		));
	}
	if target_uid == owner_uid {
		return Err(AppError::status_json(
			StatusCode::BAD_REQUEST,
			json!({ "code": "INVALID_TARGET", "message": "The current owner cannot be selected" }),
		));
	}

	let target_row = sqlx::query(
		"SELECT om.user_id, om.status, u.username, u.slug, u.avatar, u.isVerified, \
		 u.active_profile_badge AS activeProfileBadge \
		 FROM organization_members om INNER JOIN users u ON u.id = om.user_id \
		 WHERE om.organization_id = ? AND om.user_id = ? LIMIT 1 FOR UPDATE",
	)
	.bind(&org_id)
	.bind(target_uid)
	.fetch_optional(&mut *tx)
	.await?;
	let Some(target) = target_row.filter(|r| row_opt_str(r, "status").as_deref() == Some("accepted")) else {
		return Err(AppError::status_json(
			StatusCode::BAD_REQUEST,
			json!({ "code": "TARGET_NOT_ACCEPTED", "message": "The new owner must be an accepted organization member" }),
		));
	};

	let target_handle = row_opt_str(&target, "slug")
		.filter(|s| !s.is_empty())
		.unwrap_or_else(|| row_str(&target, "username"));
	if target_handle.is_empty() || confirmation != target_handle {
		return Err(AppError::status_json(
			StatusCode::BAD_REQUEST,
			json!({ "code": "CONFIRMATION_MISMATCH", "message": "Confirmation does not match the new owner" }),
		));
	}

	let tf_row = sqlx::query("SELECT secret, enabled FROM user_two_factor WHERE user_id = ? LIMIT 1")
		.bind(auth.0.id)
		.fetch_optional(&mut *tx)
		.await?;
	let two_factor_enabled = tf_row.as_ref().map(|r| row_bool(r, "enabled")).unwrap_or(false);
	if two_factor_enabled && two_factor_code.is_empty() {
		return Err(AppError::status_json(
			StatusCode::BAD_REQUEST,
			json!({ "code": "TWO_FACTOR_REQUIRED", "message": "Two-factor authentication code is required" }),
		));
	}
	if two_factor_enabled {
		let secret = tf_row
			.as_ref()
			.map(|r| row_str(r, "secret"))
			.unwrap_or_default();
		if !verify_totp_code(&secret, &two_factor_code) {
			return Err(AppError::status_json(
				StatusCode::BAD_REQUEST,
				json!({ "code": "INVALID_TWO_FACTOR_CODE", "message": "Invalid two-factor authentication code" }),
			));
		}
	}

	let now = Utc::now().timestamp();
	let org_perms_json = serde_json::to_string(ALL_ORG_PERMISSIONS).unwrap_or_else(|_| "[]".to_string());
	let former_owner_proj_json =
		serde_json::to_string(ALL_COLLABORATOR_PERMISSIONS).unwrap_or_else(|_| "[]".to_string());

	let upd = sqlx::query(
		"UPDATE organizations SET owner_user_id = ?, updated_at = ? WHERE id = ? AND owner_user_id = ?",
	)
	.bind(target_uid)
	.bind(now)
	.bind(&org_id)
	.bind(owner_uid)
	.execute(&mut *tx)
	.await?;
	if upd.rows_affected() == 0 {
		return Err(AppError::status_json(
			StatusCode::CONFLICT,
			json!({ "code": "OWNERSHIP_CHANGED", "message": "Organization ownership changed before the transfer completed" }),
		));
	}

	sqlx::query(
		"UPDATE organization_members \
		 SET role = 'Owner', status = 'accepted', project_permissions = '[]', organization_permissions = ?, \
		 project_access_mode = 'all', updated_at = ? \
		 WHERE organization_id = ? AND user_id = ?",
	)
	.bind(&org_perms_json)
	.bind(now)
	.bind(&org_id)
	.bind(target_uid)
	.execute(&mut *tx)
	.await?;

	sqlx::query(
		"UPDATE organization_members \
		 SET role = 'Member', status = 'accepted', project_permissions = '[]', organization_permissions = ?, \
		 project_access_mode = 'selected', updated_at = ? \
		 WHERE organization_id = ? AND user_id = ?",
	)
	.bind(&org_perms_json)
	.bind(now)
	.bind(&org_id)
	.bind(owner_uid)
	.execute(&mut *tx)
	.await?;

	sqlx::query(
		"DELETE FROM organization_member_project_overrides WHERE organization_id = ? AND user_id IN (?, ?)",
	)
	.bind(&org_id)
	.bind(target_uid)
	.bind(owner_uid)
	.execute(&mut *tx)
	.await?;

	sqlx::query(
		"INSERT INTO organization_member_project_overrides \
		 (organization_id, user_id, project_id, role, project_permissions, created_at, updated_at) \
		 SELECT op.organization_id, ?, op.project_id, NULL, ?, ?, ? \
		 FROM organization_projects op WHERE op.organization_id = ?",
	)
	.bind(owner_uid)
	.bind(&former_owner_proj_json)
	.bind(now)
	.bind(now)
	.bind(&org_id)
	.execute(&mut *tx)
	.await?;

	let former_owner_projects = sqlx::query(
		"SELECT project_id FROM organization_projects WHERE organization_id = ?",
	)
	.bind(&org_id)
	.fetch_all(&mut *tx)
	.await?;

	if two_factor_enabled {
		sqlx::query("UPDATE user_two_factor SET last_used_at = ? WHERE user_id = ?")
			.bind(Utc::now().timestamp_millis())
			.bind(auth.0.id)
			.execute(&mut *tx)
			.await?;
	}

	tx.commit().await?;

	log_organization_audit(
		&state.db,
		&org_id,
		auth.0.id,
		"organization_ownership_transferred",
		Some("user"),
		Some(&target_uid.to_string()),
		Some(&json!({ "former_owner_user_id": owner_uid })),
	)
	.await;

	let former_overrides: Vec<Value> = former_owner_projects
		.iter()
		.map(|r| {
			json!({
				"project_id": row_str(r, "project_id"),
				"project_permissions": ALL_COLLABORATOR_PERMISSIONS,
			})
		})
		.collect();

	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"organization": {
			"id": org_id,
			"slug": row_str(&org_row, "slug"),
			"name": row_str(&org_row, "name"),
			"summary": row_opt_str(&org_row, "summary").unwrap_or_default(),
			"icon_url": row_opt_str(&org_row, "icon_url").filter(|s| !s.is_empty()).unwrap_or_else(|| DEFAULT_ORG_ICON.to_string()),
			"owner_user_id": target_uid,
		},
		"owner": {
			"user_id": target_uid,
			"username": row_str(&target, "username"),
			"slug": row_opt_str(&target, "slug"),
			"avatar": row_opt_str(&target, "avatar"),
			"isVerified": row_i64(&target, "isVerified"),
			"activeProfileBadge": row_opt_str(&target, "activeProfileBadge"),
			"role": "Owner",
			"status": "accepted",
			"project_permissions": [],
			"organization_permissions": ALL_ORG_PERMISSIONS,
			"project_access_mode": "all",
			"project_overrides": [],
		},
		"former_owner": {
			"user_id": owner_uid,
			"username": row_str(&org_row, "owner_username"),
			"slug": row_opt_str(&org_row, "owner_slug"),
			"avatar": row_opt_str(&org_row, "owner_avatar"),
			"isVerified": row_i64(&org_row, "owner_isVerified"),
			"activeProfileBadge": row_opt_str(&org_row, "owner_activeProfileBadge"),
			"role": "Member",
			"status": "accepted",
			"project_permissions": [],
			"organization_permissions": ALL_ORG_PERMISSIONS,
			"project_access_mode": "selected",
			"project_overrides": former_overrides,
		},
	})))
}

#[put("/{slug}/members/{userId}")]
pub async fn update_member(
	path: web::Path<(String, i64)>,
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, target_uid) = path.into_inner();
	let org = get_organization_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Organization not found"))?;

	let access = get_org_member_access(&state.db, &org.id, org.owner_user_id, auth.0.id)
		.await?
		.filter(|a| a.has_org_perm(org_permissions::MANAGE_MEMBERS))
		.ok_or_else(|| AppError::forbidden("Access denied"))?;
	let _ = access;

	let member_exists = sqlx::query(
		"SELECT user_id FROM organization_members WHERE organization_id = ? AND user_id = ? LIMIT 1",
	)
	.bind(&org.id)
	.bind(target_uid)
	.fetch_optional(&state.db)
	.await?;
	if member_exists.is_none() {
		return Err(AppError::not_found("Member not found"));
	}

	let is_owner_member = target_uid == org.owner_user_id;
	if is_owner_member
		&& (body.get("organization_permissions").is_some() || body.get("status").is_some())
	{
		return Err(AppError::bad_request(
			"Cannot update organization owner permissions",
		));
	}

	let mut set_clauses: Vec<String> = Vec::new();
	let mut binds: Vec<String> = Vec::new();
	let mut updated_fields: Vec<&str> = Vec::new();

	if let Some(v) = body.get("role") {
		let r = sanitize_plain_text(v.as_str().unwrap_or("Member"), false);
		set_clauses.push("role = ?".to_string());
		binds.push(if r.is_empty() { "Member".to_string() } else { r });
		updated_fields.push("role");
	}
	if let Some(v) = body.get("organization_permissions") {
		let perms: Vec<String> = v
			.as_array()
			.map(|arr| {
				arr.iter()
					.filter_map(|x| x.as_str().map(str::to_string))
					.collect()
			})
			.unwrap_or_default();
		set_clauses.push("organization_permissions = ?".to_string());
		binds.push(serde_json::to_string(&perms).unwrap_or_else(|_| "[]".to_string()));
		updated_fields.push("organization_permissions");
	}
	if let Some(v) = body.get("status") {
		let s = v.as_str().unwrap_or("");
		if !matches!(s, "invited" | "accepted" | "declined") {
			return Err(AppError::bad_request("Invalid status"));
		}
		set_clauses.push("status = ?".to_string());
		binds.push(s.to_string());
		updated_fields.push("status");
	}

	if set_clauses.is_empty() {
		return Err(AppError::bad_request("No changes provided"));
	}

	let now = Utc::now().timestamp();
	set_clauses.push("updated_at = ?".to_string());
	updated_fields.push("updated_at");

	let sql = format!(
		"UPDATE organization_members SET {} WHERE organization_id = ? AND user_id = ?",
		set_clauses.join(", ")
	);
	let mut q = sqlx::query(&sql);
	for b in &binds {
		q = q.bind(b);
	}
	q.bind(now)
		.bind(&org.id)
		.bind(target_uid)
		.execute(&state.db)
		.await?;

	log_organization_audit(
		&state.db,
		&org.id,
		auth.0.id,
		"organization_member_updated",
		Some("user"),
		Some(&target_uid.to_string()),
		Some(&json!({ "updated_fields": updated_fields })),
	)
	.await;

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[delete("/{slug}/members/{userId}")]
pub async fn remove_member(
	path: web::Path<(String, i64)>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, target_uid) = path.into_inner();
	let org = get_organization_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Organization not found"))?;

	let is_self = auth.0.id == target_uid;
	let access = get_org_member_access(&state.db, &org.id, org.owner_user_id, auth.0.id)
		.await?
		.ok_or_else(|| AppError::forbidden("Access denied"))?;

	if !is_self && !access.has_org_perm(org_permissions::MANAGE_MEMBERS) {
		return Err(AppError::forbidden("Access denied"));
	}
	if org.owner_user_id == target_uid {
		return Err(AppError::bad_request("Cannot remove organization owner"));
	}

	sqlx::query("DELETE FROM organization_members WHERE organization_id = ? AND user_id = ?")
		.bind(&org.id)
		.bind(target_uid)
		.execute(&state.db)
		.await?;

	if !is_self {
		let now = Utc::now().timestamp();
		sqlx::query(
			"INSERT INTO notification_events \
			 (recipient_user_id, actor_user_id, event_type, object_type, object_id, created_at) \
			 VALUES (?, ?, 'organization_member_removed', 'organization', ?, ?) \
			 ON DUPLICATE KEY UPDATE created_at = VALUES(created_at), read_at = NULL",
		)
		.bind(target_uid)
		.bind(auth.0.id)
		.bind(&org.id)
		.bind(now)
		.execute(&state.db)
		.await?;
	}

	log_organization_audit(
		&state.db,
		&org.id,
		auth.0.id,
		if is_self {
			"organization_member_left"
		} else {
			"organization_member_removed"
		},
		Some("user"),
		Some(&target_uid.to_string()),
		None,
	)
	.await;

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[post("/invites/{inviteId}/accept")]
pub async fn accept_invite(
	path: web::Path<i64>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let invite_id = path.into_inner();
	let invite = sqlx::query(
		"SELECT id, organization_id, invited_user_id, role, organization_permissions \
		 FROM organization_invitations \
		 WHERE id = ? AND invited_user_id = ? AND status = 'pending' LIMIT 1",
	)
	.bind(invite_id)
	.bind(auth.0.id)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Invitation not found"))?;

	let org_id = row_str(&invite, "organization_id");
	let invited_uid = row_i64(&invite, "invited_user_id");
	let role = row_str(&invite, "role");
	let org_perms = row_opt_str(&invite, "organization_permissions").unwrap_or_else(|| "[]".to_string());
	let now = Utc::now().timestamp();

	sqlx::query(
		"UPDATE organization_invitations SET status = 'declined', updated_at = ? \
		 WHERE organization_id = ? AND invited_user_id = ? AND status = 'accepted' AND id <> ?",
	)
	.bind(now)
	.bind(&org_id)
	.bind(invited_uid)
	.bind(invite_id)
	.execute(&state.db)
	.await?;

	sqlx::query("UPDATE organization_invitations SET status = 'accepted', updated_at = ? WHERE id = ?")
		.bind(now)
		.bind(invite_id)
		.execute(&state.db)
		.await?;

	sqlx::query(
		"INSERT INTO organization_members \
		 (organization_id, user_id, role, status, project_permissions, organization_permissions, project_access_mode, created_at, updated_at) \
		 VALUES (?, ?, ?, 'accepted', '[]', ?, 'selected', ?, ?) \
		 ON DUPLICATE KEY UPDATE \
		 role = VALUES(role), status = 'accepted', project_permissions = '[]', \
		 organization_permissions = VALUES(organization_permissions), project_access_mode = 'selected', \
		 updated_at = VALUES(updated_at)",
	)
	.bind(&org_id)
	.bind(invited_uid)
	.bind(&role)
	.bind(&org_perms)
	.bind(now)
	.bind(now)
	.execute(&state.db)
	.await?;

	let default_proj_json =
		serde_json::to_string(DEFAULT_ORG_PROJECT_PERMISSIONS).unwrap_or_else(|_| "[]".to_string());
	sqlx::query(
		"INSERT INTO organization_member_project_overrides \
		 (organization_id, user_id, project_id, role, project_permissions, created_at, updated_at) \
		 SELECT op.organization_id, ?, op.project_id, NULL, ?, ?, ? \
		 FROM organization_projects op WHERE op.organization_id = ? \
		 ON DUPLICATE KEY UPDATE project_permissions = VALUES(project_permissions), updated_at = VALUES(updated_at)",
	)
	.bind(invited_uid)
	.bind(&default_proj_json)
	.bind(now)
	.bind(now)
	.bind(&org_id)
	.execute(&state.db)
	.await?;

	sqlx::query(
		"UPDATE notification_events SET read_at = ? \
		 WHERE recipient_user_id = ? AND event_type = 'organization_invite' \
		 AND object_type = 'organization' AND object_id = ?",
	)
	.bind(now)
	.bind(auth.0.id)
	.bind(&org_id)
	.execute(&state.db)
	.await?;

	log_organization_audit(
		&state.db,
		&org_id,
		auth.0.id,
		"organization_invite_accepted",
		Some("invite"),
		Some(&invite_id.to_string()),
		None,
	)
	.await;

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[post("/invites/{inviteId}/decline")]
pub async fn decline_invite(
	path: web::Path<i64>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let invite_id = path.into_inner();
	let now = Utc::now().timestamp();
	let res = sqlx::query(
		"UPDATE organization_invitations SET status = 'declined', updated_at = ? \
		 WHERE id = ? AND invited_user_id = ? AND status = 'pending'",
	)
	.bind(now)
	.bind(invite_id)
	.bind(auth.0.id)
	.execute(&state.db)
	.await?;

	if res.rows_affected() == 0 {
		return Err(AppError::not_found("Invitation not found"));
	}

	if let Some(row) = sqlx::query("SELECT organization_id FROM organization_invitations WHERE id = ? LIMIT 1")
		.bind(invite_id)
		.fetch_optional(&state.db)
		.await?
	{
		let org_id = row_str(&row, "organization_id");
		log_organization_audit(
			&state.db,
			&org_id,
			auth.0.id,
			"organization_invite_declined",
			Some("invite"),
			Some(&invite_id.to_string()),
			None,
		)
		.await;
	}

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}