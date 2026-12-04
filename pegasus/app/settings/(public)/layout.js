import { getViewerForRequest } from "@/utils/auth/server";
import { cookies } from "next/headers";
import { getLocale, getTranslations } from "next-intl/server";
import UserSettingsSidebar from "@/components/ui/UserSettingsSidebar";
import { isDeveloperModeEnabledFromCookieValue } from "@/utils/featureFlags";

export default async function Layout({ children }) {
	const cookieStore = await cookies();
	const featureFlagsCookie = cookieStore.get("featureFlags")?.value;
	const isFeatureFlagsVisible = isDeveloperModeEnabledFromCookieValue(featureFlagsCookie);
	const resolvedLocale = await getLocale();
	const t = await getTranslations({ locale: resolvedLocale, namespace: "SettingsBlogPage" });
	const tSidebar = await getTranslations({ locale: resolvedLocale, namespace: "SettingsBlogPage.sidebar" });

    const { user: initialUser } = await getViewerForRequest();

    const isAuthenticated = Boolean(initialUser);

    return (
        <div className="layout">
            <div className="page-content settings-page">
                {isAuthenticated ? (
                    <UserSettingsSidebar
                        user={initialUser}
                        profileIconAlt={t("sidebar.profileIconAlt")}
                        mode="settings"
						labels={{
							profile: tSidebar("profile"),
							appearance: tSidebar("appearance"),
							language: tSidebar("language"),
							accountSecurity: tSidebar("accountSecurity"),
							apiTokens: tSidebar("apiTokens"),
							verification: tSidebar("verification"),
							featureFlags: tSidebar("featureFlags"),
						}}
						isFeatureFlagsVisible={isFeatureFlagsVisible}
					/>
				) : (
					<UserSettingsSidebar
                        user={null}
                        profileIconAlt={t("sidebar.profileIconAlt")}
                        mode="public-settings"
						labels={{
							appearance: tSidebar("appearance"),
							language: tSidebar("language"),
							featureFlags: tSidebar("featureFlags"),
						}}
						isFeatureFlagsVisible={isFeatureFlagsVisible}
					/>
				)}

                {children}
            </div>
        </div>
    );
}