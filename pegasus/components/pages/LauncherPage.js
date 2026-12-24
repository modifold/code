import Link from "@/components/ui/AppLink";
import { useTranslations } from "next-intl";
import { LauncherHeroActions } from "./LauncherDownloadActions";

function DownloadGlyph() {
	return (
		<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" className="lucide lucide-download-icon lucide-download">
			<path d="M12 15V3"/>
			<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/>
			<path d="m7 10 5 5 5-5"/>
		</svg>
	);
}

function LauncherLinuxPackages({ linux }) {
	const packages = [
		linux?.debX64 ? { href: linux.debX64, label: "x64 (.deb)" } : null,
		linux?.rpmX64 ? { href: linux.rpmX64, label: "x64 (.rpm)" } : null,
		linux?.appImageArm64 ? { href: linux.appImageArm64, label: "ARM64 (AppImage)" } : null,
		linux?.debArm64 ? { href: linux.debArm64, label: "ARM64 (.deb)" } : null,
		linux?.rpmArm64 ? { href: linux.rpmArm64, label: "ARM64 (.rpm)" } : null,
	].filter(Boolean);

	if(!packages.length) {
		return null;
	}

	return (
		<div className="launcher-platform__links">
			{packages.map((pkg) => (
				<a key={pkg.label} href={pkg.href} download="" className="launcher-platform__sublink">
					<DownloadGlyph />
					<span>{pkg.label}</span>
				</a>
			))}
		</div>
	);
}

export default function LauncherPage({ release, initialPlatform }) {
	const t = useTranslations("LauncherPage");

	const downloads = release?.downloads;

	return (
		<main className="layout launcher-page">
			<section className="launcher-hero">
				<div className="launcher-hero__media">
					<img
						src="/images/launcher/home.png"
						alt={t("hero.screenshotAlt")}
						width={2000}
						height={1464}
						className="launcher-screenshot launcher-screenshot--hero"
						fetchPriority="high"
					/>
				</div>

				<div className="launcher-hero__copy">
					<div className="home-safety-section__backdrop launcher-hero__backdrop" aria-hidden="true">
						<svg width="710" height="802" viewBox="0 0 710 802" fill="none" xmlns="http://www.w3.org/2000/svg">
							<path d="M347.578 2.0083C352.164 -0.669477 357.835 -0.669387 362.421 2.0083L702.7 200.728C707.22 203.368 710 208.209 710 213.446V590.725C710 595.988 707.193 600.85 702.638 603.481L362.36 800.027C357.805 802.657 352.193 802.658 347.639 800.027L7.36041 603.481C2.80578 600.85 0 595.988 0 590.725V213.446C0.000100346 208.209 2.77944 203.368 7.29959 200.728L347.578 2.0083ZM39.2283 227.081V577.138L355.002 760.096L670.775 577.138V227.081L355.002 41.8568L39.2283 227.081ZM634.49 245.207V560.145L355.002 719.313L75.5127 560.145V245.207L355.002 82.6402L634.49 245.207ZM112.673 541.452L340.28 671.732V414.571L112.673 285.424V541.452ZM373.118 414.946V670.6L599.593 541.084V284.291L373.118 414.946ZM316.5 584.505V625.48L282.529 606.029V565.246L316.5 584.505ZM429.737 606.028L395.766 625.479V584.504L429.737 565.245V606.028ZM171.556 502.938V543.722L136.453 524.463V483.679L171.556 502.938ZM575.813 524.462L540.709 543.72V502.937L575.813 483.678V524.462ZM255.352 444.029V519.931L191.939 484.812V408.91L255.352 444.029ZM520.327 484.811L456.914 519.93V444.028L520.327 408.909V484.811ZM317.632 433.833V476.882L282.529 457.623V414.574L317.632 433.833ZM429.737 457.622L394.634 476.881V433.832L429.737 414.573V457.622ZM171.556 354.532V395.315L136.453 376.057V335.273L171.556 354.532ZM575.813 376.056L540.709 395.314V354.531L575.813 335.272V376.056Z" fill="currentColor"/>
						</svg>
					</div>

					<h1 className="hero-title">Modifold Launcher</h1>

					<p className="hero-description">{t("hero.description")}</p>

					<LauncherHeroActions release={release} initialPlatform={initialPlatform} />
				</div>
			</section>

			<section className="launcher-features">
				<div className="home-section-intro">
					<h2 className="home-section-title">{t("features.title")}</h2>

					<p className="home-section-lead">{t("features.lead")}</p>
				</div>

				<div className="launcher-showcases">
					<article className="launcher-showcase">
						<div className="launcher-showcase__copy">
							<h3>{t("features.catalogTitle")}</h3>

							<p>{t("features.catalogText")}</p>
						</div>

						<div className="launcher-showcase__media">
							<img
								src="/images/launcher/catalog.png"
								alt={t("features.catalogAlt")}
								width={2000}
								height={1464}
								className="launcher-screenshot"
								loading="lazy"
							/>
						</div>
					</article>

					<article className="launcher-showcase">
						<div className="launcher-showcase__copy">
							<h3>{t("features.skinsTitle")}</h3>

							<p>{t("features.skinsText")}</p>
						</div>

						<div className="launcher-showcase__media">
							<img
								src="/images/launcher/skins.png"
								alt={t("features.skinsAlt")}
								width={2000}
								height={1464}
								className="launcher-screenshot"
								loading="lazy"
							/>
						</div>
					</article>
				</div>

				<div className="launcher-highlights__grid">
					<article className="home-player-tool">
						<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" className="lucide lucide-box-icon lucide-box">
							<path d="M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z"/>
							<path d="m3.3 7 8.7 5 8.7-5"/>
							<path d="M12 22V12"/>
						</svg>

						<h3>{t("highlights.instancesTitle")}</h3>

						<p>{t("highlights.instancesText")}</p>
					</article>

					<article className="home-player-tool">
						<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" className="lucide lucide-refresh-cw-icon lucide-refresh-cw">
							<path d="M3 12a9 9 0 0 1 15-6.7L21 8"/>
							<path d="M21 3v5h-5"/>
							<path d="M21 12a9 9 0 0 1-15 6.7L3 16"/>
							<path d="M8 16H3v5"/>
						</svg>

						<h3>{t("highlights.updatesTitle")}</h3>

						<p>{t("highlights.updatesText")}</p>
					</article>

					<article className="home-player-tool">
						<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" className="lucide lucide-shield-check-icon lucide-shield-check">
							<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/>
							<path d="m9 12 2 2 4-4"/>
						</svg>

						<h3>{t("highlights.nativeTitle")}</h3>

						<p>{t("highlights.nativeText")}</p>
					</article>
				</div>
			</section>

			<section id="security-notice" className="launcher-security home-safety-section" aria-labelledby="launcher-security-title">
				<div className="home-safety-section__backdrop" aria-hidden="true">
					<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="0.7" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-shield-icon lucide-shield">
						<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/>
					</svg>
				</div>

				<div className="home-safety-section__copy">
					<h2 id="launcher-security-title" className="home-section-title">{t("security.title")}</h2>

					<p className="home-section-lead">{t("security.description")}</p>
				</div>

				<div className="home-safety-section__grid launcher-security__guides">
					<article className="home-player-tool home-safety-tool">
						<svg xmlns="http://www.w3.org/2000/svg" width="28" height="28" viewBox="0 0 24 24" fill="currentColor" className="launcher-security__platform-icon" aria-hidden="true">
							<path d="M3 5.5 10.5 4.4v7.1H3V5.5Zm8.5-1.3L21 2.8v8.7h-9.5V4.2ZM3 12.5h7.5v7.1L3 18.5v-6Zm8.5 0H21v8.7l-9.5-1.4v-7.3Z"/>
						</svg>

						<h3>{t("security.windowsTitle")}</h3>

						<p>{t("security.windowsSteps")}</p>
					</article>

					<article className="home-player-tool home-safety-tool">
						<svg xmlns="http://www.w3.org/2000/svg" width="28" height="28" viewBox="0 0 24 24" fill="currentColor" className="launcher-security__platform-icon" aria-hidden="true">
							<path d="M18.71 19.5c-.83 1.24-1.71 2.45-3.05 2.47-1.34.03-1.77-.79-3.29-.79-1.53 0-2 .77-3.27.82-1.31.05-2.3-1.32-3.14-2.53C4.25 17 2.94 12.45 4.7 9.39c.87-1.52 2.43-2.48 4.12-2.51 1.28-.02 2.5.87 3.29.87.78 0 2.26-1.07 3.81-.91.65.03 2.47.26 3.64 1.98-.09.06-2.17 1.28-2.15 3.81.03 3.02 2.65 4.03 2.68 4.04-.03.07-.42 1.44-1.38 2.83M15.97 6.33c.64-.78 1.08-1.86.96-2.94-.93.04-2.06.62-2.72 1.4-.58.68-1.1 1.79-.96 2.84 1.04.08 2.08-.52 2.72-1.3Z"/>
						</svg>

						<h3>{t("security.macTitle")}</h3>

						<p>{t("security.macSteps")}</p>
					</article>
				</div>
			</section>

			<section className="launcher-beta" aria-labelledby="launcher-beta-title">
				<div className="launcher-beta__copy">
					<h2 id="launcher-beta-title" className="home-section-title">{t("beta.title")}</h2>

					<p className="home-section-lead">{t("beta.description")}</p>
				</div>

				<div className="launcher-beta__grid">
					<article className="home-player-tool">
						<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-bug-icon lucide-bug" aria-hidden="true">
							<path d="m8 2 1.88 1.88" />
							<path d="M14.12 3.88 16 2" />
							<path d="M9 7.13v-1a3.003 3.003 0 1 1 6 0v1" />
							<path d="M12 20c-3.3 0-6-2.7-6-6v-3a4 4 0 0 1 4-4h4a4 4 0 0 1 4 4v3c0 3.3-2.7 6-6 6" />
							<path d="M12 20v-9" />
							<path d="M6.53 9C4.6 8.8 3 7.1 3 5" />
							<path d="M6 13H2" />
							<path d="M3 21c0-2.1 1.7-3.9 3.8-4" />
							<path d="M20.97 5c0 2.1-1.6 3.8-3.5 4" />
							<path d="M22 13h-4" />
							<path d="M17.2 17c2.1.1 3.8 1.9 3.8 4" />
						</svg>
						<h3>{t("beta.reportTitle")}</h3>
						<p>{t("beta.reportText")}</p>
					</article>

					<article className="home-player-tool">
						<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-sparkles-icon lucide-sparkles" aria-hidden="true">
							<path d="M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z" />
						</svg>
						<h3>{t("beta.ideasTitle")}</h3>
						<p>{t("beta.ideasText")}</p>
					</article>

					<article className="home-player-tool">
						<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-message-circle-icon lucide-message-circle" aria-hidden="true">
							<path d="M7.9 20A9 9 0 1 0 4 16.1L2 22Z" />
						</svg>
						<h3>{t("beta.discussTitle")}</h3>
						<p>{t("beta.discussText")}</p>
					</article>
				</div>

				<a href="https://discord.gg/PgVCEBkwzH" target="_blank" rel="noopener noreferrer" className="button button--size-xl button--type-primary button--with-icon button--active-transform">
					<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 71 55" aria-hidden="true" fill="none">
						<path fill="currentColor" d="M60.105 4.898A58.6 58.6 0 0 0 45.653.415a.22.22 0 0 0-.233.11 41 41 0 0 0-1.8 3.697c-5.456-.817-10.885-.817-16.23 0-.485-1.164-1.201-2.587-1.828-3.697a.23.23 0 0 0-.233-.11 58.4 58.4 0 0 0-14.451 4.483.2.2 0 0 0-.095.082C1.578 18.73-.944 32.144.293 45.39a.24.24 0 0 0 .093.167c6.073 4.46 11.955 7.167 17.729 8.962a.23.23 0 0 0 .249-.082 42 42 0 0 0 3.627-5.9.225.225 0 0 0-.123-.312 39 39 0 0 1-5.539-2.64.228.228 0 0 1-.022-.378c.372-.279.744-.569 1.1-.862a.22.22 0 0 1 .23-.03c11.619 5.304 24.198 5.304 35.68 0a.22.22 0 0 1 .233.027c.356.293.728.586 1.103.865a.228.228 0 0 1-.02.378 36.4 36.4 0 0 1-5.54 2.637.227.227 0 0 0-.121.315 47 47 0 0 0 3.624 5.897.225.225 0 0 0 .249.084c5.801-1.794 11.684-4.502 17.757-8.961a.23.23 0 0 0 .092-.164c1.48-15.315-2.48-28.618-10.497-40.412a.18.18 0 0 0-.093-.084m-36.38 32.427c-3.497 0-6.38-3.211-6.38-7.156s2.827-7.156 6.38-7.156c3.583 0 6.438 3.24 6.382 7.156 0 3.945-2.827 7.156-6.381 7.156m23.593 0c-3.498 0-6.38-3.211-6.38-7.156s2.826-7.156 6.38-7.156c3.582 0 6.437 3.24 6.38 7.156 0 3.945-2.798 7.156-6.38 7.156"/>
					</svg>
					{t("beta.discord")}
				</a>
			</section>

			<section id="download-options" className="launcher-downloads" aria-labelledby="launcher-downloads-title">
				<div className="home-section-intro">
					<h2 id="launcher-downloads-title" className="home-section-title launcher-downloads__title">
						{t("downloads.title")}
						<span className="home-pill home-pill--safety">{t("downloads.beta")}</span>
					</h2>

					<p className="home-section-lead">
						{t("downloads.lead")}
					</p>
				</div>

				{release?.available && downloads ? (
					<div className="launcher-platforms">
						<article className="launcher-platform">
							<div className="launcher-platform__icon" aria-hidden="true">
								<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32" viewBox="0 0 24 24" fill="currentColor">
									<path d="M3 5.5 10.5 4.4v7.1H3V5.5Zm8.5-1.3L21 2.8v8.7h-9.5V4.2ZM3 12.5h7.5v7.1L3 18.5v-6Zm8.5 0H21v8.7l-9.5-1.4v-7.3Z"/>
								</svg>
							</div>

							<h3>{t("downloads.windows")}</h3>

							{downloads.windows?.x64 && (
								<a href={downloads.windows.x64} download="" className="launcher-platform__primary">
									<DownloadGlyph />

									<span>{t("downloads.windowsExe")}</span>
								</a>
							)}

							<div className="launcher-platform__links">
								{downloads.windows?.msi && (
									<a href={downloads.windows.msi} download="" className="launcher-platform__sublink">
										<DownloadGlyph />

										<span>x64 (.msi)</span>
									</a>
								)}

								{downloads.windows?.arm64 && (
									<a href={downloads.windows.arm64} download="" className="launcher-platform__sublink">
										<DownloadGlyph />

										<span>ARM64 (.exe)</span>
									</a>
								)}
							</div>
						</article>

						<article className="launcher-platform">
							<div className="launcher-platform__icon" aria-hidden="true">
								<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32" viewBox="0 0 24 24" fill="currentColor">
									<path d="M18.71 19.5c-.83 1.24-1.71 2.45-3.05 2.47-1.34.03-1.77-.79-3.29-.79-1.53 0-2 .77-3.27.82-1.31.05-2.3-1.32-3.14-2.53C4.25 17 2.94 12.45 4.7 9.39c.87-1.52 2.43-2.48 4.12-2.51 1.28-.02 2.5.87 3.29.87.78 0 2.26-1.07 3.81-.91.65.03 2.47.26 3.64 1.98-.09.06-2.17 1.28-2.15 3.81.03 3.02 2.65 4.03 2.68 4.04-.03.07-.42 1.44-1.38 2.83M15.97 6.33c.64-.78 1.08-1.86.96-2.94-.93.04-2.06.62-2.72 1.4-.58.68-1.1 1.79-.96 2.84 1.04.08 2.08-.52 2.72-1.3Z"/>
								</svg>
							</div>

							<h3>{t("downloads.macos")}</h3>

							{downloads.macos?.universal && (
								<a href={downloads.macos.universal} download="" className="launcher-platform__primary">
									<DownloadGlyph />

									<span>{t("downloads.macosDmg")}</span>
								</a>
							)}

							<p className="launcher-platform__note">{t("downloads.macosArch")}</p>
						</article>

						<article className="launcher-platform">
							<div className="launcher-platform__icon" aria-hidden="true">
								<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-terminal-icon lucide-terminal">
									<path d="m4 17 6-6-6-6"/>
									<path d="M12 19h8"/>
								</svg>
							</div>

							<h3>{t("downloads.linux")}</h3>

							{downloads.linux?.appImageX64 && (
								<a href={downloads.linux.appImageX64} download="" className="launcher-platform__primary">
									<DownloadGlyph />
									
									<span>{t("downloads.linuxAppImage")}</span>
								</a>
							)}

							<LauncherLinuxPackages linux={downloads.linux} />
						</article>
					</div>
				) : (
					<div className="launcher-downloads__unavailable">
						<p>{t("downloads.unavailable")}</p>
					</div>
				)}

				<div className="launcher-downloads__footer">
					<p className="launcher-downloads__security-link">
						<a href="#security-notice">{t("downloads.securityReminder")}</a>
					</p>

					<p className="launcher-downloads__legal">
						{t.rich("downloads.legal", {
							terms: (chunks) => <Link prefetch={false} href="/legal/terms">{chunks}</Link>,
							privacy: (chunks) => <Link prefetch={false} href="/legal/privacy">{chunks}</Link>,
						})}
					</p>
				</div>
			</section>
		</main>
	);
}