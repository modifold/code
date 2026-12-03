export const SESSION_COOKIE = "authToken";

export function getBrowserSessionToken() {
	if(typeof document === "undefined") return null;

	const prefix = `${SESSION_COOKIE}=`;
	const cookie = document.cookie.split("; ").find((entry) => entry.startsWith(prefix));
	if(!cookie) return null;

	try {
		return decodeURIComponent(cookie.slice(prefix.length)) || null;
	} catch {
		return null;
	}
}

export function clearBrowserSession() {
	const secure = window.location.protocol === "https:" ? "; Secure" : "";
	document.cookie = `${SESSION_COOKIE}=; Path=/; Max-Age=0; SameSite=Lax${secure}`;
	const { hostname } = window.location;
	if(hostname === "modifold.com" || hostname.endsWith(".modifold.com")) {
		document.cookie = `${SESSION_COOKIE}=; Domain=modifold.com; Path=/; Max-Age=0; SameSite=Lax${secure}`;
	}
	
	try {
		localStorage.removeItem(SESSION_COOKIE);
	} catch {}
}

export function setBrowserSessionToken(token) {
	clearBrowserSession();
	const secure = window.location.protocol === "https:" ? "; Secure" : "";
	document.cookie = `${SESSION_COOKIE}=${encodeURIComponent(token)}; Path=/; Max-Age=2592000; SameSite=Lax${secure}`;
}