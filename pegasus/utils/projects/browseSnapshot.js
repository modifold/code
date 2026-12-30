const STORAGE_KEY = "modifold:browse-snapshots:v1";
const MAX_SNAPSHOTS = 12;

export function getBrowseSnapshot(scope) {
	if(typeof window === "undefined") return undefined;

	try {
		const entries = JSON.parse(sessionStorage.getItem(STORAGE_KEY) || "[]");
		return entries.find(([key]) => key === scope)?.[1];
	} catch {}
}

export function setBrowseSnapshot(scope, recommendation) {
	try {
		const entries = JSON.parse(sessionStorage.getItem(STORAGE_KEY) || "[]");
		const remaining = entries.filter(([key]) => key !== scope).slice(0, MAX_SNAPSHOTS - 1);
		sessionStorage.setItem(STORAGE_KEY, JSON.stringify([[scope, recommendation], ...remaining]));
	} catch {}
}