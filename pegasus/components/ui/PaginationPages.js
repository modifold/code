import { getPaginationItems } from "@/utils/pagination";

export default function PaginationPages({ currentPage, totalPages, renderPage }) {
    const renderItems = (compact) => getPaginationItems(currentPage, totalPages, compact).map((page) => (
        typeof page === "string" ? <span key={page} className="pagination-ellipsis" aria-hidden="true">…</span> : renderPage(page)
    ));

    return (
        <>
            <span className="pagination-pages--desktop">{renderItems(false)}</span>
            <span className="pagination-pages--mobile">{renderItems(true)}</span>
        </>
    );
}