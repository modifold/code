const crypto = require("crypto");
const { Readable } = require("node:stream");
const { processImage, readImageStream } = require("./images");
const { getPublicUrl, uploadBuffer } = require("./fileHosting");

const PROVIDER_HOSTS = {
	discord: new Set(["cdn.discordapp.com", "media.discordapp.net"]),
	github: new Set(["avatars.githubusercontent.com", "avatars.github.com", "github.com"]),
	telegram: new Set(["t.me", "telegram.org"]),
};

const importSocialAvatar = async ({ userId, provider, sourceUrl }) => {
	if(!sourceUrl) {
		return null;
	}

	const signal = AbortSignal.timeout(10000);
	let url = new URL(sourceUrl);
	let response;
	for(let hop = 0; hop <= 3; hop += 1) {
		const host = url.hostname;
		const allowed = PROVIDER_HOSTS[provider]?.has(host) || (provider === "telegram" && /^cdn\d+\.telesco\.pe$/.test(host));
		if(!allowed || url.protocol !== "https:" || url.port || url.username || url.password) {
			throw new Error("Unsupported avatar origin");
		}
		response = await fetch(url, { redirect: "manual", signal, headers: { Accept: "image/*" } });
		if(response.status < 300 || response.status >= 400) {
			break;
		}
		await response.body?.cancel();
		url = new URL(response.headers.get("location") || "", url);
	}

	if(!response?.ok || !response.body) {
		await response?.body?.cancel().catch(() => undefined);
		throw new Error("Social avatar request failed");
	}

	const buffer = await readImageStream(Readable.fromWeb(response.body, { signal }), 5 * 1024 * 1024);
	const image = await processImage(buffer, {
		flattenAnimation: true,
		resize: { width: 512, height: 512, fit: "inside", withoutEnlargement: true },
	});
	const objectKey = "users/" + userId + "/avatar/" + provider + "-" + crypto.randomBytes(6).toString("hex") + ".webp";

	await uploadBuffer({
		key: objectKey,
		body: image.buffer,
		contentType: image.mimeType,
		signal,
	});

	return getPublicUrl(objectKey);
};

module.exports = {
	importSocialAvatar,
};