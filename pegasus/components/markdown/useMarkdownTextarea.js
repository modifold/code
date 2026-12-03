"use client";

import { useEffect, useRef } from "react";

function resizeTextarea(textarea) {
	if(!textarea) return;
	textarea.style.height = "auto";
	textarea.style.height = `${Math.max(textarea.scrollHeight, 260)}px`;
}

export default function useMarkdownTextarea({ textareaRef, value, setValue, isPreviewVisible }) {
	const focusFrame = useRef(0);

	useEffect(() => {
		if(isPreviewVisible) return;
		const frame = requestAnimationFrame(() => resizeTextarea(textareaRef.current));
		return () => cancelAnimationFrame(frame);
	}, [textareaRef, value, isPreviewVisible]);

	useEffect(() => () => cancelAnimationFrame(focusFrame.current), [isPreviewVisible]);

	function updateTextareaValue(nextValue, selectionStart, selectionEnd) {
		setValue(nextValue);
		cancelAnimationFrame(focusFrame.current);
		focusFrame.current = requestAnimationFrame(() => {
			const textarea = textareaRef.current;
			if(!textarea) return;

			resizeTextarea(textarea);
			textarea.focus({ preventScroll: true });
			if(typeof selectionStart === "number" && typeof selectionEnd === "number") {
				textarea.setSelectionRange(selectionStart, selectionEnd);
			}
		});
	};

	return { updateTextareaValue, resizeTextarea: (event) => resizeTextarea(event.currentTarget) };
}