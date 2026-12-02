import BrowseTabs from "@/components/pages/browse/BrowseTabs";

export default function BrowseLayout({ children }) {
    return (
        <div className="layout">
            <BrowseTabs />

            {children}
        </div>
    );
}