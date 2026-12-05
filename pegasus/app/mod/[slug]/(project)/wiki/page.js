import WikiPage from "@/components/pages/WikiPage";
import { getProjectForRequest, getProjectWiki } from "@/utils/projects/server";
import { getProjectMetadata } from "@/utils/projects/metadata";

export async function generateMetadata({ params }) {
	const { slug, page_slug } = await params;
	const { project, authToken } = await getProjectForRequest(slug);
	const wikiData = await getProjectWiki(slug, authToken, page_slug);
	const pageTitle = wikiData.selected_page?.title || wikiData.selected_page_slug;

	return getProjectMetadata(project, `/wiki/${encodeURIComponent(wikiData.selected_page_slug)}`, {
		title: pageTitle,
		description: wikiData.page.content,
	});
}

export default async function Page({ params }) {
	const { slug, page_slug } = await params;
	const { project, authToken } = await getProjectForRequest(slug);
	const wikiData = await getProjectWiki(slug, authToken, page_slug);

	return <WikiPage project={project} authToken={Boolean(authToken)} wikiData={wikiData} />;
}