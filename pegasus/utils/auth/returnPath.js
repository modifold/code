const BASE_URL = "https://return-path.invalid";

export function getSafeReturnPath(value) {
	if(typeof value !== "string" || !value.startsWith("/") || value.startsWith("//")) {
		return "/";
	}

	try {
		const url = new URL(value, BASE_URL);
		return url.origin === BASE_URL ? value : "/";
	} catch {
		return "/";
	}
}