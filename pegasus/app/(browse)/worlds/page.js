import BrowsePage from "@/components/pages/BrowsePage";
import { getBrowseMetadata, getBrowsePageData } from "@/utils/projects/browseServer";

export function generateMetadata({ searchParams }) {
	return getBrowseMetadata("/worlds", "world", searchParams);
}

export default async function Page({ searchParams }) {
	const data = await getBrowsePageData("world", searchParams);
	return <BrowsePage {...data} />;
}