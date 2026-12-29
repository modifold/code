import { getRequestSessionToken } from "@/utils/auth/requestSession";
import { serverApiFetch } from "@/utils/api/server";
import { parseRecProfile, REC_COOKIE_NAME, serializeRecParams } from "@/utils/projects/tasteProfile";
import { getLocale, getTranslations } from "next-intl/server";
import { cookies } from "next/headers";
import DiscoverProjectsPage from "@/components/pages/discover/DiscoverProjectsPage";

const apiBase = process.env.API_BASE || process.env.NEXT_PUBLIC_API_BASE;

export async function generateMetadata() {
	const resolvedLocale = await getLocale();
	const t = await getTranslations({ locale: resolvedLocale, namespace: "pageTitle" });

	return {
		title: t("discover"),
	};
}

async function fetchDiscoverData(authToken, recParams = {}) {
	try {
		const qs = new URLSearchParams(recParams).toString();
		const url = qs ? `${apiBase}/v2/discover?${qs}` : `${apiBase}/v2/discover`;
		const isPersonalized = Boolean(authToken || qs);
		const response = await serverApiFetch(url, isPersonalized ? {
			headers: authToken ? { Authorization: `Bearer ${authToken}` } : {},
			cache: "no-store",
		} : {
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
	const cookieStore = await cookies();
	const authToken = (await getRequestSessionToken(cookieStore)) || null;
	const recParams = serializeRecParams(parseRecProfile(cookieStore.get(REC_COOKIE_NAME)?.value));
	const data = await fetchDiscoverData(authToken, recParams);

	return <DiscoverProjectsPage data={data} isPersonalized={Boolean(authToken || recParams.taste)} />;
}