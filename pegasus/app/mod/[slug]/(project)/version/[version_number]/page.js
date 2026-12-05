import { cache } from "react";
import { serverApiFetch } from "@/utils/api/server";
import { getLocale, getTranslations } from "next-intl/server";
import VersionPage from "@/components/pages/VersionPage";
import { getProjectBasePath } from "@/utils/projectRoutes";
import { fetchGameVersionItems } from "@/utils/gameVersions/server";
import { getProjectForRequest } from "@/utils/projects/server";
import { getProjectMetadata } from "@/utils/projects/metadata";

const serverApiBase = process.env.API_BASE || process.env.NEXT_PUBLIC_API_BASE;

const getVersion = cache(async (slug, versionNumber, authToken) => {
    const response = await serverApiFetch(`${serverApiBase}/projects/${encodeURIComponent(slug)}/version/${encodeURIComponent(versionNumber)}`, {
        headers: authToken ? { Authorization: `Bearer ${authToken}` } : {},
        cache: "no-store",
    });
    return response.ok ? response.json() : null;
});

export async function generateMetadata({ params }) {
    const { slug, version_number } = await params;
    const { project, authToken } = await getProjectForRequest(slug);
    const version = await getVersion(slug, version_number, authToken);
    const basePath = getProjectBasePath(project.project_type);
    const versionNumber = typeof version?.version_number === "string" ? version.version_number.trim() : "";

    return getProjectMetadata(project, `${basePath}/${project.slug}/version/${version_number}`, {
        title: versionNumber ? `${versionNumber} — ${project.title} — Modifold` : undefined,
    });
}

export default async function Page({ params }) {
    const { slug, version_number } = await params;
    const resolvedLocale = await getLocale();
    const t = await getTranslations({ locale: resolvedLocale, namespace: "ProjectPage" });
	const { project, authToken } = await getProjectForRequest(slug);

    const version = await getVersion(slug, version_number, authToken);
    if(!version) {
        return <div>{t("versionNotFound")}</div>;
    }

    const [settingsAccessRes, gameVersions] = await Promise.all([
        authToken ? serverApiFetch(`${serverApiBase}/projects/${encodeURIComponent(slug)}/settings`, {
            headers: { Authorization: `Bearer ${authToken}` },
        }) : null,
        fetchGameVersionItems(),
    ]);
    const canEditVersion = Boolean(settingsAccessRes?.ok);

	return <VersionPage project={project} version={version} authToken={Boolean(authToken)} gameVersions={gameVersions} canEditVersion={canEditVersion} />;
}