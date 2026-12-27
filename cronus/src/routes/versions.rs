use crate::{
	clients::db::{row_i64, row_opt_str, row_str},
	error::AppError,
	middleware::{auth::OptionalAuthUser, project_access::get_user_role},
	state::AppState,
	utils::{
		game_version_branches::normalize_game_version_branches,
		organizations::{org_project_permissions, resolve_project_access},
		project_details::{get_version_file_fields, parse_json_string_array},
		project_visibility::{can_access_restricted_project, is_privileged_user_role},
		version_deps::get_version_dependencies_by_ids,
	},
};
use actix_web::{get, web, HttpResponse};
use serde_json::{json, Value};

#[get("/{versionId}")]
pub async fn get_version(
	path: web::Path<String>,
	auth_user: OptionalAuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let version_id = path.into_inner();

	let row = sqlx::query(
		"SELECT v.id, v.project_id, v.version_number, v.downloads, v.changelog, \
		 v.release_channel, v.game_versions, v.file_url, v.file_size, v.file_sha256, \
		 v.created_at, v.moderation_status, v.moderation_reason, \
		 p.user_id, p.slug AS project_slug, p.status AS project_status, p.visibility AS project_visibility \
		 FROM project_versions v \
		 INNER JOIN projects p ON p.id = v.project_id \
		 WHERE BINARY v.id = BINARY ? LIMIT 1",
	)
	.bind(&version_id)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Version not found"))?;

	let project_id = row_str(&row, "project_id");
	let owner_user_id = row_i64(&row, "user_id");
	let project_status = row_str(&row, "project_status");
	let project_visibility = row_str(&row, "project_visibility");
	let user_id = auth_user.0.as_ref().map(|u| u.id);

	let (access, user_role) = if let Some(uid) = user_id {
		let (acc, role) = tokio::join!(
			resolve_project_access(&state.db, &project_id, Some(owner_user_id), uid),
			get_user_role(&state.db, uid)
		);
		(Some(acc), role.ok().flatten())
	} else {
		(None, None)
	};

	if !can_access_restricted_project(
		&project_status,
		&project_visibility,
		user_id,
		user_role.as_deref(),
		access.as_ref(),
	) {
		return Err(AppError::forbidden(
			"You do not have permission to view this project",
		));
	}

	let can_view_mod = user_id.is_some()
		&& (is_privileged_user_role(user_role.as_deref())
			|| access.as_ref().map(|a| a.is_owner).unwrap_or(false)
			|| access
				.as_ref()
				.map(|a| a.has_project_permission(org_project_permissions::MANAGE_VERSIONS))
				.unwrap_or(false));

	let mod_status = row_str(&row, "moderation_status");
	if mod_status != "approved" && !can_view_mod {
		return Err(AppError::not_found("Version not found"));
	}

	let vid = row_str(&row, "id");
	let deps_map = get_version_dependencies_by_ids(&state.db, &[vid.clone()]).await?;
	let deps = deps_map.get(&vid).cloned().unwrap_or_default();

	let gvs_raw = row_opt_str(&row, "game_versions");
	let gvs = normalize_game_version_branches(&parse_json_string_array(gvs_raw.as_deref()));

	let file_url = row_opt_str(&row, "file_url");
	let file_size = crate::clients::db::row_opt_i64(&row, "file_size");
	let file_sha = row_opt_str(&row, "file_sha256");
	let file_fields = get_version_file_fields(file_url.as_deref(), file_size, file_sha.as_deref());

	let mut resp = json!({
		"id": vid,
		"project_id": project_id,
		"version_number": row_str(&row, "version_number"),
		"downloads": row_i64(&row, "downloads"),
		"changelog": row_opt_str(&row, "changelog"),
		"release_channel": row_opt_str(&row, "release_channel"),
		"game_versions": gvs,
		"file_url": file_url,
		"file_size": file_size,
		"created_at": crate::clients::db::row_dt_iso(&row, "created_at"),
		"download_url": file_fields.get("download_url").cloned().unwrap_or(Value::Null),
		"file_sha256": file_fields.get("file_sha256").cloned().unwrap_or(Value::Null),
		"hashes": file_fields.get("hashes").cloned().unwrap_or(json!({})),
		"primary_file": file_fields.get("primary_file").cloned().unwrap_or(Value::Null),
		"files": file_fields.get("files").cloned().unwrap_or(json!([])),
		"dependencies": deps,
	});

	if can_view_mod {
		if let Some(obj) = resp.as_object_mut() {
			obj.insert("moderation_status".to_string(), json!(mod_status));
			obj.insert(
				"moderation_reason".to_string(),
				json!(row_opt_str(&row, "moderation_reason")),
			);
		}
	}

	Ok(HttpResponse::Ok().json(resp))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(get_version);
}