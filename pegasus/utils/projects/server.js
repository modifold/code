import { getRequestSessionToken } from "@/utils/auth/requestSession";
import { cache } from "react";
import { after } from "next/server";
import { forbidden, notFound } from "next/navigation";
import { cookies } from "next/headers";
import { getServerApiBase, serverApiFetch } from "@/utils/api/server";

const serverApiBase = getServerApiBase();

const getAuthorizedFetchOptions = (authToken, cacheOptions) => authToken ? {
    headers: {
        Accept: "application/json",
        Authorization: `Bearer ${authToken}`,
    },
    cache: "no-store",
} : {
    headers: { Accept: "application/json" },
    ...cacheOptions,
};

export const getProjectTypeTitle = (projectType) => ({
    mod: "Hytale Mod",
    modpack: "Hytale Modpack",
    world: "Hytale World",
	prefab: "Hytale Prefab",
})[projectType] || "Hytale Project";

export const getApplicationCategory = (projectType) => ({
    mod: "Game Mod",
    modpack: "Modpack",
    world: "Game Map",
	prefab: "Game Asset",
})[projectType] || String(projectType || "project").replace("_", " ").replace(/\b\w/g, (letter) => letter.toUpperCase());

export const getProjectBySlug = cache(async (slug, authToken = "", versionsLimit = 100, versionsOffset = 0) => {
	let response;
	const query = new URLSearchParams({
		versions_limit: String(versionsLimit),
		versions_offset: String(versionsOffset),
	});

	try {
		response = await serverApiFetch(`${serverApiBase}/projects/${slug}?${query}`, getAuthorizedFetchOptions(authToken, {
			next: { revalidate: 60, tags: [`project:${slug}`] },
		}));
	} catch (error) {
		throw new Error(`Could not load project ${slug}`, { cause: error });
	}

	if(response.status === 403) {
		forbidden();
	}

	if(response.status === 404) {
		notFound();
	}

	if(!response.ok) {
		throw new Error(`Could not load project ${slug}: API returned ${response.status}`);
	}

	return response.json();
});

export const getProjectSettingsForRequest = cache(async (slug) => {
	const cookieStore = await cookies();
	const authToken = (await getRequestSessionToken(cookieStore)) || "";

	if(!authToken) {
		return { project: null, authToken, status: 401 };
	}

	let response;
	try {
		response = await serverApiFetch(`${serverApiBase}/projects/${slug}/settings`, {
			headers: { Authorization: `Bearer ${authToken}` },
			cache: "no-store",
		});
	} catch (error) {
		throw new Error(`Could not load project settings for ${slug}`, { cause: error });
	}

	if(response.status === 404) {
		notFound();
	}

	if(response.status === 401 || response.status === 403) {
		return { project: null, authToken, status: response.status };
	}

	if(!response.ok) {
		throw new Error(`Could not load project settings for ${slug}: API returned ${response.status}`);
	}

	return {
		project: await response.json(),
		authToken,
		status: response.status,
	};
});

export const getProjectForRequest = cache(async (slug, versionsLimit = 0, versionsOffset = 0) => {
	const cookieStore = await cookies();
	const authToken = (await getRequestSessionToken(cookieStore)) || "";
	const project = await getProjectBySlug(slug, authToken, versionsLimit, versionsOffset);

	return { project, authToken };
});

export const getProjectWiki = cache(async (slug, authToken, pageSlug = "") => {
	const path = `/projects/${encodeURIComponent(slug)}/wiki${pageSlug ? `/${encodeURIComponent(pageSlug)}` : ""}`;
	const response = await serverApiFetch(`${serverApiBase}${path}`, getAuthorizedFetchOptions(authToken, { cache: "no-store" }));
	if(response.status === 404) notFound();
	if(!response.ok) throw new Error(`Could not load project wiki: HTTP ${response.status}`);

	const data = await response.json();
	if(!data.page) notFound();
	return data;
});

export const recordProjectView = (slug, requestHeaders) => {
	const purpose = requestHeaders.get("sec-purpose") || requestHeaders.get("purpose") || "";
	if(purpose.includes("prefetch") || requestHeaders.has("next-router-prefetch") || requestHeaders.has("next-router-segment-prefetch")) {
		return;
	}

	const xff = requestHeaders.get("x-forwarded-for");
	const clientIp = (xff?.split(",")[0] || requestHeaders.get("x-real-ip") || "").trim();
	after(() => (
        serverApiFetch(`${serverApiBase}/projects/${encodeURIComponent(slug)}/view`, {
            method: "POST",
            headers: {
                ...(clientIp ? { "x-forwarded-for": clientIp } : {}),
            },
            cache: "no-store",
        }).catch(console.error)
    ));
};