import { requireModerationSession } from "@/utils/moderation/server";
import { serverApiFetch } from "@/utils/api/server";
const serverApiBase = process.env.API_BASE || process.env.NEXT_PUBLIC_API_BASE;

import { getLocale, getTranslations } from "next-intl/server";
import UsersModerationPage from "@/components/pages/UsersModerationPage";

export async function generateMetadata() {
    const resolvedLocale = await getLocale();
    const t = await getTranslations({ locale: resolvedLocale, namespace: "UsersModerationPage" });

    return {
        title: t("metadata.title"),
    };
}

async function fetchUsers(authToken) {
    try {
        const query = new URLSearchParams({ page: "1", limit: "15" });
        const response = await serverApiFetch(`${serverApiBase}/moderation/users?${query}`, {
            headers: { Authorization: `Bearer ${authToken}` },
            cache: "no-store",
        });
		if(!response.ok) {
			throw new Error(`Moderation users API returned ${response.status}`);
		}
		const data = await response.json();

        return data;
    } catch (err) {
        console.error("Error fetching users for moderation:", err);
        return null;
    }
}

export default async function UsersModerationServer() {
    const { authToken, user } = await requireModerationSession();
    const canEdit = user.isRole === "admin";

    const initialData = await fetchUsers(authToken);

    return <UsersModerationPage authToken={Boolean(authToken)} initialData={initialData} canEdit={canEdit} />;
}