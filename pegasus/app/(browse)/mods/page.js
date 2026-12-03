import { getLocale, getTranslations } from "next-intl/server";
import BrowsePage from "@/components/pages/BrowsePage";
import { getBrowsePageData } from "@/utils/projects/browseServer";

export async function generateMetadata() {
    const resolvedLocale = await getLocale();
    const t = await getTranslations({ locale: resolvedLocale, namespace: "pageTitle" });

    return {
        title: t("mods"),
    };
}

export default async function Page({ searchParams }) {
	const data = await getBrowsePageData("mod", searchParams);
	return <BrowsePage {...data} />;
}