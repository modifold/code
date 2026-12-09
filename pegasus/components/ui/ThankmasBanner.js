"use client";

import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import Image from "next/image";
import { useLocale, useTranslations } from "next-intl";
import ThankmasCoin from "./ThankmasCoin";
import Tooltip from "./Tooltip";

const eventStart = "2026-12-13T17:00:00+01:00";
const eventStartTime = Date.parse(eventStart);
const countdownUnits = [
	["day", 86400],
	["hour", 3600],
	["minute", 60],
	["second", 1],
];

function getRemainingSeconds() {
	return Math.max(0, Math.ceil((eventStartTime - Date.now()) / 1000));
}

function ThankmasCountdown() {
	const locale = useLocale();
	const [remaining, setRemaining] = useState(getRemainingSeconds);
	const formatters = useMemo(() => countdownUnits.map(([unit]) => (
		new Intl.NumberFormat(locale, { style: "unit", unit, unitDisplay: "narrow" })
	)), [locale]);

	useEffect(() => {
		const timer = setInterval(() => {
			const seconds = getRemainingSeconds();
			setRemaining(seconds);
			if(seconds === 0) clearInterval(timer);
		}, 250);

		return () => clearInterval(timer);
	}, []);

	let seconds = remaining;
	const formatted = [];
	for(const [index, [, unitSeconds]] of countdownUnits.entries()) {
		formatted.push(formatters[index].format(Math.floor(seconds / unitSeconds)));
		seconds %= unitSeconds;
	}

	return <span className="thankmas-banner__countdown">{formatted.join(" ")}</span>;
}

function subscribe() {
	return () => {};
}

function getCookieSnapshot() {
	return document.cookie.split("; ").includes("thankmas-2026-dismissed=1");
}

function getServerSnapshot() {
	return true;
}

export default function ThankmasBanner({ placement }) {
	const t = useTranslations("ThankmasBanner");
	const isHome = placement === "home";
	const [dismissed, setDismissed] = useState(false);
	const cookieHidden = useSyncExternalStore(subscribe, getCookieSnapshot, getServerSnapshot);

	if(placement === "sidebar" && (dismissed || cookieHidden)) return null;

	function dismiss() {
		document.cookie = "thankmas-2026-dismissed=1; max-age=31536000; path=/; samesite=lax";
		setDismissed(true);
	}

	const eventDate = (
		<div className="thankmas-banner__date">
			<Tooltip content={<ThankmasCountdown />}>
				<time className="thankmas-banner__date-trigger" dateTime={eventStart} tabIndex={0}>
					<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-calendar-days" aria-hidden="true">
						<path d="M8 2v4"/>
						<path d="M16 2v4"/>
						<rect width="18" height="18" x="3" y="4" rx="2"/>
						<path d="M3 10h18"/>
						<path d="M8 14h.01"/>
						<path d="M12 14h.01"/>
						<path d="M16 14h.01"/>
					</svg>
					
					{t("date")}
				</time>
			</Tooltip>
		</div>
	);

	return (
		<aside className={`thankmas-banner thankmas-banner--${placement}`} aria-label="Hytale Thankmas">
			{placement === "sidebar" && (
				<div className="thankmas-banner__dismiss">
					<Tooltip content={t("dismiss")}>
						<button className="thankmas-banner__close" type="button" aria-label={t("dismiss")} onClick={dismiss}>
							<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-x" aria-hidden="true">
								<path d="M18 6 6 18"/>
								<path d="m6 6 12 12"/>
							</svg>
						</button>
					</Tooltip>
				</div>
			)}

			{isHome ? (
				<div className="thankmas-banner__illustration">
					<Image className="thankmas-banner__wordmark" src="/images/thankmas/wordmark.svg" alt="" width={200} height={75} unoptimized />
					
					{eventDate}
				</div>
			) : <ThankmasCoin />}

			<div className="thankmas-banner__content">
				{!isHome && eventDate}

				<h2>Hytale Thankmas</h2>

				<p>{t("description")}</p>

				<a className="thankmas-banner__link" href="https://hytalethankmas.com/" target="_blank" rel="noopener noreferrer">
					{t("action")}

					<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-external-link" aria-hidden="true">
						<path d="M15 3h6v6"/>
						<path d="M10 14 21 3"/>
						<path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>
					</svg>
				</a>
			</div>
		</aside>
	);
}