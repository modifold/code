const { logger } = require("../packages/shared/logger");
const { db } = require("../config/db");
const { getPrivateObjectDownloadUrl } = require("./fileHosting");
const { getArtifactIdentity } = require("./argusIdentity");

const isArgusEnabled = () => !["0", "false", "no", "off"].includes(String(process.env.ARGUS_ENABLED || "true").trim().toLowerCase());

const notifyArgusAboutVersion = async ({ versionId, projectId, projectSlug, fileUrl, fileName, fileSize, artifactIdentity }) => {
	if(!isArgusEnabled()) {
		return {
			queued: false,
			mockClean: true,
			result: {
				verdict: "approved",
				reason: "CLEAN",
				report: {
					scanner: "argus",
					mock: true,
					severity: "low",
					score: 0,
					findings: [{
						severity: "low",
						type: "mock_clean",
						message: "CLEAN",
					}],
					file_name: String(fileName || ""),
					file_url: fileUrl || null,
				},
			},
		};
	}

	const argusBaseUrl = String(process.env.ARGUS_BASE_URL || "").replace(/\/+$/, "");
	const sharedSecret = process.env.ARGUS_SHARED_SECRET;

	if(!argusBaseUrl || !sharedSecret) {
		return { queued: false, reason: "not_configured" };
	}

	const response = await fetch(`${argusBaseUrl}/scan`, {
		method: "POST",
		signal: AbortSignal.timeout(10000),
		headers: {
			"Content-Type": "application/json",
			"Authorization": `Bearer ${sharedSecret}`,
		},
		body: JSON.stringify({
			version_id: versionId,
			project_id: projectId,
			project_slug: projectSlug,
			file_url: fileUrl,
			file_name: fileName,
			file_size: fileSize,
			artifact_identity: artifactIdentity,
			callback_url: `https://api.modifold.com/moderation/argus/versions/${versionId}/report`,
		}),
	});

	if(!response.ok) {
		const body = await response.text().catch(() => "");
		throw new Error(`Argus scan request failed: ${response.status} ${body}`.trim());
	}

	return { queued: true };
};

const queueArgusScan = ({ versionId, project, quarantineKey = null, fileUrl = null, fileName, fileSize, connection = db }) => {
	return Promise.resolve().then(async () => {
		const scanFileUrl = quarantineKey ? await getPrivateObjectDownloadUrl(quarantineKey, {
			expiresInSeconds: Number(process.env.ARGUS_FILE_URL_TTL_SECONDS) || 6 * 60 * 60,
		}) : fileUrl;
		
		if(!scanFileUrl) {
			throw new Error("Version file is unavailable for Argus scan");
		}

		return notifyArgusAboutVersion({
			versionId,
			projectId: project.id,
			projectSlug: project.slug,
			fileUrl: scanFileUrl,
			fileName,
			fileSize,
			artifactIdentity: getArtifactIdentity(quarantineKey, fileUrl),
		});
	}).then(async (result) => {
		if(result.queued) {
			await connection.query("UPDATE project_versions SET moderation_status = 'scanning', scan_requested_at = NOW() WHERE id = ? AND moderation_status = 'pending' AND quarantine_key <=> ? AND file_url <=> ?", [versionId, quarantineKey, fileUrl]);
			return;
		}

		if(result.mockClean) {
			await connection.query(
				`UPDATE project_versions
				SET moderation_status = 'needs_review',
				moderation_reason = ?,
				argus_report = ?,
				scan_requested_at = NOW(),
				scanned_at = NOW()
				WHERE id = ? AND moderation_status IN ('pending', 'scanning') AND quarantine_key <=> ? AND file_url <=> ?`,
				[result.result.reason, JSON.stringify(result.result.report), versionId, quarantineKey, fileUrl]
			);

			return;
		}

		throw new Error(`Argus scan was not queued: ${result.reason || "unknown reason"}`);
	}).catch(async (error) => {
		logger.error("Error queuing Argus scan:", error);
		try {
			await connection.query(
				"UPDATE project_versions SET moderation_reason = ?, scan_requested_at = NOW(), argus_report = JSON_OBJECT('error', ?, 'source', 'cronus_argus_dispatch') WHERE id = ? AND moderation_status IN ('pending', 'scanning') AND quarantine_key <=> ? AND file_url <=> ?",
				["Argus scan could not be started; retry pending.", error.message, versionId, quarantineKey, fileUrl]
			);
		} catch (updateError) {
			logger.error("Error recording Argus dispatch failure:", updateError);
		}
	});
};

const recoverArgusScans = async () => {
	if(!isArgusEnabled()) return;
	
	const connection = await db.getConnection();
	let locked = false;
	
	try {
		const [[lock]] = await connection.query("SELECT GET_LOCK('modifold:argus:recovery', 0) AS acquired");
		locked = Number(lock?.acquired) === 1;
		
		if(!locked) return;
		
		const [versions] = await connection.query(
			`SELECT v.id, v.project_id, v.quarantine_key, v.file_url, v.file_size, p.slug
			FROM project_versions v JOIN projects p ON p.id = v.project_id
			WHERE v.moderation_status IN ('pending', 'scanning')
			AND (v.scan_requested_at IS NULL OR v.scan_requested_at < DATE_SUB(NOW(), INTERVAL 5 MINUTE))
			AND (v.quarantine_key IS NOT NULL OR v.file_url IS NOT NULL)
			ORDER BY v.scan_requested_at ASC LIMIT 5`
		);

		for(const version of versions) {
			await queueArgusScan({ versionId: version.id, project: { id: version.project_id, slug: version.slug }, quarantineKey: version.quarantine_key, fileUrl: version.file_url, fileName: (version.quarantine_key || version.file_url || "").split("/").pop(), fileSize: version.file_size, connection });
			await connection.query("UPDATE project_versions SET scan_requested_at = NOW() WHERE id = ? AND moderation_status IN ('pending', 'scanning') AND quarantine_key <=> ? AND file_url <=> ?", [version.id, version.quarantine_key, version.file_url]);
		}
	} finally {
		if(locked) await connection.query("SELECT RELEASE_LOCK('modifold:argus:recovery')").catch(() => undefined);
		connection.release();
	}
};

module.exports = { notifyArgusAboutVersion, queueArgusScan, recoverArgusScans, getArtifactIdentity };