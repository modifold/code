const { db } = require("../config/db");
const { logger } = require("../packages/shared/logger");
const { verifyAccessToken } = require("../utils/authTokens");
const { isSessionCurrent } = require("../utils/authStorage");

const ACCESS_USER = Symbol("accessUser");
const TOKEN_PREFIX_API = "mf_";

const getBearerToken = (req) => {
	const header = req.headers.authorization;
	if(typeof header !== "string" || !header.startsWith("Bearer ")) {
		return null;
	}

	return header.slice(7).trim();
};

const getAccessUser = (req, token) => {
	if(ACCESS_USER in req) {
		return req[ACCESS_USER];
	}

	let user = null;
	try {
		user = { ...verifyAccessToken(token), viaApiToken: false };
	} catch {
		// Invalid credentials are handled by the route's authentication policy.
	}

	req[ACCESS_USER] = user;
	return user;
};

const identifyAccessToken = (req, res, next) => {
	const token = getBearerToken(req);
	if(token && !token.startsWith(TOKEN_PREFIX_API)) {
		req.rateLimitUserId = getAccessUser(req, token)?.id;
	}
	next();
};

const getCurrentAccessUser = (req, token) => {
	req.accessSession ??= (async () => {
		const user = getAccessUser(req, token);
		return user && await isSessionCurrent(user) ? user : null;
	})();
	return req.accessSession;
};

const applyAccessIdentity = async (req, res, next) => {
	if(req.rateLimitUserId) {
		try {
			const user = await getCurrentAccessUser(req, getBearerToken(req));
			if(user) {
				req.user = user;
			}
		} catch(error) {
			logger.warn({ event: "access_session_lookup_failed", error: error.code }, "Unable to validate access session");
		}
	}
	next();
};

const authenticateApiToken = async (token) => {
	const [[apiToken]] = await db.query(
		`SELECT id, user_id, expires_at, last_used_at FROM api_tokens
		WHERE token = ? AND BINARY token = BINARY ? AND revoked = 0 LIMIT 1`,
		[token, token]
	);

	if(!apiToken) {
		return { status: 401, message: "Invalid or deleted API token" };
	}

	const lastUsedCutoff = new Date(Date.now() - 5 * 60 * 1000);
	if(apiToken.expires_at && new Date(apiToken.expires_at) < new Date()) {
		return { status: 403, message: "API token has expired" };
	}

	if(!apiToken.last_used_at || new Date(apiToken.last_used_at) < lastUsedCutoff) {
		await db.query(
			`UPDATE api_tokens SET last_used_at = NOW()
			WHERE id = ? AND revoked = 0 AND (last_used_at IS NULL OR last_used_at < ?)`,
			[apiToken.id, lastUsedCutoff]
		);
	}

	return { user: { id: apiToken.user_id, viaApiToken: true } };
};

const createAuthMiddleware = (required) => async (req, res, next) => {
	const reject = (status, message) => required ? res.status(status).json({ message }) : next();
	const token = getBearerToken(req);
	if(token === null) {
		return reject(401, "No token provided");
	}

	if(token.startsWith(TOKEN_PREFIX_API)) {
		let result;
		try {
			result = await authenticateApiToken(token);
		} catch (error) {
			logger.error({ event: "api_token_lookup_failed", code: error.code }, "API token check failed");
			return reject(500, "Server error during token validation");
		}

		if(!result.user) {
			return reject(result.status, result.message);
		}

		req.user = result.user;
		return next();
	}

	let user;
	try {
		user = await getCurrentAccessUser(req, token);
	} catch {
		return reject(500, "Server error during token validation");
	}
	if(!user) {
		return reject(403, "Invalid JWT token");
	}

	req.user = user;
	return next();
};

module.exports = createAuthMiddleware(true);
module.exports.optionalAuth = createAuthMiddleware(false);
module.exports.identifyAccessToken = identifyAccessToken;
module.exports.applyAccessIdentity = applyAccessIdentity;