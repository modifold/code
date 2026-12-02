import BrowseTabs from "@/components/pages/browse/BrowseTabs";

export default function DiscoverLayout({ children }) {
	return (
		<>
			<div className="layout">
				<BrowseTabs />

				{children}
			</div>
		</>
	);
}