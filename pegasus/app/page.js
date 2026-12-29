import { getRequestSessionToken } from "@/utils/auth/requestSession";
import { serverApiFetch } from "@/utils/api/server";
import { parseRecProfile, REC_COOKIE_NAME, serializeRecParams } from "@/utils/projects/tasteProfile";
import { getLocale, getTranslations } from "next-intl/server";
import { cookies } from "next/headers";
import HomePage from "@/components/pages/HomePage";
import { getNewsIndex } from "@/utils/news/server";

export const revalidate = 60;

const apiBase = process.env.API_BASE || process.env.NEXT_PUBLIC_API_BASE;

export async function generateMetadata() {
    const resolvedLocale = await getLocale();
    const t = await getTranslations({ locale: resolvedLocale, namespace: "HomePage" });

    return {
        title: t("title"),
        description: t("description"),
    };
}

async function fetchDiscoverData(authToken, recParams = {}) {
	if(!apiBase) {
		return null;
	}

	try {
		const qs = new URLSearchParams(recParams).toString();
		const url = qs ? `${apiBase}/v2/discover?${qs}` : `${apiBase}/v2/discover`;
		const isPersonalized = Boolean(authToken || qs);
		const response = await serverApiFetch(url, isPersonalized ? {
			headers: authToken ? { Authorization: `Bearer ${authToken}` } : {},
			cache: "no-store",
		} : {
			next: { revalidate: 60 },
		});

		if(!response.ok) {
			console.error("Failed to fetch homepage discover data:", response.status);
			return null;
		}

		return await response.json();
	} catch (error) {
		console.error("Failed to fetch homepage discover data:", error);
		return null;
	}
}

export default async function Page() {
	const [resolvedLocale, cookieStore] = await Promise.all([
		getLocale(),
		cookies(),
	]);
	const authToken = (await getRequestSessionToken(cookieStore)) || null;
	const recParams = serializeRecParams(parseRecProfile(cookieStore.get(REC_COOKIE_NAME)?.value));
	const [news, discoverData] = await Promise.all([
		getNewsIndex(resolvedLocale).then(({ articles }) => articles.slice(0, 3)),
		fetchDiscoverData(authToken, recParams),
	]);

	return <HomePage news={news} locale={resolvedLocale} discoverData={discoverData} authToken={Boolean(authToken)} />;
}