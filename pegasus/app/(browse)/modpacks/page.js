import BrowsePage from "@/components/pages/BrowsePage";
import { getBrowseMetadata, getBrowsePageData } from "@/utils/projects/browseServer";

export function generateMetadata({ searchParams }) {
	return getBrowseMetadata("/modpacks", "modpack", searchParams);
}

export default async function Page({ searchParams }) {
	const data = await getBrowsePageData("modpack", searchParams);
	return <BrowsePage {...data} />;
}