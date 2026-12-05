import { cache } from "react";
import { serverApiFetch } from "@/utils/api/server";
import { notFound } from "next/navigation";
import IssueDetailPage from "@/components/pages/IssueDetailPage";
import { getProjectMetadata } from "@/utils/projects/metadata";
import { getProjectForRequest } from "@/utils/projects/server";

const serverApiBase = process.env.API_BASE || process.env.NEXT_PUBLIC_API_BASE;

const getIssue = cache(async (slug, issueId, authToken) => {
	const response = await serverApiFetch(`${serverApiBase}/projects/${encodeURIComponent(slug)}/issues/${encodeURIComponent(issueId)}`, {
		headers: authToken ? { Authorization: `Bearer ${authToken}` } : {},
		cache: "no-store",
	});
	if(response.status === 404) notFound();
	if(!response.ok) throw new Error(`Could not load issue: HTTP ${response.status}`);
	return response.json();
});

export async function generateMetadata({ params }) {
	const { slug, issueId } = await params;
	const { project, authToken } = await getProjectForRequest(slug);
	if(!project.issues_enabled) notFound();

	const { issue } = await getIssue(slug, issueId, authToken);
	return getProjectMetadata(project, `/issues/${issue.id}`, {
		title: issue.title,
		description: issue.body,
	});
}

export default async function Page({ params }) {
	const { slug, issueId } = await params;
	const { project, authToken } = await getProjectForRequest(slug);
	if(!project.issues_enabled) notFound();

	const issueData = await getIssue(slug, issueId, authToken);

    return (
        <IssueDetailPage key={`${project.slug}:${issueData.issue?.id}`}
            project={project}
            authToken={Boolean(authToken)}
            initialIssue={issueData.issue}
            initialComments={issueData.comments}
            initialEvents={issueData.events}
            initialCanManage={issueData.canManage}
            initialAvailableLabels={issueData.availableLabels}
        />
    );
}