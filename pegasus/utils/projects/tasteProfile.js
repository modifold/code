export const REC_COOKIE_NAME = "mf_rec";

const MAX_TASTE_TAGS = 10;
const MAX_SKIPPED_IDS = 24;
const MAX_SKIP_COUNT = 6;
const COOKIE_MAX_AGE_SECS = 60 * 60 * 24 * 14;
const DECAY_STEP = 0.92;

function normalizeTags(tags) {
	if(Array.isArray(tags)) {
		return tags.map((tag) => String(tag || "").trim()).filter(Boolean);
	}
	
	if(typeof tags === "string") {
		return tags.split(",").map((tag) => tag.trim()).filter(Boolean);
	}

	return [];
}

export function parseRecProfile(raw) {
	if(!raw || typeof raw !== "string") {
		return { t: {}, s: {} };
	}

	try {
		const decoded = raw.includes("%") ? decodeURIComponent(raw) : raw;
		const parsed = JSON.parse(decoded);
		const t = {};
		const s = {};

		if(parsed?.t && typeof parsed.t === "object") {
			for(const [tag, weight] of Object.entries(parsed.t)) {
				const key = String(tag || "").trim();
				const num = Number(weight);
				if(key && key.length <= 64 && Number.isFinite(num) && num > 0.05) {
					t[key] = Math.min(num, 10);
				}
			}
		}

		if(parsed?.s && typeof parsed.s === "object") {
			for(const [id, count] of Object.entries(parsed.s)) {
				const key = String(id || "").trim();
				const num = Math.floor(Number(count));
				if(key && key.length <= 64 && /^[a-zA-Z0-9_-]+$/.test(key) && num >= 1) {
					s[key] = Math.min(num, MAX_SKIP_COUNT);
				}
			}
		}

		return { t, s };
	} catch {
		return { t: {}, s: {} };
	}
}

export function serializeRecParams(profile) {
	if(!profile) return {};
	const params = {};
	const tagEntries = Object.entries(profile.t || {})
		.sort((a, b) => b[1] - a[1])
		.slice(0, MAX_TASTE_TAGS);
	
	if(tagEntries.length > 0) {
		const max = tagEntries[0][1] || 1;
		params.taste = tagEntries
			.map(([tag, weight]) => `${tag}:${Math.max(0.1, Math.min(1, weight / max)).toFixed(2)}`)
			.join(",");
	}

	const skippedEntries = Object.entries(profile.s || {}).slice(-MAX_SKIPPED_IDS);
	
		if(skippedEntries.length > 0) {
		params.skipped = skippedEntries
			.map(([id, count]) => `${id}:${Math.min(MAX_SKIP_COUNT, Math.max(1, count))}`)
			.join(",");
	}

	return params;
}

function readClientProfile() {
	if(typeof document === "undefined") return { t: {}, s: {} };
	
	try {
		const prefix = `${REC_COOKIE_NAME}=`;
		const match = document.cookie.split("; ").find((part) => part.startsWith(prefix));
		return parseRecProfile(match ? match.slice(prefix.length) : "");
	} catch {
		return { t: {}, s: {} };
	}
}

function writeClientProfile(profile) {
	if(typeof document === "undefined") return;

	try {
		const trimmedTags = Object.fromEntries(
			Object.entries(profile.t || {})
				.filter(([, w]) => w >= 0.1)
				.sort((a, b) => b[1] - a[1])
				.slice(0, MAX_TASTE_TAGS)
				.map(([k, v]) => [k, Number(v.toFixed(2))])
		);

		const trimmedSkips = Object.fromEntries(
			Object.entries(profile.s || {}).slice(-MAX_SKIPPED_IDS)
		);

		const encoded = encodeURIComponent(JSON.stringify({ t: trimmedTags, s: trimmedSkips }));
		document.cookie = `${REC_COOKIE_NAME}=${encoded}; path=/; max-age=${COOKIE_MAX_AGE_SECS}; samesite=lax`;
	} catch {}
}

export function getClientRecParams() {
	return serializeRecParams(readClientProfile());
}

/* records a card scroll-past without click in the local recommendation profile */
export function recordLocalSkip(projectId) {
	const id = String(projectId || "").trim();
	if(!id || !/^[a-zA-Z0-9_-]+$/.test(id)) return;
	const profile = readClientProfile();
	const prev = Number(profile.s[id]) || 0;
	delete profile.s[id];
	profile.s[id] = Math.min(MAX_SKIP_COUNT, prev + 1);
	writeClientProfile(profile);
}

/* records interest from a click, view, download, or like and clears the skip penalty */
export function recordLocalEngagement(project, weight = 0.45) {
	if(!project) return;
	const profile = readClientProfile();
	const id = String(project.id || "").trim();
	if(id && profile.s[id]) {
		delete profile.s[id];
	}

	const tags = normalizeTags(project.tags);
	if(tags.length > 0) {
		for(const key of Object.keys(profile.t)) {
			profile.t[key] = profile.t[key] * DECAY_STEP;
		}

		for(const tag of tags) {
			profile.t[tag] = Math.min(10, (profile.t[tag] || 0) + weight);
		}
	}

	writeClientProfile(profile);
}