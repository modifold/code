const { createHash } = require("node:crypto");
const { db } = require("../config/db");
const { enqueueJob } = require("./asyncJobs");
const { deleteObject, deletePrefix, getPublicObjectKeyFromUrl, getPublicUrl, normalizeObjectKey } = require("./fileHosting");

const STORAGE_DELETE_JOB = "storage.delete";

const queueStorageDelete = async (connection, key, publicity) => {
	if(!key) {
		return;
	}
	const objectKey = normalizeObjectKey(key);
	const digest = createHash("sha256").update(`${publicity}:${objectKey}`).digest("hex");
	await enqueueJob({
		connection,
		jobType: STORAGE_DELETE_JOB,
		idempotencyKey: `storage:delete:${digest}`,
		payload: { key: objectKey, publicity },
	});
};

const queuePublicVersionDelete = (connection, url, projectId) => {
	const key = getPublicObjectKeyFromUrl(url);
	return key?.startsWith(`projects/${projectId}/`) ? queueStorageDelete(connection, key, "public") : undefined;
};

const queueStoragePrefixDelete = async (connection, prefix, publicity) => {
	const key = normalizeObjectKey(prefix);
	const digest = createHash("sha256").update(`${publicity}:${key}`).digest("hex");
	await enqueueJob({
		connection,
		jobType: STORAGE_DELETE_JOB,
		idempotencyKey: `storage:prefix-delete:${digest}`,
		payload: { key, publicity, directory: true },
	});
};

const queueUnclaimedVersionObject = async (versionId, key, publicity) => {
	const digest = createHash("sha256").update(`${publicity}:${key}`).digest("hex");
	await enqueueJob({
		jobType: STORAGE_DELETE_JOB,
		idempotencyKey: `storage:unclaimed:${digest}`,
		payload: { key, publicity, checkVersionId: versionId },
		availableAt: new Date(Date.now() + 10 * 60 * 1000),
	});
};

const deleteQueuedStorageObject = async (job, signal) => {
	const { key, publicity, checkVersionId, directory } = job.payload;
	if(checkVersionId) {
		const [[version]] = await db.query("SELECT quarantine_key, file_url FROM project_versions WHERE id = ?", [checkVersionId]);
		if(publicity === "private" ? version?.quarantine_key === key : version?.file_url === getPublicUrl(key)) {
			return;
		}
	}
	signal.throwIfAborted();
	const options = { signal: AbortSignal.any([signal, AbortSignal.timeout(directory ? 90000 : 15000)]) };
	return directory ? deletePrefix(key, publicity, options) : deleteObject(key, publicity, options);
};

module.exports = { STORAGE_DELETE_JOB, deleteQueuedStorageObject, queuePublicVersionDelete, queueStorageDelete, queueStoragePrefixDelete, queueUnclaimedVersionObject };