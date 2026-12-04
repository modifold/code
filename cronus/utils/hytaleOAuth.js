const { getProviderJson, postProviderJson } = require("./providerHttp");
const { createOAuthState } = require("./oauthState");

const trimTrailingSlash = (value) => String(value || "").replace(/\/+$/, "");
const getPublicApiBase = () => trimTrailingSlash(process.env.PUBLIC_API_BASE || process.env.NEXT_PUBLIC_API_BASE || "https://api.modifold.com");
const getHytaleRedirectUri = () => process.env.HYTALE_REDIRECT_URI || `${getPublicApiBase()}/auth/hytale-callback`;

const getHytaleConfig = () => {
	const clientId = process.env.HYTALE_CLIENT_ID;
	const clientSecret = process.env.HYTALE_CLIENT_SECRET;

	if(!clientId || !clientSecret) {
		throw new Error("Hytale OAuth is not configured");
	}

	return { clientId, clientSecret };
};

const createHytaleAuthorizationUrl = async (req, res, { next, session }) => {
	const { clientId } = getHytaleConfig();
	const { state, codeChallenge } = await createOAuthState(req, res, { provider: "hytale", next, session, pkce: true });

	const params = new URLSearchParams({
		response_type: "code",
		client_id: clientId,
		redirect_uri: getHytaleRedirectUri(),
		scope: "openid hytale:profile",
		state,
		code_challenge: codeChallenge,
		code_challenge_method: "S256",
	});

	return `https://connect.accounts.hytale.com/oauth2/auth?${params.toString()}`;
};

const exchangeHytaleCode = async ({ code, codeVerifier }) => {
	const { clientId, clientSecret } = getHytaleConfig();
	const tokenResponse = await postProviderJson(
		`https://connect.accounts.hytale.com/oauth2/token`,
		new URLSearchParams({
			grant_type: "authorization_code",
			code,
			redirect_uri: getHytaleRedirectUri(),
			code_verifier: codeVerifier,
		}),
		{
			headers: {
				"Content-Type": "application/x-www-form-urlencoded",
				Authorization: `Basic ${Buffer.from(`${clientId}:${clientSecret}`).toString("base64")}`,
			},
		}
	);

	const accessToken = tokenResponse.data?.access_token;
	if(!accessToken) {
		throw new Error(tokenResponse.data?.error_description || "Unable to obtain Hytale access token");
	}

	const userInfoResponse = await getProviderJson(`https://connect.accounts.hytale.com/userinfo`, {
		headers: { Authorization: `Bearer ${accessToken}` },
	});

	const userInfo = userInfoResponse.data || {};
	const hytaleSub = String(userInfo.sub || "").trim();
	const hytaleProfileUuid = String(userInfo.profile?.uuid || "").trim() || null;
	const hytaleProfileUsername = String(userInfo.profile?.username || "").trim().slice(0, 100) || null;

	if(!hytaleSub) {
		throw new Error("Hytale account identifier is missing");
	}

	if(!hytaleProfileUuid || !hytaleProfileUsername) {
		throw new Error("Hytale game profile is missing");
	}

	return {
		hytaleSub,
		hytaleProfileUuid,
		hytaleProfileUsername,
	};
};

module.exports = {
	createHytaleAuthorizationUrl,
	exchangeHytaleCode,
	getHytaleRedirectUri,
};