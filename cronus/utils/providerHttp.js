const MAX_JSON_BYTES = 256 * 1024;

const requestProviderJson = async (url, { method = "GET", headers: suppliedHeaders, body } = {}) => {
	const headers = new Headers(suppliedHeaders);
	if(!headers.has("Accept")) {
		headers.set("Accept", "application/json");
	}
	headers.set("User-Agent", "Modifold Cronus");
	if(body && !(body instanceof URLSearchParams)) {
		headers.set("Content-Type", "application/json");
		body = JSON.stringify(body);
	}

	const response = await fetch(url, {
		method, headers, body, redirect: "error", signal: AbortSignal.timeout(10000),
	});
	if(!response.ok) {
		await response.body?.cancel().catch(() => undefined);
		throw Object.assign(new Error(`Provider request failed (${response.status})`), { status: response.status });
	}

	const chunks = [];
	let size = 0;
	for await (const chunk of response.body || []) {
		size += chunk.length;
		if(size > MAX_JSON_BYTES) {
			throw new Error("Provider response exceeds the size limit");
		}
		chunks.push(chunk);
	}
	return { data: JSON.parse(Buffer.concat(chunks, size).toString("utf8")) };
};

module.exports = {
	getProviderJson: (url, options) => requestProviderJson(url, options),
	postProviderJson: (url, body, options) => requestProviderJson(url, { ...options, method: "POST", body }),
};