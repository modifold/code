export function onRequestError(error, request, context) {
	console.error("Pegasus request error", {
		method: request.method,
		route: context.routePath,
		name: error.name,
		digest: error.digest,
	});
}