"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslations } from "next-intl";
import Checkbox from "@/components/ui/Checkbox";
import Tooltip from "@/components/ui/Tooltip";
import { getBrowseGameVersionGroups, normalizeGameVersionItemsPayload } from "@/utils/gameVersions";
import { apiClient } from "@/utils/api/client";
import { isLibraryTag } from "@/utils/projects/browse";
import RollingButtonLabel from "@/components/ui/RollingButtonLabel";

const normalizeTags = (tags) => tags.map((tag) => (typeof tag === "string" ? { name: tag } : tag)).filter((tag) => tag && typeof tag.name === "string");
const DEPENDENCY_PROJECT_SEARCH_DEBOUNCE_MS = 350;
const DEPENDENCY_TYPES = ["required", "optional", "embedded"];
const VISIBLE_CATEGORY_COUNT = 8;
const FILTER_EXIT_DURATION_MS = 240;

function useAnimatedFilterItems(open) {
	const [retained, setRetained] = useState(open);

	useEffect(() => {
		if(open) {
			setRetained(true);
			return;
		}

		if(window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
			setRetained(false);
			return;
		}

		const timer = setTimeout(() => setRetained(false), FILTER_EXIT_DURATION_MS);
		return () => clearTimeout(timer);
	}, [open]);

	return open || retained;
}

function getRevealDelays(position, count) {
	const step = 80 / Math.max(count - 1, 4);
	return { "--reveal-delay": `${position * step}ms`, "--hide-delay": `${(count - 1 - position) * step}ms` };
}

function useDebouncedValue(value, delay) {
	const [debouncedValue, setDebouncedValue] = useState(value);

	useEffect(() => {
		const timeoutId = setTimeout(() => setDebouncedValue(value), delay);
		return () => clearTimeout(timeoutId);
	}, [delay, value]);

	return debouncedValue;
}

async function fetchDependencyProjectOptions({ queryKey, signal }) {
	const [, , params] = queryKey;
	const response = await apiClient.get("/projects/dependency-options", { params, signal });
	return Array.isArray(response.data?.projects) ? response.data.projects : [];
}

function DependencyFilter({ t, selectedProjectId, dependencyType, onSelectProject, onSelectDependencyType, onClear }) {
	const [searchInput, setSearchInput] = useState("");
	const [selectedProject, setSelectedProject] = useState(null);
	const [isProjectPopoverOpen, setIsProjectPopoverOpen] = useState(false);
	const [isDependencyTypePopoverOpen, setIsDependencyTypePopoverOpen] = useState(false);
	const projectFieldRef = useRef(null);
	const dependencyTypeRef = useRef(null);
	const debouncedSearchInput = useDebouncedValue(searchInput.trim(), DEPENDENCY_PROJECT_SEARCH_DEBOUNCE_MS);

	const projectOptionsQuery = useQuery({
		queryKey: ["projects", "dependency-options", { search: debouncedSearchInput, limit: 8 }],
		queryFn: fetchDependencyProjectOptions,
		enabled: isProjectPopoverOpen && !selectedProjectId && Boolean(debouncedSearchInput),
		staleTime: 30 * 1000,
	});
	const selectedProjectQuery = useQuery({
		queryKey: ["projects", "dependency-options", { id: selectedProjectId }],
		queryFn: fetchDependencyProjectOptions,
		enabled: Boolean(selectedProjectId) && selectedProject?.id !== selectedProjectId,
		staleTime: 30 * 1000,
	});
	const projectOptions = projectOptionsQuery.data || [];
	const resolvedSelectedProject = selectedProject?.id === selectedProjectId ? selectedProject : selectedProjectQuery.data?.[0] || null;

	useEffect(() => {
		if(!selectedProjectId) {
			setSelectedProject(null);
			setSearchInput("");
			setIsProjectPopoverOpen(false);
			setIsDependencyTypePopoverOpen(false);
		}
	}, [selectedProjectId]);

	useEffect(() => {
		const handleClickOutside = (event) => {
			if(projectFieldRef.current && !projectFieldRef.current.contains(event.target)) {
				setIsProjectPopoverOpen(false);
			}

			if(dependencyTypeRef.current && !dependencyTypeRef.current.contains(event.target)) {
				setIsDependencyTypePopoverOpen(false);
			}
		};

		document.addEventListener("mousedown", handleClickOutside);
		return () => document.removeEventListener("mousedown", handleClickOutside);
	}, []);

	const handleSelectProject = (project) => {
		setSelectedProject(project);
		setSearchInput(project.title || project.slug || project.id);
		setIsProjectPopoverOpen(false);
		onSelectProject(project.id);
	};

	const handleClear = () => {
		setSelectedProject(null);
		setSearchInput("");
		setIsDependencyTypePopoverOpen(false);
		onClear();
	};

	const selectedDependencyType = DEPENDENCY_TYPES.includes(dependencyType) ? dependencyType : "required";

	return (
		<div className="browse-filter-section browse-dependency-filter" onKeyDown={(event) => {
			if(event.key === "Escape" && (isProjectPopoverOpen || isDependencyTypePopoverOpen)) {
				event.stopPropagation();
				setIsProjectPopoverOpen(false);
				setIsDependencyTypePopoverOpen(false);
			}
		}}>
			<h2>{t("dependencies.title")}</h2>

			{selectedProjectId ? (
				<div className="browse-dependency-filter__selected">
					<img src={resolvedSelectedProject?.icon_url || "/images/no-project-icon.svg"} alt="" width="40" height="40" className="browse-dependency-filter__project-icon" />

					<div className="browse-dependency-filter__selected-copy">
						<strong title={resolvedSelectedProject?.title || selectedProjectId}>{resolvedSelectedProject?.title || selectedProjectId}</strong>

						<div className="browse-dependency-filter__type" ref={dependencyTypeRef}>
							<button type="button" className="browse-dependency-filter__type-button" onClick={() => setIsDependencyTypePopoverOpen((previous) => !previous)} aria-expanded={isDependencyTypePopoverOpen}>
								<RollingButtonLabel>{t(`dependencies.types.${selectedDependencyType}`)}</RollingButtonLabel>

								<svg className={`icon icon--chevron_down ${isDependencyTypePopoverOpen ? "rotate" : ""}`} xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
									<path d="m6 9 6 6 6-6"/>
								</svg>
							</button>

							{isDependencyTypePopoverOpen && (
								<div className="popover browse-dependency-filter__type-popover">
									<div className="context-list">
										{DEPENDENCY_TYPES.map((type) => (
											<button key={type} type="button" className={`context-list-option ${selectedDependencyType === type ? "context-list-option--selected" : ""}`} onClick={() => {
												onSelectDependencyType(type);
												setIsDependencyTypePopoverOpen(false);
											}}>
												<span className="context-list-option__label">{t(`dependencies.types.${type}`)}</span>
											</button>
										))}
									</div>
								</div>
							)}
						</div>
					</div>

					<button type="button" className="browse-dependency-filter__clear" onClick={handleClear} aria-label={t("dependencies.clear")} title={t("dependencies.clear")}>
						<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
							<path d="M18 6 6 18"/>
							<path d="m6 6 12 12"/>
						</svg>
					</button>
				</div>
			) : (
				<div className="field field--default browse-dependency-filter__field" ref={projectFieldRef}>
					<label className="field__wrapper">
						<div className="field__wrapper-body">
							<svg className="icon field__icon field__icon--left" xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
								<circle cx="11" cy="11" r="8"/>
								<path d="m21 21-4.3-4.3"/>
							</svg>

							<input type="text" className="text-input" value={searchInput} onChange={(event) => {
								setSearchInput(event.target.value);
								setIsProjectPopoverOpen(true);
							}} onFocus={() => setIsProjectPopoverOpen(true)} placeholder={t("dependencies.placeholder")} aria-label={t("dependencies.title")} autoComplete="off" />
						</div>
					</label>

					{isProjectPopoverOpen && debouncedSearchInput && (
						<div className="popover browse-dependency-filter__projects-popover">
							<div className="context-list" data-scrollable="" style={{ maxHeight: "280px" }}>
								{projectOptionsQuery.isFetching ? (
									<div className="context-list-option"><span className="context-list-option__label">{t("dependencies.searching")}</span></div>
								) : projectOptionsQuery.isError ? (
									<div className="context-list-option"><span className="context-list-option__label">{t("dependencies.error")}</span></div>
								) : projectOptions.length === 0 ? (
									<div className="context-list-option"><span className="context-list-option__label">{t("dependencies.empty")}</span></div>
								) : projectOptions.map((project) => (
									<button key={project.id} type="button" className="context-list-option context-list-option--with-art" onClick={() => handleSelectProject(project)}>
										<span className="context-list-option__art">
											<img src={project.icon_url || "/images/no-project-icon.svg"} alt="" />
										</span>
										
										<span className="context-list-option__label">{project.title}</span>
									</button>
								))}
							</div>
						</div>
					)}
				</div>
			)}
		</div>
	);
}

export default function BrowseFiltersSidebar({ t, projectType, tags = [], selectedTags = [], excludedTags = [], useDefaultExcludeLibraries = false, onToggleTag, onToggleExcludeTag, gameVersions = [], selectedGameVersions = [], useDefaultGameVersions = false, onToggleGameVersion, onSelectGameVersionGroup, selectedDependencyProjectId = "", dependencyType = "required", onSelectDependencyProject, onSelectDependencyType, onClearDependency, onClearFilters, hideClearButton = false, getCategoryLabel = (label) => label }) {
    const normalizedTags = normalizeTags(tags);
    const normalizedGameVersions = useMemo(() => normalizeGameVersionItemsPayload({ game_versions: gameVersions }), [gameVersions]);
	const gameVersionGroups = useMemo(() => getBrowseGameVersionGroups(normalizedGameVersions), [normalizedGameVersions]);
    const [showAllVersions, setShowAllVersions] = useState(false);
    const [showAllCategories, setShowAllCategories] = useState(false);
	const retainPrereleases = useAnimatedFilterItems(showAllVersions);
	const retainCategories = useAnimatedFilterItems(showAllCategories);
    const versionListRef = useRef(null);
	const discovery = useTranslations("Discovery");
	const hasSelectedFilters = selectedTags.length > 0 || excludedTags.length > 0 || (projectType === "mod" && !useDefaultExcludeLibraries) || selectedGameVersions.length > 0 || useDefaultGameVersions || Boolean(selectedDependencyProjectId);
	const visibleTags = normalizedTags.filter((tag, index) => index < VISIBLE_CATEGORY_COUNT || selectedTags.includes(tag.name) || excludedTags.includes(tag.name) || retainCategories);
	const extraTags = normalizedTags.slice(VISIBLE_CATEGORY_COUNT).filter((tag) => !selectedTags.includes(tag.name) && !excludedTags.includes(tag.name));
	const extraTagPositions = new Map(extraTags.map((tag, index) => [tag.name, index]));
	const selectedGameVersionSet = useMemo(() => new Set(selectedGameVersions), [selectedGameVersions]);
	const groupedVersionSet = useMemo(() => new Set(gameVersionGroups.flatMap((group) => group.versions)), [gameVersionGroups]);
    const visibleGameVersions = useMemo(() => normalizedGameVersions.filter((item) => (
		item.is_browse_visible !== false &&
		!groupedVersionSet.has(item.version) &&
		(retainPrereleases || item.version_type === "release")
	)), [groupedVersionSet, normalizedGameVersions, retainPrereleases]);
	const prereleaseVersions = visibleGameVersions.filter((item) => item.version_type !== "release");
	const prereleasePositions = new Map(prereleaseVersions.map((item, index) => [item.version, index]));
    const updateVersionListFade = useCallback(() => {
        const list = versionListRef.current;
        if(!list) {
            return;
        }

        const canScrollTop = list.scrollTop > 1;
        const canScrollBottom = list.scrollTop + list.clientHeight < list.scrollHeight - 1;

        list.style.setProperty("--_top-fade-height", canScrollTop ? "var(--_fade-height)" : "0px");
        list.style.setProperty("--_bottom-fade-height", canScrollBottom ? "var(--_fade-height)" : "0px");
    }, []);

    useEffect(() => {
        updateVersionListFade();
    }, [gameVersionGroups, visibleGameVersions, updateVersionListFade]);

    const gameVersionsSection = normalizedGameVersions.length > 0 ? (
        <div className="browse-filter-section">
            <h2>{t("gameVersions")}</h2>

            <ul ref={versionListRef} className="category-list browse-version-list" role="list" onScroll={updateVersionListFade}>
				{gameVersionGroups.map((group) => {
					const isExplicitlySelected = group.versions.length > 0 && group.versions.every((version) => selectedGameVersionSet.has(version));
					const isSelected = isExplicitlySelected || (useDefaultGameVersions && group.is_browse_default);

					return (
						<li key={group.key} className="category-list__item">
							<Checkbox className="browse-filter-choice" checked={isSelected} onChange={() => onSelectGameVersionGroup?.(group.versions, { isDefault: group.is_browse_default })}>
								<span className="browse-version-group__text">
									<span>{group.label}</span>

									{group.range_label && (
										<span className="browse-version-group__range">({group.range_label})</span>
									)}
								</span>

							</Checkbox>
						</li>
					);
				})}

                {visibleGameVersions.map((item) => {
                    const isSelected = selectedGameVersions.includes(item.version);
					const isPrerelease = item.version_type !== "release";
					const position = prereleasePositions.get(item.version);

                    return (
                        <li key={item.version} className={`category-list__item${isPrerelease ? ` browse-filter-reveal${showAllVersions ? " browse-filter-reveal--open" : ""}` : ""}`} style={isPrerelease ? getRevealDelays(position, prereleaseVersions.length) : undefined} aria-hidden={isPrerelease && !showAllVersions ? true : undefined} inert={isPrerelease && !showAllVersions} onTransitionEnd={isPrerelease ? updateVersionListFade : undefined}>
                            {isPrerelease ? <div className="browse-filter-reveal__content"><Checkbox className="browse-filter-choice" checked={isSelected} onChange={() => onToggleGameVersion(item.version)}>{item.label}</Checkbox></div> : (
                            <Checkbox className="browse-filter-choice" checked={isSelected} onChange={() => onToggleGameVersion(item.version)}>{item.label}</Checkbox>
							)}
                        </li>
                    );
                })}
            </ul>

            <Checkbox className="browse-version-checkbox" checked={showAllVersions} onChange={setShowAllVersions}>
                {t("showPrereleases")}
            </Checkbox>
        </div>
    ) : null;

    const renderCategoryRow = (tag) => {
		const isSelected = selectedTags.includes(tag.name);
		const isExplicitlyExcluded = excludedTags.includes(tag.name);
		const isDefaultExcluded = !isSelected && !isExplicitlyExcluded && useDefaultExcludeLibraries && isLibraryTag(tag.name);
		const isExcluded = isExplicitlyExcluded || isDefaultExcluded;
		const label = getCategoryLabel(tag.name);
		const excludeLabel = isExcluded ? discovery("includeCategory", { category: label }) : discovery("excludeCategory", { category: label });

		return (
			<div className={`browse-category-row${isExcluded ? " browse-category-row--excluded" : ""}`}>
				<Checkbox className="browse-filter-choice" checked={isSelected} onChange={() => onToggleTag(tag.name)}>
					<span className="browse-category-row__label">{label}</span>
				</Checkbox>

				{onToggleExcludeTag && (
					<Tooltip content={excludeLabel}>
						<button type="button" className={`browse-category-exclude${isExcluded ? " browse-category-exclude--active" : ""}`} aria-pressed={isExcluded} aria-label={excludeLabel} onClick={() => onToggleExcludeTag(tag.name)}>
							<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-ban" aria-hidden="true">
								<path d="M4.929 4.929 19.07 19.071" />
								<circle cx="12" cy="12" r="10" />
							</svg>
						</button>
					</Tooltip>
				)}
			</div>
		);
	};

    const categoriesSection = (
        <div className="browse-filter-section">
            <h2>{t("categories")}</h2>

            <ul className="category-list" role="list">
                {visibleTags.map((tag) => {
					const isExtra = extraTagPositions.has(tag.name);
					const position = extraTagPositions.get(tag.name);

					return <li key={tag.name} className={`category-list__item${isExtra ? ` browse-filter-reveal${showAllCategories ? " browse-filter-reveal--open" : ""}` : ""}`} style={isExtra ? getRevealDelays(position, extraTags.length) : undefined} aria-hidden={isExtra && !showAllCategories ? true : undefined} inert={isExtra && !showAllCategories}>
						{isExtra ? <div className="browse-filter-reveal__content">{renderCategoryRow(tag)}</div> : renderCategoryRow(tag)}
                    </li>
				})}
            </ul>

            {normalizedTags.length > VISIBLE_CATEGORY_COUNT && (
				<button className="browse-categories-toggle" type="button" aria-expanded={showAllCategories} onClick={() => setShowAllCategories((previous) => !previous)}>
					<RollingButtonLabel showAlternate={showAllCategories} alternateLabel={t("showLessCategories")}>{t("showMoreCategories")}</RollingButtonLabel>
				</button>
			)}
        </div>
    );

    return (
        <div className="sidebar--browse">
			<div className="browse-sidebar-header">
				<h2 className="browse-sidebar-title">
					<svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
						<path d="M4 21v-7m0-4V3m8 18v-9m0-4V3m8 18v-5m0-4V3M1 14h6m2-6h6m2 8h6" transform="rotate(90 12 12)" />
					</svg>

					{t("mobileFilters.title")}
				</h2>
				
				{!hideClearButton && (
					<div className={`browse-reset-visibility${hasSelectedFilters ? " browse-reset-visibility--visible" : ""}`} aria-hidden={!hasSelectedFilters} inert={!hasSelectedFilters}>
						<Tooltip content={hasSelectedFilters ? t("clearFilters") : ""}>
							<button type="button" className="button button--size-m button--type-minimal button--icon-only browse-reset-button" onClick={onClearFilters} aria-label={t("clearFilters")}>
								<svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
									<path d="M18 6 6 18M6 6l12 12" />
								</svg>
							</button>
						</Tooltip>
					</div>
				)}
			</div>

			{categoriesSection}

			{gameVersionsSection}

			{projectType === "mod" && (
				<DependencyFilter t={t} selectedProjectId={selectedDependencyProjectId} dependencyType={dependencyType} onSelectProject={onSelectDependencyProject} onSelectDependencyType={onSelectDependencyType} onClear={onClearDependency} />
			)}
        </div>
    );
}