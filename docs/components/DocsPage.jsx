import Link from 'next/link';
import { ChevronLeft, ChevronRight, SquarePen } from 'lucide-react';
import ReactMarkdown from 'react-markdown';
import rehypeRaw from 'rehype-raw';
import remarkGfm from 'remark-gfm';

import TableOfContents from '@/components/TableOfContents';
import { getAllDocs } from '@/lib/docs';
import { createMarkdownComponents, extractHeadings } from '@/lib/markdown';
import { buildDocsTree, flattenDocsTree } from '@/lib/navigation';

export default function DocsPage({ doc }) {
    const headings = extractHeadings(doc.content);
    const showDescription = Boolean(doc.description) && doc.description.trim().toLowerCase() !== doc.title.trim().toLowerCase();

    const orderedDocs = flattenDocsTree(buildDocsTree(getAllDocs()));
    const currentIndex = orderedDocs.findIndex((item) => item.href === doc.href);
    const prevDoc = currentIndex > 0 ? orderedDocs[currentIndex - 1] : null;
    const nextDoc = currentIndex !== -1 && currentIndex < orderedDocs.length - 1 ? orderedDocs[currentIndex + 1] : null;
    const editHref = doc.filePath ? `https://github.com/modifold/code/edit/main/docs/${doc.filePath}` : null;

    return (
        <>
            <article className="prose">
                {!doc.hideHeader ? (
                    <>
                        <h1>{doc.title}</h1>
                        {showDescription ? <p className="description">{doc.description}</p> : null}
                    </>
                ) : null}

                <ReactMarkdown components={createMarkdownComponents()} remarkPlugins={[remarkGfm]} rehypePlugins={[rehypeRaw]}>
                    {doc.content}
                </ReactMarkdown>

                <footer className="doc-footer">
                    {editHref ? (
                        <a className="doc-edit-link" href={editHref} target="_blank" rel="noopener noreferrer">
                            <SquarePen size={14} />

                            <span>Edit this page on GitHub</span>
                        </a>
                    ) : null}

                    {prevDoc || nextDoc ? (
                        <nav className="doc-pager" aria-label="Page pagination">
                            {prevDoc ? (
                                <Link href={prevDoc.href} className="doc-pager-card doc-pager-prev">
                                    <span className="doc-pager-label">
                                        <ChevronLeft size={14} />

                                        <span>Previous</span>
                                    </span>

                                    <span className="doc-pager-title">{prevDoc.title}</span>
                                </Link>
                            ) : <div />}

                            {nextDoc ? (
                                <Link href={nextDoc.href} className="doc-pager-card doc-pager-next">
                                    <span className="doc-pager-label">
                                        <span>Next</span>

                                        <ChevronRight size={14} />
                                    </span>

                                    <span className="doc-pager-title">{nextDoc.title}</span>
                                </Link>
                            ) : null}
                        </nav>
                    ) : null}
                </footer>
            </article>

            <TableOfContents headings={headings} />
        </>
    );
}