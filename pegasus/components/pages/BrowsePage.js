"use client";

import PaginationPages from "@/components/ui/PaginationPages";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Skeleton } from "skullet/react";
import ProjectCard from "../project/ProjectCard";
import ProjectCardMedia from "../project/ProjectCardMedia";
import BrowseFiltersSidebar from "./browse/BrowseFiltersSidebar";
import BrowseToolbar from "./browse/BrowseToolbar";
import BrowseFiltersModal from "@/modal/BrowseFiltersModal";
import "@/styles/Browse.css";
import { useTranslations } from "next-intl";
import { useSearchParams, usePathname } from "next/navigation";
import { apiClient } from "@/utils/api/client";
import { projectQueryKeys } from "@/utils/projects/queryKeys";
import { getCategoryLabel } from "@/utils/categoryLabels";
import { getBrowseGameVersionGroups, getEffectiveBrowseGameVersions, normalizeGameVersionBranches } from "@/utils/gameVersions";

const skeletonProject = {
    slug: "loading", title: "Project name", summary: "A short description of this project and its features.",
    owner: { username: "Creator", slug: "creator" }, tags: ["adventure", "magic"],
    downloads: 1000, followers: 100, updated_at: "2026-01-01T00:00:00Z",
};

function parseQueryString(queryString, projectType) {
    const params = new URLSearchParams(queryString || "");
    const rawSort = params.get("sort");
    const rawPage = Number.parseInt(params.get("page"), 10);
    const gameVersions = normalizeGameVersionBranches(params.getAll("v"));

    return {
        tags: params.getAll("c"),
        gameVersions,
		useDefaultGameVersions: projectType !== "world" && projectType !== "prefab" && gameVersions.length === 0 && params.get("versions") !== "all",
        sort: ["downloads", "recent", "updated"].includes(rawSort) ? rawSort : "downloads",
        search: params.get("q") || "",
		dependencyProjectId: params.get("dependency") || "",
		dependencyType: ["required", "optional", "embedded"].includes(params.get("dependency_type")) ? params.get("dependency_type") : "required",
        page: Number.isFinite(rawPage) && rawPage > 0 ? rawPage : 1,
    };
}

function buildQueryString({ sort, search, tags, gameVersions, useDefaultGameVersions, dependencyProjectId, dependencyType, page }, projectType) {
    const params = new URLSearchParams();

    if(search) {
        params.set("q", search);
    }

    if(sort && sort !== "downloads") {
        params.set("sort", sort);
    }

    if(page > 1) {
        params.set("page", String(page));
    }

    [...tags].sort().forEach((tag) => params.append("c", tag));
    [...gameVersions].sort().forEach((version) => params.append("v", version));
	if(projectType !== "world" && projectType !== "prefab" && !useDefaultGameVersions && gameVersions.length === 0) {
        params.set("versions", "all");
    }

	if(dependencyProjectId) {
		params.set("dependency", dependencyProjectId);
		params.set("dependency_type", dependencyType);
	}

    return params.toString();
}

async function fetchBrowseProjects({ queryKey, signal }) {
    const [, , apiParams] = queryKey;
    const res = await apiClient.get("/projects", {
        params: apiParams,
        signal,
    });

    return {
        projects: res.data.projects || [],
        totalPages: res.data.totalPages || 1,
        timestamp: Date.now(),
    };
}

export default function BrowsePage({ projectType, initialData = null, initialCardView = "list", tags = [], gameVersions = [] }) {
    const t = useTranslations("BrowsePage");
    const tLabels = useTranslations("CategoryLabels");
    const searchParams = useSearchParams();
    const pathname = usePathname();
    const resultsRef = useRef(null);

    const urlQueryString = searchParams.toString();
    const {
        sort, search, tags: selectedTags, gameVersions: selectedGameVersions,
        useDefaultGameVersions, dependencyProjectId, dependencyType, page: currentPage,
    } = useMemo(() => parseQueryString(urlQueryString, projectType), [urlQueryString, projectType]);
    const [searchDraft, setSearchDraft] = useState(null);
    const searchInput = searchDraft && searchDraft.pathname === pathname && searchDraft.committed === search ? searchDraft.value : search;
    const [cardView, setCardView] = useState(initialCardView === "media" ? "media" : "list");
	const [isFiltersOpen, setIsFiltersOpen] = useState(false);
	const closeFilters = useCallback(() => setIsFiltersOpen(false), []);
	const effectiveGameVersions = getEffectiveBrowseGameVersions(selectedGameVersions, gameVersions, { useDefault: useDefaultGameVersions });
	const gameVersionGroups = getBrowseGameVersionGroups(gameVersions);
	const selectedDependencyQuery = useQuery({
		queryKey: ["projects", "dependency-options", { id: dependencyProjectId }],
		queryFn: async ({ signal }) => {
			const response = await apiClient.get("/projects/dependency-options", { params: { id: dependencyProjectId }, signal });
			return Array.isArray(response.data?.projects) ? response.data.projects : [];
		},
		enabled: projectType === "mod" && Boolean(dependencyProjectId),
		staleTime: 30 * 1000,
	});

	const scrollToResults = useCallback((force = false) => {
		if(!force && window.matchMedia("(max-width: 859px)").matches) {
			return;
		}

        requestAnimationFrame(() => {
            const results = resultsRef.current;
            if(!results || (!force && results.getBoundingClientRect().top >= 0)) {
                return;
            }

            results.scrollIntoView({
                behavior: window.matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth",
                block: "start",
            });
        });
    }, []);

    useEffect(() => {
        try {
            document.cookie = `browse_card_view_${projectType}=${encodeURIComponent(cardView)}; path=/; max-age=31536000; samesite=lax`;
        } catch {}
    }, [projectType, cardView]);

    const updateBrowseState = useCallback((update) => {
        const url = new URL(window.location.href);
        if(url.pathname !== pathname) {
            return false;
        }

        const queryString = url.searchParams.toString();
        const currentState = parseQueryString(queryString, projectType);
        const nextState = update(currentState);
        if(nextState === currentState) {
            return false;
        }

        const nextQueryString = buildQueryString(nextState, projectType);
        if(nextQueryString === queryString) {
            return false;
        }

        url.search = nextQueryString;
        window.history.replaceState(null, "", url);
        return true;
    }, [pathname, projectType]);

    useEffect(() => {
        if(!searchDraft) {
            return;
        }

        const url = new URL(window.location.href);
        if(searchDraft.pathname !== url.pathname || searchDraft.committed !== (url.searchParams.get("q") || "")) {
            setSearchDraft(null);
            return;
        }

        if(searchDraft.value === searchDraft.committed) {
            return;
        }

        const timer = setTimeout(() => {
            if(updateBrowseState((state) => state.search === searchDraft.committed ? { ...state, search: searchDraft.value, page: 1 } : state)) {
                scrollToResults();
            }
        }, 350);

        const cancelPendingSearch = () => {
            clearTimeout(timer);
            setSearchDraft(null);
        };

        const cancelOnLinkNavigation = (event) => {
            if(event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey || !(event.target instanceof Element)) {
                return;
            }

            const link = event.target.closest("a[href]");
            if(!link || (link.target && link.target !== "_self") || link.hasAttribute("download")) {
                return;
            }

            const target = new URL(link.href, window.location.href);
            if(target.origin === window.location.origin && (!target.hash || target.pathname !== window.location.pathname || target.search !== window.location.search)) {
                cancelPendingSearch();
            }
        };

        document.addEventListener("click", cancelOnLinkNavigation, true);
        window.addEventListener("popstate", cancelPendingSearch);
        return () => {
            clearTimeout(timer);
            document.removeEventListener("click", cancelOnLinkNavigation, true);
            window.removeEventListener("popstate", cancelPendingSearch);
        };
    }, [search, searchDraft, scrollToResults, updateBrowseState]);

    const apiParams = useMemo(() => {
		const effectiveGameVersions = getEffectiveBrowseGameVersions(selectedGameVersions, gameVersions, { useDefault: useDefaultGameVersions });
		const nextApiParams = {
			type: projectType,
			sort,
			search,
			tags: [...selectedTags].sort().join(","),
			page: currentPage,
			limit: 20,
		};

		if(effectiveGameVersions.length > 0) {
			nextApiParams.game_versions = [...effectiveGameVersions].sort().join(",");
		}

		if(dependencyProjectId) {
			nextApiParams.dependency_project = dependencyProjectId;
			nextApiParams.dependency_type = dependencyType;
		}

		return nextApiParams;
	}, [projectType, sort, search, selectedTags, selectedGameVersions, useDefaultGameVersions, gameVersions, dependencyProjectId, dependencyType, currentPage]);

    const apiKey = useMemo(() => JSON.stringify(apiParams), [apiParams]);
    const projectsQuery = useQuery({
        queryKey: projectQueryKeys.browse(apiParams),
        queryFn: fetchBrowseProjects,
        staleTime: 30 * 1000,
        placeholderData: (previousData, previousQuery) => {
            const previousParams = previousQuery?.queryKey?.[2];
            if(!previousParams) return undefined;
            const { page: previousPage, ...previousFilters } = previousParams;
            const { page, ...currentFilters } = apiParams;
            return JSON.stringify(previousFilters) === JSON.stringify(currentFilters) ? previousData : undefined;
        },
        initialData: initialData?.apiKey === apiKey ? {
            projects: initialData.projects || [],
            totalPages: initialData.totalPages || 1,
            timestamp: initialData.timestamp || Date.now(),
        } : undefined,
        initialDataUpdatedAt: initialData?.apiKey === apiKey ? initialData.timestamp : undefined,
    });

    const projectsData = projectsQuery.data;
    const projects = projectsData?.projects || [];
    const totalPages = projectsData?.totalPages || 1;
    const relativeTimeBase = projectsData?.timestamp || Date.now();
    const loading = projectsQuery.isPending;

    const toggleCardView = () => {
        setCardView((prev) => (prev === "media" ? "list" : "media"));
    };

    const updateFilters = (getChanges, shouldScroll = true) => {
        const changed = updateBrowseState((state) => ({ ...state, ...getChanges(state), page: 1 }));
        if(changed && shouldScroll) {
            scrollToResults();
        }
    };

    const toggleTag = (tag) => {
        updateFilters((state) => ({
            tags: state.tags.includes(tag) ? state.tags.filter((item) => item !== tag) : [...state.tags, tag],
        }));
    };

    const toggleGameVersion = (version) => {
        updateFilters((state) => ({
            gameVersions: state.gameVersions.includes(version)
                ? state.gameVersions.filter((item) => item !== version)
                : [...state.gameVersions, version],
            useDefaultGameVersions: false,
        }));
    };

    const selectGameVersionGroup = (versions, options = {}) => {
        const groupVersions = [...new Set(Array.isArray(versions) ? versions : [])];
        updateFilters((state) => {
            const isSelected = (state.useDefaultGameVersions && options.isDefault) || (groupVersions.length > 0 && groupVersions.every((version) => state.gameVersions.includes(version)));
            return {
                gameVersions: isSelected ? state.gameVersions.filter((version) => !groupVersions.includes(version)) : [...new Set([...state.gameVersions, ...groupVersions])],
                useDefaultGameVersions: false,
            };
        });
    };

    const emptyFilters = {
        tags: [],
        gameVersions: [],
        useDefaultGameVersions: false,
        dependencyProjectId: "",
        dependencyType: "required",
    };
    const clearFilters = () => {
        setSearchDraft(null);
        updateFilters(() => ({ ...emptyFilters, search: "", sort: "downloads" }));
    };

    const formatCategoryLabel = (tag) => getCategoryLabel(tLabels, tag);
    const clearMobileFilters = () => updateFilters(() => emptyFilters, false);
    const applyMobileFilters = (filters) => {
        updateFilters(() => ({
            tags: filters.selectedTags,
            gameVersions: filters.selectedGameVersions,
            useDefaultGameVersions: filters.useDefaultGameVersions,
            dependencyProjectId: filters.dependencyProjectId,
            dependencyType: filters.dependencyType,
        }), false);
        closeFilters();
    };
    const mobileFilterChips = selectedTags.map((tag) => ({
        key: `category-${tag}`,
        label: formatCategoryLabel(tag),
        onRemove: () => updateFilters((state) => ({ tags: state.tags.filter((item) => item !== tag) }), false),
    }));
    const removeMobileGameVersions = (versions) => {
        updateFilters((state) => ({
            gameVersions: getEffectiveBrowseGameVersions(state.gameVersions, gameVersions, { useDefault: state.useDefaultGameVersions }).filter((version) => !versions.includes(version)),
            useDefaultGameVersions: false,
        }), false);
    };
	const groupedVersions = new Set();

	gameVersionGroups.forEach((group) => {
		if(group.versions.every((version) => effectiveGameVersions.includes(version))) {
			group.versions.forEach((version) => groupedVersions.add(version));
			mobileFilterChips.push({
				key: `group-${group.key}`,
				label: `${group.label}${group.range_label ? ` (${group.range_label})` : ""}`,
				onRemove: () => removeMobileGameVersions(group.versions),
			});
		}
	});

	effectiveGameVersions.filter((version) => !groupedVersions.has(version)).forEach((version) => {
		mobileFilterChips.push({ key: `version-${version}`, label: version, onRemove: () => removeMobileGameVersions([version]) });
	});

	if(dependencyProjectId) {
		const project = selectedDependencyQuery.data?.[0];
		mobileFilterChips.push({
			key: "dependency",
			label: `${t("dependencies.title")}: ${project?.title || dependencyProjectId} (${t(`dependencies.types.${dependencyType}`)})`,
			onRemove: () => updateFilters(() => ({ dependencyProjectId: "", dependencyType: "required" }), false),
		});
	}

    const handleSortSelect = (sortOption) => updateFilters(() => ({ sort: sortOption }));

    const handleSearchChange = (event) => {
        const url = new URL(window.location.href);
        setSearchDraft({ pathname: url.pathname, committed: url.searchParams.get("q") || "", value: event.target.value });
    };

    const handleClearSearch = () => {
        setSearchDraft(null);
        updateFilters(() => ({ search: "" }));
    };

    const handleSelectDependencyProject = (projectId) => updateFilters(() => ({ dependencyProjectId: projectId, dependencyType: "required" }));
    const handleSelectDependencyType = (nextDependencyType) => updateFilters(() => ({ dependencyType: nextDependencyType }));
    const handleClearDependency = () => updateFilters(() => ({ dependencyProjectId: "", dependencyType: "required" }));

    const handlePageChange = (nextPage, shouldScrollToResults = false) => {
        const normalizedPage = Math.min(totalPages, Math.max(1, nextPage));
        const changed = updateBrowseState((state) => ({ ...state, page: normalizedPage }));
        if(changed && shouldScrollToResults) {
            scrollToResults(true);
        }
    };

    const getPageButtons = (shouldScrollToResults) => (
        <PaginationPages currentPage={currentPage} totalPages={totalPages} renderPage={(i) => (
            <button key={i} className={`button button--size-m pagination-button ${currentPage === i ? "button--type-primary" : "button--type-secondary"}`} onClick={() => handlePageChange(i, shouldScrollToResults)} aria-current={currentPage === i ? "page" : undefined}>
                {i}
            </button>
        )} />
    );

    const renderPaginationControls = ({ style, shouldScrollToResults = false } = {}) => {
        if(totalPages <= 1) {
            return null;
        }

        return (
            <div className="pagination-controls" style={style}>
                <button className="button button--size-m button--type-secondary button--icon-only" onClick={() => handlePageChange(currentPage - 1, shouldScrollToResults)} disabled={currentPage === 1} aria-disabled={currentPage === 1} aria-label={t("previous")}>
                    <svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-chevron-left-icon lucide-chevron-left">
                        <path d="m15 18-6-6 6-6"/>
                    </svg>
                </button>

                {getPageButtons(shouldScrollToResults)}

                <button className="button button--size-m button--type-secondary button--icon-only" onClick={() => handlePageChange(currentPage + 1, shouldScrollToResults)} disabled={currentPage === totalPages} aria-disabled={currentPage === totalPages} aria-label={t("next")}>
                    <svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-chevron-right-icon lucide-chevron-right">
                        <path d="m9 18 6-6-6-6"/>
                    </svg>
                </button>
            </div>
        );
    };

    return (
        <div className="browse-page">
            <BrowseFiltersSidebar t={t} projectType={projectType} tags={tags} selectedTags={selectedTags} onToggleTag={toggleTag} gameVersions={gameVersions} selectedGameVersions={selectedGameVersions} useDefaultGameVersions={useDefaultGameVersions} onToggleGameVersion={toggleGameVersion} onSelectGameVersionGroup={selectGameVersionGroup} selectedDependencyProjectId={dependencyProjectId} dependencyType={dependencyType} onSelectDependencyProject={handleSelectDependencyProject} onSelectDependencyType={handleSelectDependencyType} onClearDependency={handleClearDependency} onClearFilters={clearFilters} getCategoryLabel={formatCategoryLabel} />

            <div className="browse-content">
                <BrowseToolbar t={t} searchInput={searchInput} onSearchChange={handleSearchChange} onClearSearch={handleClearSearch} cardView={cardView} onToggleCardView={toggleCardView} sort={sort} onSortSelect={handleSortSelect} paginationControls={renderPaginationControls({ style: { marginTop: 0, marginLeft: "auto" } })} onOpenFilters={() => setIsFiltersOpen(true)} filterCount={mobileFilterChips.length} isFiltersOpen={isFiltersOpen} />

				{mobileFilterChips.length > 0 && (
					<div className="browse-selected-filters browse-selected-filters--mobile" aria-label={t("mobileFilters.selected")}>
						{mobileFilterChips.map((chip) => (
							<button key={chip.key} className="browse-selected-filter-chip" type="button" onClick={chip.onRemove} aria-label={t("mobileFilters.remove", { label: chip.label })}>
								<span>{chip.label}</span>

								<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true">
									<path d="m6 6 12 12M18 6 6 18" />
								</svg>
							</button>
						))}

						{mobileFilterChips.length > 1 && (
							<button type="button" className="browse-selected-filter-chip" onClick={clearMobileFilters}>
                                {t("clearAllFilters")}
                            </button>
						)}
					</div>
				)}

                {(selectedTags.length > 0 || selectedGameVersions.length > 0) && (
                    <div className="browse-selected-filters browse-selected-filters--desktop">
                        {selectedTags.length + selectedGameVersions.length > 1 && (
                            <button className="browse-selected-filter-chip" type="button" onClick={clearFilters}>
                                <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-circle-x-icon lucide-circle-x">
                                    <circle cx="12" cy="12" r="10"/>
                                    <path d="m15 9-6 6"/>
                                    <path d="m9 9 6 6"/>
                                </svg>

                                {t("clearAllFilters")}
                            </button>
                        )}

                        {selectedTags.map((tag) => (
                            <button key={tag} className="browse-selected-filter-chip" type="button" onClick={() => toggleTag(tag)}>
                                <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-x-icon lucide-x">
                                    <path d="M18 6 6 18"/>
                                    <path d="m6 6 12 12"/>
                                </svg>

                                {formatCategoryLabel(tag)}
                            </button>
                        ))}

                        {selectedGameVersions.map((version) => (
                            <button key={version} className="browse-selected-filter-chip" type="button" onClick={() => toggleGameVersion(version)}>
                                <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-x-icon lucide-x">
                                    <path d="M18 6 6 18"/>
                                    <path d="m6 6 12 12"/>
                                </svg>

                                {version}
                            </button>
                        ))}
                    </div>
                )}

                {loading ? (
                    <div ref={resultsRef} className={cardView === "media" ? "browse-project-grid" : "browse-project-list"} aria-label={t("loading")} aria-busy="true">
                        {Array.from({ length: 10 }).map((_, index) => (
                            <Skeleton key={index} loading remember={false}>
                                {cardView === "media" ? <ProjectCardMedia project={skeletonProject} /> : <ProjectCard project={skeletonProject} />}
                            </Skeleton>
                        ))}
                    </div>
                ) : projectsQuery.isError && !projectsData ? (
                    <div ref={resultsRef} className="subsite-empty-feed browse-status">
                        <p className="subsite-empty-feed__title" role="status">{t("loadError")}</p>
                        <button type="button" className="button button--size-m button--type-secondary" onClick={() => projectsQuery.refetch()} disabled={projectsQuery.isFetching}>{t("retry")}</button>
                    </div>
                ) : projects.length > 0 ? (
                    <div ref={resultsRef} className={cardView === "media" ? "browse-project-grid" : "browse-project-list"} aria-busy={projectsQuery.isFetching}>
                        {projects.map((project) => (
                            cardView === "media" ? <ProjectCardMedia key={project.id} project={project} relativeTimeBase={relativeTimeBase} /> : <ProjectCard key={project.id} project={project} relativeTimeBase={relativeTimeBase} />
                        ))}
                    </div>
                ) : (
                    <div ref={resultsRef} className="subsite-empty-feed">
                        <img src="/images/kweebec.png" alt="" style={{ width: "200px" }} />

                        <p className="subsite-empty-feed__title">{t("noProjects")}</p>
                    </div>
                )}

                {projectsQuery.isError && projectsData && (
                    <div className="browse-status">
                        <p role="status">{t("refreshError")}</p>
                        <button type="button" className="button button--size-m button--type-secondary" onClick={() => projectsQuery.refetch()} disabled={projectsQuery.isFetching}>{t("retry")}</button>
                    </div>
                )}
                {renderPaginationControls({ shouldScrollToResults: true })}
            </div>

			<BrowseFiltersModal
				isOpen={isFiltersOpen}
				onClose={closeFilters}
				onApply={applyMobileFilters}
				t={t}
				filters={{ selectedTags, selectedGameVersions, useDefaultGameVersions, dependencyProjectId, dependencyType }}
				sidebarProps={{ projectType, tags, gameVersions, getCategoryLabel: formatCategoryLabel }}
			/>
        </div>
    );
}