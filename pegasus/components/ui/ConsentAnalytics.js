"use client";

import { useLayoutEffect, useRef } from "react";
import Script from "next/script";

const MEASUREMENT_ID = "G-P5V8PSTGNR";
const METRIKA_ID = 104468237;

export default function ConsentAnalytics({ enabled }) {
	const googleInitialized = useRef(false);
	const metrikaInitialized = useRef(false);

	useLayoutEffect(() => {
		if(enabled && !window.ym) {
			window.ym = function enqueueMetrikaCommand() {
				(window.ym.a ||= []).push(arguments);
			};
			window.ym.l = Date.now();
		}

		window[`ga-disable-${MEASUREMENT_ID}`] = !enabled;
		if(!enabled && metrikaInitialized.current) {
			window.ym?.(METRIKA_ID, "destruct");
			metrikaInitialized.current = false;
		}
	}, [enabled]);

	if(!enabled) {
		return null;
	}

	return (
		<>
			<Script
				src={`https://www.googletagmanager.com/gtag/js?id=${MEASUREMENT_ID}`}
				strategy="afterInteractive"
				onReady={() => {
					if(googleInitialized.current) return;
					window.dataLayer ||= [];
					function gtag() { window.dataLayer.push(arguments); }
					gtag("js", new Date());
					gtag("config", MEASUREMENT_ID);
					googleInitialized.current = true;
				}}
			/>
			<Script
				src={`https://mc.yandex.ru/metrika/tag.js?id=${METRIKA_ID}`}
				strategy="afterInteractive"
				onReady={() => {
					if(metrikaInitialized.current || typeof window.ym !== "function") return;
					window.ym(METRIKA_ID, "init", {
						ssr: true,
						webvisor: true,
						clickmap: true,
						ecommerce: "dataLayer",
						accurateTrackBounce: true,
						trackLinks: true,
					});
					metrikaInitialized.current = true;
				}}
			/>
		</>
	);
}