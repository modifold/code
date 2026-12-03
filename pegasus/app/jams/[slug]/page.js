import { getRequestSessionToken } from "@/utils/auth/requestSession";
import { getJam, requireJam } from "@/utils/jams/server";
import { cookies } from "next/headers";
import ModJamPageView from "@/components/mod-jams/ModJamPage";

export async function generateMetadata({ params }) {
	const { slug } = await params;
	const cookieStore = await cookies();
	const authToken = (await getRequestSessionToken(cookieStore)) || null;
	const { data } = await getJam(slug, authToken).catch(() => ({ data: null }));

	if(!data?.mod_jam) {
		return { title: "Mod Jam — Modifold" };
	}

	return {
		title: `${data.mod_jam.title} — Mod Jam — Modifold`,
		description: data.mod_jam.summary,
	};
}

export default async function ModJamPage({ params }) {
	const { slug } = await params;
	const cookieStore = await cookies();
	const authToken = (await getRequestSessionToken(cookieStore)) || null;
	const data = await requireJam(slug, authToken);

	return <ModJamPageView jam={data.mod_jam} submissions={data.submissions || []} jury={data.jury || []} nominations={data.nominations || []} permissions={data.permissions || {}} authToken={Boolean(authToken)} />;
}