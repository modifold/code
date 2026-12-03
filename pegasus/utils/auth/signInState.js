import { getSafeReturnPath } from "./returnPath";

const KEY = "modifold:sign-in-state";
const CALLBACK_PATH = "/auth/callback";
const MAX_AGE = 10 * 60 * 1000;

export function createSignInState(provider, returnPath) {
	const nonce = crypto.randomUUID();
	sessionStorage.setItem(KEY, JSON.stringify({
		provider,
		nonce,
		returnPath: getSafeReturnPath(returnPath),
		expires: Date.now() + MAX_AGE,
	}));
	
	return `${CALLBACK_PATH}?state=${nonce}`;
}

export function consumeSignInState(callbackPath, { telegramFragment = false } = {}) {
	try {
		const pending = JSON.parse(sessionStorage.getItem(KEY) || "null");
		if(!pending || pending.expires <= Date.now()) return null;

		if(telegramFragment) {
			if(pending.provider !== "telegram") return null;
		} else {
			const url = new URL(getSafeReturnPath(callbackPath), "https://return-path.invalid");
			if(url.pathname !== CALLBACK_PATH || url.searchParams.get("state") !== pending.nonce) return null;
		}

		sessionStorage.removeItem(KEY);
		return getSafeReturnPath(pending.returnPath);
	} catch {
		return null;
	}
}