"use client";

import { useEffect, useRef, useState } from "react";
import { apiClient } from "../api/client";

export function useVersionUpload() {
	const active = useRef(null);
	const [progress, setProgress] = useState(null);

	useEffect(() => () => active.current?.abort(), []);

	const save = async ({ slug, versionId, form }) => {
		const projectPath = `/projects/${encodeURIComponent(slug)}`;
		const url = `${projectPath}/versions${versionId ? `/${encodeURIComponent(versionId)}` : ""}`;
		const method = versionId ? "PUT" : "POST";
		const trackProgress = !versionId && Boolean(form.get("file"));
		const controller = new AbortController();
		active.current = controller;
		setProgress(trackProgress ? 0 : null);

		const onUploadProgress = trackProgress ? ({ loaded, total }) => {
			if(total > 0 && active.current === controller && !controller.signal.aborted) {
				setProgress(Math.min(100, Math.floor(100 * loaded / total)));
			}
		} : undefined;

		try {
			const { data } = await apiClient.request({ url, method, data: form, signal: controller.signal, onUploadProgress });
			return data;
		} finally {
			if(active.current === controller) {
				active.current = null;
				setProgress(null);
			}
		}
	};

	return { save, progress };
}