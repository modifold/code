const { getVersionDependencyRows } = require("../../utils/versionDependencies");
const { logger } = require("../../packages/shared/logger");

const express = require("express");

const { db } = require("../../config/db");
const { parseVersionArray } = require("../../utils/projectDetails");
const { normalizeGameVersionBranches } = require("../../utils/gameVersionBranches");
const { getUserRole } = require("../../middleware/projectAccess");
const optionalAuth = require("../../middleware/optionalAuth");
const { ORG_PROJECT_PERMISSIONS, hasProjectPermission, resolveProjectAccess } = require("../../utils/organizations");
const { canAccessRestrictedProject, isPrivilegedUserRole } = require("../../utils/projectVisibility");

const router = express.Router();

router.get("/:versionId", optionalAuth, async (req, res) => {
	const { versionId } = req.params;

	try {
		const [versions] = await db.query(
			`SELECT
			v.id,
			v.project_id,
			v.version_number,
			v.downloads,
			v.changelog,
			v.release_channel,
			v.game_versions,
			v.loaders,
			v.file_url,
			v.file_size,
			v.created_at,
			v.moderation_status,
			v.moderation_reason,
			p.user_id,
			p.slug AS project_slug,
			p.status AS project_status,
			p.visibility AS project_visibility
			FROM project_versions v
			INNER JOIN projects p ON p.id = v.project_id
			WHERE BINARY v.id = BINARY ?
			LIMIT 1`,
			[versionId]
		);

		if(!versions.length) {
			return res.status(404).json({ message: "Version not found" });
		}

		const version = versions[0];
		const project = {
			id: version.project_id,
			user_id: version.user_id,
			slug: version.project_slug,
			status: version.project_status,
			visibility: version.project_visibility,
		};
		const userId = req.user?.id || null;
		const [access, userRole] = await Promise.all([
			userId ? resolveProjectAccess(db, project, userId) : null,
			getUserRole(userId),
		]);

		if(!canAccessRestrictedProject({ project, userId, userRole, access })) {
			return res.status(403).json({ message: "You do not have permission to view this project" });
		}

		const canViewModerationFields = Boolean(
			userId && (isPrivilegedUserRole(userRole) || access?.isOwner || hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.MANAGE_VERSIONS))
		);

		if(version.moderation_status !== "approved" && !canViewModerationFields) {
			return res.status(404).json({ message: "Version not found" });
		}

		const dependencyRows = await getVersionDependencyRows(db, [version.id]);
		const dependencies = dependencyRows.map(({ source_version_id, ...dependency }) => dependency);
		const response = {
			id: version.id,
			project_id: version.project_id,
			version_number: version.version_number,
			downloads: version.downloads,
			changelog: version.changelog,
			release_channel: version.release_channel,
			game_versions: normalizeGameVersionBranches(parseVersionArray(version.game_versions)),
			loaders: parseVersionArray(version.loaders),
			file_url: version.file_url,
			download_url: version.file_url || null,
			file_size: version.file_size,
			created_at: version.created_at,
			primary_file: version.file_url ? { url: version.file_url, size: version.file_size, primary: true } : null,
			files: version.file_url ? [{ url: version.file_url, size: version.file_size, primary: true }] : [],
			dependencies: dependencies.map((dependency) => ({
				...dependency,
				download_url: dependency.file_url || null,
				primary_file: dependency.file_url ? { url: dependency.file_url, size: dependency.file_size, primary: true } : null,
				files: dependency.file_url ? [{ url: dependency.file_url, size: dependency.file_size, primary: true }] : [],
			})),
		};

		if(canViewModerationFields) {
			response.moderation_status = version.moderation_status;
			response.moderation_reason = version.moderation_reason;
		}

		return res.json(response);
	} catch(error) {
		logger.error("Error fetching v2 version:", error);
		return res.status(500).json({ message: "Error fetching version", error: error.message });
	}
});

module.exports = router;