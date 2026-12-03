"use client";

import PaginationPages from "@/components/ui/PaginationPages";

import React, { useState, useRef, useEffect, useMemo } from "react";
import Link from "@/components/ui/AppLink";
import { getProjectPath } from "@/utils/projectRoutes";
import { useRouter, useSearchParams } from "next/navigation";
import VersionDisplay from "../VersionDisplay";
import GameVersionPopover from "../GameVersionPopover";
import { useTranslations, useLocale, useNow } from "next-intl";
import ProjectSidebar from "../project/ProjectSidebar";
import VersionDownloadButton from "../project/VersionDownloadButton";
import Tooltip from "../ui/Tooltip";
import DownloadCount from "../ui/DownloadCount";
import { DEFAULT_GAME_VERSIONS, getGameVersionLabel, normalizeGameVersionBranches, sortByKnownGameVersions } from "@/utils/gameVersions";
import { useHydrationTimeZone } from "@/utils/date/useHydrationTimeZone";
import { getVersionDownloadUrl } from "@/utils/projects/downloads";

const releaseChannels = ["release", "beta", "alpha"];
const VERSION_MODERATION_BADGE_TYPES = {
    draft: "pending",
    pending: "pending",
    scanning: "pending",
    needs_review: "pending",
    blocked: "blocked",
    error: "error",
};
const VERSION_MODERATION_STATUS_KEYS = new Set(Object.keys(VERSION_MODERATION_BADGE_TYPES));

function parseVersionList(value) {
	if(Array.isArray(value)) {
		return value.map((item) => String(item).trim()).filter(Boolean);
	}

	if(!value || String(value).trim() === "null") {
		return [];
	}

	return String(value).split(",").map((item) => item.trim()).filter(Boolean);
}

function shouldSkipVersionRowNavigation(target) {
	if(!(target instanceof Element)) {
		return false;
	}

	return Boolean(target.closest("a, button, .version-table__download-action, .download-button, .version-table__game-versions, .version-table__size, .version-table__published, .version__metadata, .version__stats"));
}

export default function VersionsPage({ project, authToken, gameVersions = DEFAULT_GAME_VERSIONS }) {
    const t = useTranslations("ProjectPage");
    const locale = useLocale();
    const now = useNow();
    const timeZone = useHydrationTimeZone();
    const router = useRouter();
    const searchParams = useSearchParams();

    const [isFilterGameVersionsPopoverOpen, setIsFilterGameVersionsPopoverOpen] = useState(false);
    const [isFilterChannelsPopoverOpen, setIsFilterChannelsPopoverOpen] = useState(false);
    const [isFilterLoadersPopoverOpen, setIsFilterLoadersPopoverOpen] = useState(false);
    const { filterGameVersions, filterChannels, filterLoaders, requestedPage } = useMemo(() => ({
        filterGameVersions: searchParams.getAll("v"),
        filterChannels: searchParams.getAll("channel"),
        filterLoaders: searchParams.getAll("loader").map((loader) => loader.toLowerCase()),
        requestedPage: Math.max(1, parseInt(searchParams.get("page"), 10) || 1),
    }), [searchParams]);
    const versionsPerPage = 15;

    const filterGameVersionsRef = useRef(null);
    const filterChannelsRef = useRef(null);
    const filterLoadersRef = useRef(null);

    const gameVersionNames = gameVersions.map((item) => item.version);
    const availableGameVersions = sortByKnownGameVersions(normalizeGameVersionBranches(project.versions.flatMap((version) => parseVersionList(version.game_versions))), gameVersionNames);
    const availableChannels = [...new Set(project.versions.map((version) => version.release_channel))].filter((channel) => releaseChannels.includes(channel));

    const filteredVersions = useMemo(() => {
        return project.versions.filter((version) => {
            const versionBranches = normalizeGameVersionBranches(parseVersionList(version.game_versions));
			const gameVersionsMatch = filterGameVersions.length === 0 || filterGameVersions.some((filterVersion) => versionBranches.includes(filterVersion));
            const channelMatch = filterChannels.length === 0 || filterChannels.includes(version.release_channel);
            const loadersMatch = filterLoaders.length === 0 || (version.loaders && filterLoaders.some(filterLoader => version.loaders.toLowerCase().split(",").map(l => l.trim()).includes(filterLoader)));

            return gameVersionsMatch && channelMatch && loadersMatch;
        });
    }, [project.versions, filterGameVersions, filterChannels, filterLoaders]);

    const totalVersions = filteredVersions.length;
    const totalPages = Math.ceil(totalVersions / versionsPerPage);
    const currentPage = Math.min(requestedPage, totalPages || 1);
    const indexOfLastVersion = currentPage * versionsPerPage;
    const indexOfFirstVersion = indexOfLastVersion - versionsPerPage;
    const currentVersions = filteredVersions.slice(indexOfFirstVersion, indexOfLastVersion);

    const replaceVersionQuery = (update) => {
        const url = new URL(window.location.href);
        update(url.searchParams);
        window.history.replaceState(null, "", url);
    };

    const setCurrentPage = (page) => replaceVersionQuery((params) => {
        if(page > 1) params.set("page", String(page));
        else params.delete("page");
    });

    const toggleFilter = (key, value) => replaceVersionQuery((params) => {
        const values = params.getAll(key);
        const matches = (entry) => (key === "loader" ? entry.toLowerCase() : entry) === value;
        if(values.some(matches)) {
            params.delete(key);
            values.filter((entry) => !matches(entry)).forEach((entry) => params.append(key, entry));
        } else {
            params.append(key, value);
        }
        params.delete("page");
    });

    useEffect(() => {
        const handleClickOutside = (event) => {
            if(filterGameVersionsRef.current && !filterGameVersionsRef.current.contains(event.target)) {
                setIsFilterGameVersionsPopoverOpen(false);
            }

            if(filterChannelsRef.current && !filterChannelsRef.current.contains(event.target)) {
                setIsFilterChannelsPopoverOpen(false);
            }

            if(filterLoadersRef.current && !filterLoadersRef.current.contains(event.target)) {
                setIsFilterLoadersPopoverOpen(false);
            }
        };

        document.addEventListener("mousedown", handleClickOutside);
        return () => document.removeEventListener("mousedown", handleClickOutside);
    }, []);

    const toggleFilterGameVersionsPopover = () => {
        setIsFilterGameVersionsPopoverOpen((prev) => !prev);
    };

    const toggleFilterChannelsPopover = () => {
        setIsFilterChannelsPopoverOpen((prev) => !prev);
    };

    const handleToggleFilterGameVersion = (version) => toggleFilter("v", version);
    const handleToggleFilterChannel = (channel) => toggleFilter("channel", channel);
    const handleToggleFilterLoader = (loader) => toggleFilter("loader", loader.toLowerCase());

    const toggleFilterLoadersPopover = () => {
        setIsFilterLoadersPopoverOpen((prev) => !prev);
    };

    const availableLoaders = useMemo(() => {
        const loaders = project.versions.flatMap((version) => version.loaders && version.loaders.trim() && version.loaders !== "null" ? version.loaders.split(",").map(l => l.trim().toLowerCase()) : []);
        return [...new Set(loaders)].sort();
    }, [project.versions]);

    const formatDate = (dateString) => {
        const date = new Date(dateString);
        return Number.isFinite(date.getTime()) ? date.toLocaleDateString(locale, { day: "numeric", month: "short", timeZone }) : "";
    };

    const formatPublicationDateTooltip = (dateString) => {
        const date = new Date(dateString);
        if(!Number.isFinite(date.getTime())) return "";
        const options = {
            timeZone,
            day: "numeric",
            month: "long",
            hour: "2-digit",
            minute: "2-digit",
        };

        const getYear = timeZone === "UTC" ? (value) => value.getUTCFullYear() : (value) => value.getFullYear();
        if(getYear(date) !== getYear(now)) {
            options.year = "numeric";
        }

        return new Intl.DateTimeFormat(locale, options).format(date);
    };

    const formatFileSize = (size) => {
        const bytes = Number(size);
        if(!Number.isFinite(bytes) || bytes <= 0) {
            return "0 B";
        }

        const units = ["B", "KB", "MB", "GB"];
        const unitIndex = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
        const value = bytes / (1024 ** unitIndex);

        return `${value.toFixed(unitIndex === 0 ? 0 : 1)} ${units[unitIndex]}`;
    };

    const getPageButtons = () => (
        <PaginationPages currentPage={currentPage} totalPages={totalPages} renderPage={(i) => (
            <button key={i} className={`button button--size-m pagination-button ${currentPage === i ? "button--type-primary" : "button--type-secondary"}`} onClick={() => setCurrentPage(i)} aria-current={currentPage === i ? "page" : undefined}>
                {i}
            </button>
        )} />
    );

    const getVersionModerationBadge = (status) => {
        const statusKey = String(status || "").trim();
        if(!VERSION_MODERATION_STATUS_KEYS.has(statusKey)) {
            return null;
        }

        return {
            type: VERSION_MODERATION_BADGE_TYPES[statusKey],
            label: t(`versions.statuses.${statusKey}`),
        };
    };

    const openVersionPage = (href) => {
        router.push(href);
    };

    const handleVersionRowClick = (event, href) => {
        if(event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey || shouldSkipVersionRowNavigation(event.target)) {
            return;
        }

        openVersionPage(href);
    };

    const handleVersionRowKeyDown = (event, href) => {
        if(shouldSkipVersionRowNavigation(event.target) || (event.key !== "Enter" && event.key !== " ")) {
            return;
        }

        event.preventDefault();
        openVersionPage(href);
    };

    return (
        <>
            <div className="project__general">
                <div>
                    <div className="version-filters" style={{ display: "flex", gap: "8px", marginBottom: "12px" }}>
                        <div className="field field--default" ref={filterGameVersionsRef}>
                            <button style={{ display: "flex", gap: "4px" }} type="button" className="button button--size-m button--type-secondary" onClick={toggleFilterGameVersionsPopover} aria-label={t("filters.gameVersionsAria")}>
                                {t("tabs.gameVersion")}

                                <svg className={`icon icon--chevron_down ${isFilterGameVersionsPopoverOpen ? "rotate" : ""}`} width="20" height="20" viewBox="0 0 24 24">
                                    <path fillRule="evenodd" clipRule="evenodd" d="M17.707 8.793a1 1 0 0 1 0 1.414l-5 5a1 1 0 0 1-1.414 0l-5-5a1 1 0 1 1 1.414-1.414L12 13.086l4.293-4.293a1 1 0 0 1 1.414 0Z" fill="currentColor"></path>
                                </svg>
                            </button>

                            {isFilterGameVersionsPopoverOpen && (
								<GameVersionPopover
									gameVersions={availableGameVersions.map((version) => ({ version, label: getGameVersionLabel(version, gameVersions) }))}
									selectedVersions={filterGameVersions}
									onToggleVersion={handleToggleFilterGameVersion}
									style={{ "--top": "calc(100% + 10px)" }}
								/>
                            )}
                        </div>

                        <div className="field field--default" ref={filterChannelsRef}>
                            <button style={{ display: "flex", gap: "4px" }} type="button" className="button button--size-m button--type-secondary" onClick={toggleFilterChannelsPopover} aria-label={t("filters.channelsAria")}>
                                {t("tabs.gameChannel")}

                                <svg className={`icon icon--chevron_down ${isFilterChannelsPopoverOpen ? "rotate" : ""}`} width="20" height="20" viewBox="0 0 24 24">
                                    <path fillRule="evenodd" clipRule="evenodd" d="M17.707 8.793a1 1 0 0 1 0 1.414l-5 5a1 1 0 0 1-1.414 0l-5-5a1 1 0 1 1 1.414-1.414L12 13.086l4.293-4.293a1 1 0 0 1 1.414 0Z" fill="currentColor"></path>
                                </svg>
                            </button>

                            {isFilterChannelsPopoverOpen && (
                                <div className="popover" style={{ "--top": "calc(100% + 10px)" }}>
                                    <div className="context-list" style={{ maxHeight: "200px" }}>
                                        {availableChannels.map((channel) => (
                                            <div key={channel} className={`context-list-option ${filterChannels.includes(channel) ? "context-list-option--selected" : ""}`} onClick={() => handleToggleFilterChannel(channel)}>
                                                <div className="context-list-option__label">{channel.charAt(0).toUpperCase() + channel.slice(1)}</div>
                                            </div>
                                        ))}
                                    </div>
                                </div>
                            )}
                        </div>

                        <div className="field field--default" ref={filterLoadersRef}>
                            <button style={{ display: "flex", gap: "4px" }} type="button" className="button button--size-m button--type-secondary" onClick={toggleFilterLoadersPopover} aria-label={t("filters.loadersAria")}>
                                {t("tabs.loader")}

                                <svg className={`icon icon--chevron_down ${isFilterLoadersPopoverOpen ? "rotate" : ""}`} width="20" height="20" viewBox="0 0 24 24">
                                    <path fillRule="evenodd" clipRule="evenodd" d="M17.707 8.793a1 1 0 0 1 0 1.414l-5 5a1 1 0 0 1-1.414 0l-5-5a1 1 0 1 1 1.414-1.414L12 13.086l4.293-4.293a1 1 0 0 1 1.414 0Z" fill="currentColor"></path>
                                </svg>
                            </button>

                            {isFilterLoadersPopoverOpen && (
                                <div className="popover" style={{ "--top": "calc(100% + 10px)" }}>
                                    <div className="context-list" style={{ maxHeight: "200px" }}>
                                        {availableLoaders.map((loader) => (
                                            <div key={loader} className={`context-list-option ${filterLoaders.includes(loader) ? "context-list-option--selected" : ""}`} onClick={() => handleToggleFilterLoader(loader)}>
                                                <div className="context-list-option__label">
                                                    {loader.charAt(0).toUpperCase() + loader.slice(1)}
                                                </div>
                                            </div>
                                        ))}
                                    </div>
                                </div>
                            )}
                        </div>
                    </div>

                    <div className="all-versions all-versions--table">
                        <div className="card-header version-table__header">
                            <div className="version-table__download-heading"></div>
                            <div>{t("versions.headers.name")}</div>
                            <div>{t("versions.headers.gameVersion")}</div>
                            <div>{t("versions.headers.size")}</div>
                            <div>{t("versions.headers.published")}</div>
                            <div>{t("versions.headers.downloads")}</div>
                        </div>

                        {currentVersions.length === 0 ? (
                            <div className="subsite-empty-feed">
                                <p className="subsite-empty-feed__title">{t("versions.empty")}</p>
                            </div>
                        ) : currentVersions.map((version) => {
                            const moderationBadge = getVersionModerationBadge(version.moderation_status);
                            const versionGameVersions = parseVersionList(version.game_versions);
                            const versionHref = `${getProjectPath(project)}/version/${version.id}`;
                            const downloadHref = getVersionDownloadUrl(version);

                            return (
                                <div key={version.id} className="version-button" role="link" tabIndex={0} onClick={(event) => handleVersionRowClick(event, versionHref)} onKeyDown={(event) => handleVersionRowKeyDown(event, versionHref)}>
                                    <span className="version-table__download-action">
                                        {downloadHref && (
                                            <Tooltip content={t("versions.download")} delay={300}>
                                                <VersionDownloadButton project={project} version={version} className={`download-button type--${version.release_channel || "release"}`} href={downloadHref} ariaLabel={t("downloadVersionAria", { version: version.version_number })}>
                                                    <svg xmlns="http://www.w3.org/2000/svg" fill="none" stroke="currentColor" strokeWidth="2" viewBox="0 0 24 24" aria-hidden="true">
                                                        <path strokeLinecap="round" strokeLinejoin="round" d="M4 16v1a3 3 0 0 0 3 3h10a3 3 0 0 0 3-3v-1m-4-4-4 4m0 0-4-4m4 4V4"></path>
                                                    </svg>
                                                </VersionDownloadButton>
                                            </Tooltip>
                                        )}
                                    </span>

                                    <Link prefetch={false} href={versionHref} className="version-table__name">
                                        <span className="version__title">
                                            {version.version_number}
                                        </span>
                                    </Link>

                                    <div className="version-table__game-versions" data-label={t("versions.headers.gameVersion")}>
                                        <div className="version-table__value">
                                            <VersionDisplay gameVersions={versionGameVersions} allGameVersions={gameVersions} />
                                        </div>
                                    </div>

                                    <div className="version-table__size" data-label={t("versions.headers.size")}>
                                        <div className="version-table__value">
                                            <span className="version_number">{formatFileSize(version.file_size)}</span>
                                        </div>
                                    </div>

                                    <div className="version__metadata version-table__published" data-label={t("versions.headers.published")}>
                                        <div className="version-table__value">
                                            {moderationBadge ? (
                                                <span className={`version__badge type--${moderationBadge.type}`} style={{ marginRight: "8px" }}>
                                                    <span className="circle"></span>
                                                    {moderationBadge.label}
                                                </span>
                                            ) : (
                                                <Tooltip content={formatPublicationDateTooltip(version.created_at)} delay={300}>
                                                    <span className="version_number">{formatDate(version.created_at)}</span>
                                                </Tooltip>
                                            )}
                                        </div>
                                    </div>

                                    <div className="version__stats" data-label={t("versions.headers.downloads")}>
                                        <div className="version-table__value">
                                            <DownloadCount value={version.downloads} />
                                        </div>
                                    </div>
                                </div>
                            );
                        })}
                    </div>

                    {totalPages > 1 && (
                        <div className="pagination-controls">
                            <button className="button button--size-m button--type-secondary" onClick={() => setCurrentPage(Math.max(1, currentPage - 1))} disabled={currentPage === 1} aria-disabled={currentPage === 1}>
                                {t("previous")}
                            </button>

                            {getPageButtons()}

                            <button className="button button--size-m button--type-secondary" onClick={() => setCurrentPage(Math.min(totalPages, currentPage + 1))} disabled={currentPage === totalPages} aria-disabled={currentPage === totalPages}>
                                {t("next")}
                            </button>
                        </div>
                    )}
                </div>

                <ProjectSidebar project={project} authToken={authToken} />
            </div>
        </>
    );
}