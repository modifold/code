use crate::clients::db::{row_bool, row_json, row_opt_str};
use serde_json::{json, Value};
use sqlx::{mysql::MySqlRow, MySqlPool};

pub fn empty_disclosures() -> Value {
	json!({
		"ai_generated": false,
		"ai_code": false,
		"ai_assets": false,
		"ai_text": false,
		"ai_functionality": false,
		"ai_explanation": "",
		"contains_paid_features": false,
		"paid_features": [],
		"contains_telemetry": false,
		"telemetry_consent": null,
		"telemetry_data": [],
		"photosensitivity_warning": false,
		"photosensitivity_explanation": "",
	})
}

pub fn empty_archive() -> Value {
	json!({
		"is_archived": false,
		"explanation": "",
	})
}

pub fn format_project_disclosures(row: Option<&MySqlRow>) -> Value {
	let Some(r) = row else {
		return empty_disclosures();
	};
	let paid = row_json(r, "paid_features")
		.and_then(|v| v.as_array().cloned())
		.unwrap_or_default();
	let telemetry = row_json(r, "telemetry_data")
		.and_then(|v| v.as_array().cloned())
		.unwrap_or_default();

	json!({
		"ai_generated": row_bool(r, "ai_generated"),
		"ai_code": row_bool(r, "ai_code"),
		"ai_assets": row_bool(r, "ai_assets"),
		"ai_text": row_bool(r, "ai_text"),
		"ai_functionality": row_bool(r, "ai_functionality"),
		"ai_explanation": row_opt_str(r, "ai_explanation").unwrap_or_default(),
		"contains_paid_features": row_bool(r, "contains_paid_features"),
		"paid_features": paid,
		"contains_telemetry": row_bool(r, "contains_telemetry"),
		"telemetry_consent": row_opt_str(r, "telemetry_consent"),
		"telemetry_data": telemetry,
		"photosensitivity_warning": row_bool(r, "photosensitivity_warning"),
		"photosensitivity_explanation": row_opt_str(r, "photosensitivity_explanation").unwrap_or_default(),
	})
}

pub fn format_project_archive(is_archived: bool, explanation: Option<&str>) -> Value {
	json!({
		"is_archived": is_archived,
		"explanation": explanation.unwrap_or_default(),
	})
}

pub async fn get_project_disclosure_state(
	db: &MySqlPool,
	project_id: &str,
	project_archive: Option<(bool, Option<String>)>,
) -> (Value, Value) {
	let disc_row = sqlx::query("SELECT * FROM project_disclosures WHERE project_id = ? LIMIT 1")
		.bind(project_id)
		.fetch_optional(db)
		.await
		.ok()
		.flatten();

	let (is_archived, explanation) = match project_archive {
		Some(pair) => pair,
		None => {
			let row = sqlx::query("SELECT is_archived, archive_explanation FROM projects WHERE id = ? LIMIT 1")
				.bind(project_id)
				.fetch_optional(db)
				.await
				.ok()
				.flatten();
			match row {
				Some(r) => (row_bool(&r, "is_archived"), row_opt_str(&r, "archive_explanation")),
				None => (false, None),
			}
		}
	};

	(
		format_project_disclosures(disc_row.as_ref()),
		format_project_archive(is_archived, explanation.as_deref()),
	)
}