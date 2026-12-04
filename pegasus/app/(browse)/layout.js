import BrowseBackground from "@/components/pages/browse/BrowseBackground";
import BrowseTabs from "@/components/pages/browse/BrowseTabs";

export default function BrowseLayout({ children }) {
	return (
		<>
			<BrowseBackground />
			
			<div className="layout">
				<BrowseTabs />

				{children}
			</div>
		</>
	);
}