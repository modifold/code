use super::{
	get_default_project_permissions, get_org_member_access, get_organization_by_slug,
	normalize_project_override_permissions_str, ALL_ORG_PERMISSIONS, DEFAULT_ORG_ICON,
	DEFAULT_ORG_PROJECT_PERMISSIONS,
};
use crate::{
	clients::db::{row_i64, row_opt_str, row_str},
	clients::storage::StorageScope,
	error::AppError,
	middleware::auth::{AuthUser, OptionalAuthUser},
	state::AppState,
	utils::{
		images::{process_image, store_image, ProcessImageOptions},
		organizations::{
			expand_project_permissions, log_organization_audit, org_permissions,
			parse_permissions_json, ALL_COLLABORATOR_PERMISSIONS,
		},
		sanitize::{sanitize_external_url, sanitize_plain_text},
		slug::{get_slug_validation_message, normalize_slug_input, validate_slug},
		two_factor::get_two_factor_row,
	},
};
use actix_multipart::Multipart;
use actix_web::{delete, get, http::StatusCode, post, put, web, HttpResponse};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::Utc;
use futures_util::TryStreamExt;
use rand::RngCore;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

fn contains_emoji(s: &str) -> bool {
	s.chars().any(|c| {
		let cp = c as u32;
		(0x1F300..=0x1FAFF).contains(&cp) || (0x2600..=0x27BF).contains(&cp)
	})
}

fn generate_id() -> String {
	let mut bytes = [0u8; 6];
	rand::thread_rng().fill_bytes(&mut bytes);
	URL_SAFE_NO_PAD.encode(bytes)
}

fn slugify_name(name: &str) -> String {
	let mut out = String::new();
	let mut last_dash = false;
	for c in name.to_lowercase().chars() {
		if c.is_ascii_alphanumeric() {
			out.push(c);
			last_dash = false;
		} else if (c.is_whitespace() || c == '-') && !last_dash && !out.is_empty() {
			out.push('-');
			last_dash = true;
		}
	}
	out.trim_matches('-').to_string()
}

fn sanitize_optional_org_link(val: Option<&Value>) -> (bool, Option<String>, bool) {
	let Some(v) = val else {
		return (false, None, false);
	};
	let raw = v.as_str().map(str::trim).unwrap_or("");
	if raw.is_empty() {
		return (true, None, false);
	}
	match sanitize_external_url(raw) {
		Some(safe) => (true, Some(safe), false),
		None => (true, None, true),
	}
}

#[get("/dashboard/organizations")]
pub async fn dashboard_organizations(
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let rows = sqlx::query(
		"SELECT o.id, o.slug, o.name, o.summary, o.icon_url, o.owner_user_id, \
		 om.role, om.status, om.project_permissions, om.organization_permissions, om.project_access_mode, \
		 (SELECT COUNT(*) FROM organization_members om2 \
		  WHERE om2.organization_id COLLATE utf8mb4_unicode_ci = o.id COLLATE utf8mb4_unicode_ci \
		  AND om2.status = 'accepted') AS members_count, \
		 (SELECT COUNT(*) FROM organization_projects op \
		  WHERE op.organization_id COLLATE utf8mb4_unicode_ci = o.id COLLATE utf8mb4_unicode_ci) AS projects_count \
		 FROM organization_members om \
		 INNER JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = om.organization_id COLLATE utf8mb4_unicode_ci \
		 WHERE om.user_id = ? AND om.status = 'accepted' \
		 ORDER BY o.updated_at DESC",
	)
	.bind(auth.0.id)
	.fetch_all(&state.db)
	.await?;

	let organizations: Vec<Value> = rows
		.iter()
		.map(|r| {
			let owner_id = row_i64(r, "owner_user_id");
			let is_owner = owner_id == auth.0.id;
			let org_perms: HashSet<String> = if is_owner {
				ALL_ORG_PERMISSIONS.iter().map(|s| (*s).to_string()).collect()
			} else {
				parse_permissions_json(row_opt_str(r, "organization_permissions").as_deref())
					.into_iter()
					.collect()
			};
			let can_manage = is_owner || ALL_ORG_PERMISSIONS.iter().any(|&p| org_perms.contains(p));
			json!({
				"id": row_str(r, "id"),
				"slug": row_str(r, "slug"),
				"name": row_str(r, "name"),
				"summary": row_opt_str(r, "summary").unwrap_or_default(),
				"icon_url": row_opt_str(r, "icon_url").filter(|s| !s.is_empty()).unwrap_or_else(|| DEFAULT_ORG_ICON.to_string()),
				"discord_url": Value::Null,
				"website_url": Value::Null,
				"twitter_url": Value::Null,
				"bluesky_url": Value::Null,
				"telegram_url": Value::Null,
				"youtube_url": Value::Null,
				"members_count": row_i64(r, "members_count"),
				"projects_count": row_i64(r, "projects_count"),
				"role": row_str(r, "role"),
				"is_owner": is_owner,
				"can_manage": can_manage,
			})
		})
		.collect();

	Ok(HttpResponse::Ok().json(json!({ "organizations": organizations })))
}

#[post("")]
pub async fn create_organization(
	body: web::Json<Value>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let raw_name = sanitize_plain_text(
		body.get("name").and_then(|v| v.as_str()).unwrap_or(""),
		false,
	);
	let raw_slug = sanitize_plain_text(
		body.get("slug").and_then(|v| v.as_str()).unwrap_or(""),
		false,
	);
	let raw_summary = sanitize_plain_text(
		body.get("summary").and_then(|v| v.as_str()).unwrap_or(""),
		true,
	);
	let icon_url = sanitize_plain_text(
		body.get("icon_url").and_then(|v| v.as_str()).unwrap_or(""),
		false,
	);

	if contains_emoji(&raw_name) {
		return Err(AppError::status_json(
			StatusCode::BAD_REQUEST,
			json!({ "code": "name_emoji", "message": "Names cannot contain emoji" }),
		));
	}
	if raw_name.is_empty() || raw_summary.is_empty() {
		return Err(AppError::bad_request("Name and summary are required"));
	}

	let base_slug = if raw_slug.is_empty() {
		normalize_slug_input(&slugify_name(&raw_name), 64)
	} else {
		normalize_slug_input(&raw_slug, 64)
	};
	let validation = validate_slug(&base_slug, 3, 64, false);
	if !validation.valid {
		let reason = validation.reason.unwrap_or("invalid_slug");
		return Err(AppError::status_json(
			StatusCode::BAD_REQUEST,
			json!({
				"message": get_slug_validation_message(Some(reason)),
				"code": reason,
			}),
		));
	}

	let exists = sqlx::query("SELECT 1 FROM organizations WHERE slug = ? LIMIT 1")
		.bind(&validation.normalized)
		.fetch_optional(&state.db)
		.await?;
	if exists.is_some() {
		return Err(AppError::status_json(
			StatusCode::BAD_REQUEST,
			json!({ "message": "This URL is already taken", "code": "slug_taken" }),
		));
	}

	let now = Utc::now().timestamp();
	let org_id = generate_id();
	let final_icon = if icon_url.is_empty() {
		DEFAULT_ORG_ICON.to_string()
	} else {
		icon_url
	};

	sqlx::query(
		"INSERT INTO organizations \
		 (id, slug, name, summary, icon_url, owner_user_id, created_at, updated_at) \
		 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
	)
	.bind(&org_id)
	.bind(&validation.normalized)
	.bind(&raw_name)
	.bind(&raw_summary)
	.bind(&final_icon)
	.bind(auth.0.id)
	.bind(now)
	.bind(now)
	.execute(&state.db)
	.await?;

	let org_perms_json = serde_json::to_string(ALL_ORG_PERMISSIONS).unwrap_or_else(|_| "[]".to_string());
	sqlx::query(
		"INSERT INTO organization_members \
		 (organization_id, user_id, role, status, project_permissions, organization_permissions, created_at, updated_at) \
		 VALUES (?, ?, 'Owner', 'accepted', '[]', ?, ?, ?)",
	)
	.bind(&org_id)
	.bind(auth.0.id)
	.bind(&org_perms_json)
	.bind(now)
	.bind(now)
	.execute(&state.db)
	.await?;

	log_organization_audit(
		&state.db,
		&org_id,
		auth.0.id,
		"organization_created",
		Some("organization"),
		Some(&org_id),
		Some(&json!({ "name": raw_name, "slug": validation.normalized })),
	)
	.await;

	Ok(HttpResponse::Created().json(json!({
		"success": true,
		"organization": {
			"id": org_id,
			"slug": validation.normalized,
			"name": raw_name,
			"summary": raw_summary,
			"icon_url": final_icon,
		}
	})))
}

#[derive(Deserialize)]
pub struct SlugAvailQuery {
	pub current: Option<String>,
}

#[get("/slug-availability/{slug}")]
pub async fn check_slug_availability(
	path: web::Path<String>,
	query: web::Query<SlugAvailQuery>,
	_auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let candidate = normalize_slug_input(&path.into_inner(), 64);
	let current_slug = query
		.current
		.as_deref()
		.unwrap_or("")
		.to_lowercase();
	let allow_legacy = !candidate.is_empty() && candidate == current_slug;
	let validation = validate_slug(&candidate, 3, 64, allow_legacy);

	if !validation.valid {
		return Ok(HttpResponse::Ok().json(json!({
			"available": false,
			"normalized": validation.normalized,
			"reason": validation.reason,
			"message": get_slug_validation_message(validation.reason),
		})));
	}

	if validation.normalized == current_slug {
		return Ok(HttpResponse::Ok().json(json!({
			"available": true,
			"normalized": validation.normalized,
			"reason": Value::Null,
			"message": Value::Null,
		})));
	}

	let exists = sqlx::query("SELECT 1 FROM organizations WHERE slug = ? LIMIT 1")
		.bind(&validation.normalized)
		.fetch_optional(&state.db)
		.await?;
	if exists.is_some() {
		return Ok(HttpResponse::Ok().json(json!({
			"available": false,
			"normalized": validation.normalized,
			"reason": "slug_taken",
			"message": "This URL is already taken",
		})));
	}

	Ok(HttpResponse::Ok().json(json!({
		"available": true,
		"normalized": validation.normalized,
		"reason": Value::Null,
		"message": Value::Null,
	})))
}

#[get("/{slug}")]
pub async fn get_organization(
	path: web::Path<String>,
	auth: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let org = get_organization_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Organization not found"))?;

	let viewer_access = if let Some(ref u) = auth.0 {
		get_org_member_access(&state.db, &org.id, org.owner_user_id, u.id).await?
	} else {
		None
	};
	let can_view_all = viewer_access.is_some();

	let member_rows = sqlx::query(
		"SELECT om.user_id, om.role, om.status, om.project_permissions, om.organization_permissions, \
		 u.username, u.slug, u.avatar, u.isVerified, u.active_profile_badge AS activeProfileBadge \
		 FROM organization_members om \
		 INNER JOIN users u ON u.id = om.user_id \
		 WHERE om.organization_id = ? AND om.status = 'accepted' \
		 ORDER BY (om.user_id = ?) DESC, om.created_at ASC",
	)
	.bind(&org.id)
	.bind(org.owner_user_id)
	.fetch_all(&state.db)
	.await?;

	let proj_sql = format!(
		"SELECT p.id, p.user_id, p.slug, p.title, p.summary, p.icon_url, p.downloads, p.followers, p.updated_at, p.tags, p.project_type \
		 FROM organization_projects op \
		 INNER JOIN projects p ON p.id COLLATE utf8mb4_unicode_ci = op.project_id COLLATE utf8mb4_unicode_ci \
		 WHERE op.organization_id = ? {} \
		 ORDER BY p.updated_at DESC",
		if can_view_all { "" } else { "AND p.status = 'approved'" }
	);
	let proj_rows = sqlx::query(&proj_sql)
		.bind(&org.id)
		.fetch_all(&state.db)
		.await?;

	let members: Vec<Value> = member_rows
		.iter()
		.map(|r| {
			json!({
				"user_id": row_i64(r, "user_id"),
				"username": row_str(r, "username"),
				"slug": row_opt_str(r, "slug"),
				"avatar": row_opt_str(r, "avatar"),
				"isVerified": row_i64(r, "isVerified"),
				"activeProfileBadge": row_opt_str(r, "activeProfileBadge"),
				"role": row_str(r, "role"),
				"status": row_str(r, "status"),
				"project_permissions": parse_permissions_json(row_opt_str(r, "project_permissions").as_deref()),
				"organization_permissions": parse_permissions_json(row_opt_str(r, "organization_permissions").as_deref()),
			})
		})
		.collect();

	let viewer_id = auth.0.as_ref().map(|u| u.id).unwrap_or(0);
	let mut liked_set = HashSet::new();
	if viewer_id > 0 && !proj_rows.is_empty() {
		let proj_ids: Vec<String> = proj_rows.iter().map(|r| row_str(r, "id")).collect();
		let ph = vec!["?"; proj_ids.len()].join(",");
		let sql = format!("SELECT project_id FROM project_likes WHERE user_id = ? AND project_id IN ({ph})");
		let mut q = sqlx::query(&sql).bind(viewer_id);
		for id in &proj_ids {
			q = q.bind(id);
		}
		if let Ok(liked_rows) = q.fetch_all(&state.db).await {
			for r in liked_rows {
				liked_set.insert(row_str(&r, "project_id"));
			}
		}
	}

	let projects: Vec<Value> = proj_rows
		.iter()
		.map(|r| {
			let id = row_str(r, "id");
			let tags: Vec<String> = row_opt_str(r, "tags")
				.unwrap_or_default()
				.split(',')
				.map(str::trim)
				.filter(|s| !s.is_empty())
				.map(str::to_string)
				.collect();
			json!({
				"id": id,
				"user_id": row_i64(r, "user_id"),
				"slug": row_str(r, "slug"),
				"title": row_str(r, "title"),
				"summary": row_opt_str(r, "summary"),
				"icon_url": row_opt_str(r, "icon_url"),
				"downloads": row_i64(r, "downloads"),
				"followers": row_i64(r, "followers"),
				"is_liked": liked_set.contains(&id),
				"updated_at": row_i64(r, "updated_at"),
				"tags": tags,
				"project_type": row_opt_str(r, "project_type"),
			})
		})
		.collect();

	let mut org_json = org.summary_json();
	if let Some(obj) = org_json.as_object_mut() {
		obj.insert("owner_user_id".to_string(), json!(org.owner_user_id));
		obj.insert("created_at".to_string(), json!(org.created_at));
		obj.insert("updated_at".to_string(), json!(org.updated_at));
	}

	let my_perms = viewer_access.map(|a| {
		json!({
			"is_owner": a.is_owner,
			"project_permissions": a.project_permissions.into_iter().collect::<Vec<_>>(),
			"organization_permissions": a.organization_permissions.into_iter().collect::<Vec<_>>(),
		})
	});

	Ok(HttpResponse::Ok().json(json!({
		"organization": org_json,
		"members": members,
		"projects": projects,
		"my_permissions": my_perms,
	})))
}

#[get("/{slug}/settings")]
pub async fn get_organization_settings(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let org = get_organization_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Organization not found"))?;

	let access = get_org_member_access(&state.db, &org.id, org.owner_user_id, auth.0.id)
		.await?
		.ok_or_else(|| AppError::forbidden("Access denied"))?;

	let two_factor_enabled = if access.is_owner {
		get_two_factor_row(&state.db, auth.0.id)
			.await
			.map(|(_, enabled)| enabled)
			.unwrap_or(false)
	} else {
		false
	};

	let member_rows = sqlx::query(
		"SELECT om.user_id, om.role, om.status, om.project_permissions, om.organization_permissions, \
		 om.project_access_mode, u.username, u.slug, u.avatar, u.isVerified, \
		 u.active_profile_badge AS activeProfileBadge \
		 FROM organization_members om \
		 INNER JOIN users u ON u.id = om.user_id \
		 WHERE om.organization_id = ? \
		 ORDER BY (om.user_id = ?) DESC, om.created_at ASC",
	)
	.bind(&org.id)
	.bind(org.owner_user_id)
	.fetch_all(&state.db)
	.await?;

	let invite_rows = sqlx::query(
		"SELECT oi.id, oi.invited_user_id, oi.invited_by_user_id, oi.role, \
		 oi.project_permissions, oi.organization_permissions, oi.created_at, \
		 u.username, u.slug, u.avatar, u.isVerified, u.active_profile_badge AS activeProfileBadge \
		 FROM organization_invitations oi \
		 INNER JOIN users u ON u.id = oi.invited_user_id \
		 WHERE oi.organization_id = ? AND oi.status = 'pending' \
		 ORDER BY oi.created_at DESC",
	)
	.bind(&org.id)
	.fetch_all(&state.db)
	.await?;

	let proj_rows = sqlx::query(
		"SELECT p.id, p.user_id, p.slug, p.title, p.summary, p.icon_url, p.tags \
		 FROM organization_projects op \
		 INNER JOIN projects p ON p.id COLLATE utf8mb4_unicode_ci = op.project_id COLLATE utf8mb4_unicode_ci \
		 WHERE op.organization_id = ? ORDER BY p.updated_at DESC",
	)
	.bind(&org.id)
	.fetch_all(&state.db)
	.await?;

	let override_rows = sqlx::query(
		"SELECT user_id, project_id, role, project_permissions \
		 FROM organization_member_project_overrides WHERE organization_id = ?",
	)
	.bind(&org.id)
	.fetch_all(&state.db)
	.await?;

	let direct_rows = sqlx::query(
		"SELECT pm.user_id, pm.project_id, pm.permissions \
		 FROM project_members pm \
		 INNER JOIN organization_projects op \
		 ON op.project_id COLLATE utf8mb4_unicode_ci = pm.project_id COLLATE utf8mb4_unicode_ci \
		 WHERE op.organization_id = ? AND pm.status IN ('accept', 'accepted')",
	)
	.bind(&org.id)
	.fetch_all(&state.db)
	.await?;

	#[derive(Clone)]
	struct OverrideItem {
		project_id: String,
		role: Option<String>,
		project_permissions: Option<Vec<String>>,
	}

	let mut overrides_by_user: HashMap<i64, HashMap<String, OverrideItem>> = HashMap::new();
	for r in &override_rows {
		let uid = row_i64(r, "user_id");
		let pid = row_str(r, "project_id");
		let perms_raw = row_opt_str(r, "project_permissions");
		let perms = perms_raw
			.as_deref()
			.map(|s| normalize_project_override_permissions_str(Some(s)));
		overrides_by_user.entry(uid).or_default().insert(
			pid.clone(),
			OverrideItem {
				project_id: pid,
				role: row_opt_str(r, "role"),
				project_permissions: perms,
			},
		);
	}

	let mut direct_by_user: HashMap<i64, Vec<Value>> = HashMap::new();
	let mut direct_viewer_perms: HashMap<String, HashSet<String>> = HashMap::new();
	for r in &direct_rows {
		let uid = row_i64(r, "user_id");
		let pid = row_str(r, "project_id");
		let raw = row_opt_str(r, "permissions");
		let norm = normalize_project_override_permissions_str(raw.as_deref());
		direct_by_user.entry(uid).or_default().push(json!({
			"project_id": pid,
			"project_permissions": norm,
		}));
		if uid == auth.0.id {
			direct_viewer_perms.insert(pid, expand_project_permissions(raw.as_deref()));
		}
	}

	let members: Vec<Value> = member_rows
		.iter()
		.map(|r| {
			let uid = row_i64(r, "user_id");
			let mode = row_opt_str(r, "project_access_mode").unwrap_or_else(|| "all".to_string());
			let default_perms =
				get_default_project_permissions(row_opt_str(r, "project_permissions").as_deref());
			let saved = overrides_by_user.get(&uid);

			let project_overrides: Vec<Value> = if mode == "selected" {
				saved
					.map(|m| {
						m.values()
							.map(|o| {
								json!({
									"project_id": o.project_id,
									"role": o.role,
									"project_permissions": o.project_permissions.as_ref().unwrap_or(&default_perms),
								})
							})
							.collect()
					})
					.unwrap_or_default()
			} else {
				proj_rows
					.iter()
					.map(|pr| {
						let pid = row_str(pr, "id");
						let ov = saved.and_then(|m| m.get(&pid));
						json!({
							"project_id": pid,
							"role": ov.and_then(|o| o.role.clone()),
							"project_permissions": ov.and_then(|o| o.project_permissions.clone()).unwrap_or_else(|| default_perms.clone()),
						})
					})
					.collect()
			};

			json!({
				"user_id": uid,
				"username": row_str(r, "username"),
				"slug": row_opt_str(r, "slug"),
				"avatar": row_opt_str(r, "avatar"),
				"isVerified": row_i64(r, "isVerified"),
				"activeProfileBadge": row_opt_str(r, "activeProfileBadge"),
				"role": row_str(r, "role"),
				"status": row_str(r, "status"),
				"project_permissions": parse_permissions_json(row_opt_str(r, "project_permissions").as_deref()),
				"organization_permissions": parse_permissions_json(row_opt_str(r, "organization_permissions").as_deref()),
				"project_access_mode": if uid == org.owner_user_id { "all" } else { "selected" },
				"project_overrides": project_overrides,
				"direct_project_access": direct_by_user.get(&uid).cloned().unwrap_or_default(),
			})
		})
		.collect();

	let pending_invites: Vec<Value> = invite_rows
		.iter()
		.map(|r| {
			json!({
				"id": row_i64(r, "id"),
				"user_id": row_i64(r, "invited_user_id"),
				"username": row_str(r, "username"),
				"slug": row_opt_str(r, "slug"),
				"avatar": row_opt_str(r, "avatar"),
				"isVerified": row_i64(r, "isVerified"),
				"activeProfileBadge": row_opt_str(r, "activeProfileBadge"),
				"role": row_str(r, "role"),
				"project_permissions": parse_permissions_json(row_opt_str(r, "project_permissions").as_deref()),
				"organization_permissions": parse_permissions_json(row_opt_str(r, "organization_permissions").as_deref()),
				"created_at": row_i64(r, "created_at"),
			})
		})
		.collect();

	let viewer_overrides = overrides_by_user.get(&auth.0.id);
	let viewer_mode = if access.project_access_mode == "selected" {
		"selected"
	} else {
		"all"
	};
	let viewer_default_perms =
		get_default_project_permissions(access.member_project_permissions_raw.as_deref());
	let can_manage_members = access.has_org_perm(org_permissions::MANAGE_MEMBERS);

	let projects: Vec<Value> = proj_rows
		.iter()
		.filter_map(|r| {
			let pid = row_str(r, "id");
			let p_owner = row_i64(r, "user_id");
			let ov = viewer_overrides.and_then(|m| m.get(&pid));
			let has_org_proj = access.is_owner || viewer_mode == "all" || ov.is_some();
			let org_proj_perms: Vec<String> = if !has_org_proj {
				Vec::new()
			} else if access.is_owner {
				ALL_COLLABORATOR_PERMISSIONS.iter().map(|s| (*s).to_string()).collect()
			} else if let Some(perms) = ov.and_then(|o| o.project_permissions.clone()) {
				perms
			} else {
				viewer_default_perms.clone()
			};

			let mut eff: HashSet<String> = org_proj_perms.into_iter().collect();
			if let Some(dp) = direct_viewer_perms.get(&pid) {
				eff.extend(dp.iter().cloned());
			}
			let is_proj_owner = p_owner == auth.0.id;
			let can_access = is_proj_owner
				|| direct_viewer_perms.contains_key(&pid)
				|| has_org_proj
				|| can_manage_members;
			if !can_access {
				return None;
			}
			let can_open_settings = is_proj_owner
				|| ALL_COLLABORATOR_PERMISSIONS
					.iter()
					.any(|&p| eff.contains(p));
			let tags: Vec<String> = row_opt_str(r, "tags")
				.unwrap_or_default()
				.split(',')
				.map(str::trim)
				.filter(|s| !s.is_empty())
				.map(str::to_string)
				.collect();
			Some(json!({
				"id": pid,
				"user_id": p_owner,
				"slug": row_str(r, "slug"),
				"title": row_str(r, "title"),
				"summary": row_opt_str(r, "summary"),
				"icon_url": row_opt_str(r, "icon_url"),
				"tags": tags,
				"permissions": {
					"can_open_settings": can_open_settings,
				},
			}))
		})
		.collect();

	let mut org_json = org.summary_json();
	if let Some(obj) = org_json.as_object_mut() {
		obj.insert("owner_user_id".to_string(), json!(org.owner_user_id));
		obj.insert("created_at".to_string(), json!(org.created_at));
		obj.insert("updated_at".to_string(), json!(org.updated_at));
	}

	Ok(HttpResponse::Ok().json(json!({
		"organization": org_json,
		"members": members,
		"pending_invites": pending_invites,
		"projects": projects,
		"available_project_override_permissions": ALL_COLLABORATOR_PERMISSIONS,
		"default_project_permissions": DEFAULT_ORG_PROJECT_PERMISSIONS,
		"security": {
			"two_factor_enabled": two_factor_enabled,
		},
		"my_permissions": {
			"user_id": auth.0.id,
			"is_owner": access.is_owner,
			"project_permissions": access.project_permissions.into_iter().collect::<Vec<_>>(),
			"organization_permissions": access.organization_permissions.into_iter().collect::<Vec<_>>(),
		},
	})))
}

#[put("/{slug}/settings")]
pub async fn update_organization_settings(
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
		.filter(|a| a.has_org_perm(org_permissions::EDIT_DETAILS))
		.ok_or_else(|| AppError::forbidden("Access denied"))?;
	let _ = access;

	let mut set_clauses: Vec<String> = Vec::new();
	let mut binds: Vec<Value> = Vec::new();
	let mut updated_fields: Vec<&str> = Vec::new();

	if let Some(v) = body.get("name") {
		let next_name = sanitize_plain_text(v.as_str().unwrap_or(""), false);
		if contains_emoji(&next_name) {
			return Err(AppError::status_json(
				StatusCode::BAD_REQUEST,
				json!({ "code": "name_emoji", "message": "Names cannot contain emoji" }),
			));
		}
		if next_name.is_empty() {
			return Err(AppError::bad_request("Name cannot be empty"));
		}
		set_clauses.push("name = ?".to_string());
		binds.push(json!(next_name));
		updated_fields.push("name");
	}

	if let Some(v) = body.get("summary") {
		let next_summary = sanitize_plain_text(v.as_str().unwrap_or(""), true);
		if next_summary.is_empty() {
			return Err(AppError::bad_request("Summary cannot be empty"));
		}
		set_clauses.push("summary = ?".to_string());
		binds.push(json!(next_summary));
		updated_fields.push("summary");
	}

	if let Some(v) = body.get("icon_url") {
		let next_icon = sanitize_plain_text(v.as_str().unwrap_or(""), false);
		let final_icon = if next_icon.is_empty() {
			DEFAULT_ORG_ICON.to_string()
		} else {
			next_icon
		};
		set_clauses.push("icon_url = ?".to_string());
		binds.push(json!(final_icon));
		updated_fields.push("icon_url");
	}

	if let Some(v) = body.get("slug") {
		let current_slug = org.slug.to_lowercase();
		let next_slug = normalize_slug_input(v.as_str().unwrap_or(""), 64);
		if next_slug != current_slug {
			let validation = validate_slug(&next_slug, 3, 64, false);
			if !validation.valid {
				let reason = validation.reason.unwrap_or("invalid_slug");
				return Err(AppError::status_json(
					StatusCode::BAD_REQUEST,
					json!({
						"message": get_slug_validation_message(Some(reason)),
						"code": reason,
					}),
				));
			}
			let exists = sqlx::query(
				"SELECT 1 FROM organizations WHERE slug = ? AND id <> ? LIMIT 1",
			)
			.bind(&validation.normalized)
			.bind(&org.id)
			.fetch_optional(&state.db)
			.await?;
			if exists.is_some() {
				return Err(AppError::status_json(
					StatusCode::BAD_REQUEST,
					json!({ "message": "This URL is already taken", "code": "slug_taken" }),
				));
			}
			set_clauses.push("slug = ?".to_string());
			binds.push(json!(validation.normalized));
			updated_fields.push("slug");
		}
	}

	if set_clauses.is_empty() {
		return Err(AppError::bad_request("No changes provided"));
	}

	let now = Utc::now().timestamp();
	set_clauses.push("updated_at = ?".to_string());
	binds.push(json!(now));
	updated_fields.push("updated_at");

	let sql = format!("UPDATE organizations SET {} WHERE id = ?", set_clauses.join(", "));
	let mut q = sqlx::query(&sql);
	for b in &binds {
		match b {
			Value::Number(n) => q = q.bind(n.as_i64().unwrap_or(0)),
			Value::String(s) => q = q.bind(s),
			_ => q = q.bind(b.to_string()),
		}
	}
	q.bind(&org.id).execute(&state.db).await?;

	log_organization_audit(
		&state.db,
		&org.id,
		auth.0.id,
		"organization_updated",
		Some("organization"),
		Some(&org.id),
		Some(&json!({ "updated_fields": updated_fields })),
	)
	.await;

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[put("/{slug}/links")]
pub async fn update_organization_links(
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
		.filter(|a| a.has_org_perm(org_permissions::EDIT_DETAILS))
		.ok_or_else(|| AppError::forbidden("Access denied"))?;
	let _ = access;

	let fields = [
		("discord_url", "Invalid Discord URL"),
		("website_url", "Invalid Website URL"),
		("twitter_url", "Invalid Twitter URL"),
		("bluesky_url", "Invalid Bluesky URL"),
		("telegram_url", "Invalid Telegram URL"),
		("youtube_url", "Invalid YouTube URL"),
	];

	let mut set_clauses: Vec<String> = Vec::new();
	let mut values: Vec<Option<String>> = Vec::new();
	let mut updated_fields: Vec<&str> = Vec::new();

	for (field, err_msg) in fields {
		let (provided, safe, invalid) = sanitize_optional_org_link(body.get(field));
		if invalid {
			return Err(AppError::bad_request(err_msg));
		}
		if provided {
			set_clauses.push(format!("{field} = ?"));
			values.push(safe);
			updated_fields.push(field);
		}
	}

	if set_clauses.is_empty() {
		return Err(AppError::bad_request("No data to update"));
	}

	let now = Utc::now().timestamp();
	set_clauses.push("updated_at = ?".to_string());
	updated_fields.push("updated_at");

	let sql = format!("UPDATE organizations SET {} WHERE id = ?", set_clauses.join(", "));
	let mut q = sqlx::query(&sql);
	for v in &values {
		q = q.bind(v);
	}
	q.bind(now).bind(&org.id).execute(&state.db).await?;

	log_organization_audit(
		&state.db,
		&org.id,
		auth.0.id,
		"organization_links_updated",
		Some("organization"),
		Some(&org.id),
		Some(&json!({ "updated_fields": updated_fields })),
	)
	.await;

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}

#[put("/{slug}/icon")]
pub async fn update_organization_icon(
	path: web::Path<String>,
	mut payload: Multipart,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let org = get_organization_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Organization not found"))?;

	let access = get_org_member_access(&state.db, &org.id, org.owner_user_id, auth.0.id)
		.await?
		.filter(|a| a.has_org_perm(org_permissions::EDIT_DETAILS))
		.ok_or_else(|| AppError::forbidden("Access denied"))?;
	let _ = access;

	let max_bytes = 20 * 1024 * 1024;
	let mut file_bytes: Option<Vec<u8>> = None;
	while let Some(mut field) = payload
		.try_next()
		.await
		.map_err(|e| AppError::bad_request(format!("Invalid multipart payload: {e}")))?
	{
		let name = field.name().unwrap_or("").to_string();
		if name == "icon" {
			let mut buf = Vec::new();
			while let Some(chunk) = field
				.try_next()
				.await
				.map_err(|e| AppError::bad_request(format!("Error reading upload: {e}")))?
			{
				if buf.len() + chunk.len() > max_bytes {
					return Err(AppError::status_msg(
						StatusCode::PAYLOAD_TOO_LARGE,
						"Icon file exceeds 20 MiB limit",
					));
				}
				buf.extend_from_slice(&chunk);
			}
			file_bytes = Some(buf);
			break;
		}
	}

	let raw = file_bytes.ok_or_else(|| AppError::bad_request("No icon uploaded"))?;
	let processed = process_image(&raw, ProcessImageOptions::default()).await?;
	let prefix = format!("organizations/{}", org.id);
	let (_key, icon_url) = store_image(&state.storage, &prefix, &processed).await?;

	let now = Utc::now().timestamp();
	sqlx::query("UPDATE organizations SET icon_url = ?, updated_at = ? WHERE id = ?")
		.bind(&icon_url)
		.bind(now)
		.bind(&org.id)
		.execute(&state.db)
		.await?;

	log_organization_audit(
		&state.db,
		&org.id,
		auth.0.id,
		"organization_icon_updated",
		Some("organization"),
		Some(&org.id),
		Some(&json!({ "icon_url": icon_url })),
	)
	.await;

	if let Some(ref old_url) = org.icon_url {
		if let Some(old_key) = old_url.strip_prefix("https://cdn.modifold.com/") {
			if old_key.starts_with(&format!("{prefix}/")) {
				let _ = state.storage.delete_object(StorageScope::Public, old_key).await;
			}
		}
	}

	Ok(HttpResponse::Ok().json(json!({ "success": true, "icon_url": icon_url })))
}

#[delete("/{slug}")]
pub async fn delete_organization(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let org = get_organization_by_slug(&state.db, &slug)
		.await?
		.ok_or_else(|| AppError::not_found("Organization not found"))?;

	let access = get_org_member_access(&state.db, &org.id, org.owner_user_id, auth.0.id)
		.await?
		.filter(|a| a.has_org_perm(org_permissions::DELETE_ORGANIZATION))
		.ok_or_else(|| AppError::forbidden("Access denied"))?;
	let _ = access;

	log_organization_audit(
		&state.db,
		&org.id,
		auth.0.id,
		"organization_deleted",
		Some("organization"),
		Some(&org.id),
		None,
	)
	.await;

	if let Ok(keys) = state
		.storage
		.list_prefix(StorageScope::Public, &format!("organizations/{}", org.id))
		.await
	{
		let _ = state.storage.delete_objects(StorageScope::Public, &keys).await;
	}
	sqlx::query("DELETE FROM organizations WHERE id = ?")
		.bind(&org.id)
		.execute(&state.db)
		.await?;

	Ok(HttpResponse::Ok().json(json!({ "success": true })))
}