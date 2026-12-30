import "server-only";
import { getRequestSessionToken } from "@/utils/auth/requestSession";
import { getViewerForRequest } from "@/utils/auth/server";
import { cookies } from "next/headers";
import { getServerApiBase, serverApiFetch } from "@/utils/api/server";
import { getBrowseApiParams, isRecommendedSortEnabled, parseQueryString } from "./browse";
import { parseFeatureFlagsCookieValue } from "@/utils/featureFlags";
import { parseRecProfile, REC_COOKIE_NAME, serializeRecParams } from "./tasteProfile";
import { fetchGameVersionItems } from "@/utils/gameVersions/server";

async function fetchBrowseResource(path, revalidate, token, noStore = false) {
	try {
		const response = await serverApiFetch(`${getServerApiBase()}${path}`, {
			...(noStore ? { cache: "no-store" } : { next: { revalidate } }),
			headers: token ? { Authorization: `Bearer ${token}` } : {},
		});
		
		if(response.ok) {
			return await response.json();
		}
	} catch (error) {
		console.error("Could not load catalog data", path.split("?")[0], error.name);
	}
	
	return null;
}

export async function getBrowsePageData(projectType, searchParams) {
	const versions = fetchGameVersionItems();
	const tags = fetchBrowseResource(`/tags/${projectType}`, 300);
	const [cookieStore, params, gameVersions] = await Promise.all([cookies(), searchParams, versions]);
	const query = new URLSearchParams(Object.entries(params || {}).flatMap(([key, value]) => (
		(Array.isArray(value) ? value : [value]).filter(Boolean).map((part) => [key, part])
	)));
	const featureFlags = parseFeatureFlagsCookieValue(cookieStore.get("featureFlags")?.value);
	const recommendedSortEnabled = isRecommendedSortEnabled(featureFlags);
	const apiParams = getBrowseApiParams(parseQueryString(query, projectType, { recommendedSortEnabled }), projectType, gameVersions);
	const token = await getRequestSessionToken(cookieStore);
	const recParams = apiParams.sort === "recommended" && !apiParams.search
		? serializeRecParams(parseRecProfile(cookieStore.get(REC_COOKIE_NAME)?.value))
		: {};
	const requestParams = { ...apiParams, ...recParams };
	const isPersonalized = Boolean(token || recParams.taste || recParams.skipped);
	const [data, tagData, { user }] = await Promise.all([
		fetchBrowseResource(`/projects?${new URLSearchParams(requestParams)}`, 60, token, isPersonalized),
		tags,
		getViewerForRequest(),
	]);

	return {
		projectType,
		initialData: data ? {
			projects: Array.isArray(data.projects) ? data.projects : [],
			recommendation: data.pagination?.snapshot ? { snapshot: data.pagination.snapshot, recParams } : null,
			totalPages: data.totalPages || 1,
			apiKey: JSON.stringify(apiParams),
			viewerId: user?.id,
			timestamp: Date.now(),
		} : null,
		initialCardView: cookieStore.get(`browse_card_view_${projectType}`)?.value === "media" ? "media" : "list",
		recommendedSortEnabled,
		tags: Array.isArray(tagData?.tags) ? tagData.tags : [],
		gameVersions,
	};
}