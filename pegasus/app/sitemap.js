import { connection } from "next/server";
import { getServerApiBase, serverApiFetch } from "@/utils/api/server";
import { DEFAULT_LOCALE } from "@/i18n/locale";
import { getNewsIndex } from "@/utils/news/server";
import { getProjectPath } from "@/utils/projectRoutes";

const indexPaths = ["/", "/launcher", "/discover", "/mods", "/modpacks", "/prefabs", "/worlds", "/blog", "/jams"];

async function getProjectEntries() {
	const entries = new Map();
	const apiUrl = new URL(`${getServerApiBase()}/projects`);
	apiUrl.search = new URLSearchParams({ sort: "recent", limit: "50" });
	const signal = AbortSignal.timeout(25_000);

	for(;;) {
		const response = await serverApiFetch(apiUrl, { signal, next: { revalidate: 300 } });
		if(!response.ok) throw new Error(`Could not load projects for sitemap: HTTP ${response.status}`);

		const { projects, pagination } = await response.json();
		if(!Array.isArray(projects) || typeof pagination?.hasMore !== "boolean") {
			throw new Error("Invalid project catalog response for sitemap");
		}

		for(const project of projects) {
			const path = getProjectPath(project);
			if(!path) continue;
			const url = `https://modifold.com${path}`;
			const updatedAt = project.updated_at ? new Date(project.updated_at) : null;
			entries.set(url, {
				url,
				...(updatedAt && Number.isFinite(updatedAt.getTime()) ? { lastModified: updatedAt } : {}),
			});
		}

		if(!pagination.hasMore) return [...entries.values()];

		const cursor = pagination.nextCursor;
		if(!cursor || cursor === apiUrl.searchParams.get("cursor")) {
			throw new Error("Invalid project catalog cursor for sitemap");
		}
		apiUrl.searchParams.set("cursor", cursor);
	}
}

export default async function sitemap() {
	await connection();
	const [{ articles }, projects] = await Promise.all([getNewsIndex(DEFAULT_LOCALE), getProjectEntries()]);
	const entries = [
		...indexPaths.map((path) => ({ url: `https://modifold.com${path}` })),
		...articles.map(({ slug }) => ({ url: `https://modifold.com${slug}` })),
		...projects,
	];
	if(entries.length > 50_000) throw new Error("Sitemap exceeds the 50,000 URL limit");

	return entries;
}