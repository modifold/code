import { getRequestSessionToken } from "@/utils/auth/requestSession";
import { serverApiFetch } from "@/utils/api/server";
import { getLocale, getTranslations } from "next-intl/server";
import { cookies } from "next/headers";
import HomePage from "@/components/pages/HomePage";
import { getPageMetadata } from "@/utils/metadata";
import { getNewsIndex } from "@/utils/news/server";

export const revalidate = 60;

const apiBase = process.env.API_BASE || process.env.NEXT_PUBLIC_API_BASE;

export async function generateMetadata() {
    const resolvedLocale = await getLocale();
    const t = await getTranslations({ locale: resolvedLocale, namespace: "HomePage" });

	return getPageMetadata({ path: "/", title: t("title"), description: t("description") });
}

async function fetchDiscoverData() {
	if(!apiBase) {
		return null;
	}

	try {
		const response = await serverApiFetch(`${apiBase}/v2/discover`, {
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
	const resolvedLocale = await getLocale();
	const [news, discoverData, cookieStore] = await Promise.all([
		getNewsIndex(resolvedLocale).then(({ articles }) => articles.slice(0, 3)),
		fetchDiscoverData(),
		cookies(),
	]);
	const authToken = (await getRequestSessionToken(cookieStore)) || null;

	return <HomePage news={news} locale={resolvedLocale} discoverData={discoverData} authToken={Boolean(authToken)} />;
}