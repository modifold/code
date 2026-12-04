const { logger } = require("../../packages/shared/logger");
const { getUserRole } = require("../../middleware/projectAccess");
const { db } = require("../../config/db");
const auth = require("../../middleware/auth");
const { sanitizeMarkdownText, sanitizePlainText } = require("../../utils/sanitize");
const { ORG_PROJECT_PERMISSIONS, resolveProjectAccess, hasProjectPermission } = require("../../utils/organizations");
const optionalAuth = require("../../middleware/optionalAuth");
const { canReadProject } = require("../../utils/projectVisibility");
const { getProjectBySlug } = require("../../utils/projectDetails");
const { normalizeEnum, parsePagination } = require("../../utils/queryPagination");

const normalizeComment = (text) => text.trim().replace(/\s+/g, " ").toLowerCase();

const getIssueAccess = async (projectId, userId) => {
	if(!projectId || !userId) {
		return {
			canManage: false,
			isModerator: false,
			access: null,
		};
	}

	const access = await resolveProjectAccess(db, projectId, userId);
	const role = await getUserRole(userId);
	const isModerator = role === "admin" || role === "moderator";

	const canManage = isModerator || access.isOwner || hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.EDIT_DETAILS) || hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.EDIT_BODY) || hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.MANAGE_VERSIONS);

	return {
		canManage,
		isModerator,
		access,
	};
};

const registerProjectIssuesRoutes = (router) => {
	router.get("/:slug/issues", optionalAuth, async (req, res) => {
		try {
			const { slug } = req.params;
			const viewerId = req.user?.id || null;
			const project = await getProjectBySlug(slug);

			if(!(await canReadProject(db, project, viewerId))) {
				return res.status(404).json({ message: "Project not found" });
			}

			const status = normalizeEnum(req.query.status, ["open", "closed", "all"], "open");
			const sort = normalizeEnum(req.query.sort, ["newest", "oldest"], "newest");
			const { page, limit, offset } = parsePagination(req.query, { defaultLimit: 20, maxLimit: 50 });

			const statusFilter = status === "closed" ? "closed" : status === "open" ? "open" : null;
			const orderDirection = sort === "oldest" ? "ASC" : "DESC";

			const [countRows] = await db.query(
				`SELECT
					SUM(status = 'open') AS openCount,
					SUM(status = 'closed') AS closedCount,
					SUM(status = 'closed' AND is_pinned = 1) AS pinnedClosedCount,
					COUNT(*) AS totalCount
				FROM project_issues
				WHERE project_id = ?`,
				[project.id]
			);

			const counts = countRows[0] || { openCount: 0, closedCount: 0, pinnedClosedCount: 0, totalCount: 0 };
			const totalCount = statusFilter === "open"
				? Number(counts.openCount || 0) + Number(counts.pinnedClosedCount || 0)
				: statusFilter === "closed"
					? Number(counts.closedCount || 0)
					: Number(counts.totalCount || 0);
			const totalPages = Math.max(1, Math.ceil(totalCount / limit));

			const params = [project.id];
			let query = `
				SELECT i.id, i.title, i.status, i.created_at, i.updated_at, i.author_user_id, i.is_pinned,
				u.username, u.slug, u.avatar, u.isVerified, u.isRole, u.active_profile_badge AS activeProfileBadge,
				(
					SELECT COUNT(*) FROM project_issue_comments ic
					WHERE ic.issue_id = i.id AND ic.status = 'visible'
				) AS comments_count
				FROM project_issues i
				LEFT JOIN users u ON u.id = i.author_user_id
				WHERE i.project_id = ?
			`;

			if(statusFilter === "open") {
				query += " AND (i.status = ? OR (i.status = 'closed' AND i.is_pinned = 1))";
				params.push("open");
			} else if(statusFilter === "closed") {
				query += " AND i.status = ?";
				params.push("closed");
			}

			query += ` ORDER BY i.is_pinned DESC, i.created_at ${orderDirection}, i.id ${orderDirection} LIMIT ? OFFSET ?`;
			params.push(limit, offset);

			const [issues] = await db.query(query, params);
			const issueIds = issues.map((issue) => issue.id);

			let labelsByIssue = {};
			if(issueIds.length > 0) {
				const [labelRows] = await db.query(
					`SELECT il.issue_id, l.id, l.name, l.color, l.is_archived
					FROM project_issue_label_links il
					INNER JOIN project_issue_labels l ON l.id = il.label_id
					WHERE il.issue_id IN (?)
					ORDER BY il.created_at ASC`,
					[issueIds]
				);

				labelsByIssue = labelRows.reduce((acc, row) => {
					if(!acc[row.issue_id]) {
						acc[row.issue_id] = [];
					}

					acc[row.issue_id].push({
						id: row.id,
						name: row.name,
						color: row.color,
						is_archived: !!row.is_archived,
					});

					return acc;
				}, {});
			}

			const formatted = issues.map((issue) => ({
				id: issue.id,
				title: issue.title,
				status: issue.status,
				created_at: issue.created_at,
				updated_at: issue.updated_at,
				is_pinned: !!issue.is_pinned,
				comments_count: Number(issue.comments_count || 0),
				labels: labelsByIssue[issue.id] || [],
				author: issue.author_user_id ? {
					id: issue.author_user_id,
					username: issue.username,
					slug: issue.slug,
					avatar: issue.avatar,
					isVerified: issue.isVerified,
					isRole: issue.isRole,
					activeProfileBadge: issue.activeProfileBadge,
				} : null,
			}));

			const access = viewerId ? await getIssueAccess(project.id, viewerId) : { canManage: false };

			return res.json({
				projectId: project.id,
				projectSlug: project.slug,
				openCount: Number(counts.openCount || 0),
				closedCount: Number(counts.closedCount || 0),
				totalCount,
				totalPages,
				page,
				limit,
				canManage: !!access.canManage,
				issues: formatted,
			});
		} catch (error) {
			if(!error.statusCode) {
				logger.error("Error fetching issues:", error);
			}
			return res.status(error.statusCode || 500).json({ message: error.statusCode ? error.message : "Error fetching issues", error: error.statusCode ? undefined : error.message });
		}
	});

	router.get("/:slug/issues/templates", optionalAuth, async (req, res) => {
		try {
			const { slug } = req.params;
			const viewerId = req.user?.id || null;
			const project = await getProjectBySlug(slug);

			if(!(await canReadProject(db, project, viewerId))) {
				return res.status(404).json({ message: "Project not found" });
			}

			const includeArchived = (req.query.include_archived || "").toString().toLowerCase() === "true";
			const access = viewerId ? await getIssueAccess(project.id, viewerId) : { canManage: false };
			const shouldIncludeArchived = includeArchived && access.canManage;

			const [rows] = await db.query(
				`SELECT id, name, description, content, title_placeholder, default_labels_json, default_assignees_json, default_type,
				created_at, updated_at, is_archived
				FROM project_issue_templates
				WHERE project_id = ? ${shouldIncludeArchived ? "" : "AND is_archived = 0"}
				ORDER BY created_at ASC`,
				[project.id]
			);

			const templates = rows.map((row) => ({
				id: row.id,
				name: row.name,
				description: row.description,
				content: row.content,
				title_placeholder: row.title_placeholder || "",
				default_labels: row.default_labels_json ? JSON.parse(row.default_labels_json) : [],
				default_assignees: row.default_assignees_json ? JSON.parse(row.default_assignees_json) : [],
				default_type: row.default_type || null,
				created_at: row.created_at,
				updated_at: row.updated_at,
				is_archived: !!row.is_archived,
			}));

			return res.json({ templates });
		} catch (error) {
			logger.error("Error fetching issue templates:", error);
			return res.status(500).json({ message: "Error fetching issue templates", error: error.message });
		}
	});

	router.post("/:slug/issues/templates", auth, async (req, res) => {
		try {
			const { slug } = req.params;
			const userId = req.user?.id;
			const { name, description, content, title_placeholder, default_labels, default_assignees, default_type } = req.body || {};

			if(!userId) {
				return res.status(401).json({ message: "Unauthorized" });
			}

			const project = await getProjectBySlug(slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const access = await getIssueAccess(project.id, userId);
			if(!access.canManage) {
				return res.status(403).json({ message: "Forbidden" });
			}

			const safeName = sanitizePlainText(name || "");
			const safeDescription = sanitizePlainText(description || "");
			const safeContent = sanitizeMarkdownText(content || "");
			const safeTitlePlaceholder = sanitizePlainText(title_placeholder || "");

			if(!safeName || safeName.length < 2) {
				return res.status(400).json({ message: "Template name is too short" });
			}

			const now = Date.now();
			const [result] = await db.query(
				`INSERT INTO project_issue_templates
				(project_id, name, description, content, title_placeholder, default_labels_json, default_assignees_json, default_type, is_archived, created_by, updated_by, created_at, updated_at)
				VALUES (?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?, ?, ?)`,
				[
					project.id,
					safeName,
					safeDescription,
					safeContent,
					safeTitlePlaceholder,
					Array.isArray(default_labels) ? JSON.stringify(default_labels) : null,
					Array.isArray(default_assignees) ? JSON.stringify(default_assignees) : null,
					default_type || null,
					userId,
					userId,
					now,
					now,
				]
			);

			return res.status(201).json({
				id: result.insertId,
				name: safeName,
				description: safeDescription,
				content: safeContent,
				title_placeholder: safeTitlePlaceholder,
				default_labels: Array.isArray(default_labels) ? default_labels : [],
				default_assignees: Array.isArray(default_assignees) ? default_assignees : [],
				default_type: default_type || null,
				created_at: now,
				updated_at: now,
			});
		} catch (error) {
			logger.error("Error creating issue template:", error);
			return res.status(500).json({ message: "Error creating issue template", error: error.message });
		}
	});

	router.patch("/:slug/issues/templates/:templateId", auth, async (req, res) => {
		try {
			const { slug, templateId } = req.params;
			const userId = req.user?.id;
			const { name, description, content, title_placeholder, default_labels, default_assignees, default_type, is_archived } = req.body || {};

			if(!userId) {
				return res.status(401).json({ message: "Unauthorized" });
			}

			const project = await getProjectBySlug(slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const access = await getIssueAccess(project.id, userId);
			if(!access.canManage) {
				return res.status(403).json({ message: "Forbidden" });
			}

			const [existing] = await db.query(
				"SELECT id FROM project_issue_templates WHERE id = ? AND project_id = ? LIMIT 1",
				[templateId, project.id]
			);
			if(!existing.length) {
				return res.status(404).json({ message: "Template not found" });
			}

			const updates = [];
			const values = [];
			const now = Date.now();

			if(name !== undefined) {
				const safeName = sanitizePlainText(name || "");
				if(!safeName || safeName.length < 2) {
					return res.status(400).json({ message: "Template name is too short" });
				}
				updates.push("name = ?");
				values.push(safeName);
			}

			if(description !== undefined) {
				updates.push("description = ?");
				values.push(sanitizePlainText(description || ""));
			}

			if(content !== undefined) {
				updates.push("content = ?");
				values.push(sanitizeMarkdownText(content || ""));
			}

			if(title_placeholder !== undefined) {
				updates.push("title_placeholder = ?");
				values.push(sanitizePlainText(title_placeholder || ""));
			}

			if(default_labels !== undefined) {
				updates.push("default_labels_json = ?");
				values.push(Array.isArray(default_labels) ? JSON.stringify(default_labels) : null);
			}

			if(default_assignees !== undefined) {
				updates.push("default_assignees_json = ?");
				values.push(Array.isArray(default_assignees) ? JSON.stringify(default_assignees) : null);
			}

			if(default_type !== undefined) {
				updates.push("default_type = ?");
				values.push(default_type || null);
			}

			if(is_archived !== undefined) {
				updates.push("is_archived = ?");
				values.push(is_archived ? 1 : 0);
			}

			if(updates.length === 0) {
				return res.status(400).json({ message: "No changes" });
			}

			updates.push("updated_by = ?");
			values.push(userId);
			updates.push("updated_at = ?");
			values.push(now);

			values.push(templateId, project.id);

			await db.query(
				`UPDATE project_issue_templates SET ${updates.join(", ")} WHERE id = ? AND project_id = ?`,
				values
			);

			return res.json({ success: true });
		} catch (error) {
			logger.error("Error updating issue template:", error);
			return res.status(500).json({ message: "Error updating issue template", error: error.message });
		}
	});

	router.delete("/:slug/issues/templates/:templateId", auth, async (req, res) => {
		try {
			const { slug, templateId } = req.params;
			const userId = req.user?.id;

			if(!userId) {
				return res.status(401).json({ message: "Unauthorized" });
			}

			const project = await getProjectBySlug(slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const access = await getIssueAccess(project.id, userId);
			if(!access.canManage) {
				return res.status(403).json({ message: "Forbidden" });
			}

			const now = Date.now();
			const [result] = await db.query(
				"UPDATE project_issue_templates SET is_archived = 1, updated_by = ?, updated_at = ? WHERE id = ? AND project_id = ?",
				[userId, now, templateId, project.id]
			);

			if(result.affectedRows === 0) {
				return res.status(404).json({ message: "Template not found" });
			}

			return res.json({ success: true });
		} catch (error) {
			logger.error("Error deleting issue template:", error);
			return res.status(500).json({ message: "Error deleting issue template", error: error.message });
		}
	});

	router.get("/:slug/issues/labels", optionalAuth, async (req, res) => {
		try {
			const { slug } = req.params;
			const viewerId = req.user?.id || null;
			const project = await getProjectBySlug(slug);

			if(!(await canReadProject(db, project, viewerId))) {
				return res.status(404).json({ message: "Project not found" });
			}

			const includeArchived = (req.query.include_archived || "").toString().toLowerCase() === "true";
			const access = viewerId ? await getIssueAccess(project.id, viewerId) : { canManage: false };
			const shouldIncludeArchived = includeArchived && access.canManage;
			const shouldRestrictToUserSelectable = !access.canManage;

			const [rows] = await db.query(
				`SELECT id, name, color, user_selectable, is_archived, created_at, updated_at
				FROM project_issue_labels
				WHERE project_id = ? ${shouldIncludeArchived ? "" : "AND is_archived = 0"}
				${shouldRestrictToUserSelectable ? "AND user_selectable = 1" : ""}
				ORDER BY created_at ASC`,
				[project.id]
			);

			const labels = rows.map((row) => ({
				id: row.id,
				name: row.name,
				color: row.color,
				user_selectable: !!row.user_selectable,
				is_archived: !!row.is_archived,
				created_at: row.created_at,
				updated_at: row.updated_at,
			}));

			return res.json({ labels });
		} catch (error) {
			logger.error("Error fetching issue labels:", error);
			return res.status(500).json({ message: "Error fetching issue labels", error: error.message });
		}
	});

	router.post("/:slug/issues/labels", auth, async (req, res) => {
		try {
			const { slug } = req.params;
			const userId = req.user?.id;
			const { name, color, user_selectable } = req.body || {};

			if(!userId) {
				return res.status(401).json({ message: "Unauthorized" });
			}

			const project = await getProjectBySlug(slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const access = await getIssueAccess(project.id, userId);
			if(!access.canManage) {
				return res.status(403).json({ message: "Forbidden" });
			}

			const safeName = sanitizePlainText(name || "");
			if(!safeName || safeName.length < 2) {
				return res.status(400).json({ message: "Label name is too short" });
			}

			const normalizedColor = typeof color === "string" ? color.trim().toLowerCase() : "";
			if(!/^#[0-9a-f]{6}$/.test(normalizedColor)) {
				return res.status(400).json({ message: "Invalid label color" });
			}
			const normalizedUserSelectable = !!user_selectable;

			const now = Date.now();
			const [result] = await db.query(
				`INSERT INTO project_issue_labels
				(project_id, name, color, user_selectable, is_archived, created_by, updated_by, created_at, updated_at)
				VALUES (?, ?, ?, ?, 0, ?, ?, ?, ?)`,
				[project.id, safeName, normalizedColor, normalizedUserSelectable ? 1 : 0, userId, userId, now, now]
			);

			return res.status(201).json({
				id: result.insertId,
				name: safeName,
				color: normalizedColor,
				user_selectable: normalizedUserSelectable,
				is_archived: false,
				created_at: now,
				updated_at: now,
			});
		} catch (error) {
			logger.error("Error creating issue label:", error);
			return res.status(500).json({ message: "Error creating issue label", error: error.message });
		}
	});

	router.patch("/:slug/issues/labels/:labelId", auth, async (req, res) => {
		try {
			const { slug, labelId } = req.params;
			const userId = req.user?.id;
			const { name, color, user_selectable, is_archived } = req.body || {};

			if(!userId) {
				return res.status(401).json({ message: "Unauthorized" });
			}

			const project = await getProjectBySlug(slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const access = await getIssueAccess(project.id, userId);
			if(!access.canManage) {
				return res.status(403).json({ message: "Forbidden" });
			}

			const updates = [];
			const values = [];
			const now = Date.now();

			if(name !== undefined) {
				const safeName = sanitizePlainText(name || "");
				if(!safeName || safeName.length < 2) {
					return res.status(400).json({ message: "Label name is too short" });
				}
				updates.push("name = ?");
				values.push(safeName);
			}

			if(color !== undefined) {
				const normalizedColor = typeof color === "string" ? color.trim().toLowerCase() : "";
				if(!/^#[0-9a-f]{6}$/.test(normalizedColor)) {
					return res.status(400).json({ message: "Invalid label color" });
				}
				updates.push("color = ?");
				values.push(normalizedColor);
			}

			if(is_archived !== undefined) {
				updates.push("is_archived = ?");
				values.push(is_archived ? 1 : 0);
			}

			if(user_selectable !== undefined) {
				updates.push("user_selectable = ?");
				values.push(user_selectable ? 1 : 0);
			}

			if(updates.length === 0) {
				return res.status(400).json({ message: "No changes" });
			}

			updates.push("updated_by = ?");
			values.push(userId);
			updates.push("updated_at = ?");
			values.push(now);

			values.push(labelId, project.id);

			const [result] = await db.query(
				`UPDATE project_issue_labels SET ${updates.join(", ")} WHERE id = ? AND project_id = ?`,
				values
			);

			if(result.affectedRows === 0) {
				return res.status(404).json({ message: "Label not found" });
			}

			return res.json({ success: true });
		} catch (error) {
			logger.error("Error updating issue label:", error);
			return res.status(500).json({ message: "Error updating issue label", error: error.message });
		}
	});

	router.delete("/:slug/issues/labels/:labelId", auth, async (req, res) => {
		try {
			const { slug, labelId } = req.params;
			const userId = req.user?.id;

			if(!userId) {
				return res.status(401).json({ message: "Unauthorized" });
			}

			const project = await getProjectBySlug(slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const access = await getIssueAccess(project.id, userId);
			if(!access.canManage) {
				return res.status(403).json({ message: "Forbidden" });
			}

			const now = Date.now();
			const [result] = await db.query(
				"UPDATE project_issue_labels SET is_archived = 1, updated_by = ?, updated_at = ? WHERE id = ? AND project_id = ?",
				[userId, now, labelId, project.id]
			);

			if(result.affectedRows === 0) {
				return res.status(404).json({ message: "Label not found" });
			}

			return res.json({ success: true });
		} catch (error) {
			logger.error("Error deleting issue label:", error);
			return res.status(500).json({ message: "Error deleting issue label", error: error.message });
		}
	});

	router.get("/:slug/issues/:issueId", optionalAuth, async (req, res) => {
		try {
			const { slug, issueId } = req.params;
			const viewerId = req.user?.id || null;
			const project = await getProjectBySlug(slug);

			if(!(await canReadProject(db, project, viewerId))) {
				return res.status(404).json({ message: "Project not found" });
			}

			const [issues] = await db.query(
				`SELECT i.id, i.title, i.body, i.status, i.created_at, i.updated_at, i.closed_at, i.closed_by, i.template_id,
				i.author_user_id, u.username, u.slug, u.avatar, u.isVerified, u.isRole, u.active_profile_badge AS activeProfileBadge
				FROM project_issues i
				LEFT JOIN users u ON u.id = i.author_user_id
				WHERE i.project_id = ? AND i.id = ? LIMIT 1`,
				[project.id, issueId]
			);

			if(!issues.length) {
				return res.status(404).json({ message: "Issue not found" });
			}

			const issue = issues[0];
			const access = viewerId ? await getIssueAccess(project.id, viewerId) : { canManage: false, isModerator: false };
			const canModerate = !!access.canManage || !!access.isModerator;

			const [labelRows] = await db.query(
				`SELECT il.label_id, l.name, l.color, l.is_archived
				FROM project_issue_label_links il
				INNER JOIN project_issue_labels l ON l.id = il.label_id
				WHERE il.issue_id = ?
				ORDER BY il.created_at ASC`,
				[issue.id]
			);

			const labels = labelRows.map((row) => ({
				id: row.label_id,
				name: row.name,
				color: row.color,
				is_archived: !!row.is_archived,
			}));

			const commentsQuery = `
				SELECT c.id, c.parent_id, c.content, c.created_at, c.updated_at, c.status, c.user_id,
				u.username, u.slug, u.avatar, u.isVerified, u.isRole, u.active_profile_badge AS activeProfileBadge
				FROM project_issue_comments c
				LEFT JOIN users u ON c.user_id = u.id
				WHERE c.issue_id = ?
				${canModerate ? "AND c.status IN ('visible', 'hidden')" : "AND c.status = 'visible'"}
				ORDER BY c.created_at ASC, c.id ASC
			`;

			const [comments] = await db.query(commentsQuery, [issue.id]);

			const formattedComments = comments.map((comment) => {
				const shouldHideContent = !canModerate && comment.status !== "visible";
				return {
					id: comment.id,
					parent_id: comment.parent_id,
					content: shouldHideContent ? null : comment.content,
					created_at: comment.created_at,
					updated_at: comment.updated_at,
					status: comment.status,
					author: {
						id: comment.user_id,
						username: comment.username,
						slug: comment.slug,
						avatar: comment.avatar,
						isVerified: comment.isVerified,
						isRole: comment.isRole,
						activeProfileBadge: comment.activeProfileBadge,
					},
				};
			});

			const [eventRows] = await db.query(
				`SELECT e.id, e.event_type, e.created_at, e.actor_user_id, e.meta,
				u.username, u.slug, u.avatar, u.isVerified, u.isRole, u.active_profile_badge AS activeProfileBadge
				FROM project_issue_events e
				LEFT JOIN users u ON u.id = e.actor_user_id
				WHERE e.issue_id = ?
				ORDER BY e.created_at ASC, e.id ASC`,
				[issue.id]
			);

			const events = eventRows.map((row) => ({
				id: row.id,
				type: row.event_type,
				created_at: row.created_at,
				meta: row.meta ? JSON.parse(row.meta) : null,
				actor: row.actor_user_id ? {
					id: row.actor_user_id,
					username: row.username,
					slug: row.slug,
					avatar: row.avatar,
					isVerified: row.isVerified,
					isRole: row.isRole,
					activeProfileBadge: row.activeProfileBadge,
				} : null,
			}));

			let availableLabels = [];
			if(access.canManage) {
				const [labelOptions] = await db.query(
					`SELECT id, name, color FROM project_issue_labels WHERE project_id = ? AND is_archived = 0 ORDER BY created_at ASC`,
					[project.id]
				);
				availableLabels = labelOptions;
			}

			const canEditIssue = !!access.canManage || (viewerId && Number(issue.author_user_id) === Number(viewerId));

			return res.json({
				issue: {
					id: issue.id,
					title: issue.title,
					body: issue.body,
					status: issue.status,
					created_at: issue.created_at,
					updated_at: issue.updated_at,
					closed_at: issue.closed_at,
					closed_by: issue.closed_by,
					template_id: issue.template_id,
					labels,
					author: issue.author_user_id ? {
						id: issue.author_user_id,
						username: issue.username,
						slug: issue.slug,
						avatar: issue.avatar,
						isVerified: issue.isVerified,
						isRole: issue.isRole,
						activeProfileBadge: issue.activeProfileBadge,
					} : null,
				},
				canManage: !!access.canManage,
				canEditIssue: !!canEditIssue,
				canComment: issue.status === "open",
				comments: formattedComments,
				events,
				availableLabels,
			});
		} catch (error) {
			logger.error("Error fetching issue:", error);
			return res.status(500).json({ message: "Error fetching issue", error: error.message });
		}
	});

	router.post("/:slug/issues", auth, async (req, res) => {
		try {
			const { slug } = req.params;
			const userId = req.user?.id;
			const { title, body, template_id, label_ids } = req.body || {};

			if(!userId) {
				return res.status(401).json({ message: "Unauthorized" });
			}

			const project = await getProjectBySlug(slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}
			const access = await getIssueAccess(project.id, userId);
			const canManageLabels = !!access.canManage;

			const safeTitle = sanitizePlainText(title || "");
			const safeBody = sanitizeMarkdownText(body || "");

			if(!safeTitle || safeTitle.length < 3) {
				return res.status(400).json({ message: "Issue title is too short" });
			}

			let template = null;
			if(template_id) {
				const [templates] = await db.query(
					"SELECT id, default_labels_json FROM project_issue_templates WHERE id = ? AND project_id = ? AND is_archived = 0 LIMIT 1",
					[template_id, project.id]
				);

				template = templates[0] || null;
			}

			const requestedLabelIds = Array.isArray(label_ids) ? [...new Set(
				label_ids.map((id) => Number(id)).filter((id) => Number.isInteger(id) && id > 0)
			)] : [];

			if(requestedLabelIds.length > 0) {
				const [requestedLabels] = await db.query(
					`SELECT id, user_selectable
					FROM project_issue_labels
					WHERE project_id = ? AND is_archived = 0 AND id IN (?)`,
					[project.id, requestedLabelIds]
				);

				if(requestedLabels.length !== requestedLabelIds.length) {
					return res.status(400).json({ message: "Some labels are invalid" });
				}

				if(!canManageLabels) {
					const hasRestricted = requestedLabels.some((label) => !label.user_selectable);
					if(hasRestricted) {
						return res.status(403).json({ message: "Some labels can only be set by project team" });
					}
				}
			}

			const resolvedTitle = safeTitle;
			const now = Date.now();

			const [result] = await db.query(
				`INSERT INTO project_issues
				(project_id, author_user_id, title, body, status, template_id, created_at, updated_at)
				VALUES (?, ?, ?, ?, 'open', ?, ?, ?)`,
				[project.id, userId, resolvedTitle, safeBody, template?.id || null, now, now]
			);

			const issueId = result.insertId;

			await db.query(
				`INSERT INTO project_issue_events (issue_id, actor_user_id, event_type, meta, created_at)
				VALUES (?, ?, 'issue_opened', ?, ?)`,
				[issueId, userId, JSON.stringify({ title: resolvedTitle }), now]
			);

			let templateLabelIds = [];
			if(template?.default_labels_json) {
				try {
					templateLabelIds = JSON.parse(template.default_labels_json) || [];
				} catch {}
			}

			const allCandidateLabelIds = [...new Set([...requestedLabelIds, ...(Array.isArray(templateLabelIds) ? templateLabelIds : [])].map((id) => Number(id)).filter((id) => Number.isInteger(id) && id > 0))];

			if(allCandidateLabelIds.length > 0) {
				const [validLabels] = await db.query(
					`SELECT id
					FROM project_issue_labels
					WHERE project_id = ?
					AND is_archived = 0
					AND id IN (?)
					${canManageLabels ? "" : "AND user_selectable = 1"}`,
					[project.id, allCandidateLabelIds]
				);

				for(const label of validLabels) {
					const [insertResult] = await db.query(
						"INSERT IGNORE INTO project_issue_label_links (issue_id, label_id, created_at, added_by) VALUES (?, ?, ?, ?)",
						[issueId, label.id, now, userId]
					);

					if(insertResult.affectedRows) {
						await db.query(
							"INSERT INTO project_issue_events (issue_id, actor_user_id, event_type, meta, created_at) VALUES (?, ?, 'label_added', ?, ?)",
							[issueId, userId, JSON.stringify({ label_id: label.id }), now]
						);
					}
				}
			}

			return res.status(201).json({
				id: issueId,
				title: resolvedTitle,
				status: "open",
				created_at: now,
			});
		} catch (error) {
			logger.error("Error creating issue:", error);
			return res.status(500).json({ message: "Error creating issue", error: error.message });
		}
	});

	router.patch("/:slug/issues/:issueId", auth, async (req, res) => {
		try {
			const { slug, issueId } = req.params;
			const userId = req.user?.id;
			const { action, title, body } = req.body || {};

			if(!userId) {
				return res.status(401).json({ message: "Unauthorized" });
			}

			const project = await getProjectBySlug(slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const access = await getIssueAccess(project.id, userId);

			const [issues] = await db.query(
				"SELECT id, status, author_user_id, title, body FROM project_issues WHERE id = ? AND project_id = ? LIMIT 1",
				[issueId, project.id]
			);
			if(!issues.length) {
				return res.status(404).json({ message: "Issue not found" });
			}

			const issue = issues[0];
			const now = Date.now();
			const canEditIssue = !!access.canManage || Number(issue.author_user_id) === Number(userId);
			const hasTitleUpdate = title !== undefined;
			const hasBodyUpdate = body !== undefined;

			if(action && (hasTitleUpdate || hasBodyUpdate)) {
				return res.status(400).json({ message: "Cannot combine action with content changes" });
			}

			if(hasTitleUpdate || hasBodyUpdate) {
				if(!canEditIssue) {
					return res.status(403).json({ message: "Forbidden" });
				}

				const updates = [];
				const values = [];
				const changedFields = [];

				if(hasTitleUpdate) {
					const safeTitle = sanitizePlainText(title || "");
					if(!safeTitle || safeTitle.length < 3) {
						return res.status(400).json({ message: "Issue title is too short" });
					}

					if(safeTitle !== issue.title) {
						updates.push("title = ?");
						values.push(safeTitle);
						changedFields.push("title");
					}
				}

				if(hasBodyUpdate) {
					const safeBody = sanitizeMarkdownText(body || "");
					if(safeBody !== (issue.body || "")) {
						updates.push("body = ?");
						values.push(safeBody);
						changedFields.push("body");
					}
				}

				if(!updates.length) {
					return res.status(400).json({ message: "No changes" });
				}

				updates.push("updated_at = ?");
				values.push(now);
				values.push(issueId);

				await db.query(
					`UPDATE project_issues SET ${updates.join(", ")} WHERE id = ?`,
					values
				);

				for(const field of changedFields) {
					await db.query(
						"INSERT INTO project_issue_events (issue_id, actor_user_id, event_type, meta, created_at) VALUES (?, ?, ?, ?, ?)",
						[issueId, userId, field === "title" ? "issue_title_updated" : "issue_body_updated", JSON.stringify({}), now]
					);
				}

				return res.json({ success: true, updatedFields: changedFields });
			}

			if(!access.canManage) {
				return res.status(403).json({ message: "Forbidden" });
			}

			if(action === "pin" || action === "unpin") {
				const nextPinned = action === "pin" ? 1 : 0;

				await db.query(
					"UPDATE project_issues SET is_pinned = ?, updated_at = ? WHERE id = ?",
					[nextPinned, now, issueId]
				);

				return res.json({ success: true, is_pinned: !!nextPinned });
			}

			if(action === "close" && issue.status !== "closed") {
				await db.query(
					"UPDATE project_issues SET status = 'closed', closed_at = ?, closed_by = ?, updated_at = ? WHERE id = ?",
					[now, userId, now, issueId]
				);

				await db.query(
					"INSERT INTO project_issue_events (issue_id, actor_user_id, event_type, meta, created_at) VALUES (?, ?, 'issue_closed', ?, ?)",
					[issueId, userId, JSON.stringify({}), now]
				);

				return res.json({ success: true, status: "closed" });
			}

			if(action === "reopen" && issue.status !== "open") {
				await db.query(
					"UPDATE project_issues SET status = 'open', closed_at = NULL, closed_by = NULL, updated_at = ? WHERE id = ?",
					[now, issueId]
				);

				await db.query(
					"INSERT INTO project_issue_events (issue_id, actor_user_id, event_type, meta, created_at) VALUES (?, ?, 'issue_reopened', ?, ?)",
					[issueId, userId, JSON.stringify({}), now]
				);

				return res.json({ success: true, status: "open" });
			}

			return res.status(400).json({ message: "Invalid action" });
		} catch (error) {
			logger.error("Error updating issue status:", error);
			return res.status(500).json({ message: "Error updating issue status", error: error.message });
		}
	});

	router.delete("/:slug/issues/:issueId", auth, async (req, res) => {
		let connection = null;

		try {
			const { slug, issueId } = req.params;
			const userId = req.user?.id;

			if(!userId) {
				return res.status(401).json({ message: "Unauthorized" });
			}

			const project = await getProjectBySlug(slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const access = await getIssueAccess(project.id, userId);
			if(!access.canManage) {
				return res.status(403).json({ message: "Forbidden" });
			}

			connection = await db.getConnection();
			await connection.beginTransaction();

			const [issues] = await connection.query(
				"SELECT id FROM project_issues WHERE id = ? AND project_id = ? LIMIT 1",
				[issueId, project.id]
			);
			if(!issues.length) {
				await connection.rollback();
				return res.status(404).json({ message: "Issue not found" });
			}

			await connection.query("DELETE FROM project_issue_comments WHERE issue_id = ?", [issueId]);
			await connection.query("DELETE FROM project_issue_events WHERE issue_id = ?", [issueId]);
			await connection.query("DELETE FROM project_issue_label_links WHERE issue_id = ?", [issueId]);
			await connection.query("DELETE FROM project_issues WHERE id = ? AND project_id = ?", [issueId, project.id]);

			await connection.commit();
			return res.json({ success: true });
		} catch (error) {
			if(connection) {
				await connection.rollback();
			}

			logger.error("Error deleting issue:", error);
			return res.status(500).json({ message: "Error deleting issue", error: error.message });
		} finally {
			if(connection) {
				connection.release();
			}
		}
	});

	router.post("/:slug/issues/:issueId/labels", auth, async (req, res) => {
		try {
			const { slug, issueId } = req.params;
			const userId = req.user?.id;
			const { label_id, action } = req.body || {};

			if(!userId) {
				return res.status(401).json({ message: "Unauthorized" });
			}

			const project = await getProjectBySlug(slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const access = await getIssueAccess(project.id, userId);
			if(!access.canManage) {
				return res.status(403).json({ message: "Forbidden" });
			}

			const [issues] = await db.query(
				"SELECT id FROM project_issues WHERE id = ? AND project_id = ? LIMIT 1",
				[issueId, project.id]
			);
			if(!issues.length) {
				return res.status(404).json({ message: "Issue not found" });
			}

			const [labels] = await db.query(
				"SELECT id FROM project_issue_labels WHERE id = ? AND project_id = ? AND is_archived = 0 LIMIT 1",
				[label_id, project.id]
			);
			if(!labels.length) {
				return res.status(404).json({ message: "Label not found" });
			}

			const now = Date.now();
			if(action === "add") {
				const [existing] = await db.query(
					"SELECT id FROM project_issue_label_links WHERE issue_id = ? AND label_id = ? LIMIT 1",
					[issueId, label_id]
				);

				if(existing.length) {
					return res.json({ success: true });
				}

				const [insertResult] = await db.query(
					"INSERT IGNORE INTO project_issue_label_links (issue_id, label_id, created_at, added_by) VALUES (?, ?, ?, ?)",
					[issueId, label_id, now, userId]
				);

				if(insertResult.affectedRows) {
					await db.query(
						"INSERT INTO project_issue_events (issue_id, actor_user_id, event_type, meta, created_at) VALUES (?, ?, 'label_added', ?, ?)",
						[issueId, userId, JSON.stringify({ label_id }), now]
					);
				}

				return res.json({ success: true });
			}

			if(action === "remove") {
				const [result] = await db.query(
					"DELETE FROM project_issue_label_links WHERE issue_id = ? AND label_id = ?",
					[issueId, label_id]
				);

				if(result.affectedRows) {
					await db.query(
						"INSERT INTO project_issue_events (issue_id, actor_user_id, event_type, meta, created_at) VALUES (?, ?, 'label_removed', ?, ?)",
						[issueId, userId, JSON.stringify({ label_id }), now]
					);
				}

				return res.json({ success: true });
			}

			return res.status(400).json({ message: "Invalid action" });
		} catch (error) {
			logger.error("Error updating issue labels:", error);
			return res.status(500).json({ message: "Error updating issue labels", error: error.message });
		}
	});

	router.post("/:slug/issues/:issueId/comments", auth, async (req, res) => {
		try {
			const { slug, issueId } = req.params;
			const userId = req.user?.id;
			const { content, parent_id } = req.body || {};

			if(!userId) {
				return res.status(401).json({ message: "Unauthorized" });
			}

			const project = await getProjectBySlug(slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const [issues] = await db.query(
				"SELECT id, status FROM project_issues WHERE id = ? AND project_id = ? LIMIT 1",
				[issueId, project.id]
			);
			if(!issues.length) {
				return res.status(404).json({ message: "Issue not found" });
			}

			if(issues[0].status !== "open") {
				return res.status(403).json({ message: "Issue is closed" });
			}

			const trimmed = sanitizeMarkdownText(content || "");
			if(!trimmed || trimmed.length < 1) {
				return res.status(400).json({ message: "Comment is too short" });
			}

			if(trimmed.length > 8000) {
				return res.status(400).json({ message: "Comment is too long" });
			}

			const [lastComment] = await db.query(
				"SELECT created_at FROM project_issue_comments WHERE user_id = ? ORDER BY created_at DESC LIMIT 1",
				[userId]
			);

			const now = Date.now();
			if(lastComment.length && now - Number(lastComment[0].created_at || 0) < 15000) {
				return res.status(429).json({ message: "Rate limited" });
			}

			if(parent_id) {
				const [parent] = await db.query(
					"SELECT id FROM project_issue_comments WHERE id = ? AND issue_id = ? LIMIT 1",
					[parent_id, issueId]
				);

				if(!parent.length) {
					return res.status(400).json({ message: "Parent comment not found" });
				}
			}

			const normalized = normalizeComment(trimmed);
			const [recent] = await db.query(
				"SELECT content FROM project_issue_comments WHERE user_id = ? AND created_at > ? ORDER BY created_at DESC LIMIT 5",
				[userId, now - 60 * 60 * 1000]
			);
			if(recent.some((row) => normalizeComment(row.content || "") === normalized)) {
				return res.status(429).json({ message: "Duplicate content" });
			}

			const [result] = await db.query(
				"INSERT INTO project_issue_comments (issue_id, user_id, parent_id, content, status, created_at, updated_at) VALUES (?, ?, ?, ?, 'visible', ?, ?)",
				[issueId, userId, parent_id || null, trimmed, now, now]
			);

			const [users] = await db.query("SELECT id, username, slug, avatar, isVerified, isRole, active_profile_badge AS activeProfileBadge FROM users WHERE id = ? LIMIT 1", [userId]);
			const author = users[0];

			return res.status(201).json({
				id: result.insertId,
				parent_id: parent_id || null,
				content: trimmed,
				created_at: now,
				updated_at: now,
				status: "visible",
				author: {
					id: author.id,
					username: author.username,
					slug: author.slug,
					avatar: author.avatar,
					isVerified: author.isVerified,
					isRole: author.isRole,
					activeProfileBadge: author.activeProfileBadge,
				},
			});
		} catch (error) {
			logger.error("Error creating issue comment:", error);
			return res.status(500).json({ message: "Error creating issue comment", error: error.message });
		}
	});

	router.patch("/:slug/issues/:issueId/comments/:commentId", auth, async (req, res) => {
		try {
			const { slug, issueId, commentId } = req.params;
			const { action, content } = req.body || {};
			const userId = req.user?.id;

			if(!userId) {
				return res.status(401).json({ message: "Unauthorized" });
			}

			const project = await getProjectBySlug(slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const access = await getIssueAccess(project.id, userId);
			const canModerate = access.canManage || access.isModerator;

			const [comments] = await db.query(
				"SELECT id, user_id, status, content FROM project_issue_comments WHERE id = ? AND issue_id = ? LIMIT 1",
				[commentId, issueId]
			);

			if(!comments.length) {
				return res.status(404).json({ message: "Comment not found" });
			}

			const comment = comments[0];
			const now = Date.now();

			if(action === "edit") {
				const isAuthor = Number(comment.user_id) === Number(userId);
				if(!isAuthor && !canModerate) {
					return res.status(403).json({ message: "Forbidden" });
				}

				if(comment.status === "deleted") {
					return res.status(400).json({ message: "Comment is deleted" });
				}

				const trimmed = sanitizeMarkdownText(content || "");
				if(!trimmed || trimmed.length < 1) {
					return res.status(400).json({ message: "Comment is too short" });
				}

				if(trimmed.length > 8000) {
					return res.status(400).json({ message: "Comment is too long" });
				}

				if(trimmed === (comment.content || "")) {
					return res.status(400).json({ message: "No changes" });
				}

				await db.query(
					"UPDATE project_issue_comments SET content = ?, updated_at = ? WHERE id = ?",
					[trimmed, now, commentId]
				);

				return res.json({ success: true, content: trimmed, updated_at: now });
			}

			if(action === "delete") {
				if(!canModerate && Number(comment.user_id) !== Number(userId)) {
					return res.status(403).json({ message: "Forbidden" });
				}

				await db.query(
					"UPDATE project_issue_comments SET status = 'deleted', content = NULL, updated_at = ? WHERE id = ?",
					[now, commentId]
				);

				return res.json({ success: true });
			}

			if(action === "hide" && canModerate) {
				await db.query("UPDATE project_issue_comments SET status = 'hidden', updated_at = ? WHERE id = ?", [now, commentId]);
				return res.json({ success: true });
			}

			if(action === "show" && canModerate) {
				await db.query("UPDATE project_issue_comments SET status = 'visible', updated_at = ? WHERE id = ?", [now, commentId]);
				return res.json({ success: true });
			}

			return res.status(400).json({ message: "Invalid action" });
		} catch (error) {
			logger.error("Error moderating issue comment:", error);
			return res.status(500).json({ message: "Error moderating issue comment", error: error.message });
		}
	});
};

module.exports = { registerProjectIssuesRoutes };