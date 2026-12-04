const { createHash, createHmac, timingSafeEqual } = require("node:crypto");
const { cacheClient } = require("../config/cache");

const ttl = 300;

const consumeTelegramData = async (data, botToken, now = Date.now()) => {
	const timestamp = Number(data?.auth_date);
	const age = Math.floor(now / 1000) - timestamp;
	if(!botToken || !data?.id || !Number.isSafeInteger(timestamp) || age < -30 || age >= ttl || typeof data.hash !== "string" || !/^[a-f0-9]{64}$/.test(data.hash)) {
		return false;
	}
	const fields = Object.entries(data).filter(([key]) => key !== "hash").sort(([a], [b]) => a < b ? -1 : Number(a !== b));
	if(fields.some(([key, value]) => !/^[a-z_]+$/.test(key) || !["string", "number"].includes(typeof value) || /[\r\n]/.test(String(value)))) {
		return false;
	}
	const checkString = fields.map(([key, value]) => `${key}=${value}`).join("\n");
	const secret = createHash("sha256").update(botToken).digest();
	const expected = createHmac("sha256", secret).update(checkString).digest();
	if(!timingSafeEqual(expected, Buffer.from(data.hash, "hex"))) {
		return false;
	}
	const used = await cacheClient.set(`oauth_telegram_used:${data.hash}`, "1", { onlyIfAbsent: true, expires: ttl - age });
	return used === "OK";
};

module.exports = { consumeTelegramData };