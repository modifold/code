use crate::{
	clients::db::{row_opt_str, row_str},
	error::AppError,
	middleware::auth::AuthUser,
	state::AppState,
	utils::{
		project_details::get_project_by_slug,
		project_visibility::can_read_project,
		sanitize::sanitize_plain_text,
		validation::validate_dto,
	},
};
use actix_web::{get, post, web, HttpResponse};
use serde::Deserialize;
use serde_json::json;
use validator::Validate;

const REPORT_REASON_CODES: &[&str] = &[
	"spam",
	"malware",
	"copyright",
	"nsfw",
	"fraud",
	"rules_violation",
	"other",
];
const REPORT_COMMENT_MAX_LENGTH: usize = 1000;

#[get("/projects/{slug}/my-status")]
pub async fn get_my_report_status(
	path: web::Path<String>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let slug = path.into_inner();
	let (pid, owner_id, _pslug, status, visibility, _icon) =
		get_project_by_slug(&state.db, &slug)
			.await?
			.ok_or_else(|| AppError::not_found("Project not found"))?;

	if !can_read_project(&state.db, &pid, owner_id, &status, &visibility, Some(auth.0.id)).await {
		return Err(AppError::not_found("Project not found"));
	}

	let row = sqlx::query(
		"SELECT id, reason_code, comment, status, \
		 DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%sZ') AS created_at, \
		 DATE_FORMAT(resolved_at, '%Y-%m-%dT%H:%i:%sZ') AS resolved_at \
		 FROM project_reports \
		 WHERE project_id = ? AND reporter_user_id = ? \
		 ORDER BY created_at DESC LIMIT 1",
	)
	.bind(&pid)
	.bind(auth.0.id)
	.fetch_optional(&state.db)
	.await?;

	let report = row.map(|r| {
		json!({
			"id": crate::clients::db::row_i64(&r, "id"),
			"reason_code": row_str(&r, "reason_code"),
			"comment": row_opt_str(&r, "comment"),
			"status": row_str(&r, "status"),
			"created_at": row_opt_str(&r, "created_at"),
			"resolved_at": row_opt_str(&r, "resolved_at"),
		})
	});

	Ok(HttpResponse::Ok().json(json!({
		"has_reported": report.is_some(),
		"can_report": report.is_none(),
		"report": report,
	})))
}

#[derive(Deserialize, Validate)]
pub struct CreateReportBody {
	#[validate(length(min = 1, max = 64, message = "Invalid report reason"))]
	reason: Option<String>,
	#[validate(length(max = 4000, message = "Comment too long"))]
	comment: Option<String>,
}

#[post("/projects/{slug}")]
pub async fn create_report(
	path: web::Path<String>,
	body: web::Json<CreateReportBody>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	validate_dto(&*body)?;
	let slug = path.into_inner();
	let project = sqlx::query(
		"SELECT id, slug, title, user_id, status, visibility FROM projects WHERE slug = ? LIMIT 1",
	)
	.bind(&slug)
	.fetch_optional(&state.db)
	.await?
	.ok_or_else(|| AppError::not_found("Project not found"))?;

	let pid = row_str(&project, "id");
	let pslug = row_str(&project, "slug");
	let title = row_str(&project, "title");
	let owner_id = crate::clients::db::row_i64(&project, "user_id");
	let status = row_str(&project, "status");
	let visibility = row_str(&project, "visibility");

	if !can_read_project(&state.db, &pid, owner_id, &status, &visibility, Some(auth.0.id)).await {
		return Err(AppError::not_found("Project not found"));
	}

	let reason_code = body.reason.as_deref().map(str::trim).unwrap_or("");
	if !REPORT_REASON_CODES.contains(&reason_code) {
		return Err(AppError::bad_request("Invalid report reason"));
	}

	let raw_comment = body.comment.as_deref().unwrap_or("");
	let cleaned = sanitize_plain_text(raw_comment, true);
	let comment = if cleaned.is_empty() {
		None
	} else {
		if cleaned.chars().count() > REPORT_COMMENT_MAX_LENGTH {
			return Err(AppError::bad_request("Comment too long"));
		}
		Some(cleaned)
	};

	let owner_opt = if owner_id > 0 { Some(owner_id) } else { None };
	let res = sqlx::query(
		"INSERT INTO project_reports \
		 (project_id, project_slug, project_title_snapshot, reported_project_owner_id, reporter_user_id, reason_code, comment, status, created_at, updated_at) \
		 VALUES (?, ?, ?, ?, ?, ?, ?, 'open', NOW(), NOW())",
	)
	.bind(&pid)
	.bind(&pslug)
	.bind(&title)
	.bind(owner_opt)
	.bind(auth.0.id)
	.bind(reason_code)
	.bind(&comment)
	.execute(&state.db)
	.await;

	let inserted = match res {
		Ok(r) => r,
		Err(err) => {
			if let Some(db_err) = err.as_database_error() {
				if db_err.code().as_deref() == Some("23000") {
					return Err(AppError::conflict("Report already submitted"));
				}
			}
			return Err(err.into());
		}
	};

	Ok(HttpResponse::Created().json(json!({
		"success": true,
		"report": {
			"id": inserted.last_insert_id() as i64,
			"reason_code": reason_code,
			"comment": comment,
			"status": "open",
		}
	})))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(get_my_report_status).service(create_report);
}