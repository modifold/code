"use client";

import { useId, useState } from "react";
import { useTranslations } from "next-intl";
import Link from "@/components/ui/AppLink";
import { getProjectPath } from "@/utils/projectRoutes";

const RICH_TAGS = {
	c: (chunks) => <code className="project-installation__code">{chunks}</code>,
	b: (chunks) => <span className="project-installation__em">{chunks}</span>,
};

export default function Installation({ project }) {
	const t = useTranslations("Discovery");
	const [isOpen, setIsOpen] = useState(false);
	const panelId = useId();
	const wiki = project.wiki_url || project.hytale_wiki_url;
	const hasWiki = Boolean(wiki && /^https?:\/\//i.test(wiki));
	const type = project.is_library ? "library" : project.project_type;
	const kind = ["mod", "library", "world", "prefab"].includes(type) ? type : "other";
	const stepPrefix = kind === "library" ? "mod" : kind;
	const stepKeys = kind === "other"
		? ["otherStep1", "otherStep2"]
		: [`${stepPrefix}Step1`, `${stepPrefix}Step2`, `${stepPrefix}Step3`];
	const focusTabIndex = isOpen ? undefined : -1;

	return (
		<section className="content content--padding project-installation">
			<button type="button" className="project-installation__toggle" onClick={() => setIsOpen((prev) => !prev)} aria-expanded={isOpen} aria-controls={panelId}>
				<svg className={`icon icon--chevron_down project-installation__chevron ${isOpen ? "rotate" : ""}`} width="24" height="24" viewBox="0 0 24 24" aria-hidden="true">
					<path fillRule="evenodd" clipRule="evenodd" d="M17.707 8.793a1 1 0 0 1 0 1.414l-5 5a1 1 0 0 1-1.414 0l-5-5a1 1 0 1 1 1.414-1.414L12 13.086l4.293-4.293a1 1 0 0 1 1.414 0Z" fill="currentColor" />
				</svg>

				<h2>{t("install")}</h2>
			</button>

			<div id={panelId} className={`project-installation__body${isOpen ? " project-installation__body--open" : ""}`} aria-hidden={!isOpen}>
				<div className="project-installation__inner">
					{kind === "library" && (
						<p className="project-installation__note">{t("installGuide.libraryNote")}</p>
					)}

					<ol>
						{stepKeys.map((key) => (
							<li key={key}>{t.rich(`installGuide.${key}`, RICH_TAGS)}</li>
						))}
					</ol>

					<div className="project-installation__links">
						<Link href={getProjectPath(project, "/versions")} tabIndex={focusTabIndex}>{t("versions")}</Link>

						{hasWiki && (
							<a href={wiki} target="_blank" rel="noopener noreferrer" tabIndex={focusTabIndex}>{t("wiki")}</a>
						)}
					</div>
				</div>
			</div>
		</section>
	);
}