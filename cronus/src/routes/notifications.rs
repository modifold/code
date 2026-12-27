use crate::{
	clients::db::{row_i64, row_opt_str, row_str},
	error::AppError,
	middleware::auth::AuthUser,
	state::AppState,
	utils::pagination::parse_pagination,
};
use actix_web::{get, post, web, HttpResponse};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

#[derive(Deserialize)]
pub struct NotificationsQuery {
	pub page: Option<String>,
	pub limit: Option<String>,
	#[serde(rename = "tzOffset")]
	pub tz_offset: Option<String>,
}

fn visible_notification_predicate(alias: &str) -> String {
	format!(
		"NOT ( \
			{alias}.event_type IN ('project_version_release', 'project_version_approved', 'project_version_rejected') \
			AND {alias}.object_type = 'project_version' \
			AND NOT EXISTS ( \
				SELECT 1 FROM project_versions visible_pv \
				WHERE BINARY visible_pv.id = BINARY {alias}.object_id \
			) \
		) \
		AND NOT ( \
			{alias}.event_type = 'project_collaboration_invite' \
			AND {alias}.object_type = 'project' \
			AND NOT EXISTS ( \
				SELECT 1 FROM project_members visible_pm \
				WHERE BINARY visible_pm.project_id = BINARY {alias}.object_id \
				AND BINARY visible_pm.user_id = BINARY {alias}.recipient_user_id \
				AND visible_pm.status = 'pending' \
			) \
		)"
	)
}

#[get("/unread-count")]
pub async fn get_unread_count(
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let pred = visible_notification_predicate("ne");
	let sql = format!(
		"SELECT COUNT(*) AS unreadCount \
		 FROM notification_events ne \
		 WHERE ne.recipient_user_id = ? \
		 AND ne.read_at IS NULL \
		 AND {pred}"
	);
	let row = sqlx::query(&sql)
		.bind(auth.0.id)
		.fetch_one(&state.db)
		.await?;
	Ok(HttpResponse::Ok().json(json!({
		"unreadCount": row_i64(&row, "unreadCount")
	})))
}

#[post("/mark-all-read")]
pub async fn mark_all_read(
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let now = Utc::now().timestamp();
	let res = sqlx::query(
		"UPDATE notification_events SET read_at = ? WHERE recipient_user_id = ? AND read_at IS NULL",
	)
	.bind(now)
	.bind(auth.0.id)
	.execute(&state.db)
	.await?;

	Ok(HttpResponse::Ok().json(json!({
		"success": true,
		"updated": res.rows_affected(),
	})))
}

#[get("")]
pub async fn list_notifications(
	query: web::Query<NotificationsQuery>,
	auth: AuthUser,
	state: web::Data<AppState>,
) -> Result<HttpResponse, AppError> {
	let user_id = auth.0.id;
	let day_seconds: i64 = 86_400;
	let raw_tz = query
		.tz_offset
		.as_deref()
		.and_then(|s| s.trim().parse::<i64>().ok())
		.unwrap_or(0);
	let clamped_tz = raw_tz.clamp(-14 * 60, 14 * 60);
	let tz_offset_seconds = clamped_tz * 60;

	let pag = parse_pagination(
		query.limit.as_deref(),
		query.page.as_deref(),
		None,
		None,
		20,
		100,
		false,
	)?;

	let pred = visible_notification_predicate("ne");
	let groups_sql = format!(
		"WITH grouped AS ( \
			SELECT ne.event_type, ne.object_type, ne.object_id, \
				CASE WHEN ne.event_type = 'follow' THEN FLOOR((ne.created_at - ?) / {day_seconds}) ELSE 0 END AS group_bucket, \
				MAX(ne.created_at) AS latest_at, \
				COUNT(*) AS total_count \
			FROM notification_events ne \
			WHERE ne.recipient_user_id = ? \
			AND {pred} \
			GROUP BY ne.event_type, ne.object_type, ne.object_id, group_bucket \
		), \
		page_groups AS ( \
			SELECT * FROM grouped \
			ORDER BY latest_at DESC, event_type, object_type, object_id, group_bucket \
			LIMIT ? OFFSET ? \
		) \
		SELECT page_groups.*, totals.totalGroups \
		FROM (SELECT COUNT(*) AS totalGroups FROM grouped) totals \
		LEFT JOIN page_groups ON TRUE \
		ORDER BY latest_at DESC, event_type, object_type, object_id, group_bucket"
	);

	let rows = sqlx::query(&groups_sql)
		.bind(tz_offset_seconds)
		.bind(user_id)
		.bind(pag.limit)
		.bind(pag.offset)
		.fetch_all(&state.db)
		.await?;

	let total_groups = rows
		.first()
		.map(|r| row_i64(r, "totalGroups"))
		.unwrap_or(0);

	struct GroupRow {
		event_type: String,
		object_type: String,
		object_id: String,
		group_bucket: i64,
		latest_at: i64,
		total_count: i64,
	}

	let group_rows: Vec<GroupRow> = rows
		.iter()
		.filter_map(|r| {
			let et = row_opt_str(r, "event_type")?;
			Some(GroupRow {
				event_type: et,
				object_type: row_str(r, "object_type"),
				object_id: row_str(r, "object_id"),
				group_bucket: row_i64(r, "group_bucket"),
				latest_at: row_i64(r, "latest_at"),
				total_count: row_i64(r, "total_count"),
			})
		})
		.collect();

	let mut project_ids: Vec<String> = Vec::new();
	let mut project_version_ids: Vec<String> = Vec::new();
	let mut organization_ids: Vec<String> = Vec::new();
	for g in &group_rows {
		if g.object_id.is_empty() {
			continue;
		}
		match g.object_type.as_str() {
			"project" => project_ids.push(g.object_id.clone()),
			"project_version" => project_version_ids.push(g.object_id.clone()),
			"organization" => organization_ids.push(g.object_id.clone()),
			_ => {}
		}
	}

	let mut project_map: HashMap<String, (Value, Option<String>)> = HashMap::new();
	if !project_ids.is_empty() {
		let ph = project_ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
		let sql = format!(
			"SELECT p.id, p.slug, p.title, p.icon_url, p.project_type, \
			 (SELECT pml.reason FROM project_moderation_logs pml \
			  WHERE BINARY pml.project_id = BINARY p.id AND pml.action = 'rejected' \
			  ORDER BY pml.created_at DESC, pml.id DESC LIMIT 1) AS moderation_reason \
			 FROM projects p WHERE p.id IN ({ph})"
		);
		let mut q = sqlx::query(&sql);
		for id in &project_ids {
			q = q.bind(id);
		}
		for r in q.fetch_all(&state.db).await? {
			let id = row_str(&r, "id");
			let val = json!({
				"id": id,
				"slug": row_str(&r, "slug"),
				"title": row_str(&r, "title"),
				"iconUrl": row_opt_str(&r, "icon_url"),
				"project_type": row_opt_str(&r, "project_type"),
				"moderationReason": row_opt_str(&r, "moderation_reason"),
			});
			project_map.insert(id, (val, row_opt_str(&r, "moderation_reason")));
		}
	}

	let mut organization_map: HashMap<String, Value> = HashMap::new();
	if !organization_ids.is_empty() {
		let ph = organization_ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
		let sql = format!("SELECT id, slug, name, icon_url FROM organizations WHERE id IN ({ph})");
		let mut q = sqlx::query(&sql);
		for id in &organization_ids {
			q = q.bind(id);
		}
		for r in q.fetch_all(&state.db).await? {
			let id = row_str(&r, "id");
			organization_map.insert(
				id.clone(),
				json!({
					"id": id,
					"slug": row_str(&r, "slug"),
					"name": row_str(&r, "name"),
					"iconUrl": row_opt_str(&r, "icon_url"),
				}),
			);
		}
	}

	struct VersionInfo {
		response_obj: Value,
		moderation_reason: Option<String>,
		owner_actor: Option<Value>,
	}

	let mut project_version_map: HashMap<String, VersionInfo> = HashMap::new();
	if !project_version_ids.is_empty() {
		let ph = project_version_ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
		let sql = format!(
			"SELECT pv.id, pv.version_number, pv.created_at, pv.moderation_reason, \
			 p.id AS project_id, p.slug AS project_slug, p.title AS project_title, \
			 p.icon_url AS project_icon_url, p.project_type, p.user_id AS project_owner_user_id, \
			 u.username AS owner_username, u.slug AS owner_slug, u.avatar AS owner_avatar, \
			 u.isVerified AS owner_is_verified, u.active_profile_badge AS owner_active_profile_badge \
			 FROM project_versions pv \
			 INNER JOIN projects p ON p.id = pv.project_id \
			 LEFT JOIN users u ON u.id = p.user_id \
			 WHERE pv.id IN ({ph})"
		);
		let mut q = sqlx::query(&sql);
		for id in &project_version_ids {
			q = q.bind(id);
		}
		for r in q.fetch_all(&state.db).await? {
			let vid = row_str(&r, "id");
			let owner_uid = row_i64(&r, "project_owner_user_id");
			let created_at = row_i64(&r, "created_at");
			let owner_actor = if owner_uid > 0 {
				Some(json!({
					"id": owner_uid,
					"username": row_opt_str(&r, "owner_username"),
					"slug": row_opt_str(&r, "owner_slug"),
					"avatar": row_opt_str(&r, "owner_avatar"),
					"isVerified": row_i64(&r, "owner_is_verified"),
					"activeProfileBadge": row_opt_str(&r, "owner_active_profile_badge"),
					"createdAt": created_at,
				}))
			} else {
				None
			};
			let response_obj = json!({
				"id": vid,
				"versionNumber": row_opt_str(&r, "version_number"),
				"createdAt": created_at,
				"project": {
					"id": row_str(&r, "project_id"),
					"slug": row_str(&r, "project_slug"),
					"title": row_str(&r, "project_title"),
					"iconUrl": row_opt_str(&r, "project_icon_url"),
					"project_type": row_opt_str(&r, "project_type"),
				}
			});
			project_version_map.insert(
				vid,
				VersionInfo {
					response_obj,
					moderation_reason: row_opt_str(&r, "moderation_reason"),
					owner_actor,
				},
			);
		}
	}

	let mut actors_by_group: HashMap<String, Vec<Value>> = HashMap::new();
	if !group_rows.is_empty() {
		let mut conds: Vec<String> = Vec::with_capacity(group_rows.len());
		let mut bind_vals: Vec<Value> = Vec::new();
		for g in &group_rows {
			bind_vals.push(json!(g.event_type));
			bind_vals.push(json!(g.object_type));
			bind_vals.push(json!(g.object_id));
			if g.event_type == "follow" {
				let bucket_start = g.group_bucket * day_seconds + tz_offset_seconds;
				conds.push("(ne.event_type = ? AND ne.object_type = ? AND ne.object_id = ? AND ne.created_at >= ? AND ne.created_at < ?)".to_string());
				bind_vals.push(json!(bucket_start));
				bind_vals.push(json!(bucket_start + day_seconds));
			} else {
				conds.push("(ne.event_type = ? AND ne.object_type = ? AND ne.object_id = ?)".to_string());
			}
		}

		let bucket_expr = format!(
			"CASE WHEN ne.event_type = 'follow' THEN FLOOR((ne.created_at - {tz_offset_seconds}) / {day_seconds}) ELSE 0 END"
		);
		let actor_sql = format!(
			"SELECT * FROM ( \
				SELECT ne.event_type, ne.object_type, ne.object_id, \
					{bucket_expr} AS group_bucket, \
					ne.actor_user_id, ne.created_at, \
					u.username, u.slug, u.avatar, u.isVerified, \
					u.active_profile_badge AS activeProfileBadge, \
					ROW_NUMBER() OVER ( \
						PARTITION BY ne.event_type, ne.object_type, ne.object_id, {bucket_expr} \
						ORDER BY ne.created_at DESC, ne.id DESC \
					) AS actor_rank \
				FROM notification_events ne \
				INNER JOIN users u ON u.id = ne.actor_user_id \
				WHERE ne.recipient_user_id = ? \
				AND {pred} \
				AND ({}) \
			) ranked \
			WHERE actor_rank <= 3 \
			ORDER BY created_at DESC",
			conds.join(" OR ")
		);

		let mut q = sqlx::query(&actor_sql).bind(user_id);
		for v in &bind_vals {
			match v {
				Value::Number(n) => q = q.bind(n.as_i64().unwrap_or(0)),
				Value::String(s) => q = q.bind(s),
				_ => q = q.bind(v.to_string()),
			}
		}
		for r in q.fetch_all(&state.db).await? {
			let key = format!(
				"{}:{}:{}:{}",
				row_str(&r, "event_type"),
				row_str(&r, "object_type"),
				row_str(&r, "object_id"),
				row_i64(&r, "group_bucket")
			);
			actors_by_group.entry(key).or_default().push(json!({
				"id": row_i64(&r, "actor_user_id"),
				"username": row_str(&r, "username"),
				"slug": row_opt_str(&r, "slug"),
				"avatar": row_opt_str(&r, "avatar"),
				"isVerified": row_i64(&r, "isVerified"),
				"activeProfileBadge": row_opt_str(&r, "activeProfileBadge"),
				"createdAt": row_i64(&r, "created_at"),
			}));
		}
	}

	let mut org_invite_map: HashMap<String, i64> = HashMap::new();
	if !organization_ids.is_empty() {
		let ph = organization_ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
		let sql = format!(
			"SELECT id, organization_id FROM organization_invitations \
			 WHERE organization_id IN ({ph}) AND invited_user_id = ? AND status = 'pending' \
			 ORDER BY created_at DESC"
		);
		let mut q = sqlx::query(&sql);
		for id in &organization_ids {
			q = q.bind(id);
		}
		q = q.bind(user_id);
		for r in q.fetch_all(&state.db).await? {
			let oid = row_str(&r, "organization_id");
			org_invite_map.entry(oid).or_insert_with(|| row_i64(&r, "id"));
		}
	}

	let mut project_invite_map: HashMap<String, i64> = HashMap::new();
	if !project_ids.is_empty() {
		let ph = project_ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
		let sql = format!(
			"SELECT id, project_id FROM project_members \
			 WHERE project_id IN ({ph}) AND user_id = ? AND status = 'pending' \
			 ORDER BY created_at DESC"
		);
		let mut q = sqlx::query(&sql);
		for id in &project_ids {
			q = q.bind(id);
		}
		q = q.bind(user_id);
		for r in q.fetch_all(&state.db).await? {
			let pid = row_str(&r, "project_id");
			project_invite_map.entry(pid).or_insert_with(|| row_i64(&r, "id"));
		}
	}

	let notifications: Vec<Value> = group_rows
		.iter()
		.map(|g| {
			let key = format!(
				"{}:{}:{}:{}",
				g.event_type, g.object_type, g.object_id, g.group_bucket
			);
			let version_info = if g.object_type == "project_version" {
				project_version_map.get(&g.object_id)
			} else {
				None
			};
			let mut normalized_actors = actors_by_group.get(&key).cloned().unwrap_or_default();
			if g.event_type == "project_version_release" {
				if let Some(mut actor) = version_info.and_then(|v| v.owner_actor.clone()) {
					if let Some(obj) = actor.as_object_mut() {
						obj.insert("createdAt".to_string(), json!(g.latest_at));
					}
					normalized_actors = vec![actor];
				}
			}
			let project_entry = if g.object_type == "project" {
				project_map.get(&g.object_id)
			} else {
				None
			};
			let moderation_reason = if g.event_type == "project_rejected" {
				project_entry.and_then(|(_, r)| r.clone())
			} else if g.event_type == "project_version_rejected" {
				version_info.and_then(|v| v.moderation_reason.clone())
			} else {
				None
			};

			let invite_id = if g.object_type == "organization" && g.event_type == "organization_invite" {
				org_invite_map.get(&g.object_id).copied()
			} else if g.object_type == "project" && g.event_type == "project_collaboration_invite" {
				project_invite_map.get(&g.object_id).copied()
			} else {
				None
			};

			json!({
				"id": key,
				"eventType": g.event_type,
				"objectType": g.object_type,
				"objectId": g.object_id,
				"inviteId": invite_id,
				"totalCount": g.total_count,
				"latestAt": g.latest_at,
				"moderationReason": moderation_reason,
				"actors": normalized_actors,
				"project": project_entry.map(|(v, _)| v.clone()),
				"projectVersion": version_info.map(|v| v.response_obj.clone()),
				"organization": if g.object_type == "organization" {
					organization_map.get(&g.object_id).cloned()
				} else {
					None
				},
			})
		})
		.collect();

	Ok(HttpResponse::Ok().json(json!({
		"notifications": notifications,
		"pagination": {
			"page": pag.page,
			"limit": pag.limit,
			"total": total_groups,
			"totalPages": ((total_groups as f64) / (pag.limit as f64)).ceil() as i64,
		},
	})))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
	cfg.service(get_unread_count)
		.service(mark_all_read)
		.service(list_notifications);
}