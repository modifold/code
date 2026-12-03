import { requireModerationSession } from "@/utils/moderation/server";
import { serverApiFetch } from "@/utils/api/server";
const serverApiBase = process.env.API_BASE || process.env.NEXT_PUBLIC_API_BASE;

import { getLocale, getTranslations } from "next-intl/server";
import StatisticsModerationPage from "@/components/pages/StatisticsModerationPage";

export async function generateMetadata() {
    const resolvedLocale = await getLocale();
    const t = await getTranslations({ locale: resolvedLocale, namespace: "ModerationPage" });

    return {
        title: `${t("tabs.statistics")} — Modifold`,
    };
}

async function fetchAnalytics(authToken) {
    try {
        const response = await serverApiFetch(`${serverApiBase}/moderation/analytics?time_range=30d`, {
            headers: { Authorization: `Bearer ${authToken}` },
            next: { revalidate: 60 },
        });

        if(!response.ok) {
            throw new Error(`Failed to fetch analytics: ${response.status}`);
        }

        return response.json();
    } catch (err) {
        console.error("Error fetching analytics data:", err);

		return null;
    }
}

export default async function StatisticsModerationServer() {
    const { authToken } = await requireModerationSession();

    const analytics = await fetchAnalytics(authToken);

	return <StatisticsModerationPage initialAnalytics={analytics} authToken={Boolean(authToken)} />;
}