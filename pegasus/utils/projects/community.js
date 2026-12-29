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
		const update = () => {
			clearTimeout(timer);
			if(visible && !document.hidden) {
				timer = setTimeout(() => {
					observer.disconnect();
					document.removeEventListener("visibilitychange", update);
					recordLocalSkip(id);
					recordRecommendation({ id, recommendation });
				}, 1000);
			}
		};

		const observer = new IntersectionObserver(([entry]) => {
			visible = entry.intersectionRatio >= 0.5;
			update();
		}, { threshold: 0.5 });

		observer.observe(card);
		document.addEventListener("visibilitychange", update);

		return () => {
			clearTimeout(timer);
			document.removeEventListener("visibilitychange", update);
			observer.disconnect();
		};
	}, [cardRef, id, recommendation]);
}