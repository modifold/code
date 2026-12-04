"use client";

import Markdown from "@/components/markdown/Markdown";
import remarkGfm from "remark-gfm";
import { userMarkdownPlugins } from "@/utils/markdown/userContent";
import { getSafeMarkdownHref, getSafeMarkdownImageSrc, prepareProjectDescriptionMarkdown } from "@/utils/projectDescriptionContent";

export default function ModJamMarkdownBlock({ children }) {
	return (
		<div className="markdown-body">
			<Markdown
				remarkPlugins={[remarkGfm]}
				rehypePlugins={userMarkdownPlugins}
				components={{
					a: ({ href, children: linkChildren }) => {
						const safeHref = getSafeMarkdownHref(href);
						if(!safeHref) {
							return <>{linkChildren}</>;
						}

						const isExternal = /^https?:\/\//i.test(safeHref);
						return <a href={safeHref} target={isExternal ? "_blank" : undefined} rel={isExternal ? "noopener noreferrer" : undefined}>{linkChildren}</a>;
					},
					img: ({ src, alt, title }) => {
						const safeSrc = getSafeMarkdownImageSrc(src);
						return safeSrc ? <img src={safeSrc} alt={alt || ""} title={title} loading="lazy" /> : null;
					},
				}}
			>
				{prepareProjectDescriptionMarkdown(children || "")}
			</Markdown>
		</div>
	);
}