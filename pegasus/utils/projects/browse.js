import { getEffectiveBrowseGameVersions, normalizeGameVersionBranches } from "../gameVersions.js";

export function parseQueryString(queryString, projectType) {
    const params = new URLSearchParams(queryString || "");
    const rawSort = params.get("sort");
    const rawPage = Number.parseInt(params.get("page"), 10);
    const gameVersions = normalizeGameVersionBranches(params.getAll("v"));

    return {
        tags: params.getAll("c"),
        gameVersions,
		useDefaultGameVersions: projectType !== "world" && projectType !== "prefab" && gameVersions.length === 0 && params.get("versions") !== "all",
        sort: ["downloads", "recent", "updated"].includes(rawSort) ? rawSort : "downloads",
        search: params.get("q") || "",
		dependencyProjectId: params.get("dependency") || "",
		dependencyType: ["required", "optional", "embedded"].includes(params.get("dependency_type")) ? params.get("dependency_type") : "required",
        page: Number.isFinite(rawPage) && rawPage > 0 ? rawPage : 1,
    };
}

export function buildQueryString({ sort, search, tags, gameVersions, useDefaultGameVersions, dependencyProjectId, dependencyType, page }, projectType) {
    const params = new URLSearchParams();

    if(search) {
        params.set("q", search);
    }

    if(sort && sort !== "downloads") {
        params.set("sort", sort);
    }

    if(page > 1) {
        params.set("page", String(page));
    }

    [...tags].sort().forEach((tag) => params.append("c", tag));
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
	const params = {
		type: projectType,
		sort: state.sort,
		search: state.search,
		tags: [...state.tags].sort().join(","),
		page: state.page,
		limit: 20,
	};
    
	if(effectiveVersions.length) params.game_versions = [...effectiveVersions].sort().join(",");
	if(projectType === "mod" && state.dependencyProjectId) {
		params.dependency_project = state.dependencyProjectId;
		params.dependency_type = state.dependencyType;
	}

	return params;
}