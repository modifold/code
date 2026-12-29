"use client";

import { useId, useState } from "react";
import { useTranslations } from "next-intl";
import Link from "@/components/ui/AppLink";
import { getProjectPath } from "@/utils/projectRoutes";

export default function Installation({ project }) {
	const t = useTranslations("Discovery");
	const [isOpen, setIsOpen] = useState(false);
	const panelId = useId();
	const wiki = project.wiki_url || project.hytale_wiki_url;
	const type = project.is_library ? "library" : project.project_type;
	const linkTabIndex = isOpen ? undefined : -1;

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
					<ol>
						<li>{t("check")} <Link href={getProjectPath(project, "/versions")} tabIndex={linkTabIndex}>{t("versions")}</Link></li>

						<li>{t(["mod", "world", "library"].includes(type) ? type : "other")}</li>

						{(type === "mod" || type === "library") && <li>{t("server")} <a href="https://support.hytale.com/hc/en-us/articles/45326769420827-Hytale-Server-Manual" target="_blank" rel="noopener noreferrer" tabIndex={linkTabIndex}>{t("manual")}</a></li>}
					</ol>

					{wiki && /^https?:\/\//i.test(wiki) && <a href={wiki} target="_blank" rel="noopener noreferrer" tabIndex={linkTabIndex}>{t("wiki")}</a>}
				</div>
			</div>
		</section>
	);
}