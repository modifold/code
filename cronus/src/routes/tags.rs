use crate::{
	clients::db::{row_i64, row_opt_str, row_str},
	error::AppError,
	state::AppState,
	utils::{
		cache::{get_cache_json, set_cache_json},
		game_version_branches::get_game_version_branch,
		project_details::normalize_project_type,
	},
};
use actix_web::{get, http::header, web, HttpResponse};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Duration;

const TAGS_CACHE_L1_SECS: u64 = 60;
const TAGS_CACHE_L2_SECS: u64 = 300;

#[derive(Clone)]
struct VersionGroupInfo {
	browse_group_key: String,
	browse_group_label: String,
	browse_group_sort: i64,
	is_browse_default: bool,
	is_browse_visible: bool,
}

fn normalize_group_versions(raw: Option<&str>) -> Vec<String> {
	let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
		return Vec::new();
	};
	if s.starts_with('[') {
		if let Ok(arr) = serde_json::from_str::<Vec<Value>>(s) {
			return arr
				.into_iter()
				.filter_map(|v| v.as_str().map(str::trim).map(str::to_string))
				.filter(|s| !s.is_empty())
				.collect();
		}
	}
	s.split(',')
		.map(str::trim)
		.filter(|s| !s.is_empty())
		.map(str::to_string)
		.collect()
}

async fn get_game_version_groups_by_version(
	state: &AppState,
) -> Result<HashMap<String, VersionGroupInfo>, AppError> {
	let tables = sqlx::query("SHOW TABLES LIKE 'game_version_groups'")
		.fetch_all(&state.db)
		.await?;
	if tables.is_empty() {
		return Ok(HashMap::new());
	}

	let rows = sqlx::query(
		"SELECT group_key, label, update_number, versions, is_browse_default, is_visible, sort_order \
		 FROM game_version_groups WHERE is_visible = 1 ORDER BY sort_order DESC, update_number DESC",
	)
	.fetch_all(&state.db)
	.await?;

	let mut map = HashMap::new();
	for r in rows {
		let versions = normalize_group_versions(row_opt_str(&r, "versions").as_deref());
		let update_num = row_i64(&r, "update_number");
		let raw_key = row_opt_str(&r, "group_key").unwrap_or_default();
		let group_key = if !raw_key.is_empty() {
			raw_key
		} else if update_num > 0 {
			format!("update-{update_num}")
		} else {
			String::new()
		};
		let raw_label = row_opt_str(&r, "label").unwrap_or_default();
		let group_label = if !raw_label.is_empty() {
			raw_label
		} else if update_num > 0 {
			format!("Update {update_num}")
		} else {
			group_key.clone()
		};

		if group_key.is_empty() || versions.is_empty() {
			continue;
		}
		let sort_order = row_i64(&r, "sort_order");
		let info = VersionGroupInfo {
			browse_group_key: group_key,
			browse_group_label: group_label,
			browse_group_sort: if sort_order != 0 { sort_order } else { update_num },
			is_browse_default: row_i64(&r, "is_browse_default") == 1,
			is_browse_visible: row_i64(&r, "is_visible") == 1,
		};
		for ver in versions {
			map.insert(ver, info.clone());
		}
	}
	Ok(map)
}

#[get("/game-versions")]
pub async fn get_game_versions(state: web::Data<AppState>) -> Result<HttpResponse, AppError> {
	let cache_key = "tags:game_versions:v1";
	if let Some(cached) = state.single_flight.get_cached(cache_key) {
		return Ok(HttpResponse::Ok()
			.insert_header((header::CACHE_CONTROL, "public, max-age=60, stale-while-revalidate=300"))
			.json(cached));
	}
	if let Some(cached) = get_cache_json(&state.redis, cache_key).await {
		state
			.single_flight
			.set_cached(cache_key, cached.clone(), Duration::from_secs(TAGS_CACHE_L1_SECS));
		return Ok(HttpResponse::Ok()
			.insert_header((header::CACHE_CONTROL, "public, max-age=60, stale-while-revalidate=300"))
			.json(cached));
	}

	let groups_by_version = get_game_version_groups_by_version(&state).await?;
	let rows = sqlx::query(
		"SELECT id, version, version_type FROM game_versions WHERE is_active = 1 ORDER BY id DESC",
	)
	.fetch_all(&state.db)
	.await?;

	struct BranchEntry {
		id: i64,
		version: String,
		version_type: String,
		has_hotfix: bool,
	}

	let mut branch_order: Vec<String> = Vec::new();
	let mut branch_rows: HashMap<String, BranchEntry> = HashMap::new();
	let mut branch_groups: HashMap<String, VersionGroupInfo> = HashMap::new();

	for r in rows {
		let id = row_i64(&r, "id");
		let ver = row_str(&r, "version");
		let vtype = row_opt_str(&r, "version_type").unwrap_or_else(|| "release".to_string());
		let branch = if vtype == "pre-release" {
			ver.clone()
		} else {
			get_game_version_branch(&ver)
		};

		if !branch_rows.contains_key(&branch) {
			branch_order.push(branch.clone());
			branch_rows.insert(
				branch.clone(),
				BranchEntry {
					id,
					version: branch.clone(),
					version_type: vtype,
					has_hotfix: false,
				},
			);
		}
		if let Some(g) = groups_by_version.get(&ver) {
			branch_groups.entry(branch.clone()).or_insert_with(|| g.clone());
		}
		if branch != ver && !ver.ends_with(".0") {
			if let Some(last) = ver.rsplit('.').next() {
				if !last.is_empty() && last.chars().all(|c| c.is_ascii_digit()) {
					if let Some(entry) = branch_rows.get_mut(&branch) {
						entry.has_hotfix = true;
					}
				}
			}
		}
	}

	let mut game_versions = Vec::with_capacity(branch_order.len());
	let mut versions = Vec::with_capacity(branch_order.len());
	for b in branch_order {
		if let Some(entry) = branch_rows.get(&b) {
			let group = groups_by_version
				.get(&entry.version)
				.or_else(|| branch_groups.get(&entry.version));
			let label = if entry.version.ends_with(".x") && !entry.has_hotfix {
				entry.version.trim_end_matches(".x").to_string()
			} else {
				entry.version.clone()
			};
			versions.push(entry.version.clone());
			game_versions.push(json!({
				"id": entry.id,
				"version": entry.version,
				"label": label,
				"version_type": entry.version_type,
				"browse_group_key": group.map(|g| g.browse_group_key.as_str()).unwrap_or(""),
				"browse_group_label": group.map(|g| g.browse_group_label.as_str()).unwrap_or(""),
				"browse_group_sort": group.map(|g| g.browse_group_sort).unwrap_or(0),
				"is_browse_default": group.map(|g| g.is_browse_default).unwrap_or(false),
				"is_browse_visible": group.map(|g| g.is_browse_visible).unwrap_or(true),
			}));
		}
	}

	let payload = json!({
		"game_versions": game_versions,
		"versions": versions,
	});
	state.single_flight.set_cached(
		"tags:game_versions:v1",
		payload.clone(),
		Duration::from_secs(TAGS_CACHE_L1_SECS),
	);
	set_cache_json(&state.redis, "tags:game_versions:v1", &payload, TAGS_CACHE_L2_SECS).await;

	Ok(HttpResponse::Ok()
		.insert_header((header::CACHE_CONTROL, "public, max-age=60, stale-while-revalidate=300"))
		.json(payload))
}

#[get("/{projectType}")]
pub async fn get_tags_by_project_type(
	path: web::Path<String>,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let project_type = normalize_project_type(&path.into_inner())
		.ok_or_else(|| AppError::bad_request("Invalid project type"))?;

	let cache_key = format!("tags:project_type:{project_type}:v1");
	if let Some(cached) = state.single_flight.get_cached(&cache_key) {
		return Ok(HttpResponse::Ok()
			.insert_header((header::CACHE_CONTROL, "public, max-age=60, stale-while-revalidate=300"))
			.json(cached));
	}
	if let Some(cached) = get_cache_json(&state.redis, &cache_key).await {
		state
			.single_flight
			.set_cached(&cache_key, cached.clone(), Duration::from_secs(TAGS_CACHE_L1_SECS));
		return Ok(HttpResponse::Ok()
			.insert_header((header::CACHE_CONTROL, "public, max-age=60, stale-while-revalidate=300"))
			.json(cached));
	}

	let rows = sqlx::query(
		"SELECT name, icon, header, project_type, sort_order \
		 FROM project_tags WHERE project_type = ? AND is_active = 1 \
		 ORDER BY sort_order ASC, name ASC",
	)
	.bind(project_type)
	.fetch_all(&state.db)
	.await?;

	let tags: Vec<Value> = rows
		.iter()
		.map(|r| {
			json!({
				"name": row_str(r, "name"),
				"icon": row_opt_str(r, "icon"),
				"header": row_opt_str(r, "header"),
				"project_type": row_str(r, "project_type"),
			})
		})
		.collect();

	let payload = json!({ "tags": tags });
	state
		.single_flight
		.set_cached(&cache_key, payload.clone(), Duration::from_secs(TAGS_CACHE_L1_SECS));
	set_cache_json(&state.redis, &cache_key, &payload, TAGS_CACHE_L2_SECS).await;

	Ok(HttpResponse::Ok()
		.insert_header((header::CACHE_CONTROL, "public, max-age=60, stale-while-revalidate=300"))
		.json(payload))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(get_game_versions)
		.service(get_tags_by_project_type);
}