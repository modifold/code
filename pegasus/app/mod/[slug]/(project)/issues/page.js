import { loadViewer } from "@/utils/auth/server";
import { serverApiFetch } from "@/utils/api/server";
import { getTranslations } from "next-intl/server";
import { notFound } from "next/navigation";
import IssuesPage from "@/components/pages/IssuesPage";
import { getProjectMetadata } from "@/utils/projects/metadata";
import { getProjectForRequest } from "@/utils/projects/server";

const serverApiBase = process.env.API_BASE || process.env.NEXT_PUBLIC_API_BASE;

export async function generateMetadata({ params, searchParams }) {
	const { slug } = await params;
	const [{ project }, query, t] = await Promise.all([getProjectForRequest(slug), searchParams, getTranslations("ProjectPage")]);
	if(!project.issues_enabled) notFound();

	const isDefault = (!query?.status || query.status === "open")
		&& (!query?.sort || query.sort === "newest")
		&& (!query?.page || query.page === "1");

	return getProjectMetadata(project, "/issues", {
		title: t("tabs.issues"),
		description: t("metadata.issuesDescription", { project: project.title }),
		index: isDefault && Number(project.issues_count) > 0,
		canonical: isDefault,
	});
}

export default async function Page({ params, searchParams }) {
    const { slug } = await params;
	const { project, authToken } = await getProjectForRequest(slug);

    const status = (await searchParams)?.status || "open";
    const sort = (await searchParams)?.sort || "newest";
    const page = (await searchParams)?.page || "1";

    if(!project.issues_enabled) {
        notFound();
    }

	const requestHeaders = {
		Accept: "application/json",
		...(authToken ? { Authorization: `Bearer ${authToken}` } : {}),
	};
	const [issuesRes, templatesRes, viewer] = await Promise.all([
		serverApiFetch(`${serverApiBase}/projects/${slug}/issues?status=${encodeURIComponent(status)}&sort=${encodeURIComponent(sort)}&page=${encodeURIComponent(page)}&limit=20`, {
			headers: requestHeaders,
			cache: "no-store",
		}),
		serverApiFetch(`${serverApiBase}/projects/${slug}/issues/templates`, {
			headers: requestHeaders,
			cache: "no-store",
		}),
		loadViewer(authToken),
	]);

    const issuesData = issuesRes.ok ? await issuesRes.json() : { issues: [], openCount: 0, closedCount: 0, totalPages: 1, page: 1 };
    const templatesData = templatesRes.ok ? await templatesRes.json() : { templates: [] };

    return (
        <IssuesPage key={`${project.slug}:${viewer.user?.id || "guest"}`}
            initialViewerId={viewer.user?.id}
            project={project}
            initialIssues={{ ...issuesData, status, sort }}
            templates={templatesData.templates || []}
        />
    );
}