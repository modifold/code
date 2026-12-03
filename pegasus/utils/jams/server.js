import "server-only";
import { cache } from "react";
import { forbidden, notFound } from "next/navigation";
import { getServerApiBase, serverApiFetch } from "@/utils/api/server";
import { ApiResponseError } from "@/utils/api/resource";

export const getJam = cache(async (slug, authToken) => {
	const response = await serverApiFetch(`${getServerApiBase()}/mod-jams/${encodeURIComponent(slug)}`, {
		headers: authToken ? { Authorization: `Bearer ${authToken}` } : undefined,
		cache: "no-store",
	});
	if(!response.ok) return { status: response.status, data: null };

	return { status: response.status, data: await response.json() };
});

export async function requireJam(slug, authToken, forEditing = false) {
	if(forEditing && !authToken) forbidden();

	const { status, data } = await getJam(slug, authToken);
	if(status === 401 || status === 403) forbidden();
	if(status >= 400 && status !== 404) throw new ApiResponseError("mod jam", status);
	if(!data?.mod_jam) notFound();
	if(forEditing && !data.permissions?.can_edit) forbidden();
	return data;
}