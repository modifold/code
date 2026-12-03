"use client";

import dynamic from "next/dynamic";
import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { useTranslations } from "next-intl";
import ImageLightbox, { useImageLightbox } from "../ui/ImageLightbox";
import { getYouTubeEmbedUrl, getYouTubeThumbnailUrl, isGalleryVideo, normalizeGalleryMedia } from "@/utils/gallery/media";

const PrefabPreviewCanvas = dynamic(() => import("./PrefabPreviewCanvas"), { ssr: false });
const wrapIndex = (index, length) => (index + length) % length;
const reduceMotion = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;

function GalleryStage({ media, selection, select, title, onOpenImage }) {
	const t = useTranslations("ProjectPage");
	const stageRef = useRef(null);
	const gesture = useRef(null);
	const released = useRef(null);
	const animations = useRef(new Map());
	const previousIndex = useRef(selection.index);
	const ignoreClick = useRef(false);
	const { index, direction } = selection;
	const active = media[index];
	const canSwipe = media.length > 1 && active.type !== "prefab";

	function stopAnimation(frame) {
		const animation = animations.current.get(frame);
		animation?.cancel();
		animations.current.delete(frame);
		delete frame.dataset.moving;
	}

	function animateFrame(frame, from, to, duration) {
		frame.dataset.moving = "";
		const animation = frame.animate([{ transform: from }, { transform: to }], { duration, easing: "cubic-bezier(.22, .61, .36, 1)" });
		animations.current.set(frame, animation);
		animation.onfinish = () => {
			if(animations.current.get(frame) === animation) {
				stopAnimation(frame);
			}
		};
	}

	function getFrame(frameIndex) {
		return stageRef.current.querySelector(`[data-gallery-index="${frameIndex}"]`);
	}

	useLayoutEffect(() => {
		const previous = previousIndex.current;
		if(previous === index) {
			return;
		}

		const currentGesture = gesture.current;
		const frames = new Set([getFrame(previous), getFrame(index), ...animations.current.keys(), ...(currentGesture?.frames ?? [])]);
		frames.delete(null);
		const startPositions = released.current || new Map();
		released.current = null;
		previousIndex.current = index;
		const reduced = reduceMotion();

		for(const frame of frames) {
			if(!startPositions.has(frame) && (animations.current.has(frame) || frame.style.transform)) {
				startPositions.set(frame, getComputedStyle(frame).transform);
			}
		}

		gesture.current = null;
		delete stageRef.current.dataset.dragging;
		for(const frame of frames) {
			stopAnimation(frame);
			frame.style.transform = "";
			if(reduced) {
				continue;
			}

			const entering = Number(frame.dataset.galleryIndex) === index;
			const leaving = Number(frame.dataset.galleryIndex) === previous;
			const position = startPositions.get(frame);
			if(entering || leaving || position) {
				const from = position ?? `translateX(${entering ? direction * 100 : 0}%)`;
				const exitDirection = !entering && !leaving ? Math.sign(new DOMMatrixReadOnly(from).m41) || -direction : -direction;
				const to = `translateX(${entering ? 0 : exitDirection * 100}%)`;
				animateFrame(frame, from, to, 320);
			}
		}
	}, [index, direction]);

	useLayoutEffect(() => {
		const running = animations.current;
		return () => {
			for(const animation of running.values()) {
				animation.cancel();
			}

			running.clear();
		};
	}, []);

	function move(step) {
		const stage = stageRef.current;
		if(document.activeElement?.closest("[data-gallery-index]")?.parentElement === stage) {
			stage.focus({ preventScroll: true });
		}
		
		select(wrapIndex(index + step, media.length), step);
	}

	function startDrag(event) {
		ignoreClick.current = false;
		if(!canSwipe || !event.isPrimary || event.button !== 0 || event.target.closest(".project-inline-gallery__control")) {
			return;
		}

		gesture.current = {
			pointerId: event.pointerId,
			startX: event.clientX,
			startY: event.clientY,
			lastX: event.clientX,
			time: event.timeStamp,
			velocity: 0,
			moved: false,
		};
	}

	function drag(event) {
		const current = gesture.current;
		if(!current || event.pointerId !== current.pointerId) {
			return;
		}

		if(event.pointerType === "mouse" && !(event.buttons & 1)) {
			finishDrag(event, "capture-lost");
			return;
		}

		const delta = event.clientX - current.startX;
		const vertical = event.clientY - current.startY;
		const stage = event.currentTarget;

		if(!current.moved) {
			if(Math.max(Math.abs(delta), Math.abs(vertical)) < 8) {
				return;
			}

			if(Math.abs(vertical) >= Math.abs(delta)) {
				gesture.current = null;
				return;
			}

			current.center = getFrame(index);
			current.left = getFrame(wrapIndex(index - 1, media.length));
			current.right = getFrame(wrapIndex(index + 1, media.length));
			current.frames = [...new Set([current.center, current.left, current.right])];
			current.width = stage.clientWidth;
			current.origin = new DOMMatrixReadOnly(getComputedStyle(current.center).transform).m41;

			for(const frame of animations.current.keys()) {
				stopAnimation(frame);
			}

			for(const frame of current.frames) {
				frame.dataset.moving = "";
			}

			current.moved = true;
			ignoreClick.current = true;
			stage.setPointerCapture(event.pointerId);
			stage.dataset.dragging = "";
		}

		event.preventDefault();
		current.velocity = (event.clientX - current.lastX) / Math.max(1, event.timeStamp - current.time);
		current.lastX = event.clientX;
		current.time = event.timeStamp;
		positionFrames(current, delta);
	}

	function positionFrames(current, delta) {
		const position = Math.max(-current.width, Math.min(current.width, current.origin + delta));
		current.position = position;

		current.center.style.transform = `translateX(${position}px)`;
		if(current.left === current.right) {
			const offset = position > 0 ? -current.width : current.width;
			current.left.style.transform = `translateX(${position + offset}px)`;
		} else {
			current.left.style.transform = `translateX(${position - current.width}px)`;
			current.right.style.transform = `translateX(${position + current.width}px)`;
		}
	}

	function finishDrag(event, outcome) {
		const current = gesture.current;
		if(!current || event.pointerId !== current.pointerId) {
			return;
		}

		gesture.current = null;
		delete event.currentTarget.dataset.dragging;
		if(!current.moved) {
			return;
		}

		const delta = event.clientX - current.startX;
		if(outcome === "release") {
			positionFrames(current, delta);
		}
		const flick = outcome === "release"
			&& Math.abs(delta) >= 24
			&& Math.abs(current.velocity) > .5
			&& Math.sign(current.velocity) === Math.sign(current.position)
			&& event.timeStamp - current.time < 120;
		const pastThreshold = Math.abs(current.position) >= Math.min(80, current.width * .2);
		const change = outcome !== "cancel" && (pastThreshold || flick);
		const step = current.position < 0 ? 1 : -1;
		const target = step > 0 ? current.right : current.left;
		const positions = new Map(current.frames.map((frame) => [frame, frame.style.transform]));

		for(const frame of current.frames) {
			frame.style.transform = "";
			delete frame.dataset.moving;
		}

		if(change) {
			released.current = new Map([[current.center, positions.get(current.center)], [target, positions.get(target)]]);
			move(step);
			return;
		}

		if(!reduceMotion()) {
			for(const [frame, from] of positions) {
				const x = new DOMMatrixReadOnly(from).m41;
				const to = frame === current.center ? 0 : x < 0 ? -100 : 100;
				animateFrame(frame, from, `translateX(${to}%)`, 220);
			}
		}
	}

	return (
		<div
			ref={stageRef}
			className={`project-inline-gallery__stage${active.type === "prefab" ? " is-prefab-active" : ""}`}
			role="region"
			aria-label={t("tabs.gallery")}
			tabIndex={media.length > 1 ? 0 : undefined}
			data-draggable={canSwipe}
			onKeyDown={(event) => {
				if(media.length < 2 || event.defaultPrevented || event.target.closest(".project-inline-gallery__pane--prefab")) {
					return;
				}
				if(event.key === "ArrowLeft" || event.key === "ArrowRight") {
					event.preventDefault();
					move(event.key === "ArrowLeft" ? -1 : 1);
				}
			}}
			onDragStart={(event) => event.preventDefault()}
			onPointerDown={startDrag}
			onPointerMove={drag}
			onPointerUp={(event) => finishDrag(event, "release")}
			onPointerCancel={(event) => finishDrag(event, "cancel")}
			onLostPointerCapture={(event) => {
				if(event.currentTarget === event.target) {
					finishDrag(event, "capture-lost");
				}
			}}
			onPointerLeave={() => {
				if(!gesture.current?.moved) {
					gesture.current = null;
				}
			}}
		>
			{media.map((item, position) => {
				const selected = position === index;
				const alt = item.title || title || t("gallery.image");
				const source = item.type === "youtube" ? item.thumbnailUrl : item.url;
				const photo = item.type === "prefab" ? null : <img className="project-inline-gallery__main-image" src={source} alt={alt} loading={selected ? "eager" : "lazy"} draggable={false} />;

				return (
					<div key={item.id || item.videoId || position} className={`project-inline-gallery__pane project-inline-gallery__pane--${item.type}`} data-gallery-index={position} data-current={selected} aria-hidden={!selected} inert={!selected}>
						{item.type === "prefab" ? (
							selected && <PrefabPreviewCanvas prefabUrl={item.url} active />
						) : item.type === "youtube" && selected ? (
							<iframe src={getYouTubeEmbedUrl(item.videoId, { autoplay: true })} title={item.title} className="project-inline-gallery__video" allow="accelerometer; autoplay; clipboard-write; encrypted-media; gyroscope; picture-in-picture; web-share" allowFullScreen />
						) : item.type === "image" ? (
							<button type="button" className="project-inline-gallery__photo" aria-label={t("gallery.viewImage", { title: alt })} onClick={(event) => {
								if(!ignoreClick.current || event.detail === 0) {
									onOpenImage(item);
								}
								ignoreClick.current = false;
							}}>
								{photo}
							</button>
						) : photo}
					</div>
				);
			})}

			{media.length > 1 && [-1, 1].map((step) => (
				<button key={step} type="button" className={`project-inline-gallery__control project-inline-gallery__arrow--${step < 0 ? "prev" : "next"}`} aria-label={t(step < 0 ? "previous" : "next")} onClick={() => move(step)}>
					<svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
						<path d={step < 0 ? "m15 18-6-6 6-6" : "m9 18 6-6-6-6"} />
					</svg>
				</button>
			))}
		</div>
	);
}

function GalleryThumbnails({ media, index, select }) {
	const t = useTranslations("ProjectPage");
	const track = useRef(null);
	const drag = useRef(null);

	function updateEdges(element) {
		element.toggleAttribute("data-fade-left", element.scrollLeft > 2);
		element.toggleAttribute("data-fade-right", element.scrollLeft + element.clientWidth < element.scrollWidth - 2);
	}

	useLayoutEffect(() => {
		const element = track.current;
		const update = () => updateEdges(element);
		const observer = new ResizeObserver(update);
		observer.observe(element);
		update();
		return () => observer.disconnect();
	}, []);

	useLayoutEffect(() => {
		const element = track.current;
		const thumb = element.children[index];
		const inset = 32;
		const left = thumb.offsetLeft - inset;
		const right = thumb.offsetLeft + thumb.offsetWidth + inset - element.clientWidth;
		if(left < element.scrollLeft) {
			element.scrollLeft = left;
		} else if(right > element.scrollLeft) {
			element.scrollLeft = right;
		}

		updateEdges(element);
	}, [index, media.length]);

	return (
		<div
			ref={track}
			className="project-inline-gallery__thumbs-track"
			role="region"
			aria-label={t("gallery.thumbnails")}
			onScroll={(event) => updateEdges(event.currentTarget)}
			onDragStart={(event) => event.preventDefault()}
			onPointerDown={(event) => {
				if(event.pointerType === "mouse" && event.button === 0) {
					drag.current = { x: event.clientX, scroll: event.currentTarget.scrollLeft, moved: false };
				}
			}}
			onPointerMove={(event) => {
				const current = drag.current;
				const element = event.currentTarget;
				if(!current || event.pointerType !== "mouse" || !(event.buttons & 1) || element.scrollWidth <= element.clientWidth) {
					return;
				}

				const delta = event.clientX - current.x;
				if(!current.moved && Math.abs(delta) > 6) {
					current.moved = true;
					element.setPointerCapture(event.pointerId);
					element.dataset.dragging = "";
				}
				if(current.moved) {
					event.preventDefault();
					element.scrollLeft = current.scroll - delta;
				}
			}}
			onPointerLeave={() => {
				if(!drag.current?.moved) {
					drag.current = null;
				}
			}}
			onLostPointerCapture={(event) => {
				drag.current = null;
				delete event.currentTarget.dataset.dragging;
			}}
			onPointerCancel={(event) => {
				drag.current = null;
				delete event.currentTarget.dataset.dragging;
			}}
			onClickCapture={(event) => {
				if(drag.current?.moved && event.detail > 0) {
					event.stopPropagation();
					drag.current = null;
				}
			}}
		>
			{media.map((item, position) => (
				<button key={item.id || item.videoId || position} type="button" className={`project-inline-gallery__thumb${position === index ? " is-active" : ""}`} onClick={() => select(position)} aria-pressed={position === index} aria-label={item.type === "prefab" ? t("prefabPreview.open") : item.type === "youtube" ? t("gallery.openVideo", { title: item.title }) : item.title || t("gallery.thumbnail", { number: position + 1 })}>
					{item.type === "prefab" ? (
						<svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
							<path d="M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z" />
							<path d="m3.3 7 8.7 5 8.7-5M12 22V12" />
						</svg>
					) : <img src={item.type === "youtube" ? item.thumbnailUrl : item.url} alt="" loading="lazy" draggable={false} />}
					
					{item.type === "youtube" && (
						<svg className="project-inline-gallery__thumb-play" viewBox="0 0 24 24" aria-hidden="true">
							<rect x="1" y="4" width="22" height="16" rx="4" fill="red" />
							<path d="m10 8 6 4-6 4z" fill="white" />
						</svg>
					)}
				</button>
			))}
		</div>
	);
}

export default function ProjectInlineGallerySlider({ media = [], projectTitle = "", prefabPreview = null }) {
	const t = useTranslations("ProjectPage");
	const items = useMemo(() => {
		const gallery = normalizeGalleryMedia(media).map((item) => isGalleryVideo(item) ? {
			...item,
			type: "youtube",
			videoId: item.youtube_video_id,
			title: item.title || t("gallery.video"),
			thumbnailUrl: getYouTubeThumbnailUrl(item.youtube_video_id),
		} : { ...item, type: "image" });

		if(prefabPreview?.url) {
			gallery.unshift({
				id: "prefab-preview",
				type: "prefab",
				url: prefabPreview.url,
				title: prefabPreview.file_name || t("prefabPreview.label"),
			});
		}
		return gallery;
	}, [media, prefabPreview, t]);

	const [selection, setSelection] = useState({ index: 0, direction: 1 });
	const { lightboxOpen, lightboxImage, openLightbox, closeLightbox } = useImageLightbox();

	if(!items.length) {
		return null;
	}

	const current = selection.index < items.length ? selection : { index: 0, direction: 1 };
	const select = (index, direction) => {
		if(index !== current.index) {
			setSelection({ index, direction: direction ?? (index > current.index ? 1 : -1) });
		}
	};

	return (
		<div className="project-inline-gallery">
			<GalleryStage media={items} selection={current} select={select} title={projectTitle} onOpenImage={openLightbox} />
			
			{items.length > 1 && <GalleryThumbnails media={items} index={current.index} select={select} />}
			
			<ImageLightbox isOpen={lightboxOpen} image={lightboxImage} onClose={closeLightbox} dialogLabel={t("gallery.lightboxLabel")} closeLabel={t("close")} openInNewTabLabel={t("gallery.openInNewTab")} fallbackAlt={t("gallery.image")} />
		</div>
	);
}