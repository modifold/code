import VersionsPage from "@/components/pages/VersionsPage";
import { getTranslations } from "next-intl/server";
import { fetchGameVersionItems } from "@/utils/gameVersions/server";
import { getProjectForRequest } from "@/utils/projects/server";
import { getProjectMetadata } from "@/utils/projects/metadata";

export async function generateMetadata({ params }) {
	const { slug } = await params;
	const [{ project }, t] = await Promise.all([getProjectForRequest(slug), getTranslations("ProjectPage")]);

	return getProjectMetadata(project, "/versions", {
		title: t("tabs.versions"),
		description: t("metadata.versionsDescription", { project: project.title }),
	});
}

export default async function Page({ params }) {
    const { slug } = await params;
	const { project, authToken } = await getProjectForRequest(slug, 100);

    const gameVersions = await fetchGameVersionItems();

	return <VersionsPage project={project} authToken={Boolean(authToken)} gameVersions={gameVersions} />;
}