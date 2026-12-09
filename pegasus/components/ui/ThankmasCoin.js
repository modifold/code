"use client";

import { useEffect, useRef, useState } from "react";
import Image from "next/image";

const coinFaces = ["/images/thankmas/coin-front.webp", "/images/thankmas/coin-back.webp"];

export default function ThankmasCoin() {
	const canvasHost = useRef(null);
	const coin = useRef(null);
	const pointer = useRef(null);
	const [ready, setReady] = useState(false);

	useEffect(() => {
		const controller = new AbortController();
		const host = canvasHost.current;
		const motionPreference = window.matchMedia("(prefers-reduced-motion: reduce)");

		function updateMotionPreference(event) {
			coin.current?.setPlaying(!event.matches);
		}

		const observer = new IntersectionObserver(async ([entry]) => {
			if(!entry.isIntersecting || controller.signal.aborted) return;
			observer.disconnect();
			try {
				const { mountThankmasCoin } = await import("./thankmasCoinScene");
				if(controller.signal.aborted) return;
				const scene = await mountThankmasCoin(host, coinFaces, controller.signal);
				if(!scene) return;
				if(controller.signal.aborted) {
					scene.dispose();
					return;
				}

				coin.current = scene;
				scene.setPlaying(!motionPreference.matches);
				setReady(true);
			} catch {
				// the static coin remains visible if WebGL or its assets cannot load
			}
		});

		observer.observe(host);
		motionPreference.addEventListener("change", updateMotionPreference);
		return () => {
			controller.abort();
			observer.disconnect();
			motionPreference.removeEventListener("change", updateMotionPreference);
			coin.current?.dispose();
			coin.current = null;
		};
	}, []);

	function hold(event) {
		if(!coin.current || pointer.current || event.button !== 0) return;
		event.currentTarget.setPointerCapture(event.pointerId);
		pointer.current = { id: event.pointerId, x: event.clientX };
		coin.current.hold(event.timeStamp);
	}

	function drag(event) {
		if(pointer.current?.id !== event.pointerId) return;
		coin.current?.dragBy(event.clientX - pointer.current.x, event.timeStamp);
		pointer.current.x = event.clientX;
	}

	function release(event) {
		if(pointer.current?.id !== event.pointerId) return;
		pointer.current = null;
		coin.current?.release(event.timeStamp, event.type === "pointerup");
	}

	return (
		<div className="thankmas-banner__illustration">
			<div className="thankmas-banner__coin" data-ready={ready} aria-hidden="true" onPointerDown={hold} onPointerMove={drag} onPointerUp={release} onPointerCancel={release} onLostPointerCapture={release}>
				<Image className="thankmas-banner__coin-front" src={coinFaces[0]} alt="" width={100} height={100} draggable={false} unoptimized />
				
				<div ref={canvasHost} className="thankmas-banner__canvas" />
			</div>
		</div>
	);
}