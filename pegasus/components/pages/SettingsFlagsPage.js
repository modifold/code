"use client";

import { useEffect, useState } from "react";
import { useRouter } from "next/navigation";
import { useTranslations } from "next-intl";
import ToggleSwitch from "@/components/ui/ToggleSwitch";
import { getCookieValue, parseFeatureFlagsCookieValue } from "@/utils/featureFlags";
import { EVENT_LIKE_CHARACTER, EVENT_LIKE_DEFAULT_ENABLED, isEventLikeAnimationEnabled } from "@/utils/projects/eventLikeAnimation";
import { isRecommendedSortEnabled, RECOMMENDED_SORT_DEFAULT_ENABLED } from "@/utils/projects/browse";

const getFlagsFromDocumentCookie = () => {
	const rawCookieValue = getCookieValue(document.cookie, "featureFlags");
	return parseFeatureFlagsCookieValue(rawCookieValue);
};

const saveFlagsToCookie = (flags) => {
	document.cookie = `featureFlags=${encodeURIComponent(JSON.stringify(flags))}; path=/; max-age=31536000; samesite=lax`;
};

const AVAILABLE_FLAGS = [
	{ key: "developerMode", title: "DeveloperMode" },
	{ key: "frostedMenus", title: "FrostedMenus" },
	{ key: "eventLikeAnimation", title: "GoblinWinterLike", defaultEnabled: EVENT_LIKE_DEFAULT_ENABLED },
	{ key: "recommendedSort", title: "RecommendedSort", defaultEnabled: RECOMMENDED_SORT_DEFAULT_ENABLED },
];

export default function SettingsFlagsPage() {
	const t = useTranslations("SettingsBlogPage.flags");
	const router = useRouter();
	const [flagsState, setFlagsState] = useState({
		developerMode: false,
		frostedMenus: false,
		eventLikeAnimation: EVENT_LIKE_DEFAULT_ENABLED,
		recommendedSort: RECOMMENDED_SORT_DEFAULT_ENABLED,
	});

	useEffect(() => {
		const flags = getFlagsFromDocumentCookie();
		setFlagsState({
			developerMode: flags.developerMode === true,
			frostedMenus: flags.frostedMenus === true,
			eventLikeAnimation: isEventLikeAnimationEnabled(flags),
			recommendedSort: isRecommendedSortEnabled(flags),
		});
	}, []);

	const handleToggleFlag = (flagKey) => {
		const nextFlagValue = !flagsState[flagKey];
		const currentFlags = getFlagsFromDocumentCookie();
		const nextFlags = {
			...currentFlags,
			[flagKey]: nextFlagValue,
		};

		setFlagsState((prev) => ({
			...prev,
			[flagKey]: nextFlagValue,
		}));
		saveFlagsToCookie(nextFlags);

		if(flagKey === "frostedMenus" && document?.body) {
			document.body.dataset.featureFlagFrostedMenus = nextFlagValue ? "true" : "false";
		}
		
		if(flagKey === "eventLikeAnimation") {
			document.body.setAttribute("data-feature-flag-event-like-animation", String(nextFlagValue));
			if(nextFlagValue) {
				const character = new window.Image();
				character.src = EVENT_LIKE_CHARACTER.src;
			}
		}

		if(flagKey === "recommendedSort") {
			router.refresh();
		}
	};

	return (
		<div className="settings-wrapper--narrow">
			<div className="settings-feature-flag-list">
				{AVAILABLE_FLAGS.map((flag) => (
					<div key={flag.key} className="settings-feature-flag-card">
						<div className="settings-feature-flag-card__content">
							<div className="settings-feature-flag-card__title">{flag.title}</div>

							<div className="settings-feature-flag-card__default">
								{t("defaultLabel")} <span data-enabled={flag.defaultEnabled}>{flag.defaultEnabled ? "true" : t("defaultValue")}</span>
							</div>
						</div>

						<ToggleSwitch id={`toggle-${flag.key}`} checked={flagsState[flag.key]} onChange={() => handleToggleFlag(flag.key)} label={`${t("ariaLabelToggle")} ${flag.title}`} />
					</div>
				))}
			</div>
		</div>
	);
}