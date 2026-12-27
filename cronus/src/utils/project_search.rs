use crate::{
	clients::{
		db::{row_opt_str, row_str},
		typesense::TypesenseClient,
	},
	error::AppError,
};
use serde_json::{json, Value};
use sqlx::MySqlPool;
use std::collections::HashSet;
use uuid::Uuid;

pub const COLLECTION: &str = "modifold_projects";
pub const COLLECTION_PREFIX: &str = "modifold_projects_index_";
pub const INDEX_LOCK: &str = "modifold:project-search:index";
pub const INDEX_BATCH_SIZE: usize = 500;
pub const SEARCH_PAGE_SIZE: usize = 250;
pub const MAX_SEARCH_MATCHES: usize = 1000;
pub const PUBLIC_PROJECT_CONDITION: &str = "p.status = 'approved' AND p.is_archived = 0 AND p.visibility = 'public'";

pub async fn search_project_ids(
	typesense: &TypesenseClient,
	query: &str,
	project_type: Option<&str>,
) -> Option<Vec<String>> {
	if !typesense.is_configured() || !query.chars().any(|c| c.is_alphanumeric()) {
		return None;
	}

	let mut ids = Vec::new();
	let mut seen = HashSet::new();
	let mut total: Option<usize> = None;

	let mut page = 1usize;
	loop {
		let mut params = vec![
			("q", query.to_string()),
			("query_by", "title,slug,summary".to_string()),
			("include_fields", "id".to_string()),
			("highlight_fields", "none".to_string()),
			("drop_tokens_threshold", "0".to_string()),
			("per_page", SEARCH_PAGE_SIZE.to_string()),
			("page", page.to_string()),
		];
		if let Some(pt) = project_type {
			params.push(("filter_by", format!("project_type:={pt}")));
		}

		let res = typesense.search(COLLECTION, &params).await.ok()?;
		let found = res.get("found").and_then(|v| v.as_u64())? as usize;
		if found > MAX_SEARCH_MATCHES || res.get("search_cutoff").and_then(|v| v.as_bool()) == Some(true) {
			return None;
		}
		if let Some(prev_total) = total {
			if prev_total != found {
				return None;
			}
		} else {
			total = Some(found);
		}

		let hits = res.get("hits").and_then(|v| v.as_array())?;
		let expected_len = SEARCH_PAGE_SIZE.min(found.saturating_sub(ids.len()));
		if hits.len() != expected_len {
			return None;
		}

		for hit in hits {
			let doc_id = hit
				.get("document")
				.and_then(|d| d.get("id"))
				.and_then(|v| v.as_str())?;
			if doc_id.is_empty() || !seen.insert(doc_id.to_string()) {
				return None;
			}
			ids.push(doc_id.to_string());
		}

		if ids.len() >= found {
			break;
		}
		page += 1;
	}

	Some(ids)
}

pub async fn sync_project_search_index(
	db: &MySqlPool,
	typesense: &TypesenseClient,
	http: &reqwest::Client,
	typesense_url: Option<&str>,
	typesense_api_key: Option<&str>,
) -> Result<(), AppError> {
	let (Some(base_url), Some(api_key)) = (typesense_url, typesense_api_key) else {
		return Ok(());
	};
	if !typesense.is_configured() {
		return Ok(());
	}

	let base = base_url.trim_end_matches('/');
	let mut conn = db.acquire().await?;
	let lock_row = sqlx::query("SELECT GET_LOCK(?, 0) AS acquired")
		.bind(INDEX_LOCK)
		.fetch_optional(&mut *conn)
		.await?;
	let acquired = lock_row
		.map(|r| crate::clients::db::row_i64(&r, "acquired") == 1)
		.unwrap_or(false);
	if !acquired {
		return Ok(());
	}

	let res = async {
		let alias_resp = http
			.get(format!("{base}/aliases/{COLLECTION}"))
			.header("X-TYPESENSE-API-KEY", api_key)
			.send()
			.await
			.map_err(AppError::internal)?;
		let current_alias_name = if alias_resp.status().is_success() {
			alias_resp
				.json::<Value>()
				.await
				.ok()
				.and_then(|v| v.get("collection_name").and_then(|c| c.as_str()).map(str::to_string))
		} else {
			None
		};

		let col_resp = http
			.get(format!("{base}/collections"))
			.header("X-TYPESENSE-API-KEY", api_key)
			.send()
			.await
			.map_err(AppError::internal)?;
		if col_resp.status().is_success() {
			if let Ok(cols) = col_resp.json::<Vec<Value>>().await {
				for c in cols {
					if let Some(name) = c.get("name").and_then(|n| n.as_str()) {
						if name.starts_with(COLLECTION_PREFIX)
							&& current_alias_name.as_deref() != Some(name)
						{
							let _ = typesense.delete_collection(name).await;
						}
					}
				}
			}
		}

		let new_name = format!("{COLLECTION_PREFIX}{}", Uuid::new_v4().simple());
		typesense
			.create_collection(&json!({
				"name": new_name,
				"fields": [
					{ "name": "title", "type": "string" },
					{ "name": "slug", "type": "string" },
					{ "name": "summary", "type": "string", "optional": true },
					{ "name": "project_type", "type": "string", "facet": true },
				],
			}))
			.await
			.map_err(AppError::internal)?;

		let mut last_id = String::new();
		loop {
			let rows = sqlx::query(&format!(
				"SELECT p.id, p.title, p.slug, p.summary, p.project_type \
				 FROM projects p WHERE {PUBLIC_PROJECT_CONDITION} AND p.id > ? ORDER BY p.id LIMIT ?"
			))
			.bind(&last_id)
			.bind(INDEX_BATCH_SIZE as i64)
			.fetch_all(&mut *conn)
			.await?;

			if rows.is_empty() {
				break;
			}

			let docs: Vec<Value> = rows
				.iter()
				.map(|r| {
					json!({
						"id": row_str(r, "id"),
						"title": row_str(r, "title"),
						"slug": row_str(r, "slug"),
						"summary": row_opt_str(r, "summary"),
						"project_type": row_str(r, "project_type"),
					})
				})
				.collect();

			typesense
				.import_jsonl(&new_name, &docs)
				.await
				.map_err(AppError::internal)?;

			if rows.len() < INDEX_BATCH_SIZE {
				break;
			}
			last_id = row_str(rows.last().unwrap(), "id");
		}

		let put_resp = http
			.put(format!("{base}/aliases/{COLLECTION}"))
			.header("X-TYPESENSE-API-KEY", api_key)
			.json(&json!({ "collection_name": new_name }))
			.send()
			.await
			.map_err(AppError::internal)?;
		if !put_resp.status().is_success() {
			return Err(AppError::internal(format!(
				"Typesense alias update failed: {}",
				put_resp.status()
			)));
		}

		Ok(())
	}
	.await;

	let _ = sqlx::query("SELECT RELEASE_LOCK(?)")
		.bind(INDEX_LOCK)
		.execute(&mut *conn)
		.await;

	res
}