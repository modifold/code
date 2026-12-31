"use client";

import { useSelectedLayoutSegment } from "next/navigation";

export default function BrowseBackground() {
	const segment = useSelectedLayoutSegment();

	if(!["mods", "prefabs", "worlds"].includes(segment)) {
		return null;
	}

	return <img src="/images/background-home.webp?v=1" className="fixed-background-teleport fixed-background-teleport--home fixed-background-teleport--browse" alt="" />;
}