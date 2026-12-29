"use client";

import { useCallback, useEffect, useId, useState } from "react";
import { useLocale, useTranslations } from "next-intl";
import Modal from "@/components/ui/AppModal";
import LevelBadge from "@/components/ui/LevelBadge";

export function formatCompactXp(value, locale = "en") {
	const n = Math.max(0, Math.floor(Number(value) || 0));
	if(n < 10000) {
		return new Intl.NumberFormat(locale).format(n);
	}
	const isCyrillic = typeof locale === "string" && (locale.startsWith("ru") || locale.startsWith("uk"));
	if(n < 999950) {
		const num = new Intl.NumberFormat(locale, { maximumFractionDigits: 1 }).format(n / 1000);
		return `${num}${isCyrillic ? "к" : "K"}`;
	}
	const num = new Intl.NumberFormat(locale, { maximumFractionDigits: 2 }).format(n / 1000000);
	return `${num}${isCyrillic ? "м" : "M"}`;
}

export default function ExperienceModal({ isOpen, onRequestClose, progress }) {
	const titleId = useId();
	const descId = useId();
	const [bodyEl, setBodyEl] = useState(null);
	const locale = useLocale();
	const t = useTranslations("Discovery");
	const tProfile = useTranslations("ProfilePage");

	const updateFade = useCallback(() => {
		if(!bodyEl) return;
		bodyEl.dataset.fadeTop = bodyEl.scrollTop > 2 ? "true" : "false";
		bodyEl.dataset.fadeBottom = bodyEl.scrollTop + bodyEl.clientHeight < bodyEl.scrollHeight - 2 ? "true" : "false";
	}, [bodyEl]);

	useEffect(() => {
		if(!isOpen || !bodyEl) return;
		const raf = requestAnimationFrame(updateFade);
		const observer = typeof ResizeObserver !== "undefined" ? new ResizeObserver(updateFade) : null;
		observer?.observe(bodyEl);

		return () => {
			cancelAnimationFrame(raf);
			observer?.disconnect();
		};
	}, [isOpen, bodyEl, updateFade]);

	if(!progress) return null;

	const level = Math.max(0, Number(progress.level) || 0);
	const nextLevel = Number.isFinite(Number(progress.next_level)) ? Number(progress.next_level) : level + 1;
	const xp = Math.max(0, Number(progress.xp) || 0);
	const start = Math.max(0, Number(progress.start) || 0);
	const next = Math.max(start + 1, Number(progress.next) || 100);
	const pendingDelta = Number(progress.pending_delta) || 0;
	const rates = progress.rates || { view: 1, download: 1, like: 5, project: 5, subscriber: 3 };
	const percent = Math.max(0, Math.min(100, ((xp - start) / (next - start)) * 100));

	let nextUpdateLabel = "";
	if(progress.next_update_at) {
		const date = new Date(progress.next_update_at);
		if(!Number.isNaN(date.getTime())) {
			nextUpdateLabel = new Intl.DateTimeFormat(locale, { day: "numeric", month: "long" }).format(date);
		}
	}

	const formatFull = (n) => new Intl.NumberFormat(locale).format(Math.max(0, Number(n) || 0));
	const absPending = formatFull(Math.abs(pendingDelta));

	const items = [
		{
			key: "view",
			xp: rates.view ?? 1,
			icon: (
				<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
					<path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0" />
					<circle cx="12" cy="12" r="3" />
				</svg>
			),
		},
		{
			key: "download",
			xp: rates.download ?? 1,
			icon: (
				<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
					<path d="M12 15V3" />
					<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
					<path d="m7 10 5 5 5-5" />
				</svg>
			),
		},
		{
			key: "like",
			xp: rates.like ?? 5,
			icon: (
				<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
					<path d="M2 9.5a5.5 5.5 0 0 1 9.591-3.676.56.56 0 0 0 .818 0A5.49 5.49 0 0 1 22 9.5c0 2.29-1.5 4-3 5.5l-5.492 5.313a2 2 0 0 1-3 .019L5 15c-1.5-1.5-3-3.2-3-5.5" />
				</svg>
			),
		},
		{
			key: "project",
			xp: rates.project ?? 5,
			icon: (
				<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
					<path d="M16 16h6" />
					<path d="M19 13v6" />
					<path d="M21 10V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l2-1.14" />
					<path d="m7.5 4.27 9 5.15" />
					<polyline points="3.29 7 12 12 20.71 7" />
					<line x1="12" x2="12" y1="22" y2="12" />
				</svg>
			),
		},
		{
			key: "subscriber",
			xp: rates.subscriber ?? 3,
			icon: (
				<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
					<path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2" />
					<circle cx="9" cy="7" r="4" />
					<line x1="19" x2="19" y1="8" y2="14" />
					<line x1="22" x2="16" y1="11" y2="11" />
				</svg>
			),
		},
	];

	return (
		<Modal aria={{ modal: true, labelledby: titleId, describedby: descId }} closeTimeoutMS={150} isOpen={isOpen} onRequestClose={onRequestClose} className="modal active experience-modal" overlayClassName="modal-overlay">
			<div className="modal-window">
				<div className="modal-window__header">
					<h2 id={titleId} className="modal-window__title">{t("ratingTitle")}</h2>

					<button className="icon-button modal-window__close" type="button" onClick={onRequestClose} aria-label={tProfile("close")}>
						<svg className="icon icon--cross" height="24" width="24" aria-hidden="true">
							<path fillRule="evenodd" clipRule="evenodd" d="M5.293 5.293a1 1 0 0 1 1.414 0L12 10.586l5.293-5.293a1 1 0 0 1 1.414 1.414L13.414 12l5.293 5.293a1 1 0 0 1-1.414 1.414L12 13.414l-5.293 5.293a1 1 0 0 1-1.414-1.414L10.586 12 5.293 6.707a1 1 0 0 1 0-1.414Z" />
						</svg>
					</button>
				</div>

				<div ref={setBodyEl} onScroll={updateFade} className="modal-window__content experience-modal__body">
					<div className="experience-modal__hero">
						<LevelBadge level={level} size={44} />

						<div className="experience-modal__pill">
							<strong>{formatCompactXp(xp, locale)}</strong>
							<span>/ {formatCompactXp(next, locale)} XP</span>
						</div>
					</div>

					<div className="experience-modal__meter" role="progressbar" aria-valuenow={xp - start} aria-valuemin={0} aria-valuemax={next - start} aria-label={t("level", { level })}>
						<div className="experience-modal__meter-fill" style={{ width: `${Math.max(percent, 4)}%` }} />
						
						<span className="experience-modal__meter-label">{t("level", { level })}</span>
						
						<span className="experience-modal__meter-label experience-modal__meter-label--next">{t("level", { level: nextLevel })}</span>
					</div>

					<p id={descId} className="experience-modal__weekly">
						{nextUpdateLabel ? t("weeklyNoticeDate", { date: nextUpdateLabel }) : t("weeklyNotice")}
						
						{pendingDelta > 0 && ` ${t("pendingGain", { xp: absPending }).replace(/ XP$/, "\u00A0XP")}`}
						
						{pendingDelta < 0 && <>{" "}<span className="experience-modal__pending--negative">{t("pendingLoss", { xp: absPending }).replace(/ XP$/, "\u00A0XP")}</span></>}
					</p>

					<p className="experience-modal__intro">{t("ratingIntro")}</p>

					<ul className="experience-modal__list" role="list">
						{items.map((item) => (
							<li key={item.key} className="experience-modal__item">
								<span className="experience-modal__item-icon">{item.icon}</span>

								<div className="experience-modal__item-copy">
									<div className="experience-modal__item-head">
										<span className="experience-modal__item-title">{t(`xpSources.${item.key}`)}</span>
										<span className="experience-modal__tag experience-modal__tag--plus">+{item.xp} XP</span>
									</div>

									<p>{t(`xpSources.${item.key}Desc`)}</p>
								</div>
							</li>
						))}

						<li className="experience-modal__item">
							<span className="experience-modal__item-icon experience-modal__item-icon--minus">
								<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
									<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8" />
									<path d="M3 3v5h5" />
								</svg>
							</span>

							<div className="experience-modal__item-copy">
								<div className="experience-modal__item-head">
									<span className="experience-modal__item-title">{t("xpSources.deduction")}</span>
									<span className="experience-modal__tag experience-modal__tag--minus">{t("xpSources.minusBadge")}</span>
								</div>

								<p>{t("xpSources.deductionDesc")}</p>
							</div>
						</li>
					</ul>
				</div>

				<div className="experience-modal__footer">
					<button type="button" className="button button--size-l button--type-primary experience-modal__ok" onClick={onRequestClose}>
						{t("understood")}
					</button>
				</div>
			</div>
		</Modal>
	);
}