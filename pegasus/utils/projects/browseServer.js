import "server-only";
import { cache } from "react";
import { cookies } from "next/headers";
import { getTranslations } from "next-intl/server";
import { getPageMetadata } from "@/utils/metadata";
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

function getBrowseState(params, projectType) {
	const query = new URLSearchParams(Object.entries(params || {}).flatMap(([key, value]) => (
		(Array.isArray(value) ? value : [value]).filter(Boolean).map((part) => [key, part])
	)));
	return parseQueryString(query, projectType);
}

export async function getBrowseMetadata(path, projectType, searchParams) {
	const [t, params] = await Promise.all([getTranslations("CatalogMetadata"), searchParams]);
	const { page, sort, search, tags, gameVersions, useDefaultGameVersions, dependencyProjectId } = getBrowseState(params, projectType);
	const isModCatalog = projectType === "mod" || projectType === "modpack";
	const hasFilters = sort !== "downloads" || search || tags.length > 0 || gameVersions.length > 0
		|| (isModCatalog && !useDefaultGameVersions) || (projectType === "mod" && dependencyProjectId);
	const isOutOfRange = !hasFilters && page > 1
		&& page > (await getBrowsePageData(projectType, searchParams)).initialData?.totalPages;
	const title = t(`${projectType}.title`);

	return getPageMetadata({
		path: page > 1 ? `${path}?page=${page}` : path,
		title: page > 1 ? t("pageTitle", { title, page }) : title,
		description: page > 1 ? null : t(`${projectType}.description`),
		robots: hasFilters || isOutOfRange ? { index: false, follow: true } : undefined,
		canonical: !hasFilters && !isOutOfRange,
	});
}

export const getBrowsePageData = cache(async (projectType, searchParams) => {
	const versions = fetchGameVersionItems();
	const tags = fetchBrowseResource(`/tags/${projectType}`, 300);
	const [cookieStore, params, gameVersions] = await Promise.all([cookies(), searchParams, versions]);
	const apiParams = getBrowseApiParams(getBrowseState(params, projectType), projectType, gameVersions);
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
});