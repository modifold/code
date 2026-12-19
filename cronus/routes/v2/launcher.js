const express = require("express");

const { clickhouse, hasClickHouseConfig } = require("../../config/clickhouse");
const { createLogger } = require("../../packages/shared/logger");
const { getRequestCountryCode } = require("../../utils/clientIp");

const logger = createLogger("launcher-telemetry");
const router = express.Router();

const UUID_V4_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const APP_VERSION_RE = /^[0-9A-Za-z._+-]{1,32}$/;
const ARCH_RE = /^[0-9A-Za-z_-]{1,24}$/;
const CHANNEL_RE = /^[0-9A-Za-z.-]{0,40}$/;
const GAME_VERSION_RE = /^[0-9A-Za-z._+-]{0,40}$/;
const LOCALE_RE = /^[A-Za-z_-]{0,16}$/;
const ALLOWED_OS = new Set(["macos", "windows", "linux", "unknown"]);
const ALLOWED_STATES = new Set(["idle", "playing"]);

const parseHeartbeatPayload = (body) => {
	const data = body && typeof body === "object" ? body : {};
	const installId = String(data.installId || "").trim();
	const appVersion = String(data.appVersion || "").trim();
	const os = String(data.os || "").trim().toLowerCase();
	const arch = String(data.arch || "").trim();
	const state = String(data.state || "").trim().toLowerCase();
	const channel = String(data.channel || "").trim();
	const gameVersion = String(data.gameVersion || "").trim();
	const locale = String(data.locale || "").trim();

	if(!UUID_V4_RE.test(installId)) {
		return { error: "Invalid installId" };
	}
	
	if(!APP_VERSION_RE.test(appVersion)) {
		return { error: "Invalid appVersion" };
	}

	if(!ALLOWED_OS.has(os)) {
		return { error: "Invalid os" };
	}

	if(!ARCH_RE.test(arch)) {
		return { error: "Invalid arch" };
	}

	if(!ALLOWED_STATES.has(state)) {
		return { error: "Invalid state" };
	}

	if(!CHANNEL_RE.test(channel)) {
		return { error: "Invalid channel" };
	}

	if(!GAME_VERSION_RE.test(gameVersion)) {
		return { error: "Invalid gameVersion" };
	}

	if(!LOCALE_RE.test(locale)) {
		return { error: "Invalid locale" };
	}

	return {
		payload: {
			install_id: installId.toLowerCase(),
			app_version: appVersion,
			os,
			arch,
			state,
			channel,
			game_version: gameVersion,
			locale,
		},
	};
};

router.post("/heartbeat", async (req, res) => {
	const { error, payload } = parseHeartbeatPayload(req.body);
	if(error) {
		return res.status(400).json({ message: error });
	}

	if(!hasClickHouseConfig || !clickhouse) {
		return res.status(202).json({ ok: true, recorded: false });
	}

	const countryCode = getRequestCountryCode(req) || "";

	try {
		await clickhouse.insert({
			table: "launcher_heartbeats",
			values: [{
				...payload,
				country_code: countryCode,
			}],
			format: "JSONEachRow",
		});
		return res.status(204).end();
	} catch(insertError) {
		logger.warn({ event: "launcher_heartbeat_insert_failed", error: insertError }, "Failed to record launcher heartbeat");
		return res.status(503).json({ code: "telemetry_unavailable" });
	}
});

module.exports = router;