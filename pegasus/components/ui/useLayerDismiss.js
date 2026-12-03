"use client";

import { useEffect, useEffectEvent } from "react";

export default function useLayerDismiss({ open, containerRef, onDismiss, dismissOnEscape = true }) {
	const dismiss = useEffectEvent(onDismiss);

	useEffect(() => {
		if(!open) return;

		const handlePointerDown = (event) => {
			if(!event.defaultPrevented && !event.composedPath().includes(containerRef.current)) {
				dismiss("outside");
			}
		};
		const handleKeyDown = (event) => {
			if(event.key === "Escape" && !event.defaultPrevented) {
				event.preventDefault();
				dismiss("escape");
			}
		};

		document.addEventListener("pointerdown", handlePointerDown);
		if(dismissOnEscape) document.addEventListener("keydown", handleKeyDown);
		return () => {
			document.removeEventListener("pointerdown", handlePointerDown);
			if(dismissOnEscape) document.removeEventListener("keydown", handleKeyDown);
		};
	}, [containerRef, dismissOnEscape, open]);
}