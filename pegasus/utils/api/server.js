import "server-only";
import { normalizeApiBase } from "./base";

export const getServerApiBase = () => normalizeApiBase(process.env.API_BASE || process.env.NEXT_PUBLIC_API_BASE || "https://api.modifold.com");

export function serverApiFetch(input, options = {}) {
	const { timeout, signal, ...init } = options;
	const base = getServerApiBase();
	const target = new URL(input, base);
	const headers = new Headers(init.headers);
	if(!headers.has("Accept")) {
		headers.set("Accept", "application/json");
	}

	if(headers.has("Authorization")) {
		init.cache = "no-store";
		delete init.next;
	}

	const rateLimitKey = process.env.RATE_LIMIT_IGNORE_KEY?.trim();
	const trustedApi = target.origin === new URL(base).origin;
	headers.delete("x-ratelimit-key");
	if(trustedApi && rateLimitKey) {
		headers.set("x-ratelimit-key", rateLimitKey);
	}

	const timeoutSignal = timeout ? AbortSignal.timeout(timeout) : undefined;
	const requestSignal = signal && timeoutSignal ? AbortSignal.any([signal, timeoutSignal]) : signal || timeoutSignal;

	return fetch(target, {
		...init,
		headers,
		...(trustedApi && rateLimitKey ? { redirect: "manual" } : {}),
		...(requestSignal ? { signal: requestSignal } : {}),
	});
}