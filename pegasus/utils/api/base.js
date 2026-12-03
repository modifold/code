export function normalizeApiBase(value) {
	const url = new URL(value);
	if(!["http:", "https:"].includes(url.protocol) || url.username || url.password || url.search || url.hash) {
		throw new TypeError("Expected an HTTP(S) API base without credentials, query or fragment");
	}

	return url.href.replace(/\/+$/, "");
}