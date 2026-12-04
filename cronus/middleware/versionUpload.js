const crypto = require("node:crypto");
const { Readable } = require("node:stream");
const multer = require("multer");
const { logger } = require("../packages/shared/logger");
const { deleteObject, uploadStream } = require("../utils/fileHosting");

const { MAX_ARCHIVE_BYTES, getLegacyVersionFileInfo, versionQuarantineKey } = require("../utils/versionArchive");

const MAX_ACTIVE_UPLOADS = 8;
let activeUploads = 0;

const removeVersionArchive = async (objectKey) => {
	if(objectKey) {
		await deleteObject(objectKey, "private", { signal: AbortSignal.timeout(10000) }).catch((error) => {
			logger.warn({ event: "version_archive_cleanup_failed", error, objectKey }, "Unable to remove uncommitted archive");
		});
	}
};

const storeArchive = async (req, file) => {
	const { filename, contentType } = getLegacyVersionFileInfo(file.originalname, file.mimetype);

	const { project, versionId } = req.versionUpload;
	const objectKey = versionQuarantineKey({ projectId: project.id, versionId, revisionId: crypto.randomUUID(), filename });
	const operation = new AbortController();
	const signal = AbortSignal.any([operation.signal, AbortSignal.timeout(300000)]);
	const abort = () => operation.abort();
	req.res.once("close", abort);
	file.stream.once("limit", abort);

	let size = 0;
	const hash = crypto.createHash("sha256");
	const inspect = async function* () {
		for await (const chunk of file.stream) {
			size += chunk.length;
			if(size > MAX_ARCHIVE_BYTES) {
				throw new multer.MulterError("LIMIT_FILE_SIZE", file.fieldname);
			}
			hash.update(chunk);
			yield chunk;
		}
	};

	const body = Readable.from(inspect(), { objectMode: false, signal });
	try {
		await uploadStream({ key: objectKey, body, contentType, publicity: "private", signal });
		signal.throwIfAborted();
		return { filename, size, objectKey, sha256: hash.digest("hex") };
	} catch(error) {
		await removeVersionArchive(objectKey);
		throw error.statusCode || error instanceof multer.MulterError ? error :
			Object.assign(new Error("Unable to store archive", { cause: error }), { statusCode: 503 });
	} finally {
		body.destroy();
		req.res.off("close", abort);
		file.stream.off("limit", abort);
	}
};

const storage = {
	_handleFile(req, file, callback) {
		if(activeUploads >= MAX_ACTIVE_UPLOADS) {
			return callback(Object.assign(new Error("Too many concurrent archive uploads"), { statusCode: 429 }));
		}
		activeUploads += 1;

		storeArchive(req, file).finally(() => { activeUploads -= 1; })
			.then((result) => callback(null, result), callback);
	},
	_removeFile(req, file, callback) {
		removeVersionArchive(file.objectKey).then(() => callback(null), callback);
	},
};

const parseArchiveUpload = multer({
	storage,
	limits: { fileSize: MAX_ARCHIVE_BYTES },
}).single("file");

module.exports = { parseArchiveUpload, removeVersionArchive };