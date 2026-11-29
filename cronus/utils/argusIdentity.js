const crypto = require("crypto");

const getArtifactIdentity = (quarantineKey, fileUrl) => {
	const source = quarantineKey || fileUrl;
	return source ? crypto.createHash("sha256").update(String(source)).digest("hex") : null;
};

const matchesArtifactIdentity = (report, quarantineKey, fileUrl) => {
	const identity = report && typeof report === "object" ? report.artifact_identity : null;
	return !identity || identity === getArtifactIdentity(quarantineKey, fileUrl);
};

module.exports = { getArtifactIdentity, matchesArtifactIdentity };