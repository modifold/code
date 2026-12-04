const { logger } = require("../../packages/shared/logger");
const { getProjectAccess } = require("../../middleware/projectAccess");
const { db } = require("../../config/db");
const auth = require("../../middleware/auth");
const { ORG_PERMISSIONS, PROJECT_COLLABORATOR_PERMISSION_KEYS, PROJECT_COLLABORATOR_PERMISSIONS, expandProjectPermissions, parsePermissions, hasProjectPermission } = require("../../utils/organizations");
const optionalAuth = require("../../middleware/optionalAuth");
const { getCacheJson, setCacheJson } = require("../../utils/cache");
const { getProjectCacheVersion, bumpProjectCacheVersion } = require("../../utils/projectCache");
const { canReadProject } = require("../../utils/projectVisibility");
const { getProjectBySlug, normalizeBoolean, normalizeProjectRole, normalizeProjectOwnerRole } = require("../../utils/projectDetails");
const { getTwoFactorRow, isTwoFactorEnabled, verifyTwoFactorCode } = require("../../utils/twoFactor");

const PROJECT_COLLABORATOR_PERMISSION_SET = new Set(PROJECT_COLLABORATOR_PERMISSIONS);
const DEFAULT_PROJECT_COLLABORATOR_PERMISSIONS = [
	PROJECT_COLLABORATOR_PERMISSION_KEYS.EDIT_GALLERY,
	PROJECT_COLLABORATOR_PERMISSION_KEYS.UPLOAD_VERSION,
];
const normalizeCollaboratorPermissions = (value, fallback = []) => {
	const source = Array.isArray(value) ? value : fallback;
	return [...new Set(expandProjectPermissions(source).filter((permission) => PROJECT_COLLABORATOR_PERMISSION_SET.has(permission)))];
};

const normalizeCollaboratorRole = (value) => normalizeProjectRole(value, "Member");

const getProjectCollaboratorManagementAccess = async (slug, userId) => {
	const [rows] = await db.query(
		`SELECT
			p.id, p.user_id, p.slug, p.status, p.title, p.icon_url, p.project_type,
			p.owner_role, p.show_owner_as_author,
			u.username AS owner_username, u.slug AS owner_slug, u.avatar AS owner_avatar,
			u.isVerified AS owner_isVerified, u.active_profile_badge AS owner_activeProfileBadge
		FROM projects p
		INNER JOIN users u ON u.id = p.user_id
		WHERE p.slug = ?
		LIMIT 1`,
		[slug]
	);
	const project = rows[0] || null;
	if(!project) {
		return null;
	}

	const access = await getProjectAccess({ project, userId });
	return {
		project,
		access,
		isOwner: Boolean(access?.isOwner),
		canManageInvites: hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.MANAGE_INVITES),
		canEditMembers: hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.EDIT_MEMBERS),
		canRemoveMembers: hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.REMOVE_MEMBERS),
	};
};

const getProjectOrganizationSettings = async ({ projectId, userId }) => {
	const [organizationRowsResult, organizationOptionRowsResult] = await Promise.all([
		db.query(
			`SELECT
			o.id,
			o.slug,
			o.name,
			o.summary,
			o.icon_url
			FROM organization_projects op
			INNER JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci
			WHERE op.project_id = ?
			LIMIT 1`,
			[projectId]
		),
		db.query(
			`SELECT
			o.id,
			o.slug,
			o.name,
			o.summary,
			o.icon_url,
			o.owner_user_id,
			om.organization_permissions
			FROM organization_members om
			INNER JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = om.organization_id COLLATE utf8mb4_unicode_ci
			WHERE om.user_id = ?
			AND om.status = 'accepted'
			ORDER BY o.updated_at DESC`,
			[userId]
		),
	]);
	const organizationRows = organizationRowsResult[0];
	const organizationOptionRows = organizationOptionRowsResult[0];
	const organizationOptions = organizationOptionRows.filter((row) => {
		if(Number(row.owner_user_id) === Number(userId)) {
			return true;
		}

		const permissions = new Set(parsePermissions(row.organization_permissions));
		return permissions.has(ORG_PERMISSIONS.ADD_PROJECT);
	}).map((row) => ({
		id: row.id,
		slug: row.slug,
		name: row.name,
		summary: row.summary || "",
		icon_url: row.icon_url || "https://modifold.com/images/no-project-icon.svg",
	}));
	const currentOrganization = organizationRows[0] ? {
		id: organizationRows[0].id,
		slug: organizationRows[0].slug,
		name: organizationRows[0].name,
		summary: organizationRows[0].summary || "",
		icon_url: organizationRows[0].icon_url || "https://modifold.com/images/no-project-icon.svg",
	} : null;

	if(currentOrganization && !organizationOptions.some((item) => item.slug === currentOrganization.slug)) {
		organizationOptions.unshift(currentOrganization);
	}

	return {
		organization: currentOrganization,
		organizationOptions,
	};
};

const findCollaboratorUser = async ({ userId, slug, username }) => {
	if(userId) {
		const [rows] = await db.query(
			"SELECT id, username, slug, avatar, isVerified, active_profile_badge AS activeProfileBadge FROM users WHERE id = ? LIMIT 1",
			[userId]
		);
		return rows[0] || null;
	}

	const identifier = String(slug || username || "").trim();
	if(!identifier) {
		return null;
	}

	const [rows] = await db.query(
		"SELECT id, username, slug, avatar, isVerified, active_profile_badge AS activeProfileBadge FROM users WHERE slug = ? OR username = ? LIMIT 1",
		[identifier, identifier]
	);
	return rows[0] || null;
};

const inviteProjectCollaborator = async (req, res) => {
	const { slug } = req.params;

	try {
		const management = await getProjectCollaboratorManagementAccess(slug, req.user.id);
		if(!management?.canManageInvites) {
			return res.status(403).json({ message: "You do not have permission to manage project invitations" });
		}
		const { project, access, isOwner } = management;

		const invitedUser = await findCollaboratorUser({
			userId: req.body?.user_id,
			slug: req.body?.slug,
			username: req.body?.username,
		});
		if(!invitedUser) {
			return res.status(404).json({ message: "User not found" });
		}

		if(Number(invitedUser.id) === Number(project.user_id)) {
			return res.status(400).json({ message: "The project owner is already a member" });
		}

		const [existingRows] = await db.query(
			"SELECT id, status FROM project_members WHERE project_id = ? AND user_id = ? LIMIT 1",
			[project.id, invitedUser.id]
		);
		if(existingRows[0]?.status === "accepted" || existingRows[0]?.status === "accept") {
			return res.status(409).json({ message: "User is already a project collaborator" });
		}
		if(existingRows[0]?.status === "pending") {
			return res.status(409).json({ message: "An invitation is already pending for this user" });
		}

		const requestedPermissions = normalizeCollaboratorPermissions(req.body?.permissions, DEFAULT_PROJECT_COLLABORATOR_PERMISSIONS);
		const permissions = isOwner ? requestedPermissions : requestedPermissions.filter((permission) => hasProjectPermission(access, permission));
		const role = normalizeCollaboratorRole(req.body?.role);
		const showAsAuthor = normalizeBoolean(req.body?.show_as_author) ? 1 : 0;
		const now = Math.floor(Date.now() / 1000);
		const connection = await db.getConnection();

		try {
			await connection.beginTransaction();
			await connection.query(
				`INSERT INTO project_members
				(project_id, user_id, role, status, show_as_author, permissions, invited_by_user_id, created_at, updated_at)
				VALUES (?, ?, ?, 'pending', ?, ?, ?, ?, ?)
				ON DUPLICATE KEY UPDATE
				role = VALUES(role), status = 'pending', show_as_author = VALUES(show_as_author), permissions = VALUES(permissions),
				invited_by_user_id = VALUES(invited_by_user_id), created_at = VALUES(created_at), updated_at = VALUES(updated_at)`,
				[project.id, invitedUser.id, role, showAsAuthor, JSON.stringify(permissions), req.user.id, now, now]
			);
			await connection.query(
				`INSERT INTO notification_events
				(recipient_user_id, actor_user_id, event_type, object_type, object_id, created_at, read_at)
				VALUES (?, ?, 'project_collaboration_invite', 'project', ?, ?, NULL)
				ON DUPLICATE KEY UPDATE actor_user_id = VALUES(actor_user_id), created_at = VALUES(created_at), read_at = NULL`,
				[invitedUser.id, req.user.id, project.id, now]
			);
			await connection.commit();
		} catch (error) {
			await connection.rollback();
			throw error;
		} finally {
			connection.release();
		}

		const [[invitation]] = await db.query(
			"SELECT id, status, created_at, updated_at FROM project_members WHERE project_id = ? AND user_id = ? LIMIT 1",
			[project.id, invitedUser.id]
		);

		return res.status(201).json({
			success: true,
			collaborator: {
				...invitedUser,
				user_id: invitedUser.id,
				invitation_id: invitation.id,
				role,
				status: invitation.status,
				show_as_author: Boolean(showAsAuthor),
				permissions,
				created_at: Number(invitation.created_at || now),
				updated_at: Number(invitation.updated_at || now),
			},
		});
	} catch (error) {
		logger.error("Error inviting project collaborator:", error);
		return res.status(500).json({ message: "Error inviting project collaborator", error: error.message });
	}
};

const updateProjectCollaborator = async (req, res) => {
	try {
		const management = await getProjectCollaboratorManagementAccess(req.params.slug, req.user.id);
		if(!management?.canEditMembers) {
			return res.status(403).json({ message: "You do not have permission to edit project collaborators" });
		}
		const { project, access, isOwner } = management;

		if(Number(req.params.userId) === Number(project.user_id)) {
			return res.status(400).json({ message: "Project owner permissions cannot be changed" });
		}
		if(!isOwner && Number(req.params.userId) === Number(req.user.id)) {
			return res.status(400).json({ message: "You cannot change your own collaborator permissions" });
		}

		const [[collaborator]] = await db.query(
			`SELECT role, show_as_author, permissions
			FROM project_members
			WHERE project_id = ? AND user_id = ? AND status IN ('pending', 'accept', 'accepted')
			LIMIT 1`,
			[project.id, req.params.userId]
		);
		if(!collaborator) {
			return res.status(404).json({ message: "Collaborator not found" });
		}

		const hasPermissions = Object.prototype.hasOwnProperty.call(req.body || {}, "permissions");
		const hasRole = Object.prototype.hasOwnProperty.call(req.body || {}, "role");
		const hasShowAsAuthor = Object.prototype.hasOwnProperty.call(req.body || {}, "show_as_author");
		const currentPermissions = normalizeCollaboratorPermissions(parsePermissions(collaborator.permissions));
		const requestedPermissions = hasPermissions
			? normalizeCollaboratorPermissions(req.body.permissions)
			: currentPermissions;
		const permissions = isOwner ? requestedPermissions : PROJECT_COLLABORATOR_PERMISSIONS.filter((permission) => (
			hasProjectPermission(access, permission)
				? requestedPermissions.includes(permission)
				: currentPermissions.includes(permission)
		));
		const role = hasRole ? normalizeCollaboratorRole(req.body.role) : normalizeCollaboratorRole(collaborator.role);
		const showAsAuthor = hasShowAsAuthor ? normalizeBoolean(req.body.show_as_author) : Boolean(collaborator.show_as_author);
		const [result] = await db.query(
			`UPDATE project_members
			SET role = ?, show_as_author = ?, permissions = ?, updated_at = ?
			WHERE project_id = ? AND user_id = ? AND status IN ('pending', 'accept', 'accepted')`,
			[role, showAsAuthor ? 1 : 0, JSON.stringify(permissions), Math.floor(Date.now() / 1000), project.id, req.params.userId]
		);
		if(!result.affectedRows) {
			return res.status(404).json({ message: "Collaborator not found" });
		}

		await bumpProjectCacheVersion(project.slug);
		return res.json({ success: true, role, show_as_author: showAsAuthor, permissions });
	} catch (error) {
		logger.error("Error updating project collaborator:", error);
		return res.status(500).json({ message: "Error updating project collaborator", error: error.message });
	}
};

const updateProjectOwnerAttribution = async (req, res) => {
	try {
		const management = await getProjectCollaboratorManagementAccess(req.params.slug, req.user.id);
		if(!management) {
			return res.status(404).json({ message: "Project not found" });
		}
		if(!management.isOwner) {
			return res.status(403).json({ message: "Only the project owner can edit owner attribution" });
		}

		const hasRole = Object.prototype.hasOwnProperty.call(req.body || {}, "role");
		const hasShowAsAuthor = Object.prototype.hasOwnProperty.call(req.body || {}, "show_as_author");
		const role = hasRole ? normalizeProjectOwnerRole(req.body.role) : normalizeProjectOwnerRole(management.project.owner_role);
		const showAsAuthor = hasShowAsAuthor ? normalizeBoolean(req.body.show_as_author) : Boolean(management.project.show_owner_as_author);
		await db.query(
			`UPDATE projects
			SET owner_role = ?, show_owner_as_author = ?, updated_at = NOW()
			WHERE id = ? AND user_id = ?`,
			[role, showAsAuthor ? 1 : 0, management.project.id, req.user.id]
		);

		await bumpProjectCacheVersion(management.project.slug);
		return res.json({ success: true, role, show_as_author: showAsAuthor });
	} catch (error) {
		logger.error("Error updating project owner attribution:", error);
		return res.status(500).json({ message: "Error updating project owner attribution", error: error.message });
	}
};

const transferProjectOwnership = async (req, res) => {
	const targetUserId = Number(req.body?.new_owner_user_id);
	const confirmation = String(req.body?.confirmation || "").trim();
	const twoFactorCode = String(req.body?.two_factor_code || "").replace(/\s+/g, "");

	if(!Number.isInteger(targetUserId) || targetUserId <= 0) {
		return res.status(400).json({ code: "INVALID_TARGET", message: "A valid new owner is required" });
	}
	if(req.user.viaApiToken) {
		return res.status(403).json({ code: "INTERACTIVE_AUTH_REQUIRED", message: "Ownership transfer requires an interactive session" });
	}

	const connection = await db.getConnection();
	try {
		await connection.beginTransaction();
		const [[project]] = await connection.query(
			`SELECT
				p.id, p.user_id, p.slug, p.title, p.project_type, p.icon_url,
				p.show_owner_as_author,
				u.username AS owner_username, u.slug AS owner_slug, u.avatar AS owner_avatar,
				u.isVerified AS owner_isVerified, u.active_profile_badge AS owner_activeProfileBadge
			FROM projects p
			INNER JOIN users u ON u.id = p.user_id
			WHERE p.slug = ?
			LIMIT 1 FOR UPDATE`,
			[req.params.slug]
		);
		if(!project) {
			await connection.rollback();
			return res.status(404).json({ code: "PROJECT_NOT_FOUND", message: "Project not found" });
		}
		if(Number(project.user_id) !== Number(req.user.id)) {
			await connection.rollback();
			return res.status(403).json({ code: "OWNER_ONLY", message: "Only the project owner can transfer ownership" });
		}
		if(targetUserId === Number(project.user_id)) {
			await connection.rollback();
			return res.status(400).json({ code: "INVALID_TARGET", message: "The current owner cannot be selected" });
		}

		const [[target]] = await connection.query(
			`SELECT
				pm.id AS member_id, pm.user_id, pm.status,
				u.username, u.slug, u.avatar, u.isVerified, u.active_profile_badge AS activeProfileBadge
			FROM project_members pm
			INNER JOIN users u ON u.id = pm.user_id
			WHERE pm.project_id = ? AND pm.user_id = ?
			LIMIT 1 FOR UPDATE`,
			[project.id, targetUserId]
		);
		if(!target || !["accept", "accepted"].includes(target.status)) {
			await connection.rollback();
			return res.status(400).json({ code: "TARGET_NOT_ACCEPTED", message: "The new owner must be an accepted project collaborator" });
		}

		const targetHandle = String(target.slug || target.username || "");
		if(!targetHandle || confirmation !== targetHandle) {
			await connection.rollback();
			return res.status(400).json({ code: "CONFIRMATION_MISMATCH", message: "Confirmation does not match the new owner" });
		}

		const twoFactorRow = await getTwoFactorRow(req.user.id, connection);
		const twoFactorEnabled = isTwoFactorEnabled(twoFactorRow);
		if(twoFactorEnabled && !twoFactorCode) {
			await connection.rollback();
			return res.status(400).json({ code: "TWO_FACTOR_REQUIRED", message: "Two-factor authentication code is required" });
		}
		if(twoFactorEnabled && !verifyTwoFactorCode(twoFactorRow, twoFactorCode)) {
			await connection.rollback();
			return res.status(400).json({ code: "INVALID_TWO_FACTOR_CODE", message: "Invalid two-factor authentication code" });
		}

		const now = Math.floor(Date.now() / 1000);
		await connection.query(
			"DELETE FROM project_members WHERE project_id = ? AND user_id = ?",
			[project.id, target.user_id]
		);
		const [projectUpdate] = await connection.query(
			`UPDATE projects
			SET user_id = ?, owner_role = 'Owner', show_owner_as_author = 1, updated_at = NOW()
			WHERE id = ? AND user_id = ?`,
			[target.user_id, project.id, project.user_id]
		);
		if(!projectUpdate.affectedRows) {
			await connection.rollback();
			return res.status(409).json({ code: "OWNERSHIP_CHANGED", message: "Project ownership changed before the transfer completed" });
		}
		await connection.query(
			`INSERT INTO project_members
			(project_id, user_id, role, status, show_as_author, permissions, invited_by_user_id, created_at, updated_at)
			VALUES (?, ?, 'Maintainer', 'accepted', ?, ?, NULL, ?, ?)
			ON DUPLICATE KEY UPDATE
			role = 'Maintainer', status = 'accepted', show_as_author = VALUES(show_as_author),
			permissions = VALUES(permissions), invited_by_user_id = NULL, updated_at = VALUES(updated_at)`,
			[
				project.id,
				project.user_id,
				normalizeBoolean(project.show_owner_as_author) ? 1 : 0,
				JSON.stringify(PROJECT_COLLABORATOR_PERMISSIONS),
				now,
				now,
			]
		);
		await connection.query(
			`DELETE FROM notification_events
			WHERE recipient_user_id = ? AND event_type = 'project_collaboration_invite'
			AND object_type = 'project' AND object_id = ?`,
			[target.user_id, project.id]
		);
		if(twoFactorEnabled) {
			await connection.query(
				"UPDATE user_two_factor SET last_used_at = ? WHERE user_id = ?",
				[Date.now(), req.user.id]
			);
		}
		await connection.commit();

		try {
			await bumpProjectCacheVersion(project.slug);
		} catch (cacheError) {
			logger.warn("Failed to invalidate project cache after ownership transfer:", cacheError.message);
		}
		return res.json({
			success: true,
			project: {
				id: project.id,
				slug: project.slug,
				title: project.title,
				project_type: project.project_type,
				user_id: target.user_id,
			},
			owner: {
				user_id: target.user_id,
				username: target.username,
				slug: target.slug,
				avatar: target.avatar,
				isVerified: Number(target.isVerified || 0),
				activeProfileBadge: target.activeProfileBadge,
				role: "Owner",
				show_as_author: true,
				status: "owner",
			},
			former_owner: {
				user_id: project.user_id,
				username: project.owner_username,
				slug: project.owner_slug,
				avatar: project.owner_avatar,
				isVerified: Number(project.owner_isVerified || 0),
				activeProfileBadge: project.owner_activeProfileBadge,
				role: "Maintainer",
				status: "accepted",
				show_as_author: Boolean(project.show_owner_as_author),
				permissions: [...PROJECT_COLLABORATOR_PERMISSIONS],
				created_at: now,
				updated_at: now,
			},
		});
	} catch (error) {
		await connection.rollback();
		logger.error("Error transferring project ownership:", error);
		return res.status(500).json({ code: "OWNERSHIP_TRANSFER_FAILED", message: "Error transferring project ownership" });
	} finally {
		connection.release();
	}
};

const removeProjectCollaborator = async (req, res) => {
	try {
		const management = await getProjectCollaboratorManagementAccess(req.params.slug, req.user.id);
		if(!management) {
			return res.status(404).json({ message: "Project not found" });
		}
		const { project, isOwner, canManageInvites, canRemoveMembers } = management;

		const isSelf = Number(req.params.userId) === Number(req.user.id);
		if(Number(req.params.userId) === Number(project.user_id)) {
			return res.status(400).json({ message: "Project owner cannot be removed" });
		}

		const [[targetMember]] = await db.query(
			"SELECT status FROM project_members WHERE project_id = ? AND user_id = ? LIMIT 1",
			[project.id, req.params.userId]
		);
		if(!targetMember) {
			return res.status(404).json({ message: "Collaborator not found" });
		}
		const canRemoveTarget = isOwner
			|| isSelf
			|| (targetMember.status === "pending" ? canManageInvites : canRemoveMembers);
		if(!canRemoveTarget) {
			return res.status(403).json({ message: "You do not have permission to remove this collaborator" });
		}

		const connection = await db.getConnection();
		try {
			await connection.beginTransaction();
			const [result] = await connection.query(
				"DELETE FROM project_members WHERE project_id = ? AND user_id = ?",
				[project.id, req.params.userId]
			);
			if(!result.affectedRows) {
				await connection.rollback();
				return res.status(404).json({ message: "Collaborator not found" });
			}
			await connection.query(
				`DELETE FROM notification_events
				WHERE recipient_user_id = ? AND event_type = 'project_collaboration_invite'
				AND object_type = 'project' AND object_id = ?`,
				[req.params.userId, project.id]
			);
			await connection.commit();
		} catch (error) {
			await connection.rollback();
			throw error;
		} finally {
			connection.release();
		}

		await bumpProjectCacheVersion(project.slug);
		return res.json({ success: true });
	} catch (error) {
		logger.error("Error removing project collaborator:", error);
		return res.status(500).json({ message: "Error removing project collaborator", error: error.message });
	}
};

const registerProjectCollaboratorsRoutes = (router) => {
	router.get("/:slug/collaborators", auth, async (req, res) => {
		try {
			const management = await getProjectCollaboratorManagementAccess(req.params.slug, req.user.id);
			if(!management || (!management.isOwner && !management.canManageInvites && !management.canEditMembers && !management.canRemoveMembers)) {
				return res.status(403).json({ message: "You do not have permission to manage project collaborators" });
			}
			const { project, access, isOwner, canManageInvites, canEditMembers, canRemoveMembers } = management;

			const [collaboratorRowsResult, organizationSettings, twoFactorRow] = await Promise.all([
					db.query(
					`SELECT
					pm.id AS invitation_id, pm.user_id, pm.role, pm.status, pm.show_as_author, pm.permissions, pm.created_at, pm.updated_at,
					u.username, u.slug, u.avatar, u.isVerified, u.active_profile_badge AS activeProfileBadge
					FROM project_members pm
					INNER JOIN users u ON u.id = pm.user_id
					WHERE pm.project_id = ? AND pm.user_id <> ? AND pm.status IN ('pending', 'accept', 'accepted')
					ORDER BY CASE WHEN pm.status = 'pending' THEN 0 ELSE 1 END, pm.created_at DESC`,
					[project.id, project.user_id]
				),
				isOwner ? getProjectOrganizationSettings({ projectId: project.id, userId: req.user.id }) : Promise.resolve({ organization: null, organizationOptions: [] }),
				isOwner ? getTwoFactorRow(req.user.id) : Promise.resolve(null),
			]);
			const rows = collaboratorRowsResult[0];

			return res.json({
				project: {
					id: project.id,
					user_id: project.user_id,
					slug: project.slug,
					title: project.title,
					icon_url: project.icon_url,
					project_type: project.project_type,
					current_user_id: req.user.id,
					organization: organizationSettings.organization,
					permissions: {
						is_owner: isOwner,
						can_manage_invites: canManageInvites,
						can_edit_members: canEditMembers,
						can_remove_members: canRemoveMembers,
					},
				},
				owner: {
					user_id: project.user_id,
					username: project.owner_username,
					slug: project.owner_slug,
					avatar: project.owner_avatar,
					isVerified: Number(project.owner_isVerified || 0),
					activeProfileBadge: project.owner_activeProfileBadge,
					role: normalizeProjectOwnerRole(project.owner_role),
					show_as_author: Boolean(project.show_owner_as_author),
					status: "owner",
				},
				organization_options: organizationSettings.organizationOptions,
				security: {
					two_factor_enabled: isOwner && isTwoFactorEnabled(twoFactorRow),
				},
				available_permissions: isOwner ? PROJECT_COLLABORATOR_PERMISSIONS : PROJECT_COLLABORATOR_PERMISSIONS.filter((permission) => hasProjectPermission(access, permission)),
				default_permissions: DEFAULT_PROJECT_COLLABORATOR_PERMISSIONS,
				collaborators: rows.map((member) => ({
					...member,
					status: member.status === "accept" ? "accepted" : member.status,
					show_as_author: Boolean(member.show_as_author),
					permissions: normalizeCollaboratorPermissions(parsePermissions(member.permissions)),
					isVerified: Number(member.isVerified || 0),
					created_at: Number(member.created_at || 0),
					updated_at: Number(member.updated_at || 0),
				})),
			});
		} catch (error) {
			logger.error("Error fetching project collaborators:", error);
			return res.status(500).json({ message: "Error fetching project collaborators", error: error.message });
		}
	});

	router.post("/:slug/collaborators/invitations", auth, inviteProjectCollaborator);
	router.post("/:slug/members", auth, inviteProjectCollaborator);
	router.patch("/:slug/owner-attribution", auth, updateProjectOwnerAttribution);
	router.post("/:slug/transfer-ownership", auth, transferProjectOwnership);
	router.patch("/:slug/collaborators/:userId", auth, updateProjectCollaborator);
	router.put("/:slug/members/:userId", auth, updateProjectCollaborator);
	router.delete("/:slug/collaborators/:userId", auth, removeProjectCollaborator);
	router.delete("/:slug/members/:userId", auth, removeProjectCollaborator);

	router.post("/collaborator-invitations/:inviteId/:action", auth, async (req, res) => {
		const action = String(req.params.action || "").toLowerCase();
		if(action !== "accept" && action !== "decline") {
			return res.status(400).json({ message: "Unsupported invitation action" });
		}

		const connection = await db.getConnection();
		try {
			await connection.beginTransaction();
			const [[invitation]] = await connection.query(
				`SELECT pm.id, pm.project_id, pm.user_id, pm.status, p.slug, p.title, p.project_type
				FROM project_members pm
				INNER JOIN projects p ON p.id = pm.project_id
				WHERE pm.id = ? AND pm.user_id = ?
				LIMIT 1 FOR UPDATE`,
				[req.params.inviteId, req.user.id]
			);
			if(!invitation || invitation.status !== "pending") {
				await connection.rollback();
				return res.status(404).json({ message: "Pending invitation not found" });
			}

			const nextStatus = action === "accept" ? "accepted" : "declined";
			await connection.query(
				"UPDATE project_members SET status = ?, updated_at = ? WHERE id = ?",
				[nextStatus, Math.floor(Date.now() / 1000), invitation.id]
			);
			await connection.query(
				`DELETE FROM notification_events
				WHERE recipient_user_id = ? AND event_type = 'project_collaboration_invite'
				AND object_type = 'project' AND object_id = ?`,
				[req.user.id, invitation.project_id]
			);
			await connection.commit();
			await bumpProjectCacheVersion(invitation.slug);

			return res.json({
				success: true,
				action,
				project: {
					id: invitation.project_id,
					slug: invitation.slug,
					title: invitation.title,
					project_type: invitation.project_type,
				},
			});
		} catch (error) {
			await connection.rollback();
			logger.error("Error responding to project collaboration invitation:", error);
			return res.status(500).json({ message: "Error responding to project collaboration invitation", error: error.message });
		} finally {
			connection.release();
		}
	});

	router.get('/:slug/members', optionalAuth, async (req, res) => {
		const { slug } = req.params;

		try {
			const project = await getProjectBySlug(slug);
			if(!(await canReadProject(db, project, req.user?.id))) {
				return res.status(404).json({ message: "Project not found" });
			}

			const cacheVersion = await getProjectCacheVersion(slug);
			const cacheKey = `modifold_project_members_${slug}_${cacheVersion}`;
			const cachedMembers = await getCacheJson(cacheKey);
			if(cachedMembers) {
				return res.json(cachedMembers);
			}

			const [members] = await db.query(
				`SELECT pm.user_id, pm.role, 'accepted' AS status, u.username, u.slug, u.avatar, u.isVerified, u.active_profile_badge AS activeProfileBadge
				FROM project_members pm
				LEFT JOIN users u ON pm.user_id = u.id
				WHERE pm.project_id = ? AND pm.user_id <> ? AND pm.show_as_author = 1 AND pm.status IN ('accept', 'accepted')`,
				[project.id, project.user_id]
			);

			await setCacheJson(cacheKey, members, 30);
			return res.json(members);
		} catch (error) {
			logger.error("Error fetching project members:", error);
			return res.status(500).json({ message: 'Error fetching members' });
		}
	});
};

module.exports = { registerProjectCollaboratorsRoutes, getProjectOrganizationSettings };