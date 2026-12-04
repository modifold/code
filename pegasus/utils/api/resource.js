import "server-only";
import { forbidden, notFound } from "next/navigation";

export class ApiResponseError extends Error {
	constructor(resource, status) {
		super(`Could not load ${resource}: API returned ${status}`);
		this.name = "ApiResponseError";
		this.status = status;
	}
}

export function requireApiResource(response, resource) {
	if(response.status === 401 || response.status === 403) forbidden();
	if(response.status === 404) notFound();
	if(!response.ok) throw new ApiResponseError(resource, response.status);
	return response.json();
}