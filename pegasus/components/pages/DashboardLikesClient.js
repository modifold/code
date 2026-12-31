"use client";
import { apiClient } from "@/utils/api/client";
import { useQuery } from "@tanstack/react-query";

import PaginationPages from "@/components/ui/PaginationPages";

import { useEffect, useState } from "react";
import { useAuth } from "../providers/AuthProvider";
import { useRouter } from "next/navigation";
import { useTranslations } from "next-intl";
import ProjectCard from "@/components/project/ProjectCard";
import UserSettingsSidebar from "@/components/ui/UserSettingsSidebar";
import { projectQueryKeys } from "@/utils/projects/queryKeys";

export default function DashboardLikesClient({ initialProjects, initialTotalPages, initialPage, initialViewerId }) {
	const t = useTranslations("LikesDashboardClient");
	const tSidebar = useTranslations("SettingsBlogPage.sidebar");
	const router = useRouter();
	const { isLoggedIn, user } = useAuth();
	const { id: viewerId } = user || {};
	const [currentPage, setCurrentPage] = useState(initialPage || 1);
	const initialData = viewerId && viewerId === initialViewerId && currentPage === initialPage
		? { projects: initialProjects, totalPages: initialTotalPages }
		: undefined;
	const likedProjects = useQuery({
		queryKey: projectQueryKeys.liked(viewerId, currentPage),
		queryFn: async ({ signal }) => {
			const { data } = await apiClient.get("/users/me/likes", { params: { page: currentPage, limit: 20 }, signal });
			return { projects: data?.projects || [], totalPages: data?.totalPages || 1 };
		},
		initialData,
		enabled: Boolean(viewerId),
	});
	const projects = likedProjects.data?.projects || [];
	const totalPages = likedProjects.data?.totalPages || 1;
	const loading = likedProjects.isPending;

	useEffect(() => {
		if(!isLoggedIn) router.push("/");
	}, [isLoggedIn, router]);

	const getPageButtons = () => (
        <PaginationPages currentPage={currentPage} totalPages={totalPages} renderPage={(i) => (
            <button key={i} className={`button button--size-m pagination-button ${currentPage === i ? "button--type-primary" : "button--type-secondary"}`} onClick={() => setCurrentPage(i)} aria-current={currentPage === i ? "page" : undefined}>
				{i}
			</button>
        )} />
    );

	return (
		<div className="layout">
			<div className="page-content settings-page">
				<UserSettingsSidebar
					user={user}
					profileIconAlt={tSidebar("profileIconAlt")}
					mode="dashboard"
					labels={{
						projects: tSidebar("projects"),
						analytics: tSidebar("analytics"),
						likes: tSidebar("likes"),
						organizations: tSidebar("organizations"),
						jams: tSidebar("jams"),
						notifications: tSidebar("notifications"),
						settings: tSidebar("settings"),
						apiTokens: tSidebar("apiTokens"),
						verification: tSidebar("verification"),
					}}
				/>

				<div className="settings-content">
					{loading ? (
						<div className="subsite-empty-feed">
							<p className="subsite-empty-feed__title">{t("loading")}</p>
						</div>
					) : projects.length > 0 ? (
						<div className="projects-grid">
							{projects.map((project) => (
								<ProjectCard key={project.id || project.slug} project={project} showLikeButton />
							))}
						</div>
					) : (
						<div className="notifications">
							<div className="subsite-empty-feed">
								<p className="subsite-empty-feed__title">{t("noLikes")}</p>
							</div>
						</div>
					)}

					{totalPages > 1 && (
						<div className="pagination-controls">
							<button className="button button--size-m button--type-secondary" onClick={() => setCurrentPage((prev) => Math.max(1, prev - 1))} disabled={currentPage === 1} aria-disabled={currentPage === 1}>
								{t("previous")}
							</button>

							{getPageButtons()}

							<button className="button button--size-m button--type-secondary" onClick={() => setCurrentPage((prev) => Math.min(totalPages, prev + 1))} disabled={currentPage === totalPages} aria-disabled={currentPage === totalPages}>
								{t("next")}
							</button>
						</div>
					)}
				</div>
			</div>
		</div>
	);
}