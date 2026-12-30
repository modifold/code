export const EVENT_LIKE_DURATION_MS = 1000;
export const EVENT_LIKE_DEFAULT_ENABLED = true;

export const EVENT_LIKE_CHARACTER = {
	src: "/images/event-like-goblin.svg",
	scale: 1.72,
	offsetX: 0,
	offsetY: -0.22,
};

export function isEventLikeAnimationEnabled(flags) {
	return typeof flags.eventLikeAnimation === "boolean" ? flags.eventLikeAnimation : EVENT_LIKE_DEFAULT_ENABLED;
}

export function getLikeAnimationState(nextLiked) {
	if(!nextLiked) return "idle";
	if(document.body.dataset.featureFlagEventLikeAnimation !== "true") return "like";
	return window.matchMedia("(prefers-reduced-motion: reduce)").matches ? "idle" : "event-like";
}