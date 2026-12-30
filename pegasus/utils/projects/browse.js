import { getEffectiveBrowseGameVersions, normalizeGameVersionBranches } from "../gameVersions.js";

export const DEFAULT_EXCLUDED_MOD_TAG = "Library";
export const RECOMMENDED_SORT_DEFAULT_ENABLED = true;
export const isLibraryTag = (tag) => typeof tag === "string" && tag.toLowerCase() === "library";

export function isRecommendedSortEnabled(flags) {
	return typeof flags?.recommendedSort === "boolean" ? flags.recommendedSort : RECOMMENDED_SORT_DEFAULT_ENABLED;
}

export function getDefaultBrowseSort(recommendedSortEnabled = RECOMMENDED_SORT_DEFAULT_ENABLED) {
	return recommendedSortEnabled ? "recommended" : "downloads";
}

export function parseQueryString(queryString, projectType, { recommendedSortEnabled = RECOMMENDED_SORT_DEFAULT_ENABLED } = {}) {
    const params = new URLSearchParams(queryString || "");
    const rawSort = params.get("sort");
    const allowedSorts = recommendedSortEnabled ? ["recommended", "downloads", "recent", "updated"] : ["downloads", "recent", "updated"];
    const defaultSort = getDefaultBrowseSort(recommendedSortEnabled);
    const rawPage = Number.parseInt(params.get("page"), 10);
    const gameVersions = normalizeGameVersionBranches(params.getAll("v"));
	const tags = [...new Set(params.getAll("c").filter(Boolean))];
	if(projectType === "mod" && params.get("libraries") === "only" && !tags.some(isLibraryTag)) {
		tags.push(DEFAULT_EXCLUDED_MOD_TAG);
	}

	const excludedTags = [...new Set(params.getAll("x").filter(Boolean))].filter((tag) => !tags.includes(tag));
	const useDefaultExcludeLibraries = projectType === "mod"
		&& params.get("libraries") !== "all"
		&& !tags.some(isLibraryTag)
		&& !excludedTags.some(isLibraryTag);

    return {
        tags,
		excludedTags,
		useDefaultExcludeLibraries,
        gameVersions,
		useDefaultGameVersions: projectType !== "world" && projectType !== "prefab" && gameVersions.length === 0 && params.get("versions") !== "all",
        sort: allowedSorts.includes(rawSort) ? rawSort : defaultSort,
        search: params.get("q") || "",
		dependencyProjectId: params.get("dependency") || "",
		dependencyType: ["required", "optional", "embedded"].includes(params.get("dependency_type")) ? params.get("dependency_type") : "required",
        page: Number.isFinite(rawPage) && rawPage > 0 ? rawPage : 1,
    };
}

export function buildQueryString({ sort, search, tags = [], excludedTags = [], useDefaultExcludeLibraries, gameVersions = [], useDefaultGameVersions, dependencyProjectId, dependencyType, page }, projectType, { recommendedSortEnabled = RECOMMENDED_SORT_DEFAULT_ENABLED } = {}) {
    const params = new URLSearchParams();
    const defaultSort = getDefaultBrowseSort(recommendedSortEnabled);
    const effectiveSort = !recommendedSortEnabled && sort === "recommended" ? defaultSort : sort;

    if(search) {
        params.set("q", search);
    }

    if(effectiveSort && effectiveSort !== defaultSort) {
        params.set("sort", effectiveSort);
    }

    if(page > 1) {
        params.set("page", String(page));
    }

    [...tags].sort().forEach((tag) => params.append("c", tag));

	[...excludedTags].sort().forEach((tag) => params.append("x", tag));

	if(projectType === "mod" && !useDefaultExcludeLibraries && !tags.some(isLibraryTag) && !excludedTags.some(isLibraryTag)) {
		params.set("libraries", "all");
	}

    [...gameVersions].sort().forEach((version) => params.append("v", version));

	if(projectType !== "world" && projectType !== "prefab" && !useDefaultGameVersions && gameVersions.length === 0) {
        params.set("versions", "all");
    }

	if(dependencyProjectId) {
		params.set("dependency", dependencyProjectId);
		params.set("dependency_type", dependencyType);
	}

    return params.toString();
}


export function getBrowseApiParams(state, projectType, gameVersions) {
	const effectiveVersions = getEffectiveBrowseGameVersions(state.gameVersions, gameVersions, { useDefault: state.useDefaultGameVersions });
	const tags = state.tags || [];
	const effectiveExcludedTags = [...(state.excludedTags || [])];
	if(projectType === "mod" && state.useDefaultExcludeLibraries && !state.search && !state.dependencyProjectId && !effectiveExcludedTags.some(isLibraryTag) && !tags.some(isLibraryTag)) {
		effectiveExcludedTags.push(DEFAULT_EXCLUDED_MOD_TAG);
	}

	const params = {
		type: projectType,
		sort: state.sort,
		search: state.search,
		tags: [...tags].sort().join(","),
		page: state.page,
		limit: 20,
	};
    
	if(effectiveExcludedTags.length) params.exclude_tags = [...effectiveExcludedTags].sort().join(",");
	
	if(projectType === "mod" && !state.useDefaultExcludeLibraries && !effectiveExcludedTags.some(isLibraryTag) && !tags.some(isLibraryTag)) {
		params.libraries = "include";
	}

	if(effectiveVersions.length) params.game_versions = [...effectiveVersions].sort().join(",");
	
	if(projectType === "mod" && state.dependencyProjectId) {
		params.dependency_project = state.dependencyProjectId;
		params.dependency_type = state.dependencyType;
	}

	return params;
}