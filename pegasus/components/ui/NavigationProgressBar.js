"use client";

import { useEffect, useEffectEvent, useRef, useState } from "react";
import { NAVIGATION_START } from "./AppLink";
import { usePathname, useSearchParams } from "next/navigation";

function getCurrentRouteKey() {
	if(typeof window === "undefined") {
		return "";
	}

	return `${window.location.pathname}${window.location.search}`;
}

export default function NavigationProgressBar() {
	const pathname = usePathname();
	const searchParams = useSearchParams();
	const [isVisible, setIsVisible] = useState(false);
	const [progress, setProgress] = useState(0);
	const isLoadingRef = useRef(false);
	const isVisibleRef = useRef(false);
	const previousRouteRef = useRef("");
	const showTimerRef = useRef(null);
	const trickleTimerRef = useRef(null);
	const finishTimerRef = useRef(null);
	const resetTimerRef = useRef(null);
	const maxTimerRef = useRef(null);
	const frameRef = useRef(null);
	const startTimerRef = useRef(null);

	const clearTimers = () => {
		window.clearTimeout(startTimerRef.current);
		window.clearTimeout(showTimerRef.current);
		window.clearInterval(trickleTimerRef.current);
		window.clearTimeout(finishTimerRef.current);
		window.clearTimeout(resetTimerRef.current);
		window.clearTimeout(maxTimerRef.current);
		window.cancelAnimationFrame(frameRef.current);
	};

	const startNavigation = () => {
		if(isLoadingRef.current) {
			return;
		}

		clearTimers();
		isLoadingRef.current = true;
		isVisibleRef.current = false;
		setProgress(0);
		setIsVisible(false);

		showTimerRef.current = window.setTimeout(() => {
			if(!isLoadingRef.current) {
				return;
			}

			isVisibleRef.current = true;
			setIsVisible(true);
			frameRef.current = requestAnimationFrame(() => setProgress(8));
			trickleTimerRef.current = window.setInterval(() => {
				setProgress((currentProgress) => {
					if(currentProgress >= 88) {
						return currentProgress;
					}

					return Math.min(88, currentProgress + Math.max(0.5, (88 - currentProgress) * 0.08));
				});
			}, 220);
		}, 90);

		maxTimerRef.current = window.setTimeout(() => {
			finishNavigation();
		}, 10000);
	};

	const scheduleStartNavigation = () => {
		if(isLoadingRef.current || startTimerRef.current) {
			return;
		}

		startTimerRef.current = window.setTimeout(() => {
			startTimerRef.current = null;
			startNavigation();
		}, 0);
	};

	const finishNavigation = () => {
		window.clearTimeout(startTimerRef.current);
		startTimerRef.current = null;
		window.clearTimeout(showTimerRef.current);
		window.clearInterval(trickleTimerRef.current);
		window.clearTimeout(maxTimerRef.current);

		if(!isLoadingRef.current) {
			return;
		}

		isLoadingRef.current = false;

		if(!isVisibleRef.current) {
			setProgress(0);
			return;
		}

		setProgress(100);
		finishTimerRef.current = window.setTimeout(() => {
			isVisibleRef.current = false;
			setIsVisible(false);
		}, 180);
		resetTimerRef.current = window.setTimeout(() => {
			setProgress(0);
		}, 280);
	};

	useEffect(() => {
		previousRouteRef.current = getCurrentRouteKey();
	}, []);

	const handleNavigationStart = useEffectEvent(scheduleStartNavigation);
	const resetTimers = useEffectEvent(clearTimers);

	useEffect(() => {
		const onNavigate = () => handleNavigationStart();
		window.addEventListener(NAVIGATION_START, onNavigate);
		window.addEventListener("popstate", onNavigate);

		return () => {
			window.removeEventListener(NAVIGATION_START, onNavigate);
			window.removeEventListener("popstate", onNavigate);
			resetTimers();
		};
	}, []);

	useEffect(() => {
		const routeKey = `${pathname || ""}${searchParams?.toString() ? `?${searchParams.toString()}` : ""}`;

		if(!previousRouteRef.current) {
			previousRouteRef.current = routeKey;
			return;
		}

		if(previousRouteRef.current === routeKey) {
			return;
		}

		previousRouteRef.current = routeKey;
		finishNavigation();
	}, [pathname, searchParams]);

	return (
		<div className={`navigation-progress ${isVisible ? "navigation-progress--visible" : ""}`} aria-hidden="true">
			<div className="navigation-progress__bar" style={{ transform: `scaleX(${progress / 100})` }} />
		</div>
	);
}