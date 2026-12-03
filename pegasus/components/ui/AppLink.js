"use client";

import Link from "next/link";

export const NAVIGATION_START = "modifold:navigation-start";

export default function AppLink({ href, onNavigate, ...props }) {
	return (
		<Link
			{...props}
			href={href}
			onNavigate={(event) => {
				let cancelled = false;
				onNavigate?.({
					preventDefault() {
						cancelled = true;
						event.preventDefault();
					},
				});
				if(cancelled || typeof href !== "string" || href.startsWith("#")) return;

				const target = new URL(href, window.location.href);
				if(target.origin === window.location.origin
					&& (target.pathname !== window.location.pathname || target.search !== window.location.search)) {
					window.dispatchEvent(new Event(NAVIGATION_START));
				}
			}}
		/>
	);
}