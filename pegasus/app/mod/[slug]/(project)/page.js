import { headers } from "next/headers";
import ProjectPage from "@/components/pages/ProjectPage";
import { getApplicationCategory, getProjectForRequest, recordProjectView } from "@/utils/projects/server";
import { getProjectMetadata, isIndexableProject } from "@/utils/projects/metadata";
import { getProjectPath } from "@/utils/projectRoutes";
import { getPrefabPreviewBySlug } from "@/utils/prefabs/server";

export async function generateMetadata({ params }) {
	const { slug } = await params;
	const { project } = await getProjectForRequest(slug);

	return getProjectMetadata(project);
}

export default async function Page({ params }) {
	const { slug } = await params;
	const { project, authToken } = await getProjectForRequest(slug);
	recordProjectView(slug, await headers());

	const prefabPreview = project.project_type === "prefab" ? await getPrefabPreviewBySlug(slug) : null;
	const isSoftware = project.project_type === "mod" || project.project_type === "modpack";
	const owner = project.owner;
	const structuredData = {
		"@context": "https://schema.org",
		"@type": isSoftware ? "SoftwareApplication" : "CreativeWork",
		name: project.title,
		description: project.summary,
		datePublished: project.created_at,
		url: `https://modifold.com${getProjectPath(project)}`,
		image: project.icon_url,
		author: owner?.username ? {
			"@type": owner.type === "organization" ? "Organization" : "Person",
			name: owner.username,
			url: owner.profile_url ? `https://modifold.com${owner.profile_url}` : undefined,
		} : undefined,
		...(isSoftware ? {
			applicationCategory: getApplicationCategory(project.project_type),
			softwareRequirements: "Hytale",
		} : { genre: getApplicationCategory(project.project_type) }),
	};

	return (
		<>
			{isIndexableProject(project) && (
				<script type="application/ld+json" dangerouslySetInnerHTML={{ __html: JSON.stringify(structuredData).replace(/</g, "\\u003c") }} />
			)}
			<ProjectPage project={project} authToken={Boolean(authToken)} showInlineGallery={true} prefabPreview={prefabPreview} />
		</>
	);
}