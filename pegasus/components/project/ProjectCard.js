"use client";
import { useEffect, useRef, useState } from "react";
import { recordRecommendation, useRecommendationImpression } from "@/utils/projects/community";
import Link from "@/components/ui/AppLink";
import { useLocale, useNow, useTranslations } from "next-intl";
import UserName from "../ui/UserName";
import ProjectTags from "../ui/ProjectTags";
import Tooltip from "../ui/Tooltip";
import DownloadCount from "../ui/DownloadCount";
import { LikeCount } from "./LikeHeartIcon";
import ProjectLikeButton from "./ProjectLikeButton";
import { formatProjectCardDate } from "@/utils/date/projectCardDate";
import { getProjectPath, isBuildContentProjectType } from "@/utils/projectRoutes";

export default function ProjectCard({ project, maxTags = 5, actions = null, relativeTimeBase = null, showLikeButton = false }) {
    const t = useTranslations("ProjectCard");
    const locale = useLocale();
    const cardRef = useRef(null);
    const hasTags = project.tags?.length > 0;
    const [liked, setLiked] = useState(Boolean(project?.is_liked));
    const [followers, setFollowers] = useState(Math.max(0, Number(project?.followers) || 0));

    useEffect(() => {
        setLiked(Boolean(project?.is_liked));
    }, [project?.id, project?.is_liked]);

    useEffect(() => {
        setFollowers(Math.max(0, Number(project?.followers) || 0));
    }, [project?.id, project?.followers]);

    useRecommendationImpression(cardRef, project);
    const now = useNow();
    const updated = formatProjectCardDate(project.updated_at, locale, relativeTimeBase ?? now);
    const updatedLabel = updated ? `${t("updated")} ${updated.absolute}` : undefined;
    const playersLast14Days = Math.max(0, Number(project?.players_last_14d) || 0);
	const isBuildContentProject = isBuildContentProjectType(project?.project_type || project?.projectType || project?.type);
	const showPlayersLast14Days = !isBuildContentProject && (project?.show_players_last_14d === true || project?.show_players_last_14d === 1 || project?.show_players_last_14d === "1");

    const formatFullNumber = (num) => {
        return new Intl.NumberFormat(locale).format(Math.max(0, Number(num) || 0));
    };

    const handleLikeStateChange = (nextLiked, delta, exactFollowers) => {
        setLiked(nextLiked);
        
        if(typeof exactFollowers === "number") {
            setFollowers(Math.max(0, exactFollowers));
        } else if(typeof delta === "number") {
            setFollowers((prev) => Math.max(0, prev + delta));
        }
    };

    const isSkeleton = Boolean(project?.isSkeleton);
    const followersTooltip = `${formatFullNumber(followers)} ${t("followers")}`;

    return (
        <div className="new-project-card" id={project.slug} ref={cardRef}>
            <Link prefetch={false} className="new-project-card__overlay" skullet-ignore="" href={getProjectPath(project)} onClick={() => recordRecommendation(project, true)} aria-label={project.title} />

            <div className="new-project-card__main" style={{ display: "flex", gap: "12px", paddingTop: "16px", paddingRight: "16px", paddingLeft: "16px", paddingBottom: hasTags ? undefined : "16px" }}>
                <img className="new-project-icon" alt={t("projectIconAlt", { title: project.title })} src={project.icon_url || "/images/no-project-icon.svg"} />

                <div className="new-project-info">
                    <div className="new-project-header">
                        <span className="new-project-title">{project.title}</span>
                        <span className="new-project-author">
                            {t("by")} <Link prefetch={false} className="new-project-author__link" href={project.owner?.profile_url || `/user/${project.owner?.slug || ""}`}><UserName user={project.owner} /></Link>
                        </span>
                    </div>

                    <p className="new-project-description">{project.summary}</p>

                    <div className="new-project-bottom">
                        <div className="new-stat" style={{ fontWeight: "400" }}>
                            <svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-download-icon lucide-download">
                                <path d="M12 15V3"/><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/>
                                <path d="m7 10 5 5 5-5"/>
                            </svg>

                            <DownloadCount value={project.downloads} />
                        </div>

                        {showLikeButton ? (
                            <ProjectLikeButton
                                project={project}
                                liked={liked}
                                followers={followers}
                                followersTooltip={followersTooltip}
                                isSkeleton={isSkeleton}
                                onStateChange={handleLikeStateChange}
                            />
                        ) : (
                            <div className="new-stat" style={{ fontWeight: "400" }}>
                                <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-heart-icon lucide-heart" aria-hidden="true">
                                    <path d="M2 9.5a5.5 5.5 0 0 1 9.591-3.676.56.56 0 0 0 .818 0A5.49 5.49 0 0 1 22 9.5c0 2.29-1.5 4-3 5.5l-5.492 5.313a2 2 0 0 1-3 .019L5 15c-1.5-1.5-3-3.2-3-5.5"/>
                                </svg>

                                <Tooltip content={followersTooltip}>
                                    <LikeCount value={followers} locale={locale} isSkeleton={isSkeleton} />
                                </Tooltip>
                            </div>
                        )}

                        {showPlayersLast14Days && (
                            <div className="new-project-players">
                                <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" fill="none" stroke="currentColor" strokeLinecap="round" strokeLinejoin="round" strokeWidth="2" viewBox="0 0 24 24">
                                    <path d="m5 3 14 9-14 9z"></path>
                                </svg>

                                <Tooltip content={t("playersLast14dTooltip", { count: formatFullNumber(playersLast14Days) })}>
                                    <span>{formatFullNumber(playersLast14Days)}</span>
                                </Tooltip>
                            </div>
                        )}

                        <div className="new-stat new-updated">
                            <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" fill="none" stroke="currentColor" strokeLinecap="round" strokeLinejoin="round" strokeWidth="2" viewBox="0 0 24 24" className="lucide lucide-heart-icon lucide-update">
                                <path d="M3 3v5h5"></path>
                                <path d="M3.05 13A9 9 0 1 0 6 5.3L3 8"></path>
                                <path d="M12 7v5l4 2"></path>
                            </svg>

                            <Tooltip content={updatedLabel}>
                                <span>{updated?.relative}</span>
                            </Tooltip>
                        </div>
                    </div>
                </div>

                {actions && (
                    <div className="new-project-actions">
                        {actions}
                    </div>
                )}
            </div>

            {hasTags && (
                <div className="new-project-tags new-project-tags--card" style={{ padding: "8px 16px" }}>
                    <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-tags-icon lucide-tags">
                        <path d="M13.172 2a2 2 0 0 1 1.414.586l6.71 6.71a2.4 2.4 0 0 1 0 3.408l-4.592 4.592a2.4 2.4 0 0 1-3.408 0l-6.71-6.71A2 2 0 0 1 6 9.172V3a1 1 0 0 1 1-1z"/>
                        <path d="M2 7v6.172a2 2 0 0 0 .586 1.414l6.71 6.71a2.4 2.4 0 0 0 3.191.193"/>
                        <circle cx="10.5" cy="6.5" r=".5" fill="currentColor"/>
                    </svg>

                    <ProjectTags limit={maxTags} tags={project.tags} />
                </div>
            )}
        </div>
    );
}