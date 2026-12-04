const { randomUUID } = require("node:crypto");
const jwt = require("jsonwebtoken");

const ALGORITHM = "HS256";
const ACCESS_ISSUER = "cronus";
const ACCESS_AUDIENCE = "modifold-api";

const signAccessToken = (id, sessionVersion = 0) => jwt.sign({ id, type: "access", session_version: sessionVersion }, process.env.JWT_SECRET, {
	algorithm: ALGORITHM,
	expiresIn: "30d",
	issuer: ACCESS_ISSUER,
	audience: ACCESS_AUDIENCE,
});

const signTwoFactorToken = (id, sessionVersion = 0) => jwt.sign({ id, type: "2fa", jti: randomUUID(), session_version: sessionVersion }, process.env.JWT_SECRET, {
	algorithm: ALGORITHM,
	expiresIn: "10m",
});

const verifySignedToken = (token, secret) => {
	const payload = jwt.verify(token, secret, { algorithms: [ALGORITHM] });
	if(!payload || typeof payload !== "object" || !Number.isSafeInteger(payload.exp)) {
		throw new Error("Invalid token claims");
	}

	return payload;
};

const hasUserId = ({ id }) => (
	(Number.isSafeInteger(id) && id > 0) || (typeof id === "string" && /^[1-9]\d*$/.test(id))
);

const verifyAccessToken = (token, secret = process.env.JWT_SECRET) => {
	const payload = verifySignedToken(token, secret);
	const isAccess = payload.type === "access" && payload.iss === ACCESS_ISSUER && payload.aud === ACCESS_AUDIENCE;
	const isLegacyAccess = payload.type === undefined && Object.keys(payload).every((key) => ["id", "iat", "exp"].includes(key));

	if(!hasUserId(payload) || (!isAccess && !isLegacyAccess)) {
		throw new Error("Invalid access token claims");
	}

	return payload;
};

const verifyTwoFactorToken = (token) => {
	const payload = verifySignedToken(token, process.env.JWT_SECRET);
	return hasUserId(payload) && payload.type === "2fa" ? payload : null;
};

module.exports = { signAccessToken, signTwoFactorToken, verifyAccessToken, verifyTwoFactorToken };