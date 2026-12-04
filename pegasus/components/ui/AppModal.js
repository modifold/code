"use client";

import { useId, useSyncExternalStore } from "react";
import Modal from "react-modal";

const QUERY = "(prefers-reduced-motion: reduce)";
const subscribe = (callback) => {
	const media = window.matchMedia(QUERY);
	media.addEventListener("change", callback);
	return () => media.removeEventListener("change", callback);
};
const getSnapshot = () => window.matchMedia(QUERY).matches;
const getServerSnapshot = () => false;

export default function AppModal({ aria, closeTimeoutMS, contentLabel, contentRef, ...props }) {
	const titleId = useId();
	const reducedMotion = useSyncExternalStore(subscribe, getSnapshot, getServerSnapshot);
	const root = typeof document === "undefined" ? undefined : document.getElementById("app");

	return (
		<Modal
			{...props}
			appElement={root}
			aria={{ modal: true, ...aria }}
			closeTimeoutMS={reducedMotion ? 0 : closeTimeoutMS}
			contentLabel={contentLabel}
			contentRef={(node) => {
				contentRef?.(node);
				if(!node || contentLabel || aria?.labelledby) return;
				const title = node.querySelector(".modal-window__title, h2, h1");
				if(title) {
					title.id ||= titleId;
					node.setAttribute("aria-labelledby", title.id);
				}
			}}
		/>
	);
}