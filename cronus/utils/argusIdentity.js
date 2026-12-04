const crypto = require("crypto");

const getArtifactIdentity = (quarantineKey, fileUrl) => {
	const source = quarantineKey || fileUrl;
	return source ? crypto.createHash("sha256").update(String(source)).digest("hex") : null;
};

const matchesArtifactIdentity = (report, quarantineKey, fileUrl) => {
	const identity = report && typeof report === "object" ? report.artifact_identity : null;
	const versionedArtifact = typeof quarantineKey === "string"
		&& /^quarantine\/projects\/[^/]+\/versions\/[^/]+\/[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}\//.test(quarantineKey);
	return identity ? identity === getArtifactIdentity(quarantineKey, fileUrl) : !versionedArtifact;
};

const matchesArtifactBytes = (report, version) => {
	if(!version.file_sha256) {
		return true;
	}
	return report?.sha256 === version.file_sha256 && report?.bytes_read === Number(version.file_size);
};

module.exports = { getArtifactIdentity, matchesArtifactBytes, matchesArtifactIdentity };