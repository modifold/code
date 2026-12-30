"use client";

import { useEffect, useRef, useState } from "react";
import { useLocale, useTranslations } from "next-intl";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "react-toastify";
import { useAuth } from "@/components/providers/AuthProvider";
import { DeferredLoginModal } from "@/components/ui/DeferredDialogs";
import Tooltip from "../ui/Tooltip";
import { apiFetch } from "@/utils/api/client";
import { projectQueryKeys } from "@/utils/projects/queryKeys";
import { recordLocalEngagement } from "@/utils/projects/tasteProfile";
import { EVENT_LIKE_DURATION_MS, getLikeAnimationState } from "@/utils/projects/eventLikeAnimation";
import LikeHeartIcon, { LikeCount } from "./LikeHeartIcon";

const BURST_DURATION_MS = 580;

/* like stat button for catalog cards, synced with likes cache and card counter */
export default function ProjectLikeButton({ project, liked, followers = 0, followersTooltip, onStateChange, isSkeleton = false }) {
	const discovery = useTranslations("Discovery");
	const tProject = useTranslations("ProjectPage");
	const locale = useLocale();
	const { isLoggedIn, user } = useAuth();
	const queryClient = useQueryClient();
	const [pending, setPending] = useState(false);
	const [loginOpen, setLoginOpen] = useState(false);
	const [anim, setAnim] = useState({ state: "idle", key: 0 });
	const timerRef = useRef(null);

	useEffect(() => () => clearTimeout(timerRef.current), []);

	const countNode = <LikeCount value={followers} locale={locale} isSkeleton={isSkeleton} />;
	const isAuthor = Boolean(user?.id && project?.user_id && Number(project.user_id) === Number(user.id));
	if(!isSkeleton && isAuthor) {
		return (
			<div className="new-stat" style={{ fontWeight: "400" }}>
				<LikeHeartIcon liked={false} size={16} />

				<Tooltip content={followersTooltip}>
					{countNode}
				</Tooltip>
			</div>
		);
	}

	const triggerAnim = (nextLiked) => {
		clearTimeout(timerRef.current);

		const nextState = getLikeAnimationState(nextLiked);

		setAnim((prev) => ({ state: nextState, key: prev.key + 1 }));
		if(nextState === "idle") return;

		const duration = nextState === "event-like" ? EVENT_LIKE_DURATION_MS : BURST_DURATION_MS;
		timerRef.current = setTimeout(() => {
			setAnim((prev) => (prev.state === nextState ? { ...prev, state: "idle" } : prev));
		}, duration);
	};

	const handleClick = async (event) => {
		event.preventDefault();
		event.stopPropagation();
		if(isSkeleton || pending) return;

		if(!isLoggedIn) {
			setLoginOpen(true);
			return;
		}

		const nextLiked = !liked;
		const previousLiked = liked;
		setPending(true);
		triggerAnim(nextLiked);

		if(nextLiked) {
			recordLocalEngagement(project, 1.0);
		}

		onStateChange?.(nextLiked, nextLiked ? 1 : -1);

		try {
			const response = await apiFetch(`/projects/${project.slug}/like`, {
				method: nextLiked ? "POST" : "DELETE",
				headers: { "Content-Type": "application/json" },
			});

			const data = await response.json().catch(() => null);
			if(response.ok && data) {
				onStateChange?.(Boolean(data.is_liked), null, typeof data.followers === "number" ? data.followers : undefined);
				queryClient.invalidateQueries({ queryKey: projectQueryKeys.likedLists(user?.id) });
			} else {
				onStateChange?.(previousLiked, nextLiked ? -1 : 1);
				toast.error(data?.message || tProject("likeError"));
			}
		} catch {
			onStateChange?.(previousLiked, nextLiked ? -1 : 1);
			toast.error(tProject("likeError"));
		} finally {
			setPending(false);
		}
	};

	const actionLabel = discovery(liked ? "unsave" : "save");
	const label = followersTooltip ? `${actionLabel} (${followersTooltip})` : actionLabel;
	const button = (
		<button
			type="button"
			className={`new-stat project-card-like${liked ? " project-card-like--active" : ""}`}
			aria-label={label}
			aria-pressed={liked}
			disabled={isSkeleton}
			aria-disabled={isSkeleton || pending}
			onClick={handleClick}
		>
			<LikeHeartIcon liked={liked} animState={anim.state} animKey={anim.key} size={16} />

			{countNode}
		</button>
	);

	return (
		<>
			{!isSkeleton && followersTooltip ? <Tooltip content={followersTooltip}>{button}</Tooltip> : button}

			{loginOpen && <DeferredLoginModal isOpen onClose={() => setLoginOpen(false)} />}
		</>
	);
}