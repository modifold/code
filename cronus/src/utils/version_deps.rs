use crate::{
	clients::db::{row_opt_i64, row_opt_str, row_str},
	error::AppError,
};
use serde_json::{json, Value};
use sqlx::{MySql, MySqlPool, Transaction};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
pub struct ResolvedDependency {
	pub project_id: String,
	pub version_id: Option<String>,
	pub dependency_type: String,
}

fn is_valid_dep_type(t: &str) -> bool {
	matches!(t, "required" | "optional" | "incompatible" | "embedded")
}

pub async fn resolve_version_dependencies(
	tx: &mut Transaction<'_, MySql>,
	dependencies_raw: Option<&Value>,
) -> Result<Vec<ResolvedDependency>, AppError> {
	let Some(raw) = dependencies_raw else {
		return Ok(Vec::new());
	};
	if raw.is_null() {
		return Ok(Vec::new());
	}

	let parsed_arr = if let Some(arr) = raw.as_array() {
		arr.clone()
	} else if let Some(s) = raw.as_str() {
		if s.trim().is_empty() {
			return Ok(Vec::new());
		}
		serde_json::from_str::<Vec<Value>>(s)
			.map_err(|_| AppError::bad_request("Invalid dependencies payload"))?
	} else {
		return Err(AppError::bad_request("Invalid dependencies payload"));
	};

	if parsed_arr.is_empty() {
		return Ok(Vec::new());
	}

	struct NormDep {
		project_id: String,
		project_slug: String,
		version_id: String,
		dep_type: String,
	}

	let mut normalized = Vec::with_capacity(parsed_arr.len());
	for item in &parsed_arr {
		let Some(obj) = item.as_object() else {
			return Err(AppError::bad_request("Dependencies must include valid fields"));
		};
		let project_id = obj
			.get("project_id")
			.or_else(|| obj.get("projectId"))
			.and_then(|v| v.as_str())
			.unwrap_or("")
			.trim()
			.to_string();
		let project_slug = obj
			.get("slug")
			.or_else(|| obj.get("project_slug"))
			.or_else(|| obj.get("projectSlug"))
			.and_then(|v| v.as_str())
			.unwrap_or("")
			.trim()
			.to_lowercase();
		let version_id = obj
			.get("version_id")
			.and_then(|v| v.as_str())
			.unwrap_or("")
			.trim()
			.to_string();
		let dep_type = obj
			.get("type")
			.or_else(|| obj.get("dependency_type"))
			.or_else(|| obj.get("dependencyType"))
			.and_then(|v| v.as_str())
			.unwrap_or("required")
			.trim()
			.to_lowercase();

		if (project_id.is_empty() && project_slug.is_empty() && version_id.is_empty())
			|| !is_valid_dep_type(&dep_type)
		{
			return Err(AppError::bad_request("Dependencies must include valid fields"));
		}

		normalized.push(NormDep {
			project_id,
			project_slug,
			version_id,
			dep_type,
		});
	}

	let identifiers: Vec<String> = normalized
		.iter()
		.filter(|d| d.project_id.is_empty() && !d.project_slug.is_empty())
		.map(|d| d.project_slug.clone())
		.collect::<HashSet<_>>()
		.into_iter()
		.collect();

	let version_ids: Vec<String> = normalized
		.iter()
		.filter(|d| !d.version_id.is_empty())
		.map(|d| d.version_id.clone())
		.collect::<HashSet<_>>()
		.into_iter()
		.collect();

	let mut projects_by_slug = HashMap::new();
	let mut projects_by_id = HashMap::new();
	if !identifiers.is_empty() {
		let ph = identifiers.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
		let sql = format!("SELECT id, slug FROM projects WHERE slug IN ({ph}) OR BINARY id IN ({ph})");
		let mut q = sqlx::query(&sql);
		for id in &identifiers {
			q = q.bind(id);
		}
		for id in &identifiers {
			q = q.bind(id);
		}
		for r in q.fetch_all(&mut **tx).await? {
			let pid = row_str(&r, "id");
			let pslug = row_str(&r, "slug").to_lowercase();
			projects_by_slug.insert(pslug, pid.clone());
			projects_by_id.insert(pid.clone(), pid);
		}
	}

	let mut versions_map = HashMap::new();
	if !version_ids.is_empty() {
		let ph = version_ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
		let sql = format!("SELECT id, project_id FROM project_versions WHERE id IN ({ph})");
		let mut q = sqlx::query(&sql);
		for vid in &version_ids {
			q = q.bind(vid);
		}
		for r in q.fetch_all(&mut **tx).await? {
			versions_map.insert(row_str(&r, "id").to_lowercase(), row_str(&r, "project_id"));
		}
	}

	let mut resolved = Vec::with_capacity(normalized.len());
	let mut unique_keys = HashSet::new();

	for dep in normalized {
		let mut pid = dep.project_id.clone();
		let vid = if dep.version_id.is_empty() {
			None
		} else {
			Some(dep.version_id.clone())
		};

		if pid.is_empty() && !dep.project_slug.is_empty() {
			pid = projects_by_slug
				.get(&dep.project_slug)
				.or_else(|| projects_by_id.get(&dep.project_slug))
				.cloned()
				.ok_or_else(|| {
					AppError::bad_request(format!("Dependency project not found: {}", dep.project_slug))
				})?;
		}

		if let Some(ref v_id) = vid {
			let v_pid = versions_map
				.get(&v_id.to_lowercase())
				.ok_or_else(|| AppError::bad_request(format!("Dependency version not found: {v_id}")))?;
			if !pid.is_empty() && &pid != v_pid {
				return Err(AppError::bad_request(format!(
					"Dependency project does not match version_id: {v_id}"
				)));
			}
			pid = v_pid.clone();
		}

		let ukey = format!("{pid}:{}", vid.as_deref().unwrap_or("__project_only__"));
		if !unique_keys.insert(ukey) {
			return Err(AppError::bad_request("Duplicate dependencies are not allowed"));
		}

		resolved.push(ResolvedDependency {
			project_id: pid,
			version_id: vid,
			dependency_type: dep.dep_type,
		});
	}

	let project_ids: Vec<String> = resolved
		.iter()
		.map(|d| d.project_id.clone())
		.collect::<HashSet<_>>()
		.into_iter()
		.collect();
	if !project_ids.is_empty() {
		let ph = project_ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
		let sql = format!("SELECT id FROM projects WHERE id IN ({ph})");
		let mut q = sqlx::query(&sql);
		for pid in &project_ids {
			q = q.bind(pid);
		}
		let existing: HashSet<String> = q
			.fetch_all(&mut **tx)
			.await?
			.into_iter()
			.map(|r| row_str(&r, "id").to_lowercase())
			.collect();
		for pid in &project_ids {
			if !existing.contains(&pid.to_lowercase()) {
				return Err(AppError::bad_request(format!("Dependency project not found: {pid}")));
			}
		}
	}

	Ok(resolved)
}

pub async fn replace_version_dependencies(
	tx: &mut Transaction<'_, MySql>,
	source_version_id: &str,
	dependencies: &[ResolvedDependency],
) -> Result<(), AppError> {
	sqlx::query("DELETE FROM dependencies WHERE version_id = ?")
		.bind(source_version_id)
		.execute(&mut **tx)
		.await?;

	for dep in dependencies {
		sqlx::query(
			"INSERT INTO dependencies (version_id, project_id, dependency_version_id, dependency_type) \
			 VALUES (?, ?, ?, ?)",
		)
		.bind(source_version_id)
		.bind(&dep.project_id)
		.bind(&dep.version_id)
		.bind(&dep.dependency_type)
		.execute(&mut **tx)
		.await?;
	}
	Ok(())
}

pub async fn get_version_dependencies_by_ids(
	db: &MySqlPool,
	version_ids: &[String],
) -> Result<HashMap<String, Vec<Value>>, AppError> {
	let unique: Vec<String> = version_ids
		.iter()
		.map(|s| s.trim().to_string())
		.filter(|s| !s.is_empty())
		.collect::<HashSet<_>>()
		.into_iter()
		.collect();

	if unique.is_empty() {
		return Ok(HashMap::new());
	}

	let ph = unique.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
	let sql = format!(
		"SELECT d.version_id AS source_version_id, d.project_id, d.dependency_version_id AS version_id, \
		 d.dependency_type, p.slug AS project_slug, p.title AS project_title, \
		 p.icon_url AS project_icon_url, p.project_type AS project_type, pv.version_number, \
		 CASE WHEN p.status = 'approved' AND p.visibility IN ('public', 'unlisted') \
		   AND pv.moderation_status = 'approved' THEN pv.file_url ELSE NULL END AS file_url, \
		 pv.file_size, \
		 CASE WHEN p.status = 'approved' AND p.visibility IN ('public', 'unlisted') \
		   AND pv.moderation_status = 'approved' THEN pv.file_sha256 ELSE NULL END AS file_sha256 \
		 FROM dependencies d \
		 LEFT JOIN projects p ON p.id = d.project_id \
		 LEFT JOIN project_versions pv ON pv.id = d.dependency_version_id \
		 WHERE d.version_id IN ({ph}) \
		 ORDER BY d.version_id ASC, d.project_id ASC, d.dependency_version_id ASC"
	);

	let mut q = sqlx::query(&sql);
	for vid in &unique {
		q = q.bind(vid);
	}

	let rows = match q.fetch_all(db).await {
		Ok(r) => r,
		Err(e) => {
			if e.to_string().to_lowercase().contains("dependencies") {
				return Ok(HashMap::new());
			}
			return Err(e.into());
		}
	};

	let mut map: HashMap<String, Vec<Value>> = HashMap::new();
	for r in rows {
		let source_id = row_str(&r, "source_version_id");
		let file_url = row_opt_str(&r, "file_url");
		let file_size = row_opt_i64(&r, "file_size");
		let file_sha256 = if file_url.is_some() {
			row_opt_str(&r, "file_sha256")
		} else {
			None
		};
		let hashes = match &file_sha256 {
			Some(s) => json!({ "sha256": s }),
			None => json!({}),
		};
		let primary_file = file_url.as_ref().map(|u| {
			json!({
				"url": u,
				"size": file_size,
				"primary": true,
				"hashes": hashes.clone(),
			})
		});
		let files = match &primary_file {
			Some(pf) => vec![pf.clone()],
			None => Vec::new(),
		};

		let item = json!({
			"project_id": row_opt_str(&r, "project_id"),
			"version_id": row_opt_str(&r, "version_id"),
			"dependency_type": row_opt_str(&r, "dependency_type"),
			"project_slug": row_opt_str(&r, "project_slug"),
			"project_title": row_opt_str(&r, "project_title"),
			"project_icon_url": row_opt_str(&r, "project_icon_url"),
			"project_type": row_opt_str(&r, "project_type"),
			"version_number": row_opt_str(&r, "version_number"),
			"file_url": file_url,
			"file_size": file_size,
			"file_sha256": file_sha256,
			"hashes": hashes,
			"download_url": file_url,
			"primary_file": primary_file,
			"files": files,
		});

		map.entry(source_id).or_default().push(item);
	}

	Ok(map)
}