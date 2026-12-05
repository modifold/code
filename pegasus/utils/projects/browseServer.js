import "server-only";
import { cookies } from "next/headers";
import { getServerApiBase, serverApiFetch } from "@/utils/api/server";
import { getBrowseApiParams, parseQueryString } from "./browse";
import { fetchGameVersionItems } from "@/utils/gameVersions/server";

async function fetchBrowseResource(path, revalidate) {
	try {
		const response = await serverApiFetch(`${getServerApiBase()}${path}`, { next: { revalidate } });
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
	const apiParams = getBrowseApiParams(parseQueryString(query, projectType), projectType, gameVersions);
	const [data, tagData] = await Promise.all([
		fetchBrowseResource(`/projects?${new URLSearchParams(apiParams)}`, 60),
		tags,
	]);

	return {
		projectType,
		initialData: data ? {
			projects: Array.isArray(data.projects) ? data.projects : [],
			totalPages: data.totalPages || 1,
			apiKey: JSON.stringify(apiParams),
			timestamp: Date.now(),
		} : null,
		initialCardView: cookieStore.get(`browse_card_view_${projectType}`)?.value === "media" ? "media" : "list",
		tags: Array.isArray(tagData?.tags) ? tagData.tags : [],
		gameVersions,
	};
}