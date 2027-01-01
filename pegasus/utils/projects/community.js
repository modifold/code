import { useEffect } from "react";
import { COOKIE_PREFERENCES_KEY, parseCookiePreferences } from "@/utils/cookiePreferences";
import { apiClient } from "@/utils/api/client";
import { recordLocalEngagement, recordLocalSkip } from "@/utils/projects/tasteProfile";

function canMeasure() {
	try {
		return parseCookiePreferences(localStorage.getItem(COOKIE_PREFERENCES_KEY))?.analytics === true;
	} catch {
		return false;
	}
}

export function recordRecommendation(project, clicked = false) {
	if(clicked && project) {
		recordLocalEngagement(project, 0.45);
	}

	if(!project?.recommendation || !canMeasure()) return;
	apiClient.post("/projects/" + project.id + "/recommendation", { ticket: project.recommendation, click: clicked }).catch(() => {});
}

export function useRecommendationImpression(cardRef, project) {
	const id = project?.id;
	const recommendation = project?.recommendation;
	useEffect(() => {
		const card = cardRef.current;
		if(!recommendation || !card || !window.IntersectionObserver) return;
		let visible = false;
		let timer;
		let shown = false;
		let stopped = false;
		let eligibleForSkip = false;

		const update = () => {
			clearTimeout(timer);
			if(document.hidden) eligibleForSkip = false;
			if(!visible || document.hidden) return;

			timer = setTimeout(() => {
				if(document.hidden || !card.isConnected) return;
				eligibleForSkip = true;
				if(shown) return;
				shown = true;
				recordRecommendation({ id, recommendation });
			}, 1000);
		};

		const stop = () => {
			stopped = true;
			clearTimeout(timer);
			observer.disconnect();
			document.removeEventListener("visibilitychange", update);
			card.removeEventListener("click", stop, true);
			card.removeEventListener("auxclick", handleAuxClick, true);
		};
		const handleAuxClick = (event) => {
			if(event.button === 1) stop();
		};

		const observer = new IntersectionObserver((entries) => {
			if(stopped) return;
			for(const entry of entries) {
				const nextVisible = entry.intersectionRatio >= 0.5;
				if(visible && !nextVisible && eligibleForSkip && !document.hidden && card.isConnected) {
					recordLocalSkip(id);
					stop();
					break;
				}
				if(visible === nextVisible) continue;
				visible = nextVisible;
				update();
			}
		}, { threshold: 0.5 });

		observer.observe(card);
		document.addEventListener("visibilitychange", update);
		card.addEventListener("click", stop, true);
		card.addEventListener("auxclick", handleAuxClick, true);

		return stop;
	}, [cardRef, id, recommendation]);
}