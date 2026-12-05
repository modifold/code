import { serverApiFetch } from "@/utils/api/server";
import { getTranslations } from "next-intl/server";
import { notFound } from "next/navigation";
import IssueCreatePage from "@/components/pages/IssueCreatePage";
import { getProjectForRequest } from "@/utils/projects/server";

const serverApiBase = process.env.API_BASE || process.env.NEXT_PUBLIC_API_BASE;

export async function generateMetadata({ params }) {
	const { slug } = await params;
	const [{ project }, t] = await Promise.all([getProjectForRequest(slug), getTranslations("Issues")]);
	if(!project.issues_enabled) notFound();

	return { title: `${project.title} — ${t("newIssue.createTitle")} — Modifold`, robots: { index: false, follow: true } };
}

export default async function Page({ params, searchParams }) {
    const { slug } = await params;
	const { project, authToken } = await getProjectForRequest(slug);
    const templateId = (await searchParams)?.template;

    if(!project.issues_enabled) {
        notFound();
    }

	const requestHeaders = {
		Accept: "application/json",
		...(authToken ? { Authorization: `Bearer ${authToken}` } : {}),
	};
	const [templatesRes, labelsRes] = await Promise.all([
		serverApiFetch(`${serverApiBase}/projects/${slug}/issues/templates`, {
			headers: requestHeaders,
			cache: "no-store",
		}),
		serverApiFetch(`${serverApiBase}/projects/${slug}/issues/labels`, {
			headers: requestHeaders,
			cache: "no-store",
		}),
	]);

    const templatesData = templatesRes.ok ? await templatesRes.json() : { templates: [] };
    const labelsData = labelsRes.ok ? await labelsRes.json() : { labels: [] };
    const template = templateId ? (templatesData.templates || []).find((item) => String(item.id) === String(templateId)) || null : null;

    return (
        <IssueCreatePage key={`${project.slug}:${template?.id || "blank"}`}
            project={project}
            authToken={Boolean(authToken)}
            template={template}
            labels={labelsData.labels || []}
        />
    );
}