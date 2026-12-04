export const authProviderQueryKeys = {
	all: ["auth-providers"],
	status: (viewerId) => [...authProviderQueryKeys.all, viewerId, "providers"],
	security: (viewerId, method) => [...authProviderQueryKeys.all, viewerId, method],
};