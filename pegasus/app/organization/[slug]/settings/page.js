import { getRequestSessionToken } from "@/utils/auth/requestSession";
import { getOrganization, getOrganizationSettings } from "@/utils/organizations/server";
import { getLocale, getTranslations } from "next-intl/server";
import OrganizationOverviewSettingsPage from "@/components/organizations/settings/OrganizationOverviewSettingsPage";

export async function generateMetadata({ params }) {
    const { slug } = await params;
    const locale = await getLocale();
    const t = await getTranslations({ locale, namespace: "Organizations" });

    try {
        const { data } = await getOrganization(slug);
        const organizationName = data?.organization?.name || t("dashboard.title");

        return {
            title: `${organizationName} — ${t("settings.navOverview")} — Modifold`,
        };
    } catch {
        return { title: `${t("settings.navOverview")} — ${t("dashboard.title")} — Modifold` };
    }
}

export default async function OrganizationSettingsRoute({ params }) {
    const { slug } = await params;
    const authToken = await getRequestSessionToken();

    const data = await getOrganizationSettings(slug, authToken);
    return <OrganizationOverviewSettingsPage authToken={Boolean(authToken)} {...data} />;
}