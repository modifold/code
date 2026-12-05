import sanitizeHtml from "sanitize-html";
import { getProjectPath } from "@/utils/projectRoutes";
import { getProjectTypeTitle } from "@/utils/projects/server";

function getDescription(text) {
	if(typeof text !== "string") return undefined;

	const value = sanitizeHtml(text
		.replace(/!\[[^\]]*\]\([^)]*\)/g, "")
		.replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
		.replace(/^[\t ]{0,3}([#>*+-]+|\d+\.)[\t ]+/gm, "")
		.replace(/[*`~]/g, ""), { allowedTags: [], allowedAttributes: {} })
		.replaceAll("&lt;", "<").replaceAll("&gt;", ">").replaceAll("&amp;", "&")
		.replace(/\s+/g, " ").trim();

	if(value.length <= 160) return value || undefined;
	const wordEnd = value.lastIndexOf(" ", 159);
	return `${value.slice(0, wordEnd > 120 ? wordEnd : 159).trimEnd()}…`;
}

export const isIndexableProject = (project) => project.status === "approved" && project.visibility === "public";

export function getProjectMetadata(project, suffix = "", { title: pageTitle, description: content, index = true, canonical = true } = {}) {
	const projectType = getProjectTypeTitle(project.project_type);
	const url = `https://modifold.com${getProjectPath(project, suffix)}`;
	const title = [pageTitle, project.title, projectType, "Modifold"].filter(Boolean).join(" — ");
	const description = getDescription(suffix ? content : project.summary);
	const gallery = Array.isArray(project.gallery) ? project.gallery : [];
	const image = (suffix === "/gallery" && gallery.find((item) => item?.featured)?.url)
		|| project.icon_url || "https://modifold.com/images/no-project-icon.svg";

	return {
		title,
		description,
		authors: project.owner?.username ? [{ name: project.owner.username }] : undefined,
		robots: index && isIndexableProject(project) ? undefined : { index: false, follow: true },
		alternates: canonical ? { canonical: url } : undefined,
		openGraph: {
			type: "website",
			siteName: "Modifold",
			title,
			description,
			url,
			images: [{ url: image, alt: `${project.title} — ${projectType}` }],
		},
		twitter: { card: "summary", title, description, images: [image] },
	};
}