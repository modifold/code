export function getPaginationItems(currentPage, totalPages, compact = false) {
    const pages = [...new Set(compact ? [1, currentPage, totalPages] : [1, currentPage - 1, currentPage, currentPage + 1, totalPages])].filter((page) => page >= 1 && page <= totalPages).sort((a, b) => a - b);
    const items = [];

    pages.forEach((page, index) => {
        const previous = pages[index - 1];
        if(!compact && previous && page - previous === 2) {
            items.push(previous + 1);
        } else if(previous && page - previous > (compact ? 1 : 2)) {
            items.push(`gap-${previous}`);
        }

        items.push(page);
    });

    return items;
}