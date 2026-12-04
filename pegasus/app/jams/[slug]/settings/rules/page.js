import { getRequestSessionToken } from "@/utils/auth/requestSession";
import { getJam, requireJam } from "@/utils/jams/server";
import { cookies } from "next/headers";
import { getLocale, getTranslations } from "next-intl/server";
import ModJamRulesSettings from "@/components/mod-jams/settings/ModJamRulesSettings";

export async function generateMetadata({ params }) {
	const { slug } = await params;
	const resolvedLocale = await getLocale();
	const t = await getTranslations({ locale: resolvedLocale, namespace: "SettingsProjectPage" });
	const cookieStore = await cookies();
	const authToken = await getRequestSessionToken(cookieStore);
	const { data } = await getJam(slug, authToken).catch(() => ({ data: null }));

	if(!data?.mod_jam) {
		return { title: "Mod Jam — Modifold" };
	}

	return { title: t("metadata.title", { title: data.mod_jam.title }) };
}

export default async function ModJamRulesSettingsPage({ params }) {
	const { slug } = await params;
	const cookieStore = await cookies();
	const authToken = await getRequestSessionToken(cookieStore);
	const data = await requireJam(slug, authToken, true);

	return <ModJamRulesSettings authToken={Boolean(authToken)} jam={data.mod_jam} />;
}