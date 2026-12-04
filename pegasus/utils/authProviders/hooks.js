"use client";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { apiClient } from "@/utils/api/client";
import { authProviderQueryKeys } from "@/utils/authProviders/queryKeys";

export function useAuthProviders({ authToken, viewerId, initialData = null }) {
	return useQuery({
		queryKey: authProviderQueryKeys.status(viewerId),
		queryFn: async ({ signal }) => {
			const response = await apiClient.get("/auth/providers", {
				signal,
			});
			return response.data;
		},
		initialData: initialData || undefined,
		enabled: Boolean(viewerId && authToken),
		staleTime: 30 * 1000,
	});
}

export function useAccountSecurityStatus({ authToken, viewerId, method, initialData }) {
	return useQuery({
		queryKey: authProviderQueryKeys.security(viewerId, method),
		queryFn: async ({ signal }) => {
			const response = await apiClient.get(`/auth/${method}/status`, {
				signal,
			});
			return response.data;
		},
		initialData: initialData ?? undefined,
		enabled: Boolean(viewerId && authToken),
	});
}

export function useStartAuthProviderLink({ authToken }) {
	return useMutation({
		mutationFn: async ({ provider, next }) => {
			const response = await apiClient.post(`/auth/providers/${provider}/link/start`, { next }, { withCredentials: true });
			return response.data;
		},
	});
}

export function useDisconnectAuthProvider({ authToken, viewerId }) {
	const queryClient = useQueryClient();

	return useMutation({
		mutationFn: async ({ provider }) => {
			const response = await apiClient.delete(`/auth/providers/${provider}`, {});
			return response.data;
		},
		onSuccess: (data) => {
			queryClient.setQueryData(authProviderQueryKeys.status(viewerId), data);
		},
	});
}