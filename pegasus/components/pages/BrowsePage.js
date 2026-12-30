"use client";

import { useAuth } from "@/components/providers/AuthProvider";
import PaginationPages from "@/components/ui/PaginationPages";

import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Skeleton } from "skullet/react";
import ProjectCard from "../project/ProjectCard";
import ProjectCardMedia from "../project/ProjectCardMedia";
import BrowseFiltersSidebar from "./browse/BrowseFiltersSidebar";
import BrowseToolbar from "./browse/BrowseToolbar";
import BrowseFiltersModal from "@/modal/BrowseFiltersModal";
import "@/styles/Browse.css";
import { useNow, useTranslations } from "next-intl";
import { useSearchParams, usePathname } from "next/navigation";
import { apiClient } from "@/utils/api/client";
import { parseQueryString, buildQueryString, getBrowseApiParams, getDefaultBrowseSort, isLibraryTag, RECOMMENDED_SORT_DEFAULT_ENABLED } from "@/utils/projects/browse";
import { getBrowseSnapshot, setBrowseSnapshot } from "@/utils/projects/browseSnapshot";
import { getClientRecParams } from "@/utils/projects/tasteProfile";
import { projectQueryKeys } from "@/utils/projects/queryKeys";
import { getCategoryLabel } from "@/utils/categoryLabels";
import { getBrowseGameVersionGroups, getEffectiveBrowseGameVersions, normalizeGameVersionBranches } from "@/utils/gameVersions";

const skeletonProject = {
    isSkeleton: true, slug: "loading", title: "Project name", summary: "A short description of this project and its features.",
    owner: { username: "Creator", slug: "creator" }, tags: ["adventure", "magic"],
    downloads: 1000, followers: 100, updated_at: "2026-01-01T00:00:00Z",
};

const subscribeToHydration = () => () => {};

function getBrowseRecommendation(client, scopeKey, scope) {
	return getBrowseSnapshot(scope) ?? client.getQueriesData({ queryKey: scopeKey })
		.find(([, data]) => data?.recommendation)?.[1].recommendation;
}

async function fetchBrowseProjects({ client, queryKey, signal }) {
	const [, , filters, , page] = queryKey;
	const scopeKey = queryKey.slice(0, -1);
	const scope = JSON.stringify(scopeKey);
	const ranked = filters.sort === "recommended";
	/* The API scopes snapshots to the taste and skip signals that created them */
	const previous = ranked ? getBrowseRecommendation(client, scopeKey, scope) : null;
	const getFreshRecParams = () => ranked && !filters.search ? getClientRecParams() : {};
	let recParams = previous?.recParams ?? getFreshRecParams();
	const fetchPage = (params, snapshot) => apiClient.get("/projects", {
		params: { ...filters, page, ...params, snapshot },
		signal,
	});

	let response;
	try {
		response = await fetchPage(recParams, previous?.snapshot);
	} catch(error) {
		if(!previous?.snapshot || error.response?.status !== 409) throw error;

		recParams = getFreshRecParams();
		response = await fetchPage(recParams);
	}

	signal.throwIfAborted();
	const { data } = response;
	const snapshot = data.pagination?.snapshot;
	const recommendation = snapshot ? { snapshot, recParams } : null;
	if(recommendation) {
		setBrowseSnapshot(scope, recommendation);
		if(previous?.snapshot && previous.snapshot !== snapshot) {
			client.removeQueries({
				queryKey: scopeKey,
				predicate: (query) => query.queryKey.at(-1) !== page && !query.isActive(),
			});
		}
	}

	return {
		projects: data.projects || [],
		recommendation,
		totalPages: data.totalPages || 1,
		timestamp: Date.now(),
	};
}

export default function BrowsePage({ projectType, initialData = null, initialCardView = "list", recommendedSortEnabled = RECOMMENDED_SORT_DEFAULT_ENABLED, tags = [], gameVersions = [] }) {
    const t = useTranslations("BrowsePage");
    const discovery = useTranslations("Discovery");
	const { user } = useAuth();
	const queryClient = useQueryClient();
	const tLabels = useTranslations("CategoryLabels");
    const searchParams = useSearchParams();
    const pathname = usePathname();
    const resultsRef = useRef(null);
	const appliedInitialData = useRef(null);
	const hydrated = useSyncExternalStore(subscribeToHydration, () => true, () => false);

    const urlQueryString = searchParams.toString();
	const legacySnapshotQuery = hydrated && searchParams.has("snapshot") ? urlQueryString : null;
    const {
        sort, search, tags: selectedTags, excludedTags, useDefaultExcludeLibraries, gameVersions: selectedGameVersions,
        useDefaultGameVersions, dependencyProjectId, dependencyType, page: currentPage,
    } = useMemo(() => parseQueryString(urlQueryString, projectType, { recommendedSortEnabled }), [urlQueryString, projectType, recommendedSortEnabled]);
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

	useEffect(() => {
		if(!legacySnapshotQuery) return;

		const url = new URL(window.location.href);
		if(url.pathname === pathname && url.searchParams.has("snapshot")) {
			url.searchParams.delete("snapshot");
			window.history.replaceState(null, "", url);
		}
	}, [pathname, legacySnapshotQuery]);

    const updateBrowseState = useCallback((update, push = false) => {
        const url = new URL(window.location.href);
        if(url.pathname !== pathname) {
            return false;
        }

        const queryString = url.searchParams.toString();
        const currentState = parseQueryString(queryString, projectType, { recommendedSortEnabled });
        const nextState = update(currentState);
        if(nextState === currentState) {
            return false;
        }

        const nextQueryString = buildQueryString(nextState, projectType, { recommendedSortEnabled });
        if(nextQueryString === queryString) {
            return false;
        }

        url.search = nextQueryString;
        if(push) {
            window.history.pushState(null, "", url);
        } else {
            window.history.replaceState(null, "", url);
        }
        return true;
    }, [pathname, projectType, recommendedSortEnabled]);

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

    const apiParams = useMemo(() => getBrowseApiParams({
        sort, search, tags: selectedTags, excludedTags, useDefaultExcludeLibraries, gameVersions: selectedGameVersions,
        useDefaultGameVersions, dependencyProjectId, dependencyType, page: currentPage,
    }, projectType, gameVersions), [projectType, sort, search, selectedTags, excludedTags, useDefaultExcludeLibraries, selectedGameVersions, useDefaultGameVersions, gameVersions, dependencyProjectId, dependencyType, currentPage]);

    const now = useNow();
    const apiKey = useMemo(() => JSON.stringify(apiParams), [apiParams]);
	const { scopeKey, queryKey, page } = useMemo(() => {
		const { page, ...filters } = apiParams;
		const scopeKey = projectQueryKeys.browse(filters, user?.id);
		return { scopeKey, queryKey: [...scopeKey, page], page };
	}, [apiParams, user?.id]);
	const snapshotScope = JSON.stringify(scopeKey);
	const matchingInitialData = initialData?.apiKey === apiKey && initialData.viewerId === user?.id ? initialData : undefined;
    const projectsQuery = useQuery({
        queryKey,
		enabled: hydrated,
		retry: (count, error) => error.response?.status !== 409 && count < 1,
        queryFn: fetchBrowseProjects,
		staleTime: (query) => {
			/* Keep the server-rendered ranking until pagination replaces its snapshot */
			if(query.state.data?.apiKey && query.state.data.recommendation) return Infinity;

			const stored = hydrated && sort === "recommended" ? getBrowseSnapshot(snapshotScope) : null;
			return stored && stored.snapshot !== query.state.data?.recommendation?.snapshot ? 0 : 30 * 1000;
		},
        placeholderData: (previousData, previousQuery) => {
            return previousQuery && JSON.stringify(previousQuery.queryKey.slice(0, -1)) === snapshotScope
                ? previousData : undefined;
        },
        initialData: () => {
			const recommendation = matchingInitialData?.recommendation;
			const active = hydrated && recommendation ? getBrowseRecommendation(queryClient, scopeKey, snapshotScope) : null;
			return active && active.snapshot !== recommendation.snapshot ? undefined : matchingInitialData;
		},
        initialDataUpdatedAt: matchingInitialData?.timestamp,
    });

    useEffect(() => {
		if(!matchingInitialData || appliedInitialData.current === matchingInitialData) return;
		appliedInitialData.current = matchingInitialData;

		const recommendation = matchingInitialData.recommendation;
		if(recommendation) {
			void queryClient.cancelQueries({ queryKey: scopeKey });
			setBrowseSnapshot(snapshotScope, recommendation);
			queryClient.removeQueries({
				queryKey: scopeKey,
				predicate: (query) => query.queryKey.at(-1) !== page && !query.isActive()
					&& query.state.data?.recommendation?.snapshot !== recommendation.snapshot,
			});
		}
		queryClient.setQueryData(queryKey, matchingInitialData, { updatedAt: matchingInitialData.timestamp });
	}, [matchingInitialData, page, queryClient, queryKey, scopeKey, snapshotScope]);

	const projectsData = projectsQuery.data;
    const projects = projectsData?.projects || [];
    const totalPages = projectsData?.totalPages || 1;
    const relativeTimeBase = projectsData?.timestamp ?? now;
    const loading = projectsQuery.isPending || projectsQuery.isPlaceholderData;
	const canCorrectPage = hydrated && projectsQuery.isSuccess;

	useEffect(() => {
		if(canCorrectPage && !projectsQuery.isFetching && !projectsQuery.isPlaceholderData && currentPage > totalPages) {
			if(new URLSearchParams(window.location.search).toString() !== urlQueryString) return;

			updateBrowseState((state) => state.page === currentPage ? { ...state, page: totalPages } : state);
		}
	}, [currentPage, totalPages, canCorrectPage, projectsQuery.isFetching, projectsQuery.isPlaceholderData, updateBrowseState, urlQueryString]);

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
            excludedTags: state.excludedTags.filter((item) => item !== tag),
            useDefaultExcludeLibraries: isLibraryTag(tag) ? false : state.useDefaultExcludeLibraries,
        }));
    };

    const toggleExcludeTag = (tag) => {
        updateFilters((state) => {
            const isLib = isLibraryTag(tag);
            const isExcluded = state.excludedTags.includes(tag) || (isLib && state.useDefaultExcludeLibraries);
            if(isExcluded) {
                return {
                    excludedTags: state.excludedTags.filter((item) => item !== tag),
                    useDefaultExcludeLibraries: isLib ? false : state.useDefaultExcludeLibraries,
                };
            }

            const useDefaultLibrary = isLib && projectType === "mod" && !state.search && !state.dependencyProjectId;
            
            return {
                tags: state.tags.filter((item) => item !== tag),
                excludedTags: useDefaultLibrary
                    ? state.excludedTags.filter((item) => item !== tag)
                    : [...state.excludedTags.filter((item) => item !== tag), tag],
                useDefaultExcludeLibraries: isLib ? useDefaultLibrary : state.useDefaultExcludeLibraries,
            };
        });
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
        excludedTags: [],
        useDefaultExcludeLibraries: projectType === "mod",
        gameVersions: [],
        useDefaultGameVersions: false,
        dependencyProjectId: "",
        dependencyType: "required",
    };

    const clearFilters = () => {
        setSearchDraft(null);
        updateFilters(() => ({ ...emptyFilters, search: "", sort: getDefaultBrowseSort(recommendedSortEnabled) }));
    };

    const formatCategoryLabel = (tag) => getCategoryLabel(tLabels, tag);
    const clearMobileFilters = () => updateFilters(() => emptyFilters, false);
    const applyMobileFilters = (filters) => {
        updateFilters(() => ({
            tags: filters.selectedTags,
            excludedTags: filters.excludedTags,
            useDefaultExcludeLibraries: filters.useDefaultExcludeLibraries,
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

	excludedTags.forEach((tag) => {
		mobileFilterChips.push({
			key: `exclude-${tag}`,
			excluded: true,
			label: discovery("excludedChip", { category: formatCategoryLabel(tag) }),
			onRemove: () => updateFilters((state) => ({ excludedTags: state.excludedTags.filter((item) => item !== tag) }), false),
		});
	});
    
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
        const changed = updateBrowseState((state) => state.page === normalizedPage ? state : { ...state, page: normalizedPage }, true);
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
            <BrowseFiltersSidebar t={t} projectType={projectType} tags={tags} selectedTags={selectedTags} excludedTags={excludedTags} useDefaultExcludeLibraries={useDefaultExcludeLibraries} onToggleTag={toggleTag} onToggleExcludeTag={toggleExcludeTag} gameVersions={gameVersions} selectedGameVersions={selectedGameVersions} useDefaultGameVersions={useDefaultGameVersions} onToggleGameVersion={toggleGameVersion} onSelectGameVersionGroup={selectGameVersionGroup} selectedDependencyProjectId={dependencyProjectId} dependencyType={dependencyType} onSelectDependencyProject={handleSelectDependencyProject} onSelectDependencyType={handleSelectDependencyType} onClearDependency={handleClearDependency} onClearFilters={clearFilters} getCategoryLabel={formatCategoryLabel} />

            <div className="browse-content">
                <BrowseToolbar t={t} searchInput={searchInput} onSearchChange={handleSearchChange} onClearSearch={handleClearSearch} cardView={cardView} onToggleCardView={toggleCardView} sort={sort} onSortSelect={handleSortSelect} recommendedSortEnabled={recommendedSortEnabled} paginationControls={renderPaginationControls({ style: { marginTop: 0, marginLeft: "auto" } })} onOpenFilters={() => setIsFiltersOpen(true)} filterCount={mobileFilterChips.length} isFiltersOpen={isFiltersOpen} />

				{mobileFilterChips.length > 0 && (
					<div className="browse-selected-filters browse-selected-filters--mobile" aria-label={t("mobileFilters.selected")}>
						{mobileFilterChips.map((chip) => (
							<button key={chip.key} className={`browse-selected-filter-chip${chip.excluded ? " browse-selected-filter-chip--excluded" : ""}`} type="button" onClick={chip.onRemove} aria-label={t("mobileFilters.remove", { label: chip.label })}>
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

                {(selectedTags.length > 0 || excludedTags.length > 0 || selectedGameVersions.length > 0) && (
                    <div className="browse-selected-filters browse-selected-filters--desktop">
                        {selectedTags.length + excludedTags.length + selectedGameVersions.length > 1 && (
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

                        {excludedTags.map((tag) => (
                            <button key={`exclude-${tag}`} className="browse-selected-filter-chip browse-selected-filter-chip--excluded" type="button" onClick={() => toggleExcludeTag(tag)}>
                                <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-ban" aria-hidden="true">
                                    <path d="M4.929 4.929 19.07 19.071"/>
                                    <circle cx="12" cy="12" r="10"/>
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
                                {cardView === "media" ? <ProjectCardMedia project={skeletonProject} /> : <ProjectCard project={skeletonProject} showLikeButton />}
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
                            cardView === "media" ? <ProjectCardMedia key={project.id} project={project} relativeTimeBase={relativeTimeBase} /> : <ProjectCard key={project.id} project={project} relativeTimeBase={relativeTimeBase} showLikeButton />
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
				filters={{ selectedTags, excludedTags, useDefaultExcludeLibraries, hasSearch: Boolean(search), selectedGameVersions, useDefaultGameVersions, dependencyProjectId, dependencyType }}
				sidebarProps={{ projectType, tags, gameVersions, getCategoryLabel: formatCategoryLabel }}
			/>
        </div>
    );
}