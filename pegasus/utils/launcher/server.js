import { cache } from "react";

const UPDATES_URL = "https://launcher-files.modifold.com/updates.json";
const ALLOWED_DOWNLOAD_HOST = "launcher-files.modifold.com";

function safeDownloadUrl(raw) {
	if(typeof raw !== "string" || !raw.trim()) {
		return null;
	}

	try {
		const parsed = new URL(raw.trim());
		if(parsed.protocol === "https:" && parsed.hostname === ALLOWED_DOWNLOAD_HOST) {
			return parsed.href;
		}
	} catch {
		return null;
	}

	return null;
}

function collectPlatformUrls(platforms, keys, extension) {
	const extLower = extension.toLowerCase();
	const candidates = [];

	for(const key of keys) {
		const entry = platforms?.[key];
		if(!entry || typeof entry !== "object") {
			continue;
		}

		if(Array.isArray(entry.install_urls)) {
			for(const item of entry.install_urls) {
				const safe = safeDownloadUrl(item);
				if(safe) {
					candidates.push(safe);
				}
			}
		}

		const direct = safeDownloadUrl(entry.url);
		if(direct) {
			candidates.push(direct);
		}
	}

	const matched = candidates.find((url) => {
		try {
			return new URL(url).pathname.toLowerCase().endsWith(extLower);
		} catch {
			return false;
		}
	});

	return matched || null;
}

export const getLauncherRelease = cache(async () => {
	try {
		const response = await fetch(UPDATES_URL, {
			next: { revalidate: 300 },
			signal: AbortSignal.timeout(8_000),
		});

		if(!response.ok) {
			return { version: null, pubDate: null, notes: null, available: false, downloads: null };
		}

		const data = await response.json();
		const platforms = data?.platforms && typeof data.platforms === "object" ? data.platforms : {};

		const downloads = {
			macos: {
				universal: collectPlatformUrls(
					platforms,
					["darwin-aarch64-app", "darwin-aarch64", "darwin-x86_64-app", "darwin-x86_64"],
					".dmg",
				),
			},
			windows: {
				x64: collectPlatformUrls(platforms, ["windows-x86_64-nsis", "windows-x86_64"], ".exe"),
				msi: collectPlatformUrls(platforms, ["windows-x86_64-msi", "windows-x86_64"], ".msi"),
				arm64: collectPlatformUrls(platforms, ["windows-aarch64-nsis", "windows-aarch64"], ".exe"),
			},
			linux: {
				appImageX64: collectPlatformUrls(platforms, ["linux-x86_64-appimage", "linux-x86_64"], ".appimage"),
				debX64: collectPlatformUrls(platforms, ["linux-x86_64-deb", "linux-x86_64"], ".deb"),
				rpmX64: collectPlatformUrls(platforms, ["linux-x86_64-rpm", "linux-x86_64"], ".rpm"),
				appImageArm64: collectPlatformUrls(platforms, ["linux-aarch64-appimage", "linux-aarch64"], ".appimage"),
				debArm64: collectPlatformUrls(platforms, ["linux-aarch64-deb", "linux-aarch64"], ".deb"),
				rpmArm64: collectPlatformUrls(platforms, ["linux-aarch64-rpm", "linux-aarch64"], ".rpm"),
			},
		};

		const hasAny = Boolean(
			downloads.macos.universal
			|| downloads.windows.x64
			|| downloads.windows.msi
			|| downloads.windows.arm64
			|| downloads.linux.appImageX64
			|| downloads.linux.debX64
			|| downloads.linux.rpmX64
			|| downloads.linux.appImageArm64
			|| downloads.linux.debArm64
			|| downloads.linux.rpmArm64
		);

		return {
			version: typeof data?.version === "string" && data.version.trim() ? data.version.trim() : null,
			pubDate: typeof data?.pub_date === "string" && data.pub_date.trim() ? data.pub_date.trim() : null,
			notes: typeof data?.notes === "string" && data.notes.trim() ? data.notes.trim() : null,
			available: hasAny,
			downloads,
		};
	} catch {
		return { version: null, pubDate: null, notes: null, available: false, downloads: null };
	}
});

export function detectPlatformFromHeaders(headerStore) {
	const chPlatform = (headerStore.get("sec-ch-ua-platform") || "").replaceAll('"', "").toLowerCase();
	const ua = (headerStore.get("user-agent") || "").toLowerCase();

	let os = "unknown";
	if(chPlatform.includes("mac") || ua.includes("mac os") || ua.includes("macintosh")) {
		os = "macos";
	} else if(chPlatform.includes("win") || ua.includes("windows")) {
		os = "windows";
	} else if(chPlatform.includes("linux") || (ua.includes("linux") && !ua.includes("android"))) {
		os = "linux";
	}

	const arch = ua.includes("arm64") || ua.includes("aarch64") ? "arm64" : "x64";
	return { os, arch };
}