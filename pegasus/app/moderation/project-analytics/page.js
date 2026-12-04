import { requireModerationSession } from "@/utils/moderation/server";
import { getTranslations } from "next-intl/server";
import ProjectAnalyticsModerationPage from "@/components/pages/ProjectAnalyticsModerationPage";
import { defaultDateRange } from "@/utils/moderation/projectAnalytics";

export async function generateMetadata() {
	const t = await getTranslations("ModerationProjectAnalytics");

	return {
		title: `${t("title")} — Modifold`,
		robots: {
			index: false,
			follow: false
		}
	};
}

export default async function ProjectAnalyticsModerationServer() {
	await requireModerationSession();
	
	return <ProjectAnalyticsModerationPage authToken initialRange={defaultDateRange()} />;
}