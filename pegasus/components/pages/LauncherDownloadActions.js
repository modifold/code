"use client";

import { useEffect, useState } from "react";
import { useTranslations } from "next-intl";

function AppleIcon() {
	return (
		<svg xmlns="http://www.w3.org/2000/svg" width="22" height="22" viewBox="0 0 24 24" fill="currentColor" className="launcher-brand-icon" aria-hidden="true">
			<path d="M18.71 19.5c-.83 1.24-1.71 2.45-3.05 2.47-1.34.03-1.77-.79-3.29-.79-1.53 0-2 .77-3.27.82-1.31.05-2.3-1.32-3.14-2.53C4.25 17 2.94 12.45 4.7 9.39c.87-1.52 2.43-2.48 4.12-2.51 1.28-.02 2.5.87 3.29.87.78 0 2.26-1.07 3.81-.91.65.03 2.47.26 3.64 1.98-.09.06-2.17 1.28-2.15 3.81.03 3.02 2.65 4.03 2.68 4.04-.03.07-.42 1.44-1.38 2.83M15.97 6.33c.64-.78 1.08-1.86.96-2.94-.93.04-2.06.62-2.72 1.4-.58.68-1.1 1.79-.96 2.84 1.04.08 2.08-.52 2.72-1.3Z"/>
		</svg>
	);
}

function WindowsIcon() {
	return (
		<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 24 24" fill="currentColor" className="launcher-brand-icon" aria-hidden="true">
			<path d="M3 5.5 10.5 4.4v7.1H3V5.5Zm8.5-1.3L21 2.8v8.7h-9.5V4.2ZM3 12.5h7.5v7.1L3 18.5v-6Zm8.5 0H21v8.7l-9.5-1.4v-7.3Z"/>
		</svg>
	);
}

function LinuxIcon() {
	return (
		<svg xmlns="http://www.w3.org/2000/svg" width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" className="lucide lucide-terminal-icon lucide-terminal">
			<path d="m4 17 6-6-6-6"/>
			<path d="M12 19h8"/>
		</svg>
	);
}

function DownloadIcon() {
	return (
		<svg xmlns="http://www.w3.org/2000/svg" width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" className="lucide lucide-download-icon lucide-download">
			<path d="M12 15V3"/>
			<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/>
			<path d="m7 10 5 5 5-5"/>
		</svg>
	);
}

export function LauncherHeroActions({ release, initialPlatform }) {
	const t = useTranslations("LauncherPage");
	const [arch, setArch] = useState(initialPlatform?.arch || "x64");
	const os = initialPlatform?.os || "unknown";

	useEffect(() => {
		let cancelled = false;
		if(typeof navigator !== "undefined" && navigator.userAgentData?.getHighEntropyValues) {
			navigator.userAgentData.getHighEntropyValues(["architecture"])
				.then((values) => {
					if(!cancelled && values?.architecture === "arm") {
						setArch("arm64");
					}
				})
				.catch(() => {});
		}

		return () => {
			cancelled = true;
		};
	}, []);

	const downloads = release?.downloads;
	let primary = {
		href: "#download-options",
		label: t("hero.downloadGeneric"),
		icon: <DownloadIcon />,
	};

	if(release?.available && downloads) {
		if(os === "macos" && downloads.macos?.universal) {
			primary = {
				href: downloads.macos.universal,
				label: t("hero.downloadForMac"),
				icon: <AppleIcon />,
			};
		} else if(os === "windows") {
			const winUrl = arch === "arm64" && downloads.windows?.arm64 ? downloads.windows.arm64 : downloads.windows?.x64;
			if(winUrl) {
				primary = {
					href: winUrl,
					label: t("hero.downloadForWindows"),
					icon: <WindowsIcon />,
				};
			}
		} else if(os === "linux") {
			const linuxUrl = arch === "arm64" && downloads.linux?.appImageArm64 ? downloads.linux.appImageArm64 : downloads.linux?.appImageX64;
			if(linuxUrl) {
				primary = {
					href: linuxUrl,
					label: t("hero.downloadForLinux"),
					icon: <LinuxIcon />,
				};
			}
		}
	}

	const isDirectDownload = primary.href.startsWith("https://");

	return (
		<div className="launcher-hero__actions">
			<a
				href={primary.href}
				className="button button--size-xl button--type-primary button--with-icon button--active-transform"
				{...(isDirectDownload ? { download: "" } : {})}
			>
				{primary.icon}
				{primary.label}
			</a>

			{isDirectDownload && (
				<a href="#download-options" className="button button--size-xl button--type-secondary button--with-icon button--active-transform">
					<DownloadIcon />

					{t("hero.moreOptions")}
				</a>
			)}
		</div>
	);
}