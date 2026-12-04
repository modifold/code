const { db } = require("../config/db");
const { removeVersionArchive } = require("../middleware/versionUpload");
const { queueArgusScan } = require("./argus");
const { getGameVersionBranch, normalizeGameVersionBranches } = require("./gameVersionBranches");
const { PROJECT_COLLABORATOR_PERMISSION_KEYS, hasProjectPermission, resolveProjectAccess } = require("./organizations");
const { sanitizeMarkdownText, sanitizePlainText } = require("./sanitize");
const { queuePublicVersionDelete, queueStorageDelete } = require("./storageCleanupJobs");
const { resolveVersionDependencies, replaceVersionDependencies } = require("./versionDependencies");

const parseJsonArrayField = (value) => {
	if(Array.isArray(value)) {
		return value;
	}

	if(typeof value !== "string") {
		return [];
	}

	try {
		const parsed = JSON.parse(value);
		return Array.isArray(parsed) ? parsed : [];
	} catch {
		return [];
	}
};

const normalizeVersionArray = (value) => {
	return [...new Set(parseJsonArrayField(value).map((item) => String(item || "").trim()).filter(Boolean))];
};

const validateGameVersions = async (versions) => {
	if(!Array.isArray(versions) || versions.length === 0) {
		return false;
	}

	const [rows] = await db.query("SELECT version FROM game_versions WHERE is_active = 1");

	const validVersions = new Set(rows.flatMap((row) => [row.version, getGameVersionBranch(row.version)]));
	return versions.every((version) => validVersions.has(version));
};

const shouldHoldVersionForProjectModeration = (project) => {
	return project?.status === "draft";
};

const lockProjectForVersionMutation = async (connection, projectId, userId, permission) => {
	const [[project]] = await connection.query("SELECT id, user_id, slug, status FROM projects WHERE id = ? FOR UPDATE", [projectId]);
	if(!project) {
		throw Object.assign(new Error("Project not found"), { statusCode: 404 });
	}
	const access = await resolveProjectAccess(connection, project, userId);
	if(!hasProjectPermission(access, permission)) {
		throw Object.assign(new Error("Unauthorized or project not found"), { statusCode: 403 });
	}
	return project;
};

const createProjectVersion = async ({ userId, projectId, versionId, file, fields }) => {
	const { version_number, changelog, release_channel, game_versions, loaders, dependencies } = fields;
	const uploadedQuarantineKey = file?.objectKey || null;
	let commitAttempted = false;

	try {
		if(!file || !version_number || !game_versions || !loaders) {
			throw Object.assign(new Error("Missing required fields or file"), { statusCode: 400 });
		}

		const safeVersionNumber = sanitizePlainText(version_number);
		if(!safeVersionNumber) {
			throw Object.assign(new Error("Invalid version number"), { statusCode: 400 });
		}

		const requestedGameVersions = normalizeVersionArray(game_versions);
		if(!(await validateGameVersions(requestedGameVersions))) {
			throw Object.assign(new Error("Invalid game versions"), { statusCode: 400 });
		}
		const normalizedGameVersions = normalizeGameVersionBranches(requestedGameVersions);

		let project;
		let result;
		const connection = await db.getConnection();

		try {
			await connection.beginTransaction();
			project = await lockProjectForVersionMutation(connection, projectId, userId, PROJECT_COLLABORATOR_PERMISSION_KEYS.UPLOAD_VERSION);
			const moderationStatus = shouldHoldVersionForProjectModeration(project) ? "draft" : "pending";
			result = { success: true, versionId, fileUrl: null, moderation_status: moderationStatus };

			const resolvedDependencies = await resolveVersionDependencies({ connection, dependenciesRaw: dependencies });

			await connection.query("INSERT INTO project_versions (id, project_id, version_number, changelog, release_channel, file_url, quarantine_key, file_size, file_sha256, game_versions, loaders, moderation_status, scan_requested_at) VALUES (?, ?, ?, ?, ?, NULL, ?, ?, ?, ?, ?, ?, ?)", [
				versionId,
				project.id,
				safeVersionNumber,
				changelog ? sanitizeMarkdownText(changelog) : null,
				release_channel || "release",
				uploadedQuarantineKey,
				file.size,
				file.sha256,
				JSON.stringify(normalizedGameVersions),
				loaders,
				moderationStatus,
				moderationStatus === "pending" ? new Date() : null,
			]);

			await replaceVersionDependencies({ connection, sourceVersionId: versionId, dependencies: resolvedDependencies });
			commitAttempted = true;
			await connection.commit();
		} catch (error) {
			await connection.rollback();
			throw error;
		} finally {
			connection.release();
		}

		if(result.moderation_status === "pending") {
			queueArgusScan({
				versionId,
				project,
				quarantineKey: uploadedQuarantineKey,
				fileName: file.originalname || file.filename,
				fileSize: file.size,
			});
		}

		return result;
	} finally {
		if(!commitAttempted) {
			await removeVersionArchive(uploadedQuarantineKey);
		}
	}
};

const updateProjectVersion = async ({ userId, projectId, versionId, file, fields }) => {
	const { version_number, changelog, release_channel, game_versions, loaders, dependencies } = fields;
	const result = { success: true };
	const uploadedQuarantineKey = file?.objectKey || null;
	let commitAttempted = false;

	try {
		const requestedGameVersions = normalizeVersionArray(game_versions);
		if(!(await validateGameVersions(requestedGameVersions))) {
			throw Object.assign(new Error("Invalid game versions"), { statusCode: 400 });
		}
		const normalizedGameVersions = normalizeGameVersionBranches(requestedGameVersions);

		const fileSize = file?.size ?? null;
		let project;
		let version;
		let nextModerationStatus = null;
		const connection = await db.getConnection();

		try {
			await connection.beginTransaction();
			project = await lockProjectForVersionMutation(connection, projectId, userId, PROJECT_COLLABORATOR_PERMISSION_KEYS.EDIT_VERSION);
			[[version]] = await connection.query(
				"SELECT moderation_status, file_url, quarantine_key FROM project_versions WHERE id = ? AND project_id = ? FOR UPDATE",
				[versionId, project.id]
			);
			if(!version) {
				throw Object.assign(new Error("Version not found"), { statusCode: 404 });
			}
			if(uploadedQuarantineKey) {
				nextModerationStatus = shouldHoldVersionForProjectModeration(project) && version.moderation_status === "draft" ? "draft" : "pending";
			}

			const resolvedDependencies = await resolveVersionDependencies({ connection, dependenciesRaw: dependencies });

			const updateFields = [
				"version_number = ?",
				"changelog = ?",
				"release_channel = ?",
				"game_versions = ?",
				"loaders = ?",
			];
			const updateParams = [
				version_number ? sanitizePlainText(version_number) : version_number,
				changelog ? sanitizeMarkdownText(changelog) : null,
				release_channel || "release",
				JSON.stringify(normalizedGameVersions),
				loaders || "[]",
			];

			if(uploadedQuarantineKey) {
				updateFields.push(
					"file_url = NULL",
					"quarantine_key = ?",
					"file_size = ?",
					"file_sha256 = ?",
					"moderation_status = ?",
					"moderation_reason = NULL",
					"moderated_by = NULL",
					"moderated_at = NULL",
					nextModerationStatus === "draft" ? "scan_requested_at = NULL" : "scan_requested_at = NOW()",
					"scanned_at = NULL",
					"argus_report = NULL"
				);
				updateParams.push(uploadedQuarantineKey, fileSize, file.sha256, nextModerationStatus);
			}

			await connection.query(
				`UPDATE project_versions SET ${updateFields.join(", ")} WHERE id = ?`,
				[...updateParams, versionId]
			);

			await replaceVersionDependencies({ connection, sourceVersionId: versionId, dependencies: resolvedDependencies });

			if(!uploadedQuarantineKey && version.moderation_status === "approved") {
				await connection.query("UPDATE projects SET updated_at = NOW() WHERE id = ?", [project.id]);
			}

			if(uploadedQuarantineKey) {
				await queuePublicVersionDelete(connection, version.file_url, project.id);
				if(version.quarantine_key !== uploadedQuarantineKey) {
					await queueStorageDelete(connection, version.quarantine_key, "private");
				}
			}
			commitAttempted = true;
			await connection.commit();
		} catch (error) {
			await connection.rollback();
			throw error;
		} finally {
			connection.release();
		}

		if(uploadedQuarantineKey && nextModerationStatus === "pending") {
			queueArgusScan({
				versionId,
				project,
				quarantineKey: uploadedQuarantineKey,
				fileName: file.originalname || file.filename,
				fileSize,
			});
		}

		return result;
	} finally {
		if(!commitAttempted) {
			await removeVersionArchive(uploadedQuarantineKey);
		}
	}
};

const deleteProjectVersion = async ({ projectId, versionId, userId }) => {
	const connection = await db.getConnection();
	try {
		await connection.beginTransaction();
		await lockProjectForVersionMutation(connection, projectId, userId, PROJECT_COLLABORATOR_PERMISSION_KEYS.DELETE_VERSION);
		const [[version]] = await connection.query(
			"SELECT id, file_url, quarantine_key, moderation_status FROM project_versions WHERE id = ? AND project_id = ? FOR UPDATE",
			[versionId, projectId]
		);
		if(!version) {
			throw Object.assign(new Error("Version not found"), { statusCode: 404 });
		}

		await queuePublicVersionDelete(connection, version.file_url, projectId);
		await queueStorageDelete(connection, version.quarantine_key, "private");
		try {
			await connection.query("DELETE FROM dependencies WHERE version_id = ? OR dependency_version_id = ?", [versionId, versionId]);
		} catch(error) {
			const message = String(error?.sqlMessage || error?.message || "").toLowerCase();
			if(!(error?.code === "ER_NO_SUCH_TABLE" && message.includes("dependencies"))) {
				throw error;
			}
		}
		await connection.query("DELETE FROM project_versions WHERE id = ?", [versionId]);
		await connection.query(
			`DELETE FROM notification_events
			WHERE event_type IN ('project_version_release', 'project_version_approved', 'project_version_rejected')
			AND object_type = 'project_version' AND object_id = ?`,
			[String(versionId)]
		);

		if(version.moderation_status === "approved") {
			await connection.query("UPDATE projects SET updated_at = NOW() WHERE id = ?", [projectId]);
		}
		await connection.commit();
	} catch(error) {
		await connection.rollback();
		throw error;
	} finally {
		connection.release();
	}
};

module.exports = { createProjectVersion, updateProjectVersion, deleteProjectVersion };