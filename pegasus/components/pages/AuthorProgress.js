"use client";

import { useState } from "react";
import { useLocale, useTranslations } from "next-intl";
import LevelBadge from "@/components/ui/LevelBadge";
import ExperienceModal, { formatCompactXp } from "@/modal/ExperienceModal";

export default function AuthorProgress({ progress }) {
	const t = useTranslations("Discovery");
	const locale = useLocale();
	const [isOpen, setIsOpen] = useState(false);

	if(!progress) return null;

	const level = Math.max(0, Number(progress.level) || 0);
	const xp = Math.max(0, Number(progress.xp) || 0);
	const start = Math.max(0, Number(progress.start) || 0);
	const next = Math.max(start + 1, Number(progress.next) || 100);
	const xpCompact = formatCompactXp(xp, locale);
	const nextCompact = formatCompactXp(next, locale);

	return (
		<>
			<button type="button" className="author-progress" onClick={() => setIsOpen(true)} aria-label={`${t("ratingTitle")} · ${t("authorLevel", { level })} · ${t("progress", { xp: xpCompact, next: nextCompact })}`}>
				<div className="author-progress__head">
					<span className="author-progress__level">
						<LevelBadge level={level} size={20} />
						
						<span className="author-progress__level-label">{t("authorLevel", { level })}</span>
					</span>

					<span className="author-progress__xp">
						{t("progress", { xp: xpCompact, next: nextCompact })}
					</span>
				</div>

				<progress value={xp - start} max={next - start} aria-hidden="true" />
			</button>

			<ExperienceModal isOpen={isOpen} onRequestClose={() => setIsOpen(false)} progress={progress} />
		</>
	);
}