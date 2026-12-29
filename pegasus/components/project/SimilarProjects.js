"use client";

import { useQuery } from "@tanstack/react-query";
import { useTranslations } from "next-intl";
import { apiClient } from "@/utils/api/client";
import DiscoverProjectRail from "@/components/pages/discover/DiscoverProjectRail";

export default function SimilarProjects({ project }) {
	const t = useTranslations("Discovery");
	const slug = project?.slug;
	const isPublic = project?.status === "approved" && project?.visibility === "public" && !project?.archive?.is_archived;

	const query = useQuery({
		queryKey: ["projects", "similar", slug],
		queryFn: async ({ signal }) => {
			const { data } = await apiClient.get(`/projects/${encodeURIComponent(slug)}/similar`, {
				params: { limit: 10 },
				signal,
			});
			return Array.isArray(data?.projects) ? data.projects : [];
		},
		enabled: Boolean(slug && isPublic),
		staleTime: 5 * 60 * 1000,
	});

	const projects = query.data || [];
	if(!projects.length) return null;

	return (
		<div className="project-similar-projects">
			<DiscoverProjectRail
				title={t("similar")}
				titleIcon={(
					<svg xmlns="http://www.w3.org/2000/svg" width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-sparkles" aria-hidden="true">
						<path d="M11.017 2.814a1 1 0 0 1 1.966 0l1.051 5.558a2 2 0 0 0 1.594 1.594l5.558 1.051a1 1 0 0 1 0 1.966l-5.558 1.051a2 2 0 0 0-1.594 1.594l-1.051 5.558a1 1 0 0 1-1.966 0l-1.051-5.558a2 2 0 0 0-1.594-1.594l-5.558-1.051a1 1 0 0 1 0-1.966l5.558-1.051a2 2 0 0 0 1.594-1.594z" />
						<path d="M20 2v4" />
						<path d="M22 4h-4" />
						<circle cx="4" cy="20" r="2" />
					</svg>
				)}
				projects={projects}
			/>
		</div>
	);
}