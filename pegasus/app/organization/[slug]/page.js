import { getRequestSessionToken } from "@/utils/auth/requestSession";
import { getOrganization, requireOrganization } from "@/utils/organizations/server";
import { getLocale, getTranslations } from "next-intl/server";
import OrganizationPage from "@/components/organizations/OrganizationPage";

export async function generateMetadata({ params }) {
    const { slug } = await params;
    const locale = await getLocale();
    const t = await getTranslations({ locale, namespace: "Organizations" });

    try {
        const { data } = await getOrganization(slug);
        const organizationName = data?.organization?.name || t("dashboard.title");

        return {
            title: `${organizationName} — Modifold`,
        };
    } catch {
        return { title: `${t("dashboard.title")} — Modifold` };
    }
}

export default async function OrganizationRoute({ params }) {
    const { slug } = await params;
    const authToken = await getRequestSessionToken();

    const data = await requireOrganization(slug, authToken);
    return <OrganizationPage {...data} />;
}