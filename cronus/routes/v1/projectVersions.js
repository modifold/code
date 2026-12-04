const { randomBytes } = require("node:crypto");

const { db } = require("../../config/db");
const { logger } = require("../../packages/shared/logger");
const auth = require("../../middleware/auth");
const optionalAuth = require("../../middleware/optionalAuth");
const { getUserRole, requireProjectPermission } = require("../../middleware/projectAccess");
const { parseArchiveUpload, removeVersionArchive } = require("../../middleware/versionUpload");
const { getRequestIpAddress } = require("../../utils/clientIp");
const { countProjectVersionDownload, prepareProjectVersionDownloadRedirect } = require("../../utils/downloadAccounting");
const { normalizeGameVersionBranches } = require("../../utils/gameVersionBranches");
const { ORG_PROJECT_PERMISSIONS, PROJECT_COLLABORATOR_PERMISSION_KEYS, hasProjectPermission, resolveProjectAccess } = require("../../utils/organizations");
const {
	getProjectBySlug, getPrivateVersionKeys, parseVersionArray, getVersionFileFields, getVersionWithPrivateFileAccess, sanitizeVersionForPublicResponse,
} = require("../../utils/projectDetails");
const { createProjectVersion, updateProjectVersion, deleteProjectVersion } = require("../../utils/projectVersionMutations");
const { canAccessRestrictedProject, canViewPrivateProjectVersions } = require("../../utils/projectVisibility");
const { buildBooleanFullTextSearch, parsePagination } = require("../../utils/queryPagination");
const { sanitizeMarkdownText } = require("../../utils/sanitize");
const { getVersionDependencies } = require("../../utils/versionDependencies");

const generateVersionId = () => randomBytes(4).toString("base64url");

const summarizeVersionLogValue = (value) => {
	if(Array.isArray(value)) {
		return value.slice(0, 20).map((item) => String(item || "").slice(0, 200));
	}

	if(typeof value === "string") {
		return value.slice(0, 500);
	}

	return value == null ? null : String(value).slice(0, 500);
};

const summarizeVersionResponse = (value) => {
	if(!value || typeof value !== "object") {
		return null;
	}

	const response = {};
	for(const key of ["success", "message", "versionId", "moderation_status"]) {
		if(value[key] !== undefined) {
			response[key] = summarizeVersionLogValue(value[key]);
		}
	}

	return Object.keys(response).length ? response : null;
};

const logVersionRequest = (req, res, next) => {
	const startedAt = Date.now();
	let responseBody = null;
	const originalJson = res.json.bind(res);

	res.json = (body) => {
		responseBody = summarizeVersionResponse(body);
		return originalJson(body);
	};

	res.once("finish", () => {
		const status = res.statusCode;
		const logMethod = status >= 400 ? logger.error : logger.info;

		logMethod({
			event: "version_request",
			method: req.method,
			path: String(req.originalUrl || "").split("?")[0],
			projectIdentifier: req.projectIdentifier?.requested || req.params?.slug || null,
			statusCode: status,
			durationMs: Date.now() - startedAt,
			userId: req.user?.id || null,
			viaApiToken: req.user?.viaApiToken === true,
			versionNumber: summarizeVersionLogValue(req.body?.version_number),
			gameVersions: summarizeVersionLogValue(req.body?.game_versions),
			loaders: summarizeVersionLogValue(req.body?.loaders),
			hasFile: Boolean(req.file),
			fileSize: req.file?.size || null,
			response: responseBody,
		}, "Version request completed");
	});

	next();
};

const getUploadProject = async (req, res, replacementId) => {
	const project = await getProjectBySlug(req.params.slug);
	if(!project) {
		res.status(404).json({ message: "Project not found" });
		return null;
	}

	const permission = replacementId ? PROJECT_COLLABORATOR_PERMISSION_KEYS.EDIT_VERSION : PROJECT_COLLABORATOR_PERMISSION_KEYS.UPLOAD_VERSION;
	if(!(await requireProjectPermission(res, { project, userId: req.user.id, permission }))) {
		return null;
	}

	if(replacementId) {
		const [[version]] = await db.query("SELECT id FROM project_versions WHERE id = ? AND project_id = ?", [replacementId, project.id]);
		if(!version) {
			res.status(404).json({ message: "Version not found" });
			return null;
		}
	}
	return project;
};

const uploadVersionFile = async (req, res, next) => {
	const replacementId = req.params.versionId;
	try {
		const project = await getUploadProject(req, res, replacementId);
		if(!project) {
			return;
		}

		req.versionUpload = { project, versionId: replacementId || generateVersionId() };
	} catch(error) {
		return next(error);
	}

	return parseArchiveUpload(req, res, (error) => {
		if(res.destroyed) {
			void removeVersionArchive(req.file?.objectKey);
			return;
		}
		if(!error) {
			return next();
		}

		const isFileTooLarge = error?.code === "LIMIT_FILE_SIZE";
		const status = isFileTooLarge ? 413 : error.statusCode || 400;
		const message = isFileTooLarge ? "File is too large" : error.message || "Invalid file upload";

		logger.error({
			event: "version_upload_middleware_error",
			method: req.method,
			path: String(req.originalUrl || "").split("?")[0],
			projectIdentifier: req.projectIdentifier?.requested || req.params?.slug || null,
			statusCode: status,
			code: error.code || null,
			message,
		}, "Version upload rejected");

		return res.status(status).json({ message });
	});
};

const handleVersionSave = (save, message) => async (req, res) => {
	const { versionId, project: { id: projectId } } = req.versionUpload;
	try {
		const result = await save({ projectId, versionId, userId: req.user.id, file: req.file, fields: req.body || {} });
		return res.json(result);
	} catch(error) {
		logger.error(message, error);
		if(error.statusCode >= 400 && error.statusCode < 500) {
			return res.status(error.statusCode).json({ message: error.message });
		}
		return res.status(500).json({ message, error: error.message });
	}
};

const handleVersionCreation = handleVersionSave(createProjectVersion, "Error creating version");
const handleVersionUpdate = handleVersionSave(updateProjectVersion, "Error updating version");

const registerProjectVersionRoutes = (router) => {
	router.get("/dependency-options", async (req, res) => {
		try {
			const search = String(req.query.search || "").trim().slice(0, 120);
			const projectId = String(req.query.id || "").trim().slice(0, 120);
			const { limit } = parsePagination({ limit: req.query.limit }, { defaultLimit: 8, maxLimit: 12 });

			if(!search && !projectId) {
				return res.json({ projects: [] });
			}

			const whereClause = ["p.status = 'approved'", "p.is_archived = 0", "p.visibility = 'public'"];
			const params = [];

			if(projectId) {
				whereClause.push("p.id = ?");
				params.push(projectId);
			} else {
				const prefixSearch = `${search.replace(/[\\%_]/g, "\\$&")}%`;
				const fullTextSearch = buildBooleanFullTextSearch(search);
				whereClause.push(fullTextSearch
					? "(p.id = ? OR p.slug LIKE ? OR MATCH(p.title, p.summary) AGAINST (? IN BOOLEAN MODE))"
					: "(p.id = ? OR p.slug LIKE ? OR p.title LIKE ?)");
				params.push(search, prefixSearch, fullTextSearch || prefixSearch);
			}

			const [projects] = await db.query(
				`SELECT p.id, p.slug, p.title, p.icon_url, p.project_type
				FROM projects p
				WHERE ${whereClause.join(" AND ")}
				ORDER BY CASE WHEN p.id = ? THEN 0 WHEN p.slug = ? THEN 1 WHEN p.title = ? THEN 2 ELSE 3 END, p.downloads DESC, p.title ASC
				LIMIT ?`,
				[...params, search || projectId, search || projectId, search || projectId, limit]
			);

			res.json({
				projects: projects.map((project) => ({
					id: project.id,
					slug: project.slug,
					title: project.title,
					icon_url: project.icon_url || "https://modifold.com/images/no-project-icon.svg",
					project_type: project.project_type,
				})),
			});
		} catch(error) {
			if(!error.statusCode) {
				logger.error("Error fetching dependency project options:", error);
			}

			res.status(error.statusCode || 500).json({ message: error.statusCode ? error.message : "Error fetching dependency project options" });
		}
	});

	router.post("/:slug/versions", logVersionRequest, auth, uploadVersionFile, handleVersionCreation);

	router.put("/:slug/versions/:versionId", logVersionRequest, auth, uploadVersionFile, handleVersionUpdate);

	router.delete("/:slug/versions/:versionId", auth, async (req, res) => {
		const { slug, versionId } = req.params;

		try {
			const project = await getProjectBySlug(slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const access = await requireProjectPermission(res, {
				project,
				userId: req.user.id,
				permission: PROJECT_COLLABORATOR_PERMISSION_KEYS.DELETE_VERSION,
			});

			if(!access) {
				return;
			}

			await deleteProjectVersion({ projectId: project.id, versionId, userId: req.user.id });

			res.json({ success: true, message: "Version deleted successfully" });
		} catch (error) {
			if(error.statusCode) {
				return res.status(error.statusCode).json({ message: error.message });
			}
			logger.error("Error deleting version:", error);
			res.status(500).json({ message: "Error deleting version", error: error.message });
		}
	});

	router.patch("/:slug/versions/:versionId/changelog", auth, async (req, res) => {
		const { slug, versionId } = req.params;
		if(typeof req.body?.changelog !== "string") {
			return res.status(400).json({ message: "Changelog must be a string" });
		}

		try {
			const project = await getProjectBySlug(slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const access = await requireProjectPermission(res, {
				project,
				userId: req.user.id,
				permission: PROJECT_COLLABORATOR_PERMISSION_KEYS.EDIT_VERSION,
			});

			if(!access) {
				return;
			}

			const [versions] = await db.query("SELECT id FROM project_versions WHERE id = ? AND project_id = ?", [versionId, project.id]);
			if(!versions.length) {
				return res.status(404).json({ message: "Version not found" });
			}

			const changelog = sanitizeMarkdownText(req.body.changelog);
			await db.query("UPDATE project_versions SET changelog = ? WHERE id = ? AND project_id = ?", [changelog || null, versionId, project.id]);
			return res.json({ changelog });
		} catch(error) {
			logger.error("Error updating version changelog:", error);
			return res.status(500).json({ message: "Error updating version changelog" });
		}
	});

	router.post('/:slug/versions/:versionId/download', optionalAuth, async (req, res) => {
		const { slug, versionId } = req.params;

		try {
			const result = await countProjectVersionDownload(req, { slug, versionId });
			return res.status(result.status).json(result.body);
		} catch (error) {
			logger.error('Error counting download:', error);
			return res.status(500).json({ message: 'Error counting download', error: error.message });
		}
	});

	router.get('/:slug/versions/:versionId/download', optionalAuth, async (req, res) => {
		const { slug, versionId } = req.params;
		logger.info({
			event: "project_version_download",
			ipAddress: getRequestIpAddress(req),
			slug,
			versionId,
		}, "Project version download requested");

		try {
			const result = await prepareProjectVersionDownloadRedirect(req, { slug, versionId });
			if(!result.downloadUrl) {
				return res.status(result.status).json(result.body);
			}

			res.set("Cache-Control", "private, no-store");
			return res.redirect(302, result.downloadUrl);
		} catch(error) {
			logger.error("Error preparing download redirect:", error);
			return res.status(500).json({ message: "Error preparing download" });
		}
	});

	router.get('/:slug/version/:version_number', optionalAuth, async (req, res) => {
		const { slug, version_number } = req.params;

		try {
			const [project] = await db.query('SELECT id, user_id, slug, status, visibility FROM projects WHERE slug = ?', [slug]);
			if(!project.length) {
				return res.status(404).json({ message: 'Project not found' });
			}

			const [version] = await db.query(
				'SELECT id, project_id, version_number, downloads, changelog, release_channel, game_versions, loaders, file_url, file_size, created_at, moderation_status, moderation_reason FROM project_versions WHERE project_id = ? AND id = ?',
				[project[0].id, version_number]
			);

			const versionViewerUserId = req.user?.id || null;
			const [versionAccess, versionViewerRole] = await Promise.all([
				versionViewerUserId ? resolveProjectAccess(db, project[0], versionViewerUserId) : null,
				getUserRole(versionViewerUserId),
			]);
			if(!canAccessRestrictedProject({
				project: project[0],
				userId: versionViewerUserId,
				userRole: versionViewerRole,
				access: versionAccess,
			})) {
				return res.status(403).json({ message: 'You do not have permission to view this project' });
			}
			const canViewModerationFields = canViewPrivateProjectVersions({
				userId: versionViewerUserId,
				userRole: versionViewerRole,
				access: versionAccess,
				hasManageVersionsPermission: hasProjectPermission(versionAccess, ORG_PROJECT_PERMISSIONS.MANAGE_VERSIONS),
			});

			if(!version.length || (version[0].moderation_status !== "approved" && !canViewModerationFields)) {
				return res.status(404).json({ message: 'Version not found' });
			}

			const [dependencies, privateVersionKeys] = await Promise.all([
				getVersionDependencies(db, version[0].id),
				getPrivateVersionKeys(project[0].id, version, canViewModerationFields),
			]);
			const selectedVersion = {
				...version[0],
				quarantine_key: privateVersionKeys.get(String(version[0].id)) || null,
			};
			const versionWithFileAccess = await getVersionWithPrivateFileAccess(selectedVersion, canViewModerationFields);
			const safeVersion = sanitizeVersionForPublicResponse(versionWithFileAccess, { includeModeration: canViewModerationFields });

			res.json({
				...safeVersion,
				game_versions: normalizeGameVersionBranches(parseVersionArray(version[0].game_versions)),
				loaders: parseVersionArray(version[0].loaders),
				...getVersionFileFields(versionWithFileAccess),
				dependencies,
			});
		} catch (error) {
			logger.error('Error fetching version:', error);
			res.status(500).json({ message: 'Error fetching version', error: error.message });
		}
	});
};

module.exports = { registerProjectVersionRoutes };