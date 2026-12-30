"use client";

import { useEffect, useId, useRef, useState } from "react";
import { usePathname } from "next/navigation";
import { useTranslations } from "next-intl";
import Link from "@/components/ui/AppLink";
import DraftPanelWindow from "@/modal/DraftPanelWindow";
import ConsentAnalytics from "./ConsentAnalytics";
import ToggleSwitch from "./ToggleSwitch";
import { COOKIE_PREFERENCES_KEY, parseCookiePreferences } from "@/utils/cookiePreferences";

export default function CookieBanner() {
	const t = useTranslations("CookieBanner");
	const pathname = usePathname();
	const titleId = useId();
	const titleRef = useRef(null);
	const customizeRef = useRef(null);
	const returnFocus = useRef(false);
	const [isSettingsOpen, setIsSettingsOpen] = useState(false);
	const [draftAnalytics, setDraftAnalytics] = useState(false);
	const [preferences, setPreferences] = useState(undefined);
	const [isClosing, setIsClosing] = useState(false);

	useEffect(() => {
		try {
			setPreferences(parseCookiePreferences(localStorage.getItem(COOKIE_PREFERENCES_KEY)));
		} catch {
			setPreferences(null);
		}

		const onStorage = (event) => {
			if(event.key !== COOKIE_PREFERENCES_KEY && event.key !== null) return;

			setPreferences(parseCookiePreferences(event.newValue));
			setIsSettingsOpen(false);
			setDraftAnalytics(false);
			setIsClosing(false);
		};
		window.addEventListener("storage", onStorage);
		return () => window.removeEventListener("storage", onStorage);
	}, []);

	useEffect(() => {
		if(isSettingsOpen) {
			titleRef.current?.focus({ preventScroll: true });
		} else if(returnFocus.current) {
			customizeRef.current?.focus({ preventScroll: true });
			returnFocus.current = false;
		}
	}, [isSettingsOpen]);

	const finishClose = () => {
		setIsClosing(false);
		setIsSettingsOpen(false);
		setDraftAnalytics(false);
	};

	useEffect(() => {
		if(!isClosing) return;

		const timer = window.setTimeout(finishClose, 260);
		return () => window.clearTimeout(timer);
	}, [isClosing]);

	const savePreferences = (analytics) => {
		if(isClosing) return;

		const next = { essential: true, analytics };
		try {
			localStorage.setItem(COOKIE_PREFERENCES_KEY, JSON.stringify(next));
		} catch {}
		setPreferences(next);
		setIsClosing(true);
	};

	const closeSettings = () => {
		returnFocus.current = true;
		setIsSettingsOpen(false);
		setDraftAnalytics(false);
	};

	const analyticsEnabled = preferences?.analytics === true && Boolean(pathname) && !/^\/auth(?:\/|$)/.test(pathname);

	return (
		<>
			<ConsentAnalytics enabled={analyticsEnabled} />
			{(preferences === null || isClosing) && (
				<section
					className={`cookie-banner${isClosing ? " cookie-banner--closing" : ""}`}
					aria-labelledby={titleId}
					inert={isClosing}
					onTransitionEnd={(event) => {
						if(isClosing && event.target === event.currentTarget && (event.propertyName === "transform" || event.propertyName === "opacity")) finishClose();
					}}
					onKeyDown={(event) => {
						if(isSettingsOpen && event.key === "Escape") closeSettings();
					}}
				>
					<DraftPanelWindow baseClassName="cookie-banner__panel" motionKey={Number(isSettingsOpen)}>
						<div className="cookie-banner__content" data-modal-panel-part>
							<div className="cookie-banner__header">
								<h2 id={titleId} ref={titleRef} tabIndex={-1}>{t(isSettingsOpen ? "settingsTitle" : "title")}</h2>
						
								{!isSettingsOpen && (
									<button ref={customizeRef} type="button" className="button button--size-s button--type-transparent button--with-icon cookie-banner__customize" onClick={() => setIsSettingsOpen(true)}>
										<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
											<path d="M4 21v-7m0-4V3m8 18v-9m0-4V3m8 18v-5m0-4V3M1 14h6m2-6h6m2 8h6"/>
										</svg>

										{t("customize")}
									</button>
								)}
							</div>

							<p className="cookie-banner__message">
								{t("message")}{" "}
								<Link prefetch={false} href="/legal/privacy" className="cookie-banner__link">{t("learnMore")}</Link>
							</p>

							{isSettingsOpen ? (
								<>
									<div className="cookie-banner__settings">
										<div className="cookie-banner__option">
											<span>{t("essentialCookies")}</span>
											<span className="cookie-banner__status">{t("alwaysEnabled")}</span>
										</div>

										<div className="cookie-banner__option">
											<span>{t("analyticsCookies")}</span>
											<ToggleSwitch checked={draftAnalytics} onChange={setDraftAnalytics} label={t("analyticsCookies")} />
										</div>
									</div>

									<div className="cookie-banner__actions cookie-banner__actions--settings">
										<button type="button" className="button button--size-m button--type-minimal" onClick={closeSettings}>
											{t("back")}
										</button>

										<button type="button" className="button button--size-m button--type-primary" onClick={() => savePreferences(draftAnalytics)}>
											{t("savePreferences")}
										</button>
									</div>
								</>
							) : (
								<div className="cookie-banner__actions">
									<button type="button" className="button button--size-m button--type-minimal button--with-icon" onClick={() => savePreferences(false)}>
										<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
											<path d="M20 13c0 5-3.5 7.5-7.7 9a1 1 0 0 1-.6 0C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.2-2.7a1.3 1.3 0 0 1 1.6 0C14.5 3.8 17 5 19 5a1 1 0 0 1 1 1z"/>
										</svg>

										{t("essentialOnly")}
									</button>

									<button type="button" className="button button--size-m button--type-minimal button--with-icon" onClick={() => savePreferences(true)}>
										<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
											<path d="m20 6-11 11-5-5"/>
										</svg>
								
										{t("acceptAll")}
									</button>
								</div>
							)}
						</div>
					</DraftPanelWindow>
				</section>
			)}
		</>
	);
}