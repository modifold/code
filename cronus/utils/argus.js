const { logger } = require("../packages/shared/logger");
const { db } = require("../config/db");
const { getPrivateObjectDownloadUrl } = require("./fileHosting");
const { getArtifactIdentity } = require("./argusIdentity");

const isArgusEnabled = () => !["0", "false", "no", "off"].includes(String(process.env.ARGUS_ENABLED || "true").trim().toLowerCase());

const notifyArgusAboutVersion = async ({ versionId, projectId, projectSlug, fileUrl, fileName, fileSize, artifactIdentity, signal }) => {
	if(!isArgusEnabled()) {
		return { queued: false, reason: "scanner_disabled" };
	}

	const argusBaseUrl = String(process.env.ARGUS_BASE_URL || "").replace(/\/+$/, "");
	const sharedSecret = process.env.ARGUS_SHARED_SECRET;

	if(!argusBaseUrl || !sharedSecret) {
		return { queued: false, reason: "not_configured" };
	}

	const base = new URL(process.env.ARGUS_CALLBACK_API_BASE?.trim() || "https://api.modifold.com");
	if(!["http:", "https:"].includes(base.protocol) || base.username || base.password || base.search || base.hash) {
		throw new Error("Invalid Argus callback API base");
	}
	const callback = new URL(`${base.href.replace(/\/+$/, "")}/moderation/argus/versions/${encodeURIComponent(versionId)}/report`);

	const response = await fetch(`${argusBaseUrl}/scan`, {
		method: "POST",
		signal: AbortSignal.any([...(signal ? [signal] : []), AbortSignal.timeout(10000)]),
		redirect: "error",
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
			callback_url: callback.href,
		}),
	});

	await response.body?.cancel().catch(() => undefined);
	if(!response.ok) {
		throw new Error(`Argus scan request failed: ${response.status}`);
	}

	return { queued: true };
};

const queueArgusScan = ({ versionId, project, quarantineKey = null, fileUrl = null, fileName, fileSize, connection = db, signal }) => {
	return Promise.resolve().then(async () => {
		signal?.throwIfAborted();
		const scanFileUrl = quarantineKey ? await getPrivateObjectDownloadUrl(quarantineKey, {
			expiresInSeconds: 6 * 60 * 60,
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
			signal,
		});
	}).then(async (result) => {
		if(result.queued) {
			await connection.query("UPDATE project_versions SET moderation_status = 'scanning', scan_requested_at = NOW() WHERE id = ? AND moderation_status = 'pending' AND quarantine_key <=> ? AND file_url <=> ?", [versionId, quarantineKey, fileUrl]);
			return;
		}

		throw new Error(`Argus scan was not queued: ${result.reason || "unknown reason"}`);
	}).catch(async (error) => {
		if(signal?.aborted) {
			return;
		}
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

const recoverArgusScans = async (signal) => {
	if(!isArgusEnabled()) {
		return;
	}

	const connection = await db.getConnection();
	let versions;
	try {
		await connection.beginTransaction();
		[versions] = await connection.query(
			`SELECT id, project_id, quarantine_key, file_url, file_size, (SELECT p.slug FROM projects p WHERE p.id = v.project_id) AS slug
			FROM project_versions v
			WHERE moderation_status IN ('pending', 'scanning')
			AND (scan_requested_at IS NULL OR scan_requested_at < DATE_SUB(NOW(), INTERVAL 5 MINUTE))
			AND (quarantine_key IS NOT NULL OR file_url IS NOT NULL)
			ORDER BY scan_requested_at ASC, id ASC LIMIT 5 FOR UPDATE SKIP LOCKED`
		);
		if(versions.length) {
			await connection.query("UPDATE project_versions SET scan_requested_at = NOW() WHERE id IN (?)", [versions.map((version) => version.id)]);
		}
		await connection.commit();
	} catch(error) {
		await connection.rollback();
		throw error;
	} finally {
		connection.release();
	}

	for(const version of versions) {
		if(signal?.aborted) {
			return;
		}
		await queueArgusScan({
			versionId: version.id,
			project: { id: version.project_id, slug: version.slug },
			quarantineKey: version.quarantine_key,
			fileUrl: version.file_url,
			fileName: (version.quarantine_key || version.file_url || "").split("/").pop(),
			fileSize: version.file_size,
			signal,
		});
	}
};

module.exports = { notifyArgusAboutVersion, queueArgusScan, recoverArgusScans, getArtifactIdentity };