use crate::{
	clients::{
		db::{row_i64, row_str},
		storage::{public_cdn_url, StorageScope, IMMUTABLE_CACHE_CONTROL},
	},
	error::AppError,
	middleware::{auth::AuthUser, project_access::get_user_role},
	state::AppState,
	utils::{
		images::{process_image, ProcessImageOptions},
		organizations::{collaborator_permissions, org_project_permissions, resolve_project_access},
		project_visibility::can_access_restricted_project,
	},
};
use actix_web::{post, web, HttpResponse};
use image::ImageFormat;
use serde::Deserialize;
use serde_json::json;
use sha1::{Digest, Sha1};

const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;

#[derive(Deserialize)]
pub struct ImageUploadQuery {
	pub context: Option<String>,
	pub project_id: Option<String>,
	pub ext: Option<String>,
}

#[post("")]
pub async fn upload_image(
	auth: AuthUser,
	query: web::Query<ImageUploadQuery>,
	body: web::Bytes,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let context = query
		.context
		.as_deref()
		.unwrap_or("")
		.trim()
		.to_lowercase();
	let project_identifier = query.project_id.as_deref().unwrap_or("").trim();
	let requested_ext = query
		.ext
		.as_deref()
		.unwrap_or("")
		.trim()
		.trim_start_matches('.')
		.to_lowercase();

	if !matches!(context.as_str(), "project" | "issue") {
		return Err(AppError::bad_request("Context must be project or issue"));
	}
	if project_identifier.is_empty() {
		return Err(AppError::bad_request("project_id is required"));
	}

	let expected_format = match requested_ext.as_str() {
		"gif" => ImageFormat::Gif,
		"jpg" | "jpeg" => ImageFormat::Jpeg,
		"png" => ImageFormat::Png,
		"webp" => ImageFormat::WebP,
		_ => return Err(AppError::bad_request("Unsupported image extension")),
	};

	if body.is_empty() {
		return Err(AppError::bad_request("Image body is required"));
	}
	if body.len() > MAX_IMAGE_BYTES {
		return Err(AppError::status_msg(
			actix_web::http::StatusCode::PAYLOAD_TOO_LARGE,
			"Image must be 10 MB or smaller",
		));
	}

	let proj_row = sqlx::query(
		"SELECT id, slug, user_id, status, visibility, issues_enabled \
		 FROM projects WHERE BINARY id = BINARY ? OR slug = ? LIMIT 1",
	)
	.bind(project_identifier)
	.bind(project_identifier)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Project not found"))?;

	let project_id = row_str(&proj_row, "id");
	let owner_id = row_i64(&proj_row, "user_id");
	let status = row_str(&proj_row, "status");
	let visibility = row_str(&proj_row, "visibility");
	let issues_enabled = row_i64(&proj_row, "issues_enabled");

	let access = resolve_project_access(&state.db, &project_id, Some(owner_id), auth.0.id).await;
	if context == "issue" {
		let role = get_user_role(&state.db, auth.0.id).await?;
		if issues_enabled == 0
			|| !can_access_restricted_project(
				&status,
				&visibility,
				Some(auth.0.id),
				role.as_deref(),
				Some(&access),
			)
		{
			return Err(AppError::not_found("Project issues not found"));
		}
	} else if !access.has_project_permission(org_project_permissions::EDIT_BODY)
		&& !access.has_project_permission(collaborator_permissions::EDIT_VERSION)
	{
		return Err(AppError::forbidden(
			"You do not have permission to upload project images",
		));
	}

	let processed = process_image(
		&body,
		ProcessImageOptions {
			keep_format: true,
			expected_format: Some(expected_format),
			..Default::default()
		},
	)
	.await?;

	let mut hasher = Sha1::new();
	hasher.update(&processed.buffer);
	let hash = hex::encode(hasher.finalize());
	let file_name = format!("{hash}.{}", processed.extension);
	let object_key = if context == "issue" {
		format!("projects/{project_id}/issues/{}/{file_name}", auth.0.id)
	} else {
		format!("projects/{project_id}/cached_images/{file_name}")
	};

	let size = processed.buffer.len();
	state
		.storage
		.put_bytes(
			StorageScope::Public,
			&object_key,
			processed.buffer,
			Some(processed.mime_type),
			Some(IMMUTABLE_CACHE_CONTROL),
		)
		.await
		.map_err(AppError::internal)?;

	let url = public_cdn_url(&object_key);
	Ok(HttpResponse::Ok().json(json!({
		"id": hash,
		"url": url,
		"raw_url": url,
		"size": size,
		"mime_type": processed.mime_type,
		"context": context,
		"project_id": project_id,
	})))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.app_data(web::PayloadConfig::default().limit(MAX_IMAGE_BYTES))
		.service(upload_image);
}