const { isIP } = require("node:net");

const getRequestIpAddress = (req) => {
	const address = req.ip || req.socket?.remoteAddress;
	if(!isIP(address)) {
		return null;
	}
	return address.replace(/^::ffff:(?=\d)/i, "");
};

const getRequestCountryCode = (req) => {
	const trustProxy = req.app?.get("trust proxy fn");
	if(process.env.CLOUDFLARE_INTEGRATION !== "true" || !trustProxy?.(req.socket?.remoteAddress, 0)) {
		return null;
	}
	const value = req.get("cf-ipcountry")?.trim().toLowerCase();
	return /^[a-z]{2}$/.test(value) ? value : null;
};

module.exports = { getRequestCountryCode, getRequestIpAddress };