import { cache } from "react";
import { serverApiFetch } from "@/utils/api/server";
import VersionPage from "@/components/pages/VersionPage";
import { notFound } from "next/navigation";
import { fetchGameVersionItems } from "@/utils/gameVersions/server";
import { getProjectForRequest } from "@/utils/projects/server";
import { getProjectMetadata } from "@/utils/projects/metadata";

const serverApiBase = process.env.API_BASE || process.env.NEXT_PUBLIC_API_BASE;

const getVersion = cache(async (slug, versionNumber, authToken) => {
    const response = await serverApiFetch(`${serverApiBase}/projects/${encodeURIComponent(slug)}/version/${encodeURIComponent(versionNumber)}`, {
        headers: authToken ? { Authorization: `Bearer ${authToken}` } : {},
        cache: "no-store",
    });
	if(response.status === 404) notFound();
	if(!response.ok) throw new Error(`Could not load version: HTTP ${response.status}`);

	return response.json();
});

export async function generateMetadata({ params }) {
    const { slug, version_number } = await params;
    const { project, authToken } = await getProjectForRequest(slug);
    const version = await getVersion(slug, version_number, authToken);
	return getProjectMetadata(project, `/version/${encodeURIComponent(version.id)}`, {
		title: version.version_number || version.id,
		description: version.changelog,
		index: !version.moderation_status || version.moderation_status === "approved",
	});
}

export default async function Page({ params }) {
    const { slug, version_number } = await params;
	const { project, authToken } = await getProjectForRequest(slug);

    const version = await getVersion(slug, version_number, authToken);

    const [settingsAccessRes, gameVersions] = await Promise.all([
        authToken ? serverApiFetch(`${serverApiBase}/projects/${encodeURIComponent(slug)}/settings`, {
            headers: { Authorization: `Bearer ${authToken}` },
        }) : null,
        fetchGameVersionItems(),
    ]);
    const canEditVersion = Boolean(settingsAccessRes?.ok);

	return <VersionPage project={project} version={version} authToken={Boolean(authToken)} gameVersions={gameVersions} canEditVersion={canEditVersion} />;
}