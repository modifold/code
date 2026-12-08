import { useEffect, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { apiClient } from "@/utils/api/client";
import { SLUG_MAX_LENGTH, validateSlug } from "@/utils/slug";

export default function useSlugAvailability({ value, savedSlug, endpoint, enabled }) {
	const queryClient = useQueryClient();
	const changed = value !== savedSlug;
	const validation = changed ? validateSlug(value) : null;
	const syntaxError = value.length > SLUG_MAX_LENGTH ? "too_long" : /[^a-z0-9-]/.test(value) ? "invalid_format" : validation?.reason;
	const candidate = enabled && changed && !syntaxError ? validation.normalized : "";
	const [debouncedCandidate, setDebouncedCandidate] = useState("");

	useEffect(() => {
		const timer = setTimeout(() => setDebouncedCandidate(candidate), 300);
		return () => clearTimeout(timer);
	}, [candidate]);

	const queryKey = ["slug-availability", endpoint, candidate];
	const query = useQuery({
		queryKey,
		enabled: Boolean(candidate) && debouncedCandidate === candidate,
		queryFn: async ({ signal }) => {
			const { data } = await apiClient.get(`${endpoint}/${encodeURIComponent(candidate)}`, { signal, timeout: 5000 });
			if(typeof data?.available !== "boolean") throw new Error("Invalid slug availability response");
			return data;
		},
		staleTime: 0,
		retry: false,
		networkMode: "always",
	});

	let status;
	let reason;
	if(enabled && changed) {
		if(syntaxError) {
			status = "invalid";
			reason = syntaxError;
		} else if(debouncedCandidate !== candidate || query.isFetching || query.isPending) {
			status = "checking";
		} else if(query.isError) {
			status = "checkFailed";
		} else if(query.data.available) {
			status = "available";
		} else {
			status = "invalid";
			reason = query.data.reason || "slug_taken";
		}
	}

	return {
		status,
		reason,
		valueToSave: validation?.normalized,
		blocksSave: status === "checking" || status === "invalid",
		markTaken: () => queryClient.setQueryData(queryKey, { available: false, reason: "slug_taken" }),
	};
}