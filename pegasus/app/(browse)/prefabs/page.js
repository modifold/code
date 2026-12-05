import BrowsePage from "@/components/pages/BrowsePage";
import { getBrowseMetadata, getBrowsePageData } from "@/utils/projects/browseServer";

export function generateMetadata({ searchParams }) {
	return getBrowseMetadata("/prefabs", "prefab", searchParams);
}

export default async function Page({ searchParams }) {
	const data = await getBrowsePageData("prefab", searchParams);
	return <BrowsePage {...data} />;
}