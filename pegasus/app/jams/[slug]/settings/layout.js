import { getRequestSessionToken } from "@/utils/auth/requestSession";
import { requireJam } from "@/utils/jams/server";
import ModJamSettingsSidebar from "@/components/mod-jams/settings/ModJamSettingsSidebar";

export default async function ModJamSettingsLayout({ children, params }) {
	const { slug } = await params;
	const authToken = await getRequestSessionToken();


	const data = await requireJam(slug, authToken, true);

	return (
		<div className="layout">
			<div className="page-content settings-page">
				<ModJamSettingsSidebar jam={data.mod_jam} />
				
				{children}
			</div>
		</div>
	);
}