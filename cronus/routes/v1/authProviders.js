const { logger } = require("../../packages/shared/logger");
const { db } = require("../../config/db");
const { getProviderJson, postProviderJson } = require("../../utils/providerHttp");
const { getTwoFactorRow, isTwoFactorEnabled } = require("../../utils/twoFactor");
const { signAccessToken, signTwoFactorToken } = require("../../utils/authTokens");
const { getSessionVersion } = require("../../utils/authStorage");
const auth = require("../../middleware/auth");
const { ACHIEVEMENT_CODES, awardAchievementToUser } = require("../../utils/achievements");
const { createHytaleAuthorizationUrl, exchangeHytaleCode } = require("../../utils/hytaleOAuth");
const { consumeOAuthState, createOAuthState } = require("../../utils/oauthState");
const { consumeTelegramData } = require("../../utils/telegramAuth");
const { importSocialAvatar } = require("../../utils/socialAvatar");
const { sanitizeDisplayName } = require("../../utils/sanitize");
const { createUniqueSlug, buildSlugBase, generateRandomSlug } = require("../../utils/slug");

const DEFAULT_AVATAR_URL = "https://modifold.com/images/user/default_ava.png";

const AUTH_PROVIDERS = {
	discord: {
		idColumn: "discord_id",
		linkedAtColumn: "discord_linked_at",
	},
	github: {
		idColumn: "github_id",
		linkedAtColumn: "github_linked_at",
	},
	telegram: {
		idColumn: "telegram_id",
		linkedAtColumn: "telegram_linked_at",
	},
	hytale: {
		idColumn: "hytale_sub",
		linkedAtColumn: "hytale_linked_at",
	},
};

const trimTrailingSlash = (value) => String(value || "").replace(/\/+$/, "");

const getPublicApiBase = () => trimTrailingSlash(process.env.PUBLIC_API_BASE || process.env.NEXT_PUBLIC_API_BASE || "https://api.modifold.com");

const getFrontendBase = () => trimTrailingSlash(process.env.FRONTEND_BASE || "https://modifold.com");

const getProviderRedirectUri = (provider) => `${getPublicApiBase()}/auth/${provider}-callback`;

const persistSocialAvatar = async ({ userId, provider, sourceUrl }) => {
	if(!sourceUrl) {
		return DEFAULT_AVATAR_URL;
	}

	try {
		const avatarUrl = await importSocialAvatar({ userId, provider, sourceUrl });
		if(avatarUrl) {
			await db.query("UPDATE users SET avatar = ? WHERE id = ?", [avatarUrl, userId]);
			return avatarUrl;
		}
	} catch(error) {
		logger.warn({
			event: "social_avatar_import_failed",
			provider,
			userId,
			error: {
				message: error?.message || "unknown error",
				code: error?.code || null,
			},
		}, "Unable to import social avatar; using default avatar");
	}

	return DEFAULT_AVATAR_URL;
};

function normalizeReturnPath(nextPath) {
	if(typeof nextPath !== "string") {
		return "/";
	}

	if(!nextPath.startsWith("/") || nextPath.startsWith("//") || /[\\\x00-\x20\x7f]/.test(nextPath)) {
		return "/";
	}

	return nextPath;
}

const hasProviderValue = (value) => value !== null && value !== undefined && String(value).trim().length > 0;

const getLoginMethodCount = (user) => {
	const providerCount = Object.values(AUTH_PROVIDERS).reduce((count, provider) => {
		return count + (hasProviderValue(user?.[provider.idColumn]) ? 1 : 0);
	}, 0);
	const hasPassword = hasProviderValue(user?.email_login_key) && hasProviderValue(user?.password_hash);

	return providerCount + (hasPassword ? 1 : 0);
};

const buildAuthProviderPayload = (user) => {
	const loginMethodCount = getLoginMethodCount(user);
	const providers = Object.fromEntries(Object.entries(AUTH_PROVIDERS).map(([providerName, provider]) => {
		const connected = hasProviderValue(user?.[provider.idColumn]);
		const providerData = {
			connected,
			connected_at: connected && user?.[provider.linkedAtColumn] ? Number(user[provider.linkedAtColumn]) : null,
			can_disconnect: connected && loginMethodCount > 1,
		};

		if(providerName === "hytale") {
			providerData.account_name = user?.hytale_profile_username || null;
		}

		return [providerName, providerData];
	}));

	return {
		providers,
		login_method_count: loginMethodCount,
		password_enabled: hasProviderValue(user?.email_login_key) && hasProviderValue(user?.password_hash),
	};
};

const getAuthProviderUser = async (queryable, userId, lock = false) => {
	const [users] = await queryable.query(
		`SELECT id, email_login_key, password_hash,
		telegram_id, telegram_linked_at,
		github_id, github_linked_at,
		discord_id, discord_linked_at,
		hytale_sub, hytale_profile_uuid, hytale_profile_username, hytale_linked_at
		FROM users
		WHERE id = ?
		LIMIT 1${lock ? " FOR UPDATE" : ""}`,
		[userId]
	);

	return users[0] || null;
};

const linkProviderToUser = async ({ provider, externalId, userId }) => {
	const providerConfig = AUTH_PROVIDERS[provider];
	if(!providerConfig || !hasProviderValue(externalId)) {
		return { success: false, code: "invalid_provider" };
	}

	const [existingUsers] = await db.query(
		`SELECT id FROM users WHERE ${providerConfig.idColumn} = ? AND id <> ? LIMIT 1`,
		[externalId, userId]
	);
	if(existingUsers.length > 0) {
		return { success: false, code: "provider_in_use" };
	}

	const [result] = await db.query(
		`UPDATE users SET ${providerConfig.idColumn} = ?, ${providerConfig.linkedAtColumn} = ? WHERE id = ?`,
		[externalId, Date.now(), userId]
	);

	return result.affectedRows > 0 ? { success: true } : { success: false, code: "user_not_found" };
};

const awardHytaleLinkedAchievement = async (userId, hytaleProfileUuid = null) => awardAchievementToUser(db, {
	userId,
	code: ACHIEVEMENT_CODES.HYTALE_LINKED,
	contextType: "hytale",
	contextId: hytaleProfileUuid,
	note: "Linked Hytale account",
});

function redirectToFrontendAuth(res, params) {
	const hash = new URLSearchParams(params).toString();
	res.set({
		"Cache-Control": "no-store, private",
		Pragma: "no-cache",
		"Referrer-Policy": "no-referrer",
	});
	return res.redirect(`${getFrontendBase()}/auth/callback#${hash}`);
}

const startProviderAuthorization = async (req, res, { provider, next, session }) => {
	if(provider === "hytale") {
		return createHytaleAuthorizationUrl(req, res, { next, session });
	}
	const { state, codeChallenge } = await createOAuthState(req, res, { provider, next, session, pkce: provider === "github" });
	if(provider === "telegram") {
		const botId = String(process.env.TELEGRAM_BOT_ID || process.env.TELEGRAM_BOT_TOKEN || "").split(":")[0];
		if(!botId) {
			throw new Error("Telegram OAuth is not configured");
		}
		const callbackUrl = new URL(getProviderRedirectUri(provider));
		callbackUrl.searchParams.set("state", state);
		const params = new URLSearchParams({ bot_id: botId, origin: getFrontendBase(), return_to: callbackUrl.href });
		return `https://oauth.telegram.org/auth?${params}`;
	}

	const github = provider === "github";
	const clientId = github ? process.env.GITHUB_CLIENT_ID : process.env.DISCORD_CLIENT_ID;
	if(!clientId) {
		throw new Error("OAuth provider is not configured");
	}
	const params = new URLSearchParams({
		client_id: clientId,
		redirect_uri: getProviderRedirectUri(provider),
		response_type: "code",
		scope: github ? "user:email" : "identify email",
		state,
	});
	if(codeChallenge) {
		params.set("code_challenge", codeChallenge);
		params.set("code_challenge_method", "S256");
	}
	const authorizationUrl = github ? "https://github.com/login/oauth/authorize" : "https://discord.com/api/oauth2/authorize";
	return `${authorizationUrl}?${params}`;
};

const getLinkSession = ({ id, session_version }) => ({ id, session_version });

const registerAuthProviderRoutes = (router) => {
	router.get("/:provider-start", async (req, res, next) => {
		const provider = req.params.provider;
		if(!Object.hasOwn(AUTH_PROVIDERS, provider)) {
			return next();
		}
		const returnPath = normalizeReturnPath(req.query.next);
		try {
			return res.redirect(await startProviderAuthorization(req, res, { provider, next: returnPath }));
		} catch(error) {
			logger.warn({ event: "oauth_start_failed", provider, code: error.code }, "OAuth start failed");
			return redirectToFrontendAuth(res, { error: "Error starting authorization", next: returnPath });
		}
	});

	router.post("/hytale-link/start", auth, async (req, res) => {
		if(req.user.viaApiToken) {
			return res.status(403).json({ success: false, code: "session_required", message: "A signed-in browser session is required" });
		}
		try {
			const url = await startProviderAuthorization(req, res, {
				provider: "hytale",
				next: normalizeReturnPath(req.body?.next),
				session: getLinkSession(req.user),
			});
			return res.json({ success: true, url });
		} catch(error) {
			logger.warn({ event: "oauth_link_start_failed", provider: "hytale", code: error.code }, "OAuth link start failed");
			return res.status(500).json({ success: false, message: "Error starting Hytale account linking" });
		}
	});

	router.post("/providers/:provider/link/start", auth, async (req, res) => {
		const provider = String(req.params.provider || "").toLowerCase();
		if(!Object.hasOwn(AUTH_PROVIDERS, provider)) {
			return res.status(400).json({ success: false, code: "invalid_provider", message: "Unknown authentication provider" });
		}

		if(req.user.viaApiToken) {
			return res.status(403).json({ success: false, code: "session_required", message: "A signed-in browser session is required" });
		}

		const providerConfig = AUTH_PROVIDERS[provider];
		try {
			const user = await getAuthProviderUser(db, req.user.id);
			if(!user) {
				return res.status(404).json({ success: false, code: "user_not_found", message: "User not found" });
			}

			if(hasProviderValue(user[providerConfig.idColumn])) {
				return res.status(409).json({ success: false, code: "provider_already_connected", message: "This provider is already connected" });
			}

			const url = await startProviderAuthorization(req, res, {
				provider,
				next: normalizeReturnPath(req.body?.next || "/settings/account-security"),
				session: getLinkSession(req.user),
			});
			return res.json({ success: true, url });
		} catch (error) {
			logger.error("Provider link start error:", {
				message: error?.message || "unknown error",
				provider,
				user_id: req.user.id,
			});
			return res.status(500).json({ success: false, code: "generic", message: error?.message || "Unable to start account linking" });
		}
	});

	router.get("/hytale-callback", async (req, res) => {
		let nextPath = "/";

		try {
			const oauthState = await consumeOAuthState(req, res, "hytale", req.query.state);
			nextPath = normalizeReturnPath(oauthState?.next);
			if(req.query.error) {
				return redirectToFrontendAuth(res, { error: req.query.error_description || req.query.error, next: nextPath });
			}

			if(!req.query.code || !oauthState?.codeVerifier) {
				return redirectToFrontendAuth(res, { error: "Hytale authorization state is missing or expired", next: nextPath });
			}

			const hytaleAccount = await exchangeHytaleCode({
				code: req.query.code,
				codeVerifier: oauthState.codeVerifier,
			});

			const linkedAt = Date.now();

			if(oauthState.mode === "link") {
				if(!oauthState.userId) {
					return redirectToFrontendAuth(res, { error: "Unable to link Hytale account", next: nextPath });
				}

				const [existingLinkedUsers] = await db.query(
					"SELECT id FROM users WHERE hytale_sub = ? AND id <> ? LIMIT 1",
					[hytaleAccount.hytaleSub, oauthState.userId]
				);

				if(existingLinkedUsers.length > 0) {
					return redirectToFrontendAuth(res, { error: "This Hytale account is already linked to another Modifold account", next: nextPath });
				}

				const [targetUsers] = await db.query("SELECT id FROM users WHERE id = ? LIMIT 1", [oauthState.userId]);
				if(!targetUsers.length) {
					return redirectToFrontendAuth(res, { error: "User not found", next: nextPath });
				}

				await db.query(
					"UPDATE users SET hytale_sub = ?, hytale_profile_uuid = ?, hytale_profile_username = ?, hytale_linked_at = ? WHERE id = ?",
					[hytaleAccount.hytaleSub, hytaleAccount.hytaleProfileUuid, hytaleAccount.hytaleProfileUsername, linkedAt, oauthState.userId]
				);

				await awardHytaleLinkedAchievement(oauthState.userId, hytaleAccount.hytaleProfileUuid);

				return redirectToFrontendAuth(res, { provider_linked: "hytale", next: nextPath });
			}

			const [existingUsers] = await db.query("SELECT id, username, slug FROM users WHERE hytale_sub = ? LIMIT 1", [hytaleAccount.hytaleSub]);
			let user = existingUsers[0];

			if(user) {
				await db.query(
					"UPDATE users SET hytale_profile_uuid = ?, hytale_profile_username = ?, hytale_linked_at = COALESCE(hytale_linked_at, ?) WHERE id = ?",
					[hytaleAccount.hytaleProfileUuid, hytaleAccount.hytaleProfileUsername, linkedAt, user.id]
				);

				await awardHytaleLinkedAchievement(user.id, hytaleAccount.hytaleProfileUuid);
			} else {
				const displayName = sanitizeDisplayName(hytaleAccount.hytaleProfileUsername, "Hytale Player");
				const slug = await createUniqueSlug(displayName, hytaleAccount.hytaleProfileUuid || null);
				const createdAt = Date.now();

				const [result] = await db.query(
					`INSERT INTO users
					(username, slug, hytale_sub, hytale_profile_uuid, hytale_profile_username, hytale_linked_at, created_at, avatar)
					VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
					[
						displayName,
						slug,
						hytaleAccount.hytaleSub,
						hytaleAccount.hytaleProfileUuid,
						hytaleAccount.hytaleProfileUsername,
						linkedAt,
						createdAt,
						"https://modifold.com/images/user/default_ava.png",
					]
				);

				user = { id: result.insertId, username: displayName, slug };
				await awardHytaleLinkedAchievement(user.id, hytaleAccount.hytaleProfileUuid);
			}

			const twoFactorRow = await getTwoFactorRow(user.id);
			if(isTwoFactorEnabled(twoFactorRow)) {
				const twoFactorToken = signTwoFactorToken(user.id, await getSessionVersion(user.id));
				return redirectToFrontendAuth(res, { twofactor: "1", twofactor_token: twoFactorToken, next: nextPath });
			}

			const token = signAccessToken(user.id, await getSessionVersion(user.id));
			return redirectToFrontendAuth(res, { token, next: nextPath });
		} catch (error) {
			logger.error("Hytale Callback Error:", error);
			return redirectToFrontendAuth(res, { error: "Error processing Hytale callback", next: nextPath });
		}
	});

	router.post("/discord-login", async (req, res) => {
	    const { code } = req.body;

	    try {
	        const tokenResponse = await postProviderJson(
	            "https://discord.com/api/oauth2/token",
	            new URLSearchParams({
	                client_id: process.env.DISCORD_CLIENT_ID,
	                client_secret: process.env.DISCORD_CLIENT_SECRET,
	                grant_type: "authorization_code",
	                code,
					redirect_uri: getProviderRedirectUri("discord"),
	            }),
	            {
	                headers: {
	                    "Content-Type": "application/x-www-form-urlencoded",
	                },
	            }
	        );

	        const { access_token } = tokenResponse.data;
	        if(!access_token) {
	            return res.status(401).json({ success: false, message: "Unable to obtain Discord access token" });
	        }

	        const userResponse = await getProviderJson("https://discord.com/api/users/@me", {
	            headers: { Authorization: `Bearer ${access_token}` },
	        });

	        const { id: discordId, username, discriminator, avatar, email } = userResponse.data;

	        const [existingUser] = await db.query("SELECT id, username, slug FROM users WHERE discord_id = ?", [discordId]);
	        let user = existingUser[0];

			if(user) {
				await db.query("UPDATE users SET discord_linked_at = COALESCE(discord_linked_at, ?) WHERE id = ?", [Date.now(), user.id]);

	            const twoFactorRow = await getTwoFactorRow(user.id);
	            if(isTwoFactorEnabled(twoFactorRow)) {
	                const twoFactorToken = signTwoFactorToken(user.id, await getSessionVersion(user.id));
	                return res.json({ twoFactorRequired: true, twoFactorToken, success: true });
	            }

	            const token = signAccessToken(user.id, await getSessionVersion(user.id));
	            return res.json({ token, user: { id: user.id, username: user.username, slug: user.slug }, success: true });
	        }

			const displayName = sanitizeDisplayName(discriminator === "0" ? username : `${username}#${discriminator}`);
	        const { baseSlug, useRandomFallback } = buildSlugBase(displayName);
	        let slug = baseSlug;
	        let slugIsUnique = false;
	        let attempts = 0;
	        const maxAttempts = 10;

	        while(!slugIsUnique && attempts < maxAttempts) {
	            const [existingSlug] = await db.query("SELECT id FROM users WHERE slug = ?", [slug]);

	            if(existingSlug.length > 0) {
	                if(useRandomFallback) {
	                    slug = generateRandomSlug();
	                } else {
	                    const randomNum = Math.floor(Math.random() * 10000) + 1;
	                    slug = `${baseSlug}-${randomNum}`;
	                }
	                attempts++;
	            } else {
	                slugIsUnique = true;
	            }
	        }

	        if(!slugIsUnique) {
	            slug = `id${discordId}`;
	            const [existingSlug] = await db.query("SELECT id FROM users WHERE slug = ?", [slug]);
	            if(existingSlug.length > 0) {
	                throw new Error("Unable to generate a unique slug, including fallback");
	            }
	        }

	        const createdAt = Date.now();
	        const socialAvatarUrl = avatar ? `https://cdn.discordapp.com/avatars/${discordId}/${avatar}.png` : null;

			const [result] = await db.query(
				"INSERT INTO users (username, slug, discord_id, discord_linked_at, email, created_at, avatar) VALUES (?, ?, ?, ?, ?, ?, ?)",
				[displayName, slug, discordId, createdAt, email, createdAt, DEFAULT_AVATAR_URL]
			);
			await persistSocialAvatar({ userId: result.insertId, provider: "discord", sourceUrl: socialAvatarUrl });

	        const token = signAccessToken(result.insertId);
	        res.json({ token, user: { id: result.insertId, username: displayName, slug }, success: true });
	    } catch (error) {
	        logger.error("Discord Login Error:", error);
	        res.status(500).json({ success: false, message: "Error during authorization via Discord" });
	    }
	});

	router.get("/discord-callback", async (req, res) => {
	    const { code } = req.query;
		let nextPath = "/";

	    try {
			const callbackState = await consumeOAuthState(req, res, "discord", req.query.state);
			nextPath = callbackState?.next || "/";
			if(!callbackState) {
				return redirectToFrontendAuth(res, { error: "Discord authorization state is missing or expired", next: nextPath });
			}

	        if(typeof code !== "string" || !code) {
	            logger.error("No code provided in Discord callback");
	            return redirectToFrontendAuth(res, { error: "No code provided", next: nextPath });
	        }

	        const tokenResponse = await postProviderJson(
	            "https://discord.com/api/oauth2/token",
	            new URLSearchParams({
	                client_id: process.env.DISCORD_CLIENT_ID,
	                client_secret: process.env.DISCORD_CLIENT_SECRET,
	                grant_type: "authorization_code",
	                code,
					redirect_uri: getProviderRedirectUri("discord"),
	            }),
	            {
	                headers: {
	                    "Content-Type": "application/x-www-form-urlencoded",
	                },
	            }
	        );

	        const { access_token, error, error_description } = tokenResponse.data;
	        if(error) {
	            logger.error("Discord token error:", error, error_description);

	            return redirectToFrontendAuth(res, { error: error_description || "Unable to obtain Discord access token", next: nextPath });
	        }

	        if(!access_token) {
	            logger.error("No access token received");

	            return redirectToFrontendAuth(res, { error: "Unable to obtain Discord access token", next: nextPath });
	        }

	        const userResponse = await getProviderJson("https://discord.com/api/users/@me", {
	            headers: { Authorization: `Bearer ${access_token}` },
	        });

	        const { id: discordId, username, discriminator, avatar, email } = userResponse.data;

			if(callbackState.mode === "link") {
				const linkResult = await linkProviderToUser({
					provider: "discord",
					externalId: discordId,
					userId: callbackState.userId,
				});
				if(!linkResult.success) {
					const message = linkResult.code === "provider_in_use"
						? "This Discord account is already linked to another Modifold account"
						: "Unable to link Discord account";
					return redirectToFrontendAuth(res, { error: message, next: nextPath });
				}

				return redirectToFrontendAuth(res, { provider_linked: "discord", next: nextPath });
			}

	        const [existingUser] = await db.query("SELECT id, username, slug FROM users WHERE discord_id = ?", [discordId]);
	        let user = existingUser[0];

	        if(!user) {
				const displayName = sanitizeDisplayName(discriminator === "0" ? username : `${username}#${discriminator}`);
	            const { baseSlug, useRandomFallback } = buildSlugBase(displayName);
	            let slug = baseSlug;

	            const [existingSlug] = await db.query("SELECT id FROM users WHERE slug = ?", [slug]);
	            if(existingSlug.length > 0) {
	                if(useRandomFallback) {
	                    slug = generateRandomSlug();
	                } else {
	                    const randomNum = Math.floor(Math.random() * 10000) + 1;
	                    slug = `${baseSlug}-${randomNum}`;
	                }

	                const [existingRandomSlug] = await db.query("SELECT id FROM users WHERE slug = ?", [slug]);
	                if(existingRandomSlug.length > 0) {
	                    slug = `id${discordId}`;
	                    const [existingFallbackSlug] = await db.query("SELECT id FROM users WHERE slug = ?", [slug]);
	                    if(existingFallbackSlug.length > 0) {
	                        throw new Error("Unable to generate a unique slug, including fallback");
	                    }
	                }
	            }

	            const createdAt = Date.now();
	            const socialAvatarUrl = avatar ? `https://cdn.discordapp.com/avatars/${discordId}/${avatar}.png` : null;

				const [result] = await db.query(
					"INSERT INTO users (username, slug, discord_id, discord_linked_at, email, created_at, avatar) VALUES (?, ?, ?, ?, ?, ?, ?)",
					[displayName, slug, discordId, createdAt, email, createdAt, DEFAULT_AVATAR_URL]
				);
				await persistSocialAvatar({ userId: result.insertId, provider: "discord", sourceUrl: socialAvatarUrl });

				user = { id: result.insertId, username: displayName, slug };
			} else {
				await db.query("UPDATE users SET discord_linked_at = COALESCE(discord_linked_at, ?) WHERE id = ?", [Date.now(), user.id]);
	        }

	        const twoFactorRow = await getTwoFactorRow(user.id);
	        if(isTwoFactorEnabled(twoFactorRow)) {
	            const twoFactorToken = signTwoFactorToken(user.id, await getSessionVersion(user.id));
	            return redirectToFrontendAuth(res, { twofactor: "1", twofactor_token: twoFactorToken, next: nextPath });
	        }

	        const token = signAccessToken(user.id, await getSessionVersion(user.id));
	        return redirectToFrontendAuth(res, { token, next: nextPath });
	    } catch (error) {
	        logger.error("Discord Callback Error:", error.message, error.stack);
			return redirectToFrontendAuth(res, { error: "Error processing Discord callback", next: nextPath });
	    }
	});

	router.get("/telegram-callback", async (req, res) => {
		const { state, ...telegramData } = req.query;
		const { id: telegramId, first_name, last_name, photo_url } = telegramData;
		let nextPath = "/";
		try {
			const callbackState = await consumeOAuthState(req, res, "telegram", state);
			nextPath = callbackState?.next || "/";
			if(!callbackState) {
				return redirectToFrontendAuth(res, { error: "Telegram authorization state is missing or expired", next: nextPath });
			}
			if(!await consumeTelegramData(telegramData, process.env.TELEGRAM_BOT_TOKEN)) {
				return redirectToFrontendAuth(res, { error: "Telegram signature is invalid or expired", next: nextPath });
			}
			if(callbackState.mode === "link") {
				const linkResult = await linkProviderToUser({
					provider: "telegram",
					externalId: telegramId,
					userId: callbackState.userId,
				});
				if(!linkResult.success) {
					const message = linkResult.code === "provider_in_use"
						? "This Telegram account is already linked to another Modifold account"
						: "Unable to link Telegram account";
					return redirectToFrontendAuth(res, { error: message, next: nextPath });
				}

				return redirectToFrontendAuth(res, { provider_linked: "telegram", next: nextPath });
			}

	        const [existingUser] = await db.query("SELECT id, username, slug FROM users WHERE telegram_id = ?", [telegramId]);
	        let user = existingUser[0];

	        if(!user) {
				const username = sanitizeDisplayName(`${first_name}${last_name ? ` ${last_name}` : ""}`);
	            const { baseSlug, useRandomFallback } = buildSlugBase(username);
	            let slug = baseSlug;
	            let slugIsUnique = false;
	            let attempts = 0;
	            const maxAttempts = 10;

	            while(!slugIsUnique && attempts < maxAttempts) {
	                const [existingSlug] = await db.query("SELECT id FROM users WHERE slug = ?", [slug]);

	                if(existingSlug.length > 0) {
	                    if(useRandomFallback) {
	                        slug = generateRandomSlug();
	                    } else {
	                        const randomNum = Math.floor(Math.random() * 10000) + 1;
	                        slug = `${baseSlug}-${randomNum}`;
	                    }
	                    attempts++;
	                } else {
	                    slugIsUnique = true;
	                }
	            }

	            if(!slugIsUnique) {
	                slug = `id${telegramId}`;
	                const [existingSlug] = await db.query("SELECT id FROM users WHERE slug = ?", [slug]);
	                if(existingSlug.length > 0) {
	                    throw new Error("Unable to generate a unique slug, including fallback");
	                }
	            }

	            const createdAt = Date.now();
	            const [result] = await db.query("INSERT INTO users (username, slug, telegram_id, telegram_linked_at, created_at, avatar) VALUES (?, ?, ?, ?, ?, ?)", [username, slug, telegramId, createdAt, createdAt, DEFAULT_AVATAR_URL]);
				await persistSocialAvatar({ userId: result.insertId, provider: "telegram", sourceUrl: photo_url });
	            user = { id: result.insertId, username, slug };
			} else {
				await db.query("UPDATE users SET telegram_linked_at = COALESCE(telegram_linked_at, ?) WHERE id = ?", [Date.now(), user.id]);
	        }

	        const twoFactorRow = await getTwoFactorRow(user.id);
	        if(isTwoFactorEnabled(twoFactorRow)) {
	            const twoFactorToken = signTwoFactorToken(user.id, await getSessionVersion(user.id));
	            return redirectToFrontendAuth(res, { twofactor: "1", twofactor_token: twoFactorToken, next: nextPath });
	        }

	        const token = signAccessToken(user.id, await getSessionVersion(user.id));
	        return redirectToFrontendAuth(res, { token, next: nextPath });
	    } catch (error) {
	        logger.error("Telegram Callback Error:", {
	            message: error?.message || "unknown error",
	            stack: error?.stack || null,
	            telegram_id: telegramId || null,
	        });
			return redirectToFrontendAuth(res, { error: "Error processing Telegram callback", next: nextPath });
	    }
	});

	router.post("/telegram-login", async (req, res) => {
	    const telegramData = req.body ?? {};
	    const { id: telegramId, first_name, last_name, photo_url } = telegramData;

	    try {
	        if(!await consumeTelegramData(telegramData, process.env.TELEGRAM_BOT_TOKEN)) {
	            return res.status(401).json({ success: false, message: "Telegram signature is invalid" });
	        }
	        const [existingUser] = await db.query("SELECT id, username, slug FROM users WHERE telegram_id = ?", [telegramId]);
	        let user = existingUser[0];

	        if(user) {
				await db.query("UPDATE users SET telegram_linked_at = COALESCE(telegram_linked_at, ?) WHERE id = ?", [Date.now(), user.id]);

	            const twoFactorRow = await getTwoFactorRow(user.id);
	            if(isTwoFactorEnabled(twoFactorRow)) {
	                const twoFactorToken = signTwoFactorToken(user.id, await getSessionVersion(user.id));
	                return res.json({ twoFactorRequired: true, twoFactorToken, success: true });
	            }

	            const token = signAccessToken(user.id, await getSessionVersion(user.id));
	            return res.json({ token, user: { id: user.id, username: user.username, slug: user.slug }, success: true });
	        }

			const username = sanitizeDisplayName(`${first_name}${last_name ? ` ${last_name}` : ""}`);
	        const { baseSlug, useRandomFallback } = buildSlugBase(username);
	        let slug = baseSlug;
	        let slugIsUnique = false;
	        let attempts = 0;
	        const maxAttempts = 10;

	        while(!slugIsUnique && attempts < maxAttempts) {
	            const [existingSlug] = await db.query("SELECT id FROM users WHERE slug = ?", [slug]);

	            if(existingSlug.length > 0) {
	                if(useRandomFallback) {
	                    slug = generateRandomSlug();
	                } else {
	                    const randomNum = Math.floor(Math.random() * 10000) + 1;
	                    slug = `${baseSlug}-${randomNum}`;
	                }
	                attempts++;
	            } else {
	                slugIsUnique = true;
	            }
	        }

	        if(!slugIsUnique) {
	            slug = `id${telegramId}`;
	            const [existingSlug] = await db.query("SELECT id FROM users WHERE slug = ?", [slug]);
	            if(existingSlug.length > 0) {
	                throw new Error("Unable to generate a unique slug, including fallback");
	            }
	        }

	        const createdAt = Date.now();
	        const [result] = await db.query("INSERT INTO users (username, slug, telegram_id, telegram_linked_at, created_at, avatar) VALUES (?, ?, ?, ?, ?, ?)", [username, slug, telegramId, createdAt, createdAt, DEFAULT_AVATAR_URL]);
			await persistSocialAvatar({ userId: result.insertId, provider: "telegram", sourceUrl: photo_url });

	        const token = signAccessToken(result.insertId);
	        res.json({ token, user: { id: result.insertId, username, slug }, success: true });
	    } catch (error) {
	        logger.error("Telegram Login Error:", {
	            message: error?.message || "unknown error",
	            stack: error?.stack || null,
	            telegram_id: telegramId || null,
	        });
	        res.status(500).json({ success: false, message: "Error during authorization via Telegram" });
	    }
	});

	router.post("/github-login", async (req, res) => {
	    const { code } = req.body;

	    try {
	        const tokenResponse = await postProviderJson(
	            "https://github.com/login/oauth/access_token",
	            {
	                client_id: process.env.GITHUB_CLIENT_ID,
	                client_secret: process.env.GITHUB_CLIENT_SECRET,
	                code,
					redirect_uri: getProviderRedirectUri("github"),
	            },
	            {
	                headers: { Accept: "application/json" },
	            }
	        );

	        const { access_token } = tokenResponse.data;
	        if(!access_token) {
	            return res.status(401).json({ success: false, message: "Unable to obtain GitHub access token" });
	        }

	        const userResponse = await getProviderJson("https://api.github.com/user", {
	            headers: { Authorization: `Bearer ${access_token}` },
	        });

	        const { id: githubId, login: username, name, avatar_url } = userResponse.data;

	        const emailResponse = await getProviderJson("https://api.github.com/user/emails", {
	            headers: { Authorization: `Bearer ${access_token}` },
	        });

	        const email = emailResponse.data.find((e) => e.primary)?.email || null;

	        const [existingUser] = await db.query("SELECT id, username, slug FROM users WHERE github_id = ?", [githubId]);
	        let user = existingUser[0];

	        if(user) {
				await db.query("UPDATE users SET github_linked_at = COALESCE(github_linked_at, ?) WHERE id = ?", [Date.now(), user.id]);

	            const twoFactorRow = await getTwoFactorRow(user.id);
	            if(isTwoFactorEnabled(twoFactorRow)) {
	                const twoFactorToken = signTwoFactorToken(user.id, await getSessionVersion(user.id));
	                return res.json({ twoFactorRequired: true, twoFactorToken, success: true });
	            }

	            const token = signAccessToken(user.id, await getSessionVersion(user.id));
	            return res.json({ token, user: { id: user.id, username: user.username, slug: user.slug }, success: true });
	        }

			const displayName = sanitizeDisplayName(name || username);
	        const { baseSlug, useRandomFallback } = buildSlugBase(displayName);
	        let slug = baseSlug;
	        let slugIsUnique = false;
	        let attempts = 0;
	        const maxAttempts = 10;

	        while(!slugIsUnique && attempts < maxAttempts) {
	            const [existingSlug] = await db.query("SELECT id FROM users WHERE slug = ?", [slug]);

	            if(existingSlug.length > 0) {
	                if(useRandomFallback) {
	                    slug = generateRandomSlug();
	                } else {
	                    const randomNum = Math.floor(Math.random() * 10000) + 1;
	                    slug = `${baseSlug}-${randomNum}`;
	                }
	                attempts++;
	            } else {
	                slugIsUnique = true;
	            }
	        }

	        if(!slugIsUnique) {
	            slug = `id${githubId}`;
	            const [existingSlug] = await db.query("SELECT id FROM users WHERE slug = ?", [slug]);
	            if(existingSlug.length > 0) {
	                throw new Error("Unable to generate a unique slug, including fallback");
	            }
	        }

	        const createdAt = Date.now();
	        const [result] = await db.query("INSERT INTO users (username, slug, github_id, github_linked_at, email, created_at, avatar) VALUES (?, ?, ?, ?, ?, ?, ?)", [displayName, slug, githubId, createdAt, email, createdAt, DEFAULT_AVATAR_URL]);
			await persistSocialAvatar({ userId: result.insertId, provider: "github", sourceUrl: avatar_url });

	        const token = signAccessToken(result.insertId);
	        res.json({ token, user: { id: result.insertId, username: displayName, slug }, success: true });
	    } catch (error) {
	        logger.error("GitHub Login Error:", error);
	        res.status(500).json({ success: false, message: "Error during authorization via GitHub" });
	    }
	});

	router.get("/github-callback", async (req, res) => {
	    const { code } = req.query;
		let nextPath = "/";

	    try {
			const callbackState = await consumeOAuthState(req, res, "github", req.query.state);
			nextPath = callbackState?.next || "/";
			if(!callbackState) {
				return redirectToFrontendAuth(res, { error: "GitHub authorization state is missing or expired", next: nextPath });
			}

	        if(typeof code !== "string" || !code) {
	            logger.error("No code provided in GitHub callback");
	            return redirectToFrontendAuth(res, { error: "No code provided", next: nextPath });
	        }

	        const tokenResponse = await postProviderJson(
	            "https://github.com/login/oauth/access_token",
	            {
	                client_id: process.env.GITHUB_CLIENT_ID,
	                client_secret: process.env.GITHUB_CLIENT_SECRET,
	                code,
	                code_verifier: callbackState.codeVerifier,
					redirect_uri: getProviderRedirectUri("github"),
	            },
	            {
	                headers: { Accept: "application/json" },
	            }
	        );

	        const { access_token, error, error_description } = tokenResponse.data;
	        if(error) {
	            logger.error("GitHub token error:", error, error_description);
	            return redirectToFrontendAuth(res, { error: error_description || "Unable to obtain GitHub access token", next: nextPath });
	        }

	        if(!access_token) {
	            logger.error("No access token received");
	            return redirectToFrontendAuth(res, { error: "Unable to obtain GitHub access token", next: nextPath });
	        }

	        const userResponse = await getProviderJson("https://api.github.com/user", {
	            headers: { Authorization: `Bearer ${access_token}` },
	        });

	        const { id: githubId, login: username, name, avatar_url } = userResponse.data;

	        const emailResponse = await getProviderJson("https://api.github.com/user/emails", {
	            headers: { Authorization: `Bearer ${access_token}` },
	        });

	        const email = emailResponse.data.find((e) => e.primary)?.email || null;

			if(callbackState.mode === "link") {
				const linkResult = await linkProviderToUser({
					provider: "github",
					externalId: githubId,
					userId: callbackState.userId,
				});
				if(!linkResult.success) {
					const message = linkResult.code === "provider_in_use"
						? "This GitHub account is already linked to another Modifold account"
						: "Unable to link GitHub account";
					return redirectToFrontendAuth(res, { error: message, next: nextPath });
				}

				return redirectToFrontendAuth(res, { provider_linked: "github", next: nextPath });
			}

	        const [existingUser] = await db.query("SELECT id, username, slug FROM users WHERE github_id = ?", [githubId]);

	        let user = existingUser[0];

	        if(!user) {
				const displayName = sanitizeDisplayName(name || username);
	            const { baseSlug, useRandomFallback } = buildSlugBase(displayName);
	            let slug = baseSlug;

	            const [existingSlug] = await db.query("SELECT id FROM users WHERE slug = ?", [slug]);
	            if(existingSlug.length > 0) {
	                if(useRandomFallback) {
	                    slug = generateRandomSlug();
	                } else {
	                    const randomNum = Math.floor(Math.random() * 10000) + 1;
	                    slug = `${baseSlug}-${randomNum}`;
	                }

	                const [existingRandomSlug] = await db.query("SELECT id FROM users WHERE slug = ?", [slug]);
	                if(existingRandomSlug.length > 0) {
	                    slug = `id${githubId}`;
	                    const [existingFallbackSlug] = await db.query("SELECT id FROM users WHERE slug = ?", [slug]);
	                    if(existingFallbackSlug.length > 0) {
	                        throw new Error("Unable to generate a unique slug, including fallback");
	                    }
	                }
	            }

	            const createdAt = Date.now();
				const [result] = await db.query(
					"INSERT INTO users (username, slug, github_id, github_linked_at, email, created_at, avatar) VALUES (?, ?, ?, ?, ?, ?, ?)",
					[displayName, slug, githubId, createdAt, email, createdAt, DEFAULT_AVATAR_URL]
				);
				await persistSocialAvatar({ userId: result.insertId, provider: "github", sourceUrl: avatar_url });

				user = { id: result.insertId, username: displayName, slug };
			} else {
				await db.query("UPDATE users SET github_linked_at = COALESCE(github_linked_at, ?) WHERE id = ?", [Date.now(), user.id]);
	        }

	        const twoFactorRow = await getTwoFactorRow(user.id);
	        if(isTwoFactorEnabled(twoFactorRow)) {
	            const twoFactorToken = signTwoFactorToken(user.id, await getSessionVersion(user.id));
	            return redirectToFrontendAuth(res, { twofactor: "1", twofactor_token: twoFactorToken, next: nextPath });
	        }

	        const token = signAccessToken(user.id, await getSessionVersion(user.id));
	        return redirectToFrontendAuth(res, { token, next: nextPath });
	    } catch (error) {
	        logger.error("GitHub Callback Error:", error.message, error.stack);
			return redirectToFrontendAuth(res, { error: "Error processing GitHub callback", next: nextPath });
	    }
	});

	router.get("/providers", auth, async (req, res) => {
		try {
			const user = await getAuthProviderUser(db, req.user.id);
			if(!user) {
				return res.status(404).json({ success: false, code: "user_not_found", message: "User not found" });
			}

			return res.json({ success: true, ...buildAuthProviderPayload(user) });
		} catch (error) {
			logger.error("Auth providers status error:", {
				message: error?.message || "unknown error",
				user_id: req.user?.id || null,
			});
			return res.status(500).json({ success: false, code: "generic", message: "Unable to load connected providers" });
		}
	});

	router.delete("/providers/:provider", auth, async (req, res) => {
		const provider = String(req.params.provider || "").toLowerCase();
		const providerConfig = AUTH_PROVIDERS[provider];
		if(!providerConfig) {
			return res.status(400).json({ success: false, code: "invalid_provider", message: "Unknown authentication provider" });
		}

		if(req.user.viaApiToken) {
			return res.status(403).json({ success: false, code: "session_required", message: "A signed-in browser session is required" });
		}

		const connection = await db.getConnection();
		let transactionStarted = false;

		try {
			await connection.beginTransaction();
			transactionStarted = true;

			const user = await getAuthProviderUser(connection, req.user.id, true);
			if(!user) {
				await connection.rollback();
				transactionStarted = false;
				return res.status(404).json({ success: false, code: "user_not_found", message: "User not found" });
			}

			if(!hasProviderValue(user[providerConfig.idColumn])) {
				await connection.rollback();
				transactionStarted = false;
				return res.status(400).json({ success: false, code: "provider_not_connected", message: "This provider is not connected" });
			}

			if(getLoginMethodCount(user) <= 1) {
				await connection.rollback();
				transactionStarted = false;
				return res.status(409).json({ success: false, code: "last_login_method", message: "Connect another sign-in method before disconnecting this one" });
			}

			if(provider === "hytale") {
				await connection.query(
					"UPDATE users SET hytale_sub = NULL, hytale_profile_uuid = NULL, hytale_profile_username = NULL, hytale_linked_at = NULL WHERE id = ?",
					[req.user.id]
				);
			} else {
				await connection.query(
					`UPDATE users SET ${providerConfig.idColumn} = NULL, ${providerConfig.linkedAtColumn} = NULL WHERE id = ?`,
					[req.user.id]
				);
			}

			await connection.commit();
			transactionStarted = false;

			const updatedUser = await getAuthProviderUser(db, req.user.id);
			return res.json({ success: true, ...buildAuthProviderPayload(updatedUser) });
		} catch (error) {
			if(transactionStarted) {
				await connection.rollback();
			}

			logger.error("Auth provider disconnect error:", {
				message: error?.message || "unknown error",
				provider,
				user_id: req.user?.id || null,
			});
			return res.status(500).json({ success: false, code: "generic", message: "Unable to disconnect provider" });
		} finally {
			connection.release();
		}
	});
};

module.exports = { registerAuthProviderRoutes };