import "server-only";
import { cache } from "react";
import { getServerApiBase, serverApiFetch } from "@/utils/api/server";
import { ApiResponseError, requireApiResource } from "@/utils/api/resource";
import { forbidden, notFound } from "next/navigation";

export const getOrganization = cache(async (slug, authToken = "") => {
	const response = await serverApiFetch(`${getServerApiBase()}/organizations/${encodeURIComponent(slug)}`, authToken
		? { headers: { Authorization: `Bearer ${authToken}` }, cache: "no-store" }
		: { next: { revalidate: 60, tags: [`organization:${slug}`] } });
	return { status: response.status, data: response.ok ? await response.json() : null };
});

export async function requireOrganization(slug, authToken) {
	const { status, data } = await getOrganization(slug, authToken);
	if([401, 403, 404].includes(status)) notFound();
	if(!data) throw new ApiResponseError("organization", status);
	return data;
}

export const getOrganizationSettings = cache(async (slug, authToken) => {
	if(!authToken) forbidden();
	const response = await serverApiFetch(`${getServerApiBase()}/organizations/${encodeURIComponent(slug)}/settings`, {
		headers: { Authorization: `Bearer ${authToken}` },
		cache: "no-store",
	});
	return requireApiResource(response, "organization settings");
});