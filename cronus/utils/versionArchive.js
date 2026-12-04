const path = require("node:path");

const MAX_ARCHIVE_BYTES = 100 * 1024 * 1024;

const archiveError = (message, statusCode = 400) => Object.assign(new Error(message), { statusCode });

const legacyMimeTypes = new Set([
	"image/jpeg", "image/png", "image/gif", "image/webp", "application/java-archive",
	"application/x-java-archive", "application/zip", "application/x-zip-compressed", "application/x-rar-compressed",
]);
const legacyExtensions = new Set([".jpg", ".jpeg", ".png", ".gif", ".webp", ".jar", ".zip", ".rar"]);

const normalizeArchiveFilename = (originalName) => {
	const filename = path.posix.basename(String(originalName || "").replace(/\\/g, "/")).replace(/[\x00-\x1f\x7f]/g, "");
	if(!filename || filename === "." || filename === "..") {
		throw archiveError("Invalid upload filename");
	}
	return filename;
};

const getLegacyVersionFileInfo = (originalName, mimeType) => {
	const filename = normalizeArchiveFilename(originalName);
	const contentType = mimeType.toLowerCase();
	if(!legacyMimeTypes.has(contentType) && !(contentType === "application/octet-stream" && legacyExtensions.has(path.extname(filename).toLowerCase()))) {
		throw archiveError("Invalid file type. Allowed: JPEG, PNG, GIF, WebP, JAR.");
	}
	return { filename, contentType };
};

const versionQuarantineKey = ({ projectId, versionId, revisionId, filename }) => (
	`quarantine/projects/${projectId}/versions/${versionId}/${revisionId}/${filename}`
);

module.exports = { MAX_ARCHIVE_BYTES, getLegacyVersionFileInfo, versionQuarantineKey };