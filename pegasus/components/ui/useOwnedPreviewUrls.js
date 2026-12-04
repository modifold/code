"use client";

import { useCallback, useEffect, useRef } from "react";

export default function useOwnedPreviewUrls(previewUrl, savedUrl) {
	const urls = useRef(new Set());

	useEffect(() => {
		for(const url of urls.current) {
			if(url !== previewUrl && url !== savedUrl) {
				URL.revokeObjectURL(url);
				urls.current.delete(url);
			}
		}
	}, [previewUrl, savedUrl]);

	useEffect(() => {
		const owned = urls.current;
		return () => {
			for(const url of owned) URL.revokeObjectURL(url);
			owned.clear();
		};
	}, []);

	return useCallback((source) => {
		const url = typeof source === "string" ? source : URL.createObjectURL(source);
		if(url.startsWith("blob:")) urls.current.add(url);
		return url;
	}, []);
}