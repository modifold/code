"use client";

import { useLayoutEffect, useRef } from "react";

const restingFrame = { transform: "translateY(0)", opacity: 1, filter: "blur(0px)" };
const incomingFrame = { transform: "translateY(-65%)", opacity: 0, filter: "blur(2px)" };
const outgoingFrame = { transform: "translateY(65%)", opacity: 0, filter: "blur(2px)" };
const timing = { duration: 180, easing: "cubic-bezier(.23,1,.32,1)" };

export default function RollingButtonLabel({ children, alternateLabel, showAlternate = false, transitionKey }) {
	const label = showAlternate ? alternateLabel : children;
	const key = transitionKey ?? label;
	const latest = useRef({ key, label });
	const current = useRef(null);
	const previous = useRef(null);
	const animations = useRef([]);

	useLayoutEffect(() => {
		const last = latest.current;
		latest.current = { key, label };
		if(last.key === key) return;

		const currentLabel = current.current;
		const previousLabel = previous.current;
		let exitStart = restingFrame;
		if(animations.current[0]?.playState === "running") {
			const { transform, opacity, filter } = getComputedStyle(currentLabel);
			exitStart = { transform, opacity, filter };
		}

		animations.current.forEach((animation) => animation.cancel());
		animations.current = [];
		previousLabel.textContent = "";
		if(typeof currentLabel.animate !== "function" || matchMedia("(prefers-reduced-motion: reduce)").matches) return;

		previousLabel.textContent = last.label;
		const incoming = currentLabel.animate([incomingFrame, restingFrame], timing);
		const outgoing = previousLabel.animate([exitStart, outgoingFrame], timing);
		outgoing.onfinish = () => {
			if(animations.current[1] === outgoing) previousLabel.textContent = "";
		};
		animations.current = [incoming, outgoing];
	}, [key, label]);

	useLayoutEffect(() => () => {
		animations.current.forEach((animation) => animation.cancel());
	}, []);

	return (
		<span className="rolling-button-label">
			{alternateLabel != null && (
				<span aria-hidden="true" className="rolling-button-label__alternate">
					{showAlternate ? children : alternateLabel}
				</span>
			)}
			<span ref={previous} aria-hidden="true" className="rolling-button-label__previous" />
			<span ref={current} className="rolling-button-label__current">{label}</span>
		</span>
	);
}