"use client";
import { apiFetch } from "@/utils/api/client";

import { useState } from "react";
import { toast } from "react-toastify";
import "react-toastify/dist/ReactToastify.css";
import { useTranslations } from "next-intl";
import UnsavedChangesBar from "@/components/ui/UnsavedChangesBar";

const HYTALE_WIKI_BASE = "https://wiki.hytalemodding.dev/mod/";
const LINK_FIELDS = [
	{ name: "issue_url", label: "issueTracker" },
	{ name: "source_url", label: "sourceCode" },
	{ name: "wiki_url", label: "wiki" },
	{ name: "hytale_wiki_slug", label: "hytaleModdingWiki" },
	{ name: "discord_url", label: "discord" },
];

const getPreviewUrl = (value, isHytaleWiki) => {
	const trimmedValue = value.trim();
	if(isHytaleWiki) {
		return /^[a-z0-9-]+$/i.test(trimmedValue) ? `${HYTALE_WIKI_BASE}${trimmedValue.toLowerCase()}` : null;
	}

	try {
		const url = new URL(trimmedValue);
		return url.protocol === "https:" || url.protocol === "http:" ? url.href : null;
	} catch {
		return null;
	}
};

export default function LinksSettings({ project, authToken }) {
	const t = useTranslations("SettingsProjectPage");
	const initialFormData = {
		issue_url: project.issue_url || "",
		source_url: project.source_url || "",
		wiki_url: project.wiki_url || "",
		discord_url: project.discord_url || "",
		hytale_wiki_slug: project.hytale_wiki_slug || "",
	};

	const [formData, setFormData] = useState(initialFormData);
	const [savedFormData, setSavedFormData] = useState(initialFormData);
	const [isSaving, setIsSaving] = useState(false);
	const isDirty = JSON.stringify(formData) !== JSON.stringify(savedFormData);

	const handleSubmit = async (e) => {
		if(e) {
			e.preventDefault();
		}

		if(isSaving || !isDirty) {
			return;
		}

		setIsSaving(true);

		try {
			const hytaleWikiSlug = (formData.hytale_wiki_slug || "").trim();
			const payload = {
				...formData,
				hytale_wiki_url: hytaleWikiSlug ? `${HYTALE_WIKI_BASE}${hytaleWikiSlug}` : "",
			};
			delete payload.hytale_wiki_slug;

			const response = await apiFetch(`/projects/${project.slug}/links`, {
				method: "PUT",
				headers: {
					"Content-Type": "application/json",
				},
				body: JSON.stringify(payload),
			});

			if(response.ok) {
				setSavedFormData({ ...formData });
				toast.success(t("links.success"));
			} else {
				const data = await response.json().catch(() => null);
				toast.error(data?.message || t("links.errors.save"));
			}
		} catch (err) {
			toast.error(t("links.errors.save"));
		} finally {
			setIsSaving(false);
		}
	};

	return (
		<>
			<div className="settings-wrapper settings-wrapper--narrow project-links-settings">
				<form onSubmit={handleSubmit}>
					<div className="project-links-settings__head" aria-hidden="true">
						<span>{t("links.columns.type")}</span>
						<span>{t("links.columns.url")}</span>
					</div>

					{LINK_FIELDS.map(({ name, label }) => {
						const id = `project-link-${name}`;
						const linkType = t(`links.fields.${label}`);
						const isHytaleWiki = name === "hytale_wiki_slug";
						const href = getPreviewUrl(formData[name], isHytaleWiki);
						const OpenLink = href ? "a" : "button";

						return (
							<div className="project-links-settings__row" key={name}>
								<label className="project-links-settings__label" htmlFor={id}>{linkType}</label>
								<div className="project-links-settings__controls">
									<div className="field field--default">
										<div className="field__wrapper">
											{isHytaleWiki && <span className="project-links-settings__prefix">/mod/</span>}
											<input
												id={id}
												name={name}
												type={isHytaleWiki ? "text" : "url"}
												value={formData[name]}
												onChange={(event) => setFormData({ ...formData, [name]: event.target.value })}
												placeholder={isHytaleWiki ? "voile" : t(`links.placeholders.${label}`)}
												className="text-input"
												autoCapitalize="none"
												spellCheck={false}
											/>
										</div>
									</div>

									<OpenLink className="project-links-settings__open button button--size-m button--type-minimal button--rounded button--icon-only button--active-transform" aria-label={t("links.actions.open", { type: linkType })} {...(href ? { href, target: "_blank", rel: "noopener noreferrer" } : { type: "button", disabled: true })}>
										<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-external-link" aria-hidden="true">
											<path d="M15 3h6v6" />
											<path d="M10 14 21 3" />
											<path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" />
										</svg>
									</OpenLink>
								</div>
							</div>
						);
					})}
				</form>
			</div>

			<UnsavedChangesBar
				isDirty={isDirty}
				isSaving={isSaving}
				onSave={handleSubmit}
				onReset={() => setFormData({ ...savedFormData })}
				saveLabel={t("links.actions.save")}
				resetLabel={t("unsavedBar.reset")}
				message={t("unsavedBar.message")}
			/>
		</>
	);
}