import { serverApiFetch } from "@/utils/api/server";
import { getTranslations } from "next-intl/server";
import { getPageMetadata } from "@/utils/metadata";
import DiscoverProjectsPage from "@/components/pages/discover/DiscoverProjectsPage";

const apiBase = process.env.API_BASE || process.env.NEXT_PUBLIC_API_BASE;

export async function generateMetadata() {
	const t = await getTranslations("CatalogMetadata.discover");
	return getPageMetadata({ path: "/discover", title: t("title"), description: t("description") });
}

async function fetchDiscoverData() {
	try {
		const response = await serverApiFetch(`${apiBase}/v2/discover`, {
			next: { revalidate: 300 },
		});

		if(!response.ok) {
			console.error("Failed to fetch discover data:", response.status);
			return null;
		}

		return await response.json();
	} catch (error) {
		console.error("Failed to fetch discover data:", error);
		return null;
	}
}

export default async function DiscoverPage() {
	const data = await fetchDiscoverData();

	return <DiscoverProjectsPage data={data} />;
}