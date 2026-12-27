use crate::{
	clients::db::{row_bool, row_i64, row_opt_str, row_str},
	error::AppError,
	middleware::auth::{AuthUser, OptionalAuthUser},
	state::AppState,
	utils::{
		cache::{get_cache_json, set_cache_json},
		organizations::{
			collaborator_permissions, org_permissions, parse_permissions_json,
			resolve_project_access, ALL_COLLABORATOR_PERMISSIONS,
		},
		project_cache::{bump_project_cache_version, get_project_cache_version},
		project_details::{
			get_project_by_slug, normalize_project_owner_role, normalize_project_role,
		},
		project_visibility::can_read_project,
		two_factor::{get_two_factor_row, verify_totp_code},
	},
};
use actix_web::{delete, get, patch, post, put, web, HttpResponse};
use chrono::Utc;
use serde_json::{json, Value};
use std::collections::HashSet;

const DEFAULT_COLLAB_PERMS: &[&str] = &[
	collaborator_permissions::EDIT_GALLERY,
	collaborator_permissions::UPLOAD_VERSION,
];

fn normalize_collab_perms(raw: Option<&Value>, fallback: &[&str]) -> Vec<String> {
	let items: Vec<String> = match raw.and_then(|v| v.as_array()) {
		Some(arr) => arr
			.iter()
			.filter_map(|v| v.as_str().map(str::to_string))
			.collect(),
		None => fallback.iter().map(|s| (*s).to_string()).collect(),
	};
	let mut seen = HashSet::new();
	items
		.into_iter()
		.filter(|p| ALL_COLLABORATOR_PERMISSIONS.contains(&p.as_str()) && seen.insert(p.clone()))
		.collect()
}

fn parse_bool_opt(v: Option<&Value>) -> bool {
	match v {
		Some(Value::Bool(b)) => *b,
		Some(Value::Number(n)) => n.as_i64() == Some(1),
		Some(Value::String(s)) => matches!(s.trim().to_lowercase().as_str(), "true" | "1"),
		_ => false,
	}
}

#[get("/{slug}/collaborators")]
pub async fn get_collaborators(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let row = sqlx::query(
		"SELECT p.id, p.user_id, p.slug, p.title, p.icon_url, p.project_type, \
		 p.owner_role, p.show_owner_as_author, \
		 u.username AS owner_username, u.slug AS owner_slug, u.avatar AS owner_avatar, \
		 u.isVerified AS owner_isVerified, u.active_profile_badge AS owner_activeProfileBadge \
		 FROM projects p INNER JOIN users u ON u.id = p.user_id WHERE p.slug = ? LIMIT 1",
	)
	.bind(&slug)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| {
		AppError::forbidden("You do not have permission to manage project collaborators")
	})?;

	let pid = row_str(&row, "id");
	let owner_id = row_i64(&row, "user_id");
	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	let can_invites = access.has_project_permission(collaborator_permissions::MANAGE_INVITES);
	let can_edit = access.has_project_permission(collaborator_permissions::EDIT_MEMBERS);
	let can_remove = access.has_project_permission(collaborator_permissions::REMOVE_MEMBERS);

	if !access.is_owner && !can_invites && !can_edit && !can_remove {
		return Err(AppError::forbidden(
			"You do not have permission to manage project collaborators",
		));
	}

	let rows = sqlx::query(
		"SELECT pm.id AS invitation_id, pm.user_id, pm.role, pm.status, pm.show_as_author, \
		 pm.permissions, pm.created_at, pm.updated_at, \
		 u.username, u.slug, u.avatar, u.isVerified, u.active_profile_badge AS activeProfileBadge \
		 FROM project_members pm INNER JOIN users u ON u.id = pm.user_id \
		 WHERE pm.project_id = ? AND pm.user_id <> ? AND pm.status IN ('pending', 'accept', 'accepted') \
		 ORDER BY CASE WHEN pm.status = 'pending' THEN 0 ELSE 1 END, pm.created_at DESC",
	)
	.bind(&pid)
	.bind(owner_id)
	.fetch_all(&state.db)
	.await?;

	let mut current_org = Value::Null;
	let mut org_options: Vec<Value> = Vec::new();
	let mut two_factor_enabled = false;

	if access.is_owner {
		if let Some(o) = sqlx::query(
			"SELECT o.id, o.slug, o.name, o.summary, o.icon_url FROM organization_projects op \
			 INNER JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci \
			 WHERE op.project_id = ? LIMIT 1",
		)
		.bind(&pid)
		.fetch_optional(&state.db)
		.await?
		{
			current_org = json!({
				"id": row_str(&o, "id"),
				"slug": row_str(&o, "slug"),
				"name": row_str(&o, "name"),
				"summary": row_opt_str(&o, "summary").unwrap_or_default(),
				"icon_url": row_opt_str(&o, "icon_url").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
			});
		}

		let opts = sqlx::query(
			"SELECT o.id, o.slug, o.name, o.summary, o.icon_url, o.owner_user_id, om.organization_permissions \
			 FROM organization_members om \
			 INNER JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = om.organization_id COLLATE utf8mb4_unicode_ci \
			 WHERE om.user_id = ? AND om.status = 'accepted' ORDER BY o.updated_at DESC",
		)
		.bind(auth.0.id)
		.fetch_all(&state.db)
		.await?;
		for o in opts {
			let ok = row_i64(&o, "owner_user_id") == auth.0.id
				|| parse_permissions_json(row_opt_str(&o, "organization_permissions").as_deref())
					.iter()
					.any(|p| p == org_permissions::ADD_PROJECT);
			if ok {
				org_options.push(json!({
					"id": row_str(&o, "id"),
					"slug": row_str(&o, "slug"),
					"name": row_str(&o, "name"),
					"summary": row_opt_str(&o, "summary").unwrap_or_default(),
					"icon_url": row_opt_str(&o, "icon_url").unwrap_or_else(|| "https://modifold.com/images/no-project-icon.svg".to_string()),
				}));
			}
		}

		if let Some((secret, enabled)) = get_two_factor_row(&state.db, auth.0.id).await {
			two_factor_enabled = enabled && !secret.is_empty();
		}
	}

	let available_perms: Vec<&str> = if access.is_owner {
		ALL_COLLABORATOR_PERMISSIONS.to_vec()
	} else {
		ALL_COLLABORATOR_PERMISSIONS
			.iter()
			.copied()
			.filter(|p| access.has_project_permission(p))
			.collect()
	};

	let collaborators: Vec<Value> = rows
		.iter()
		.map(|m| {
			let raw_status = row_str(m, "status");
			let perms = parse_permissions_json(row_opt_str(m, "permissions").as_deref());
			json!({
				"invitation_id": row_i64(m, "invitation_id"),
				"user_id": row_i64(m, "user_id"),
				"role": row_opt_str(m, "role"),
				"status": if raw_status == "accept" { "accepted" } else { raw_status.as_str() },
				"show_as_author": row_bool(m, "show_as_author"),
				"permissions": perms,
				"created_at": row_i64(m, "created_at"),
				"updated_at": row_i64(m, "updated_at"),
				"username": row_str(m, "username"),
				"slug": row_str(m, "slug"),
				"avatar": row_opt_str(m, "avatar"),
				"isVerified": row_i64(m, "isVerified"),
				"activeProfileBadge": row_opt_str(m, "activeProfileBadge"),
			})
		})
		.collect();

	Ok(HttpResponse::Ok().json(json!({
		"project": {
			"id": pid,
			"user_id": owner_id,
			"slug": row_str(&row, "slug"),
			"title": row_str(&row, "title"),
			"icon_url": row_opt_str(&row, "icon_url"),
			"project_type": row_str(&row, "project_type"),
			"current_user_id": auth.0.id,
			"organization": current_org,
			"permissions": {
				"is_owner": access.is_owner,
				"can_manage_invites": can_invites,
				"can_edit_members": can_edit,
				"can_remove_members": can_remove,
			},
		},
		"owner": {
			"user_id": owner_id,
			"username": row_str(&row, "owner_username"),
			"slug": row_str(&row, "owner_slug"),
			"avatar": row_opt_str(&row, "owner_avatar"),
			"isVerified": row_i64(&row, "owner_isVerified"),
			"activeProfileBadge": row_opt_str(&row, "owner_activeProfileBadge"),
			"role": normalize_project_owner_role(row_opt_str(&row, "owner_role").as_deref()),
			"show_as_author": row_bool(&row, "show_owner_as_author"),
			"status": "owner",
		},
		"organization_options": org_options,
		"security": { "two_factor_enabled": two_factor_enabled },
		"available_permissions": available_perms,
		"default_permissions": DEFAULT_COLLAB_PERMS,
		"collaborators": collaborators,
	})))
}

async fn invite_collaborator_impl(
	slug: &str,
	auth: &AuthUser,
	body: &Value,
	state: &AppState,
) -> Result<HttpResponse, AppError> {
	let (pid, owner_id, _, _, _, _) = get_project_by_slug(&state.db, slug)
		.await?
		.ok_or_else(|| {
			AppError::forbidden("You do not have permission to manage project invitations")
		})?;

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(collaborator_permissions::MANAGE_INVITES) {
		return Err(AppError::forbidden(
			"You do not have permission to manage project invitations",
		));
	}

	let user_row = if let Some(uid) = body.get("user_id").and_then(|v| v.as_i64()) {
		sqlx::query(
			"SELECT id, username, slug, avatar, isVerified, active_profile_badge AS activeProfileBadge FROM users WHERE id = ? LIMIT 1",
		)
		.bind(uid)
		.fetch_optional(&state.db)
		.await?
	} else {
		let ident = body
			.get("slug")
			.or_else(|| body.get("username"))
			.and_then(|v| v.as_str())
			.unwrap_or("")
			.trim();
		if ident.is_empty() {
			None
		} else {
			sqlx::query(
				"SELECT id, username, slug, avatar, isVerified, active_profile_badge AS activeProfileBadge FROM users WHERE slug = ? OR username = ? LIMIT 1",
			)
			.bind(ident)
			.bind(ident)
			.fetch_optional(&state.db)
			.await?
		}
	};

	let invited = user_row.ok_or_else(|| AppError::not_found("User not found"))?;
	let invited_id = row_i64(&invited, "id");
	if invited_id == owner_id {
		return Err(AppError::bad_request("The project owner is already a member"));
	}

	if let Some(ex) = sqlx::query("SELECT id, status FROM project_members WHERE project_id = ? AND user_id = ? LIMIT 1")
		.bind(&pid)
		.bind(invited_id)
		.fetch_optional(&state.db)
		.await?
	{
		let st = row_str(&ex, "status");
		if st == "accepted" || st == "accept" {
			return Err(AppError::conflict("User is already a project collaborator"));
		}
		if st == "pending" {
			return Err(AppError::conflict("An invitation is already pending for this user"));
		}
	}

	let req_perms = normalize_collab_perms(body.get("permissions"), DEFAULT_COLLAB_PERMS);
	let perms: Vec<String> = if access.is_owner {
		req_perms
	} else {
		req_perms
			.into_iter()
			.filter(|p| access.has_project_permission(p))
			.collect()
	};
	let role = normalize_project_role(body.get("role").and_then(|v| v.as_str()), "Member");
	let show_as_author = parse_bool_opt(body.get("show_as_author"));
	let now = Utc::now().timestamp();

	let mut tx = state.db.begin().await?;
	sqlx::query(
		"INSERT INTO project_members \
		 (project_id, user_id, role, status, show_as_author, permissions, invited_by_user_id, created_at, updated_at) \
		 VALUES (?, ?, ?, 'pending', ?, ?, ?, ?, ?) \
		 ON DUPLICATE KEY UPDATE \
		 role = VALUES(role), status = 'pending', show_as_author = VALUES(show_as_author), \
		 permissions = VALUES(permissions), invited_by_user_id = VALUES(invited_by_user_id), \
		 created_at = VALUES(created_at), updated_at = VALUES(updated_at)",
	)
	.bind(&pid)
	.bind(invited_id)
	.bind(&role)
	.bind(if show_as_author { 1 } else { 0 })
	.bind(serde_json::to_string(&perms)?)
	.bind(auth.0.id)
	.bind(now)
	.bind(now)
	.execute(&mut *tx)
	.await?;

	sqlx::query(
		"INSERT INTO notification_events \
		 (recipient_user_id, actor_user_id, event_type, object_type, object_id, created_at, read_at) \
		 VALUES (?, ?, 'project_collaboration_invite', 'project', ?, ?, NULL) \
		 ON DUPLICATE KEY UPDATE actor_user_id = VALUES(actor_user_id), created_at = VALUES(created_at), read_at = NULL",
	)
	.bind(invited_id)
	.bind(auth.0.id)
	.bind(&pid)
	.bind(now)
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;

	let inv = sqlx::query(
		"SELECT id, status, created_at, updated_at FROM project_members WHERE project_id = ? AND user_id = ? LIMIT 1",
	)
	.bind(&pid)
	.bind(invited_id)
	.fetch_one(&state.db)
	.await?;

	Ok(HttpResponse::Created().json(json!({
		"success": true,
		"collaborator": {
			"id": invited_id,
			"user_id": invited_id,
			"username": row_str(&invited, "username"),
			"slug": row_str(&invited, "slug"),
			"avatar": row_opt_str(&invited, "avatar"),
			"isVerified": row_i64(&invited, "isVerified"),
			"activeProfileBadge": row_opt_str(&invited, "activeProfileBadge"),
			"invitation_id": row_i64(&inv, "id"),
			"role": role,
			"status": row_str(&inv, "status"),
			"show_as_author": show_as_author,
			"permissions": perms,
			"created_at": row_i64(&inv, "created_at"),
			"updated_at": row_i64(&inv, "updated_at"),
		}
	})))
}

#[post("/{slug}/collaborators/invitations")]
pub async fn invite_collaborator(
	path: web::Path<String>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	invite_collaborator_impl(&path.into_inner(), &auth, &body, &state).await
}

#[post("/{slug}/members")]
pub async fn invite_member_alias(
	path: web::Path<String>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	invite_collaborator_impl(&path.into_inner(), &auth, &body, &state).await
}

#[patch("/{slug}/owner-attribution")]
pub async fn update_owner_attribution(
	path: web::Path<String>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let row = sqlx::query("SELECT id, user_id, slug, owner_role, show_owner_as_author FROM projects WHERE slug = ? LIMIT 1")
		.bind(&slug)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;

	let pid = row_str(&row, "id");
	let owner_id = row_i64(&row, "user_id");
	if owner_id != auth.0.id {
		return Err(AppError::forbidden(
			"Only the project owner can edit owner attribution",
		));
	}

	let role = if body.get("role").is_some() {
		normalize_project_owner_role(body.get("role").and_then(|v| v.as_str()))
	} else {
		normalize_project_owner_role(row_opt_str(&row, "owner_role").as_deref())
	};
	let show = if body.get("show_as_author").is_some() {
		parse_bool_opt(body.get("show_as_author"))
	} else {
		row_bool(&row, "show_owner_as_author")
	};

	sqlx::query("UPDATE projects SET owner_role = ?, show_owner_as_author = ?, updated_at = NOW() WHERE id = ? AND user_id = ?")
		.bind(&role)
		.bind(if show { 1 } else { 0 })
		.bind(&pid)
		.bind(auth.0.id)
		.execute(&state.db)
		.await?;

	bump_project_cache_version(&state.redis, &slug).await;
	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"role": role,
		"show_as_author": show,
	})))
}

#[post("/{slug}/transfer-ownership")]
pub async fn transfer_ownership(
	path: web::Path<String>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let target_uid = body
		.get("new_owner_user_id")
		.and_then(|v| v.as_i64())
		.filter(|&id| id > 0)
		.ok_or_else(|| {
			AppError::status_json(
				actix_web::http::StatusCode::BAD_REQUEST,
				json!({ "code": "INVALID_TARGET", "message": "A valid new owner is required" }),
			)
		})?;
	if auth.0.via_api_token {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::FORBIDDEN,
			json!({ "code": "INTERACTIVE_AUTH_REQUIRED", "message": "Ownership transfer requires an interactive session" }),
		));
	}
	let confirmation = body.get("confirmation").and_then(|v| v.as_str()).unwrap_or("").trim();
	let tfa_code: String = body
		.get("two_factor_code")
		.and_then(|v| v.as_str())
		.unwrap_or("")
		.chars()
		.filter(|c| !c.is_whitespace())
		.collect();

	let mut tx = state.db.begin().await?;
	let proj = sqlx::query(
		"SELECT p.id, p.user_id, p.slug, p.title, p.project_type, p.show_owner_as_author, \
		 u.username AS owner_username, u.slug AS owner_slug, u.avatar AS owner_avatar, \
		 u.isVerified AS owner_isVerified, u.active_profile_badge AS owner_activeProfileBadge \
		 FROM projects p INNER JOIN users u ON u.id = p.user_id WHERE p.slug = ? LIMIT 1 FOR UPDATE",
	)
	.bind(&slug)
	.fetch_optional(&mut *tx)
	.await?
	.ok_or_else(|| {
		AppError::status_json(
			actix_web::http::StatusCode::NOT_FOUND,
			json!({ "code": "PROJECT_NOT_FOUND", "message": "Project not found" }),
		)
	})?;

	let pid = row_str(&proj, "id");
	let cur_owner_id = row_i64(&proj, "user_id");
	if cur_owner_id != auth.0.id {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::FORBIDDEN,
			json!({ "code": "OWNER_ONLY", "message": "Only the project owner can transfer ownership" }),
		));
	}
	if target_uid == cur_owner_id {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "code": "INVALID_TARGET", "message": "The current owner cannot be selected" }),
		));
	}

	let target = sqlx::query(
		"SELECT pm.status, u.username, u.slug, u.avatar, u.isVerified, u.active_profile_badge AS activeProfileBadge \
		 FROM project_members pm INNER JOIN users u ON u.id = pm.user_id \
		 WHERE pm.project_id = ? AND pm.user_id = ? LIMIT 1 FOR UPDATE",
	)
	.bind(&pid)
	.bind(target_uid)
	.fetch_optional(&mut *tx)
	.await?;

	let Some(t) = target.filter(|r| matches!(row_str(r, "status").as_str(), "accept" | "accepted")) else {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "code": "TARGET_NOT_ACCEPTED", "message": "The new owner must be an accepted project collaborator" }),
		));
	};

	let t_slug = row_str(&t, "slug");
	let t_uname = row_str(&t, "username");
	let handle = if t_slug.is_empty() { &t_uname } else { &t_slug };
	if confirmation != handle {
		return Err(AppError::status_json(
			actix_web::http::StatusCode::BAD_REQUEST,
			json!({ "code": "CONFIRMATION_MISMATCH", "message": "Confirmation does not match the new owner" }),
		));
	}

	if let Some((secret, true)) = get_two_factor_row(&state.db, auth.0.id).await {
		if !secret.is_empty() {
			if tfa_code.is_empty() {
				return Err(AppError::status_json(
					actix_web::http::StatusCode::BAD_REQUEST,
					json!({ "code": "TWO_FACTOR_REQUIRED", "message": "Two-factor authentication code is required" }),
				));
			}
			if !verify_totp_code(&secret, &tfa_code) {
				return Err(AppError::status_json(
					actix_web::http::StatusCode::BAD_REQUEST,
					json!({ "code": "INVALID_TWO_FACTOR_CODE", "message": "Invalid two-factor authentication code" }),
				));
			}
			sqlx::query("UPDATE user_two_factor SET last_used_at = ? WHERE user_id = ?")
				.bind(Utc::now().timestamp_millis())
				.bind(auth.0.id)
				.execute(&mut *tx)
				.await?;
		}
	}

	let now = Utc::now().timestamp();
	sqlx::query("DELETE FROM project_members WHERE project_id = ? AND user_id = ?")
		.bind(&pid)
		.bind(target_uid)
		.execute(&mut *tx)
		.await?;
	sqlx::query("UPDATE projects SET user_id = ?, owner_role = 'Owner', show_owner_as_author = 1, updated_at = NOW() WHERE id = ? AND user_id = ?")
		.bind(target_uid)
		.bind(&pid)
		.bind(cur_owner_id)
		.execute(&mut *tx)
		.await?;

	let all_perms = serde_json::to_string(ALL_COLLABORATOR_PERMISSIONS)?;
	let show_owner = row_bool(&proj, "show_owner_as_author");
	sqlx::query(
		"INSERT INTO project_members (project_id, user_id, role, status, show_as_author, permissions, invited_by_user_id, created_at, updated_at) \
		 VALUES (?, ?, 'Maintainer', 'accepted', ?, ?, NULL, ?, ?) \
		 ON DUPLICATE KEY UPDATE role = 'Maintainer', status = 'accepted', show_as_author = VALUES(show_as_author), \
		 permissions = VALUES(permissions), invited_by_user_id = NULL, updated_at = VALUES(updated_at)",
	)
	.bind(&pid)
	.bind(cur_owner_id)
	.bind(if show_owner { 1 } else { 0 })
	.bind(&all_perms)
	.bind(now)
	.bind(now)
	.execute(&mut *tx)
	.await?;

	sqlx::query(
		"DELETE FROM notification_events WHERE recipient_user_id = ? AND event_type = 'project_collaboration_invite' AND object_type = 'project' AND object_id = ?",
	)
	.bind(target_uid)
	.bind(&pid)
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;

	bump_project_cache_version(&state.redis, &slug).await;
	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"project": {
			"id": pid,
			"slug": row_str(&proj, "slug"),
			"title": row_str(&proj, "title"),
			"project_type": row_str(&proj, "project_type"),
			"user_id": target_uid,
		},
		"owner": {
			"user_id": target_uid,
			"username": t_uname,
			"slug": t_slug,
			"avatar": row_opt_str(&t, "avatar"),
			"isVerified": row_i64(&t, "isVerified"),
			"activeProfileBadge": row_opt_str(&t, "activeProfileBadge"),
			"role": "Owner",
			"show_as_author": true,
			"status": "owner",
		},
		"former_owner": {
			"user_id": cur_owner_id,
			"username": row_str(&proj, "owner_username"),
			"slug": row_str(&proj, "owner_slug"),
			"avatar": row_opt_str(&proj, "owner_avatar"),
			"isVerified": row_i64(&proj, "owner_isVerified"),
			"activeProfileBadge": row_opt_str(&proj, "owner_activeProfileBadge"),
			"role": "Maintainer",
			"status": "accepted",
			"show_as_author": show_owner,
			"permissions": ALL_COLLABORATOR_PERMISSIONS,
			"created_at": now,
			"updated_at": now,
		}
	})))
}

async fn update_collaborator_impl(
	slug: &str,
	target_uid: i64,
	auth: &AuthUser,
	body: &Value,
	state: &AppState,
) -> Result<HttpResponse, AppError> {
	let (pid, owner_id, _, _, _, _) = get_project_by_slug(&state.db, slug)
		.await?
		.ok_or_else(|| {
			AppError::forbidden("You do not have permission to edit project collaborators")
		})?;
	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	if !access.has_project_permission(collaborator_permissions::EDIT_MEMBERS) {
		return Err(AppError::forbidden(
			"You do not have permission to edit project collaborators",
		));
	}
	if target_uid == owner_id {
		return Err(AppError::bad_request("Project owner permissions cannot be changed"));
	}
	if !access.is_owner && target_uid == auth.0.id {
		return Err(AppError::bad_request(
			"You cannot change your own collaborator permissions",
		));
	}

	let collab = sqlx::query(
		"SELECT role, show_as_author, permissions FROM project_members \
		 WHERE project_id = ? AND user_id = ? AND status IN ('pending', 'accept', 'accepted') LIMIT 1",
	)
	.bind(&pid)
	.bind(target_uid)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Collaborator not found"))?;

	let cur_perms = parse_permissions_json(row_opt_str(&collab, "permissions").as_deref());
	let req_perms = if body.get("permissions").is_some() {
		normalize_collab_perms(body.get("permissions"), &[])
	} else {
		cur_perms.clone()
	};
	let perms: Vec<String> = if access.is_owner {
		req_perms
	} else {
		ALL_COLLABORATOR_PERMISSIONS
			.iter()
			.copied()
			.filter(|p| {
				if access.has_project_permission(p) {
					req_perms.iter().any(|rp| rp == p)
				} else {
					cur_perms.iter().any(|cp| cp == p)
				}
			})
			.map(str::to_string)
			.collect()
	};
	let role = if body.get("role").is_some() {
		normalize_project_role(body.get("role").and_then(|v| v.as_str()), "Member")
	} else {
		normalize_project_role(row_opt_str(&collab, "role").as_deref(), "Member")
	};
	let show = if body.get("show_as_author").is_some() {
		parse_bool_opt(body.get("show_as_author"))
	} else {
		row_bool(&collab, "show_as_author")
	};

	sqlx::query(
		"UPDATE project_members SET role = ?, show_as_author = ?, permissions = ?, updated_at = ? \
		 WHERE project_id = ? AND user_id = ? AND status IN ('pending', 'accept', 'accepted')",
	)
	.bind(&role)
	.bind(if show { 1 } else { 0 })
	.bind(serde_json::to_string(&perms)?)
	.bind(Utc::now().timestamp())
	.bind(&pid)
	.bind(target_uid)
	.execute(&state.db)
	.await?;

	bump_project_cache_version(&state.redis, slug).await;
	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"role": role,
		"show_as_author": show,
		"permissions": perms,
	})))
}

#[patch("/{slug}/collaborators/{userId}")]
pub async fn patch_collaborator(
	path: web::Path<(String, i64)>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, uid) = path.into_inner();
	update_collaborator_impl(&slug, uid, &auth, &body, &state).await
}

#[put("/{slug}/members/{userId}")]
pub async fn put_member_alias(
	path: web::Path<(String, i64)>,
	auth: AuthUser,
	body: web::Json<Value>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, uid) = path.into_inner();
	update_collaborator_impl(&slug, uid, &auth, &body, &state).await
}

async fn remove_collaborator_impl(
	slug: &str,
	target_uid: i64,
	auth: &AuthUser,
	state: &AppState,
) -> Result<HttpResponse, AppError> {
	let (pid, owner_id, _, _, _, _) = get_project_by_slug(&state.db, slug)
		.await?
		.ok_or_else(|| AppError::not_found("Project not found"))?;
	if target_uid == owner_id {
		return Err(AppError::bad_request("Project owner cannot be removed"));
	}

	let access = resolve_project_access(&state.db, &pid, Some(owner_id), auth.0.id).await;
	let member = sqlx::query("SELECT status FROM project_members WHERE project_id = ? AND user_id = ? LIMIT 1")
		.bind(&pid)
		.bind(target_uid)
		.fetch_optional(&state.db)
		.await?
		.ok_or_else(|| AppError::not_found("Collaborator not found"))?;

	let st = row_str(&member, "status");
	let is_self = target_uid == auth.0.id;
	let allowed = access.is_owner
		|| is_self
		|| if st == "pending" {
			access.has_project_permission(collaborator_permissions::MANAGE_INVITES)
		} else {
			access.has_project_permission(collaborator_permissions::REMOVE_MEMBERS)
		};
	if !allowed {
		return Err(AppError::forbidden(
			"You do not have permission to remove this collaborator",
		));
	}

	let mut tx = state.db.begin().await?;
	sqlx::query("DELETE FROM project_members WHERE project_id = ? AND user_id = ?")
		.bind(&pid)
		.bind(target_uid)
		.execute(&mut *tx)
		.await?;
	sqlx::query(
		"DELETE FROM notification_events WHERE recipient_user_id = ? AND event_type = 'project_collaboration_invite' AND object_type = 'project' AND object_id = ?",
	)
	.bind(target_uid)
	.bind(&pid)
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;

	bump_project_cache_version(&state.redis, slug).await;
	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[delete("/{slug}/collaborators/{userId}")]
pub async fn delete_collaborator(
	path: web::Path<(String, i64)>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, uid) = path.into_inner();
	remove_collaborator_impl(&slug, uid, &auth, &state).await
}

#[delete("/{slug}/members/{userId}")]
pub async fn delete_member_alias(
	path: web::Path<(String, i64)>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (slug, uid) = path.into_inner();
	remove_collaborator_impl(&slug, uid, &auth, &state).await
}

#[post("/collaborator-invitations/{inviteId}/{action}")]
pub async fn respond_invitation(
	path: web::Path<(i64, String)>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let (invite_id, raw_action) = path.into_inner();
	let action = raw_action.to_lowercase();
	if action != "accept" && action != "decline" {
		return Err(AppError::bad_request("Unsupported invitation action"));
	}

	let mut tx = state.db.begin().await?;
	let inv = sqlx::query(
		"SELECT pm.id, pm.project_id, pm.status, p.slug, p.title, p.project_type \
		 FROM project_members pm INNER JOIN projects p ON p.id = pm.project_id \
		 WHERE pm.id = ? AND pm.user_id = ? LIMIT 1 FOR UPDATE",
	)
	.bind(invite_id)
	.bind(auth.0.id)
	.fetch_optional(&mut *tx)
	.await?;

	let Some(inv) = inv.filter(|r| row_str(r, "status") == "pending") else {
		return Err(AppError::not_found("Pending invitation not found"));
	};

	let pid = row_str(&inv, "project_id");
	let pslug = row_str(&inv, "slug");
	let next_status = if action == "accept" { "accepted" } else { "declined" };

	sqlx::query("UPDATE project_members SET status = ?, updated_at = ? WHERE id = ?")
		.bind(next_status)
		.bind(Utc::now().timestamp())
		.bind(invite_id)
		.execute(&mut *tx)
		.await?;
	sqlx::query(
		"DELETE FROM notification_events WHERE recipient_user_id = ? AND event_type = 'project_collaboration_invite' AND object_type = 'project' AND object_id = ?",
	)
	.bind(auth.0.id)
	.bind(&pid)
	.execute(&mut *tx)
	.await?;
	tx.commit().await?;

	bump_project_cache_version(&state.redis, &pslug).await;
	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"action": action,
		"project": {
			"id": pid,
			"slug": pslug,
			"title": row_str(&inv, "title"),
			"project_type": row_str(&inv, "project_type"),
		}
	})))
}

#[get("/{slug}/members")]
pub async fn get_public_members(
	path: web::Path<String>,
	auth_user: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let Some((pid, owner_id, pslug, p_status, p_vis, _)) = get_project_by_slug(&state.db, &slug).await? else {
		return Err(AppError::not_found("Project not found"));
	};
	if !can_read_project(
		&state.db,
		&pid,
		owner_id,
		&p_status,
		&p_vis,
		auth_user.0.map(|u| u.id),
	)
	.await
	{
		return Err(AppError::not_found("Project not found"));
	}

	let ver = get_project_cache_version(&state.redis, &pslug).await;
	let cache_key = format!("modifold_project_members_{pslug}_{ver}");
	if let Some(cached) = get_cache_json(&state.redis, &cache_key).await {
		return Ok(HttpResponse::Ok().json(cached));
	}

	let rows = sqlx::query(
		"SELECT pm.user_id, pm.role, 'accepted' AS status, u.username, u.slug, u.avatar, u.isVerified, u.active_profile_badge AS activeProfileBadge \
		 FROM project_members pm LEFT JOIN users u ON pm.user_id = u.id \
		 WHERE pm.project_id = ? AND pm.user_id <> ? AND pm.show_as_author = 1 AND pm.status IN ('accept', 'accepted')",
	)
	.bind(&pid)
	.bind(owner_id)
	.fetch_all(&state.db)
	.await?;

	let members: Vec<Value> = rows
		.iter()
		.map(|r| {
			json!({
				"user_id": row_i64(r, "user_id"),
				"role": row_opt_str(r, "role"),
				"status": row_str(r, "status"),
				"username": row_str(r, "username"),
				"slug": row_str(r, "slug"),
				"avatar": row_opt_str(r, "avatar"),
				"isVerified": row_i64(r, "isVerified"),
				"activeProfileBadge": row_opt_str(r, "activeProfileBadge"),
			})
		})
		.collect();

	let val = Value::Array(members);
	set_cache_json(&state.redis, &cache_key, &val, 30).await;
	Ok(HttpResponse::Ok().json(val))
}