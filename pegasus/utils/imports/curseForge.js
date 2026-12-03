import { apiClient } from "@/utils/api/client";

export const prepareCurseForgeProfile = async ({ profileUrl }) => {
	const response = await apiClient.post("/v2/imports/curseforge/profile", { profile_url: profileUrl });
	return response.data;
};

export const verifyCurseForgeImport = async ({ importId, code }) => {
	const response = await apiClient.post(`/v2/imports/curseforge/${importId}/verify`, { code });
	return response.data;
};

export const prepareCurseForgeProjects = async ({ projectUrls }) => {
	const response = await apiClient.post("/v2/imports/curseforge/projects", { project_urls: projectUrls });
	return response.data;
};

export const startCurseForgeImport = async ({ importId, projectIds }) => {
	const response = await apiClient.post(`/v2/imports/curseforge/${importId}/start`, { project_ids: projectIds });
	return response.data;
};

export const retryCurseForgeImportItem = async ({ importId, itemId }) => {
	const response = await apiClient.post(`/v2/imports/curseforge/${importId}/items/${itemId}/retry`, {});
	return response.data;
};

export const getCurseForgeImport = async ({ importId, signal }) => {
	const response = await apiClient.get(`/v2/imports/curseforge/${importId}`, { signal });
	return response.data;
};