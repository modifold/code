import { useTranslations } from "next-intl";
import Link from "@/components/ui/AppLink";
import { getProjectPath } from "@/utils/projectRoutes";

export default function Installation({ project }) {
	const t = useTranslations("Discovery");
	const wiki = project.wiki_url || project.hytale_wiki_url;
	const type = project.is_library ? "library" : project.project_type;
	
	return (
		<section className="content content--padding project-installation">
			<h2>{t("install")}</h2>
			
			<ol>
				<li>{t("check")} <Link href={getProjectPath(project, "/versions")}>{t("versions")}</Link></li>
				
				<li>{t(["mod", "world", "library"].includes(type) ? type : "other")}</li>
				
				{(type === "mod" || type === "library") && <li>{t("server")} <a href="https://support.hytale.com/hc/en-us/articles/45326769420827-Hytale-Server-Manual" target="_blank" rel="noopener noreferrer">{t("manual")}</a></li>}
			</ol>

			{wiki && /^https?:\/\//i.test(wiki) && <a href={wiki} target="_blank" rel="noopener noreferrer">{t("wiki")}</a>}
		</section>
	);
}