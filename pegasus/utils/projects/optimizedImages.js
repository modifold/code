export const OPTIMIZED_IMAGE_HOSTS = ["cdn.modifold.com", "api.modifold.com", "staging-api.modifold.com", "media.modifold.com", "modifold.com"];

export function shouldOptimizeProjectImage(src) {
	if(typeof src !== "string") {
		return false;
	}
	if(src.startsWith("/") && !src.startsWith("//")) {
		return !src.includes("?");
	}

	try {
		const url = new URL(src);
		return url.protocol === "https:" && !url.port && OPTIMIZED_IMAGE_HOSTS.includes(url.hostname);
	} catch {
		return false;
	}
}