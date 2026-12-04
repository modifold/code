const { logger } = require("../../packages/shared/logger");

const express = require("express");
const { registerAuthProviderRoutes } = require("./authProviders");
const { createUniqueSlug } = require("../../utils/slug");
const { db } = require("../../config/db");
const { cacheClient } = require("../../config/cache");

const crypto = require("crypto");
const { postProviderJson } = require("../../utils/providerHttp");
const { authenticator, getTwoFactorRow, isTwoFactorEnabled } = require("../../utils/twoFactor");
const { signAccessToken, signTwoFactorToken, verifyTwoFactorToken } = require("../../utils/authTokens");
const { isSessionCurrent, updatePassword } = require("../../utils/authStorage");
const { sendMail } = require("../../utils/smtpMailer");
const router = express.Router();
router.use("/password/recovery", require("./passwordRecovery"));
const auth = require("../../middleware/auth");
const { createRateLimiter } = require("../../middleware/rateLimit");
const { getVisibleProfileBadge } = require("../../utils/profileBadges");

const { containsEmoji } = require("../../utils/sanitize");
const EMAIL_CODE_TTL_MS = 5 * 60 * 1000;
const EMAIL_CODE_MAX_ATTEMPTS = 5;
const BCRYPT_COST = 12;

function normalizeEmail(email) {
    return String(email || "").trim().toLowerCase();
}

function normalizeCode(code) {
    return String(code || "").replace(/\D/g, "").slice(0, 6);
}

function hashEmailCode(email, code) {
    return crypto.createHash("sha256").update(`${normalizeEmail(email)}:${code}:${process.env.JWT_SECRET}`).digest("hex");
}

function isEmail(value) {
    return /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value);
}

function validatePassword(password) {
    if(typeof password !== "string" || password.length < 8) {
        return "Password must be at least 8 characters long";
    }

    return null;
}

async function verifyHCaptcha(token, remoteIp) {
    if(!process.env.HCAPTCHA_SECRET) {
        throw new Error("HCAPTCHA_SECRET is not configured");
    }

    if(!process.env.HCAPTCHA_SITE_KEY) {
        throw new Error("HCAPTCHA_SITE_KEY is not configured");
    }

    const params = new URLSearchParams({
        secret: process.env.HCAPTCHA_SECRET,
        response: token || "",
        sitekey: process.env.HCAPTCHA_SITE_KEY,
    });

    if(remoteIp) {
        params.set("remoteip", remoteIp);
    }

    const response = await postProviderJson("https://api.hcaptcha.com/siteverify", params, {
        headers: { "Content-Type": "application/x-www-form-urlencoded" },
    });

    return response.data?.success === true;
}

function buildEmailVerificationHtml(code) {
    const digits = code.split("").map((digit) => `
        <td style="width:44px;height:52px;border-radius:12px;background:#f5f5f5;border:1px solid #ececec;text-align:center;font-size:28px;line-height:52px;font-weight:700;color:#000000;font-family:Inter,Arial,sans-serif;">${digit}</td>
    `).join("");

    return `<!doctype html>
<html lang="en">
<head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width,initial-scale=1">
    <title>Modifold verification code</title>
</head>
<body style="margin:0;padding:0;background:#f5f7fb;color:#172033;font-family:Inter,Arial,sans-serif;">
    <table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="background:#dfdfdf;padding:32px 12px;">
        <tr>
            <td align="center">
                <table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="max-width:560px;background:#ffffff;border-radius:24px;overflow:hidden;">
                    <tr>
                        <td style="padding:30px 32px 18px;text-align:center;background:#f5f5f5;">
                            <img
                                src="https://cdn.modifold.com/static/email-logo.png"
                                width="48"
                                height="48"
                                alt="Modifold"
                                style="display:block;margin:0 auto;border:0;outline:none;text-decoration:none;"
                            >
                            <h1 style="margin:18px 0 8px;font-size:26px;line-height:32px;color:#000000;">Confirm your email</h1>
                            <p style="margin:0;color:#595959;font-size:15px;line-height:22px;">Your code to create a Modifold account</p>
                        </td>
                    </tr>
                    <tr>
                        <td style="padding:32px;text-align:center;">
                            <p style="margin:0 0 22px;color:#000000;font-size:16px;line-height:24px;">Enter this code in the registration window. It is valid for 5 minutes.</p>
                            <table role="presentation" cellspacing="8" cellpadding="0" align="center" style="margin:0 auto 24px;">
                                <tr>${digits}</tr>
                            </table>
                            <p style="margin:0;color:#595959;font-size:13px;line-height:20px;">If you did not create a Modifold account, you can safely ignore this email.</p>
                        </td>
                    </tr>
                </table>
                <p style="margin:18px 0 0;color:#595959;font-size:12px;line-height:18px;">Modifold • no-reply@modifold.com</p>
            </td>
        </tr>
    </table>
</body>
</html>`;
}

async function hashPassword(password) {
    if(!globalThis.Bun?.password?.hash) {
        throw new Error("Bun password hashing API is not available");
    }

    return Bun.password.hash(password, {
        algorithm: "bcrypt",
        cost: BCRYPT_COST,
    });
}

async function verifyPassword(password, hash) {
    if(!globalThis.Bun?.password?.verify) {
        throw new Error("Bun password verify API is not available");
    }

    return Bun.password.verify(password, hash);
}

registerAuthProviderRoutes(router);

const emailLoginLimiter = createRateLimiter({
	namespace: "email-login-account",
	requestsPerMinute: 12,
	burstSize: 6,
	failClosed: true,
	getSubject: (req) => {
		const email = normalizeEmail(req.body?.email);
		return isEmail(email) && crypto.createHmac("sha256", process.env.JWT_SECRET).update(email).digest("hex");
	},
});

router.post("/email-login", emailLoginLimiter, async (req, res) => {
    const email = normalizeEmail(req.body?.email);
    const password = req.body?.password;

    if(!isEmail(email) || typeof password !== "string") {
        return res.status(400).json({ success: false, message: "Email and password are required" });
    }

    try {
        const [users] = await db.query("SELECT id, username, slug, password_hash, sessions_revoked_at FROM users WHERE email_login_key = ? LIMIT 1", [email]);
        const user = users[0];

        if(!user?.password_hash) {
            return res.status(401).json({ success: false, message: "Invalid email or password" });
        }

        const passwordMatches = await verifyPassword(password, user.password_hash);
        if(!passwordMatches) {
            return res.status(401).json({ success: false, message: "Invalid email or password" });
        }

        const sessionVersion = Number(user.sessions_revoked_at || 0);
        const twoFactorRow = await getTwoFactorRow(user.id);
        if(isTwoFactorEnabled(twoFactorRow)) {
            const twoFactorToken = signTwoFactorToken(user.id, sessionVersion);
            return res.json({ twoFactorRequired: true, twoFactorToken, success: true });
        }

        const token = signAccessToken(user.id, sessionVersion);
        res.json({ token, user: { id: user.id, username: user.username, slug: user.slug }, success: true });
    } catch (error) {
        logger.error("Email Login Error:", {
            message: error?.message || "unknown error",
            stack: error?.stack || null,
            email,
        });
        res.status(500).json({ success: false, message: "Error during email authorization" });
    }
});

router.post("/email-register/start", async (req, res) => {
    const username = String(req.body?.username || "").trim();
    const email = normalizeEmail(req.body?.email);
    const password = req.body?.password;
    const hcaptchaToken = req.body?.hcaptchaToken;

	if(containsEmoji(username)) {
		return res.status(400).json({ success: false, code: "name_emoji", message: "Names cannot contain emoji" });
	}

    if(username.length < 2 || username.length > 100) {
        return res.status(400).json({ success: false, message: "Username must be between 2 and 100 characters" });
    }

    if(!isEmail(email)) {
        return res.status(400).json({ success: false, message: "Valid email is required" });
    }

    const passwordError = validatePassword(password);
    if(passwordError) {
        return res.status(400).json({ success: false, message: passwordError });
    }

    if(!hcaptchaToken) {
        return res.status(400).json({ success: false, message: "Captcha is required" });
    }

    try {
        const captchaValid = await verifyHCaptcha(hcaptchaToken, req.ip);
        if(!captchaValid) {
            return res.status(400).json({ success: false, message: "Captcha verification failed" });
        }

        const [existingEmail] = await db.query("SELECT id FROM users WHERE email_login_key = ? LIMIT 1", [email]);
        if(existingEmail.length > 0) {
            return res.status(409).json({ success: false, message: "Email is already registered" });
        }

        const code = String(crypto.randomInt(100000, 1000000));
        const codeHash = hashEmailCode(email, code);
        const passwordHash = await hashPassword(password);
        const now = Date.now();
        const expiresAt = now + EMAIL_CODE_TTL_MS;

        await db.query("DELETE FROM email_auth_verifications WHERE email = ? OR expires_at < ?", [email, now]);
        await db.query(
            "INSERT INTO email_auth_verifications (email, username, password_hash, code_hash, expires_at, created_at) VALUES (?, ?, ?, ?, ?, ?)",
            [email, username, passwordHash, codeHash, expiresAt, now]
        );

        await sendMail({
            to: email,
            subject: "Your Modifold verification code",
            text: `Your Modifold verification code is ${code}. It is valid for 5 minutes.`,
            html: buildEmailVerificationHtml(code),
        });

        res.json({ success: true, expiresIn: Math.floor(EMAIL_CODE_TTL_MS / 1000) });
    } catch (error) {
        logger.error("Email Register Start Error:", {
            message: error?.message || "unknown error",
            stack: error?.stack || null,
            email,
        });
        res.status(500).json({ success: false, message: "Error starting email registration" });
    }
});

router.post("/email-register/confirm", async (req, res) => {
    const email = normalizeEmail(req.body?.email);
    const code = normalizeCode(req.body?.code);
    const now = Date.now();

    if(!isEmail(email) || code.length !== 6) {
        return res.status(400).json({ success: false, message: "Email and 6-digit code are required" });
    }

    try {
        const [rows] = await db.query(
            "SELECT id, username, password_hash, code_hash, expires_at, attempts FROM email_auth_verifications WHERE email = ? AND used_at IS NULL ORDER BY id DESC LIMIT 1",
            [email]
        );
        const verification = rows[0];

        if(!verification || Number(verification.expires_at) < now) {
            return res.status(400).json({ success: false, message: "Code is expired" });
        }

        if(Number(verification.attempts) >= EMAIL_CODE_MAX_ATTEMPTS) {
            return res.status(429).json({ success: false, message: "Too many code attempts" });
        }

        const expectedHash = hashEmailCode(email, code);
        if(expectedHash !== verification.code_hash) {
            await db.query("UPDATE email_auth_verifications SET attempts = attempts + 1 WHERE id = ?", [verification.id]);
            return res.status(400).json({ success: false, message: "Invalid code" });
        }

        const [existingEmail] = await db.query("SELECT id FROM users WHERE email_login_key = ? LIMIT 1", [email]);
        if(existingEmail.length > 0) {
            await db.query("UPDATE email_auth_verifications SET used_at = ? WHERE id = ?", [now, verification.id]);
            return res.status(409).json({ success: false, message: "Email is already registered" });
        }

		if(containsEmoji(verification.username)) {
			return res.status(400).json({ success: false, code: "name_emoji", message: "Names cannot contain emoji" });
		}

        const slug = await createUniqueSlug(verification.username);
        const [result] = await db.query(
            "INSERT INTO users (username, slug, email, email_login_key, password_hash, email_verified_at, created_at, avatar) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            [verification.username, slug, email, email, verification.password_hash, now, now, "https://modifold.com/images/user/default_ava.png"]
        );

        await db.query("UPDATE email_auth_verifications SET used_at = ? WHERE id = ?", [now, verification.id]);

        const token = signAccessToken(result.insertId);
        res.json({ token, user: { id: result.insertId, username: verification.username, slug }, success: true });
    } catch (error) {
        logger.error("Email Register Confirm Error:", {
            message: error?.message || "unknown error",
            stack: error?.stack || null,
            email,
        });
        res.status(500).json({ success: false, message: "Error confirming email registration" });
    }
});

router.get("/user", auth, async (req, res) => {
    try {
		const [users] = await db.query("SELECT id, username, slug, avatar, cover, description, created_at, isVerified, telegram_id, telegram_linked_at, github_id, github_linked_at, discord_id, discord_linked_at, hytale_sub, hytale_profile_uuid, hytale_profile_username, hytale_linked_at, isRole, active_profile_badge, social_links FROM users WHERE id = ?", [req.user.id]);

        if(!users.length) {
            return res.status(404).json({ message: "User not found" });
        }

        const userData = {
            ...users[0],
            activeProfileBadge: await getVisibleProfileBadge(db, users[0]),
            social_links: users[0].social_links ? JSON.parse(users[0].social_links) : {},
        };
        delete userData.active_profile_badge;

        res.json({ user: userData, success: true });
    } catch (error) {
        logger.error("Auth /user Error:", {
            message: error?.message || "unknown error",
            stack: error?.stack || null,
            user_id: req.user?.id || null,
        });
        res.status(500).json({ message: "Error receiving user data", error });
    }
});

router.get("/2fa/status", auth, async (req, res) => {
    try {
        const twoFactorRow = await getTwoFactorRow(req.user.id);
        res.json({ enabled: isTwoFactorEnabled(twoFactorRow) });
    } catch (error) {
        logger.error("2FA status error:", error);
        res.status(500).json({ message: "Error fetching 2FA status" });
    }
});

router.get("/password/status", auth, async (req, res) => {
    try {
        const [users] = await db.query("SELECT password_hash, email_login_key FROM users WHERE id = ? LIMIT 1", [req.user.id]);
        const user = users[0];

        if(!user) {
            return res.status(404).json({ message: "User not found" });
        }

        res.json({ enabled: Boolean(user.password_hash && user.email_login_key) });
    } catch (error) {
        logger.error("Password status error:", error);
        res.status(500).json({ message: "Error fetching password status" });
    }
});

router.post("/password/change", auth, async (req, res) => {
    try {
        const currentPassword = req.body?.currentPassword;
        const newPassword = req.body?.newPassword;

        if(typeof currentPassword !== "string" || typeof newPassword !== "string") {
            return res.status(400).json({ code: "missing_fields", message: "Current password and new password are required" });
        }

        const passwordError = validatePassword(newPassword);
        if(passwordError) {
            return res.status(400).json({ code: "password_too_short", message: passwordError });
        }

        const [users] = await db.query("SELECT password_hash, email_login_key, sessions_revoked_at FROM users WHERE id = ? LIMIT 1", [req.user.id]);
        const user = users[0];

        if(!user) {
            return res.status(404).json({ code: "user_not_found", message: "User not found" });
        }

        if(!user.password_hash || !user.email_login_key) {
            return res.status(400).json({ code: "password_login_disabled", message: "Password login is not enabled for this account" });
        }

		const sessionVersion = Number(user.sessions_revoked_at || 0);
		if(!req.user.viaApiToken && (req.user.session_version ?? 0) !== sessionVersion) {
			return res.status(401).json({ code: "session_expired", message: "Invalid or expired session" });
		}

        const passwordMatches = await verifyPassword(currentPassword, user.password_hash);
        if(!passwordMatches) {
            return res.status(400).json({ code: "current_password_incorrect", message: "Current password is incorrect" });
        }

        const passwordUnchanged = await verifyPassword(newPassword, user.password_hash);
        if(passwordUnchanged) {
            return res.status(400).json({ code: "password_unchanged", message: "New password must be different from the current password" });
        }

        const newPasswordHash = await hashPassword(newPassword);
        const nextVersion = await updatePassword(db, {
			id: req.user.id,
			hash: newPasswordHash,
			previous: { hash: user.password_hash, sessionVersion },
		});
		if(nextVersion === null) {
			return res.status(409).json({ code: "password_changed", message: "Password was changed. Try again." });
		}

        res.set("Cache-Control", "no-store");
		return res.json(req.user.viaApiToken
			? { success: true }
			: { success: true, token: signAccessToken(req.user.id, nextVersion) });
    } catch (error) {
        logger.error("Password change error:", error);
        res.status(500).json({ code: "generic", message: "Error changing password" });
    }
});

router.post("/2fa/setup", auth, async (req, res) => {
    try {
        const twoFactorRow = await getTwoFactorRow(req.user.id);
        if(twoFactorRow && twoFactorRow.enabled === 1) {
            return res.status(400).json({ message: "2FA already enabled" });
        }

        const [users] = await db.query("SELECT username, slug, email FROM users WHERE id = ? LIMIT 1", [req.user.id]);
        const user = users[0];
        if(!user) {
            return res.status(404).json({ message: "User not found" });
        }

        const secret = authenticator.generateSecret();
        const label = user.email || user.username || user.slug || "Modifold";
        const otpauth = authenticator.keyuri(label, "Modifold", secret);
        const now = Date.now();

        await db.query(
            "INSERT INTO user_two_factor (user_id, secret, enabled, created_at, updated_at) VALUES (?, ?, 0, ?, ?) ON DUPLICATE KEY UPDATE secret = IF(enabled = 0, VALUES(secret), secret), updated_at = IF(enabled = 0, VALUES(updated_at), updated_at), last_used_at = IF(enabled = 0, NULL, last_used_at)",
            [req.user.id, secret, now, now]
        );

        res.json({ secret, otpauth });
    } catch (error) {
        logger.error("2FA setup error:", error);
        res.status(500).json({ message: "Error creating 2FA setup" });
    }
});

router.post("/2fa/confirm", auth, async (req, res) => {
    try {
        const code = String(req.body?.code || "").replace(/\s+/g, "");
        if(!code) {
            return res.status(400).json({ message: "Code is required" });
        }

        const twoFactorRow = await getTwoFactorRow(req.user.id);
        if(!twoFactorRow?.secret) {
            return res.status(400).json({ message: "2FA setup not initialized" });
        }

        const isValid = authenticator.check(code, twoFactorRow.secret);
        if(!isValid) {
            return res.status(400).json({ message: "Invalid code" });
        }

        const now = Date.now();
        const [enabled] = await db.query(
            "UPDATE user_two_factor SET enabled = 1, enabled_at = ?, updated_at = ? WHERE user_id = ? AND BINARY secret = BINARY ?",
            [now, now, req.user.id, twoFactorRow.secret]
        );
        if(!enabled.affectedRows) {
            return res.status(409).json({ message: "2FA setup has changed" });
        }

        res.json({ enabled: true });
    } catch (error) {
        logger.error("2FA confirm error:", error);
        res.status(500).json({ message: "Error confirming 2FA" });
    }
});

router.post("/2fa/disable", auth, async (req, res) => {
    try {
        const code = String(req.body?.code || "").replace(/\s+/g, "");
        if(!code) {
            return res.status(400).json({ message: "Code is required" });
        }

        const twoFactorRow = await getTwoFactorRow(req.user.id);
        if(!isTwoFactorEnabled(twoFactorRow)) {
            return res.status(400).json({ message: "2FA is not enabled" });
        }

        const isValid = authenticator.check(code, twoFactorRow.secret);
        if(!isValid) {
            return res.status(400).json({ message: "Invalid code" });
        }

        const now = Date.now();
        const [disabled] = await db.query(
            "UPDATE user_two_factor SET enabled = 0, secret = NULL, updated_at = ? WHERE user_id = ? AND enabled = 1 AND BINARY secret = BINARY ?",
            [now, req.user.id, twoFactorRow.secret]
        );
        if(!disabled.affectedRows) {
            return res.status(409).json({ message: "2FA setup has changed" });
        }

        res.json({ enabled: false });
    } catch (error) {
        logger.error("2FA disable error:", error);
        res.status(500).json({ message: "Error disabling 2FA" });
    }
});

const readTwoFactorChallenge = async (req, res, next) => {
	const { token, code } = req.body || {};
	if(!token || !code) {
		return res.status(400).json({ message: "Token and code are required" });
	}
	try {
		const payload = verifyTwoFactorToken(token);
		if(!payload) {
			return res.status(401).json({ message: "Invalid 2FA token" });
		}
		req.twoFactorChallenge = payload;
		return next();
	} catch {
		return res.status(401).json({ message: "Invalid or expired 2FA token" });
	}
};

const twoFactorLoginLimiter = createRateLimiter({
	namespace: "two-factor-account",
	requestsPerMinute: 12,
	burstSize: 6,
	failClosed: true,
	getSubject: (req) => req.twoFactorChallenge.id,
});

router.post("/2fa/verify-login", readTwoFactorChallenge, twoFactorLoginLimiter, async (req, res) => {
    try {
        const { token, code } = req.body;
        const payload = req.twoFactorChallenge;
        if(!await isSessionCurrent(payload)) {
            return res.status(401).json({ message: "Invalid 2FA token" });
        }
        const userId = payload.id;
        const twoFactorRow = await getTwoFactorRow(userId);
        if(!isTwoFactorEnabled(twoFactorRow)) {
            return res.status(400).json({ message: "2FA is not enabled" });
        }

        const normalizedCode = String(code).replace(/\s+/g, "");
		const now = Date.now();
		const check = authenticator.clone({ epoch: now });
		const delta = /^\d{6}$/.test(normalizedCode) ? check.checkDelta(normalizedCode, twoFactorRow.secret) : null;
		if(delta === null) {
			return res.status(400).json({ message: "Invalid code" });
		}

		const challengeId = crypto.createHash("sha256").update(token).digest("hex");
		const consumed = await cacheClient.set(`two_factor_used:${challengeId}`, "1", {
			onlyIfAbsent: true,
			expires: Math.max(1, payload.exp - Math.floor(now / 1000)),
		});
		if(consumed !== "OK") {
			return res.status(401).json({ message: "Invalid or expired 2FA token" });
		}

		const stepMs = check.allOptions().step * 1000;
		const acceptedStep = (Math.floor(now / stepMs) + delta) * stepMs;
		const [updated] = await db.query(
			`UPDATE user_two_factor SET last_used_at = ? WHERE user_id = ? AND enabled = 1
			AND BINARY secret = BINARY ? AND (last_used_at IS NULL OR last_used_at < ?)`,
			[acceptedStep, userId, twoFactorRow.secret, acceptedStep]
		);
		if(!updated.affectedRows) {
			return res.status(400).json({ message: "Invalid code" });
		}

        const authToken = signAccessToken(userId, payload.session_version);
        res.json({ token: authToken, success: true });
    } catch (error) {
        logger.error("2FA login verify error:", error);
        res.status(500).json({ message: "Error verifying 2FA code" });
    }
});

module.exports = router;
