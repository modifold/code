const { createHash, randomBytes } = require("node:crypto");
const { cacheClient } = require("../config/cache");
const { isSessionCurrent } = require("./authStorage");

const stateTtlSeconds = 600;
const randomState = () => randomBytes(32).toString("base64url");
const validState = (value) => typeof value === "string" && /^[A-Za-z0-9_-]{43}$/.test(value);
const digest = (value) => createHash("sha256").update(value).digest("base64url");
const storageKey = (provider, state, proof) => `oauth_state:${provider}:${state}:${digest(proof)}`;
const cookieOptions = (req) => ({
	path: "/",
	httpOnly: true,
	sameSite: "lax",
	secure: req.secure || (process.env.PUBLIC_API_BASE || process.env.NEXT_PUBLIC_API_BASE || "https://api.modifold.com").startsWith("https:"),
});
const cookieName = (req, state) => `${cookieOptions(req).secure ? "__Host-" : ""}cronus-oauth-${state}`;

const createOAuthState = async (req, res, options) => {
	const { provider, next, session, pkce } = options;
	const state = randomState();
	const proof = randomState();
	const codeVerifier = pkce ? randomBytes(48).toString("base64url") : undefined;
	const payload = { mode: session ? "link" : "login", userId: session?.id, session, next, codeVerifier };
	await cacheClient.set(storageKey(provider, state, proof), JSON.stringify(payload), { expires: stateTtlSeconds });
	res.cookie(cookieName(req, state), proof, { ...cookieOptions(req), maxAge: stateTtlSeconds * 1000 });
	res.set("Cache-Control", "no-store");
	return { state, codeChallenge: codeVerifier && digest(codeVerifier) };
};

const consumeOAuthState = async (req, res, provider, state) => {
	if(!validState(state)) {
		return null;
	}
	const name = cookieName(req, state);
	const prefix = `${name}=`;
	const cookies = (req.headers.cookie || "").split(";").map((part) => part.trim()).filter((part) => part.startsWith(prefix));
	const proof = cookies.length === 1 ? cookies[0].slice(prefix.length) : null;
	if(!validState(proof)) {
		return null;
	}
	res.clearCookie(name, cookieOptions(req));
	const stored = await cacheClient.getAndDelete(storageKey(provider, state, proof));
	if(!stored) {
		return null;
	}
	const payload = JSON.parse(stored.toString());
	return payload.session && !await isSessionCurrent(payload.session) ? null : payload;
};

module.exports = { createOAuthState, consumeOAuthState };