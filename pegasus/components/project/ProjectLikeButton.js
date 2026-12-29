"use client";

import { useEffect, useRef, useState } from "react";
import { useTranslations } from "next-intl";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "react-toastify";
import { useAuth } from "@/components/providers/AuthProvider";
import { DeferredLoginModal } from "@/components/ui/DeferredDialogs";
import { apiFetch } from "@/utils/api/client";
import { projectQueryKeys } from "@/utils/projects/queryKeys";
import { recordLocalEngagement } from "@/utils/projects/tasteProfile";
import LikeHeartIcon from "./LikeHeartIcon";

const BURST_DURATION_MS = 580;
const UNLIKE_DURATION_MS = 200;

/* like button for catalog cards, synced with likes cache and card counter */
export default function ProjectLikeButton({ project, liked, onStateChange, isSkeleton = false }) {
	const discovery = useTranslations("Discovery");
	const tProject = useTranslations("ProjectPage");
	const { isLoggedIn, user } = useAuth();
	const queryClient = useQueryClient();
	const [pending, setPending] = useState(false);
	const [loginOpen, setLoginOpen] = useState(false);
	const [anim, setAnim] = useState({ state: "idle", key: 0 });
	const timerRef = useRef(null);

	useEffect(() => () => clearTimeout(timerRef.current), []);

	const isAuthor = Boolean(user?.id && project?.user_id && Number(project.user_id) === Number(user.id));
	if(!isSkeleton && isAuthor) return null;

	const triggerAnim = (nextLiked) => {
		clearTimeout(timerRef.current);

		const nextState = nextLiked ? "like" : "unlike";

		setAnim((prev) => ({ state: nextState, key: prev.key + 1 }));

		timerRef.current = setTimeout(() => {
			setAnim((prev) => (prev.state === nextState ? { ...prev, state: "idle" } : prev));
		}, nextLiked ? BURST_DURATION_MS : UNLIKE_DURATION_MS);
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

	const label = discovery(liked ? "unsave" : "save");

	return (
		<>
			<button type="button" className={`project-card-like${liked ? " project-card-like--active" : ""}`} aria-label={label} title={label} aria-pressed={liked} disabled={isSkeleton} aria-disabled={isSkeleton || pending} onClick={handleClick}>
				<LikeHeartIcon liked={liked} animState={anim.state} animKey={anim.key} size={18} />
			</button>

			{loginOpen && <DeferredLoginModal isOpen onClose={() => setLoginOpen(false)} />}
		</>
	);
}