"use client";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useAuth } from "@/components/providers/AuthProvider";
import { apiClient } from "@/utils/api/client";
import { moderationStatisticsQueryKeys, userModerationQueryKeys } from "./queryKeys";

export function useModerationStatistics({ authToken, timeRange, initialAnalytics }) {
	const { user } = useAuth();

	return useQuery({
		queryKey: moderationStatisticsQueryKeys.analytics(user?.id, timeRange),
		queryFn: async ({ signal }) => {
			const response = await apiClient.get("/moderation/analytics", {
				params: { time_range: timeRange },
				signal,
			});

			return response.data;
		},
		initialData: timeRange === "30d" ? initialAnalytics || undefined : undefined,
		enabled: Boolean(authToken),
	});
}

export function useModerationUsers({ authToken, page, search, initialData }) {
	const { user } = useAuth();

	return useQuery({
		queryKey: userModerationQueryKeys.list(user?.id, page, search),
		queryFn: async ({ signal }) => {
			const response = await apiClient.get("/moderation/users", {
				params: {
					page,
					limit: 15,
					search,
				},
				signal,
			});

			return {
				...response.data,
				users: Array.isArray(response.data?.users) ? response.data.users : [],
			};
		},
		initialData: page === 1 && !search ? initialData || undefined : undefined,
		enabled: Boolean(authToken),
	});
}

export function useUserModerationActions({ authToken, userId }) {
	const { user } = useAuth();
	const queryClient = useQueryClient();
	const invalidate = () => queryClient.invalidateQueries({ queryKey: userModerationQueryKeys.root(user?.id) });

	const saveUser = useMutation({
		mutationFn: async (data) => (
			await apiClient.put(`/moderation/users/${userId}`, data, {})
		).data,
		onSuccess: invalidate,
	});

	const updateAchievement = useMutation({
		mutationFn: async ({ code, earned }) => (
			await apiClient.put(`/moderation/users/${userId}/achievements/${encodeURIComponent(code)}`, { earned }, {})
		).data,
		onSuccess: invalidate,
	});

	return { saveUser, updateAchievement };
}

export function useModerationAchievements({ authToken, userId, enabled }) {
	const { user } = useAuth();

	return useQuery({
		queryKey: userModerationQueryKeys.achievements(user?.id, userId),
		queryFn: async ({ signal }) => {
			const response = await apiClient.get(`/moderation/users/${userId}/achievements`, {
				signal,
			});

			return Array.isArray(response.data?.achievements) ? response.data.achievements : [];
		},
		enabled: Boolean(enabled && userId && authToken),
		staleTime: 0,
	});
}
export function useModerationQueue({
	endpoint, collection, params, initialViewerId, initialRows, initialTotalPages, useInitialData,
}) {
	const { user } = useAuth();
	const viewerId = user?.id;
	const queryClient = useQueryClient();
	const queueKey = ["moderation-queue", viewerId, endpoint];
	const path = endpoint === "projects" ? "/moderation" : `/moderation/${endpoint}`;
	const { data, error } = useQuery({
		queryKey: [...queueKey, params],
		queryFn: async ({ signal }) => {
			const { data: result } = await apiClient.get(path, { params, signal });
			return { rows: result[collection] || [], totalPages: result.totalPages || 1 };
		},
		enabled: Boolean(viewerId),
		initialData: viewerId === initialViewerId && useInitialData && initialRows
			? { rows: initialRows, totalPages: initialTotalPages || 1 }
			: undefined,
		placeholderData: (previous, previousQuery) => previousQuery?.queryKey[1] === viewerId ? previous : undefined,
	});

	function updateRows(update) {
		const filter = { queryKey: queueKey };
		void queryClient.cancelQueries(filter).then(() => {
			queryClient.setQueriesData(filter, (current) => current && { ...current, rows: update(current.rows) });
			return queryClient.invalidateQueries(filter);
		});
	}

	return { rows: data?.rows || [], totalPages: data?.totalPages || 1, updateRows, error };
}