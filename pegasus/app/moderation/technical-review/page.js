import { requireModerationSession } from "@/utils/moderation/server";
import { serverApiFetch } from "@/utils/api/server";
import { getLocale, getTranslations } from "next-intl/server";
import TechnicalReviewPage from "@/components/pages/TechnicalReviewPage";

const serverApiBase = process.env.API_BASE || process.env.NEXT_PUBLIC_API_BASE;

export async function generateMetadata() {
	const resolvedLocale = await getLocale();
	const t = await getTranslations({ locale: resolvedLocale, namespace: "TechnicalReviewPage" });

	return {
		title: t("metadata.title"),
	};
}

async function fetchVersions(authToken) {
	try {
		const query = new URLSearchParams({
			page: "1",
			limit: "20",
			status: "needs_review",
			sort: "oldest",
			search: "",
		});
		const response = await serverApiFetch(`${serverApiBase}/moderation/technical-review?${query}`, {
			headers: { Authorization: `Bearer ${authToken}` },
			cache: "no-store",
		});
		if(!response.ok) {
			throw new Error(`Technical review API returned ${response.status}`);
		}
		const data = await response.json();

		return {
			versions: data.versions || [],
			totalPages: data.totalPages || 1,
		};
	} catch (error) {
		console.error("Error fetching versions for technical review:", error);
		return { versions: [], totalPages: 1 };
	}
}

export default async function TechnicalReviewServer() {
	const { authToken, user } = await requireModerationSession();

	const { versions, totalPages } = await fetchVersions(authToken);

	return <TechnicalReviewPage initialViewerId={user.id} initialVersions={versions} initialTotalPages={totalPages} />;
}