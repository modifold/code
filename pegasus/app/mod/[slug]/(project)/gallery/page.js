import GalleryPage from "@/components/pages/GalleryPage";
import { getTranslations } from "next-intl/server";
import { getProjectForRequest } from "@/utils/projects/server";
import { getProjectMetadata } from "@/utils/projects/metadata";

export async function generateMetadata({ params }) {
	const { slug } = await params;
	const [{ project }, t] = await Promise.all([getProjectForRequest(slug), getTranslations("ProjectPage")]);

	return getProjectMetadata(project, "/gallery", {
		title: t("tabs.gallery"),
		description: t("metadata.galleryDescription", { project: project.title }),
		index: Boolean(project.gallery?.length),
	});
}

export default async function Page({ params }) {
    const { slug } = await params;
	const { project, authToken } = await getProjectForRequest(slug);

	return <GalleryPage project={project} authToken={Boolean(authToken)} />;
}