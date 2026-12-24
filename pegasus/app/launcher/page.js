import { getLocale, getTranslations } from "next-intl/server";
import { headers } from "next/headers";
import LauncherPage from "@/components/pages/LauncherPage";
import { detectPlatformFromHeaders, getLauncherRelease } from "@/utils/launcher/server";

export const revalidate = 300;

export async function generateMetadata() {
	const [resolvedLocale, release] = await Promise.all([getLocale(), getLauncherRelease()]);
	const t = await getTranslations({ locale: resolvedLocale, namespace: "LauncherPage" });

	const title = release?.version ? t("meta.titleWithVersion", { version: release.version }) : t("meta.title");
	const description = t("meta.description");

	return {
		title,
		description,
		openGraph: {
			title,
			description,
			url: "https://modifold.com/launcher",
			siteName: "Modifold",
			type: "website",
			images: [
				{
					url: "https://modifold.com/images/launcher/home.png",
					width: 2000,
					height: 1464,
					alt: title,
				},
			],
		},
		twitter: {
			card: "summary_large_image",
			title,
			description,
			images: ["https://modifold.com/images/launcher/home.png"],
		},
	};
}

export default async function Page() {
	const [resolvedLocale, requestHeaders, release] = await Promise.all([
		getLocale(),
		headers(),
		getLauncherRelease(),
	]);

	const initialPlatform = detectPlatformFromHeaders(requestHeaders);

	return <LauncherPage release={release} initialPlatform={initialPlatform} locale={resolvedLocale} />;
}