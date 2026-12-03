import axios from "axios";
import { getBrowserSessionToken } from "../auth/sessionCookies";

const apiBase = process.env.NEXT_PUBLIC_API_BASE;

function resolveApiUrl(path) {
	if(typeof path !== "string" || !path.startsWith("/") || /^\/[\\/]/.test(path)) {
		throw new TypeError("Expected a relative Cronus API path");
	}
	const url = new URL(`${apiBase}${path}`);
	if(url.origin !== new URL(apiBase).origin) throw new TypeError("Unexpected Cronus API origin");
	return url;
}

function applySession(headers) {
	const token = getBrowserSessionToken();
	if(token && !headers.has("Authorization")) headers.set("Authorization", `Bearer ${token}`);
	return Boolean(token || headers.has("Authorization"));
}

export async function apiFetch(path, options = {}) {
	const url = resolveApiUrl(path);
	const headers = new Headers(options.headers);
	const authenticated = applySession(headers);
	return fetch(url, { ...options, headers, ...(authenticated ? { cache: "no-store" } : {}) });
}

export const apiClient = axios.create({
	baseURL: apiBase,
	headers: { Accept: "application/json" },
});

apiClient.interceptors.request.use((config) => {
	config.url = resolveApiUrl(config.url).href;
	config.baseURL = undefined;
	applySession(config.headers);
	return config;
});

export const getErrorStatus = (error) => error?.response?.status;