"use client";

import Image from "next/image";
import { useState } from "react";
import { useTranslations } from "next-intl";
import { toast } from "react-toastify";
import { useAuth } from "@/components/providers/AuthProvider";
import AppModal from "@/components/ui/AppModal";
import RollingButtonLabel from "@/components/ui/RollingButtonLabel";
import DraftPanelWindow from "@/modal/DraftPanelWindow";
import { apiClient } from "@/utils/api/client";
import { getActiveSupportProvider, getSupportProfileUrl, supportProviders } from "@/utils/authorSupport";

export default function AuthorSupportSettings({ user, disabled }) {
	const t = useTranslations("AuthorSupport");
	const tCommon = useTranslations("Common");
	const { setUser } = useAuth();
	const [editor, setEditor] = useState(null);
	const [isSaving, setIsSaving] = useState(false);
	const activeProvider = getActiveSupportProvider(user.social_links);
	const provider = editor?.provider;
	const isLinked = provider?.id === activeProvider?.id && Boolean(activeProvider);
	const showFeedback = Boolean(editor?.value.trim());
	const previewUrl = provider ? getSupportProfileUrl(provider, editor.previewValue) : null;
	const profileUrl = showFeedback ? previewUrl : null;
	const invalid = showFeedback && !profileUrl;
	const currentProfileUrl = isLinked ? getSupportProfileUrl(provider, user.social_links[provider.id]) : null;

	const openEditor = (option) => {
		const value = option.id === activeProvider?.id ? user.social_links[option.id] : "";
		setEditor({ provider: option, value, previewValue: value, open: true });
	};

	const changeValue = (event) => {
		const value = event.target.value;
		setEditor((current) => ({ ...current, value, previewValue: value.trim() || current.previewValue }));
	};

	const closeEditor = () => {
		setEditor((current) => current && { ...current, open: false });
	};

	const save = async (value) => {
		if(isSaving) return;

		setIsSaving(true);
		try {
			const { data } = await apiClient.put("/users/me", { [provider.id]: value });
			const links = data?.social_links;
			const savedProvider = getActiveSupportProvider(links);
			const savedUrl = savedProvider?.id === provider.id ? getSupportProfileUrl(provider, links[provider.id]) : null;
			if(!links || (value ? savedUrl !== profileUrl : Boolean(links[provider.id]))) {
				toast.error(t("saveError"));
				return;
			}

			setUser((current) => current?.id === user.id ? { ...current, social_links: links } : current);
			toast.success(t(value ? "saved" : "removed"));
			closeEditor();
		} catch(error) {
			const code = error.response?.data?.code;
			toast.error(code === "invalid_buy_me_a_coffee" || code === "invalid_ko_fi" ? t("invalidProfile") : t("saveError"));
		} finally {
			setIsSaving(false);
		}
	};

	return (
		<>
			<h2 className="blog-settings__field-title">{t("profileTitle")}</h2>
			<p className="blog-settings__input blog-settings__field-description">{t("profileHint")}</p>

			<div className="blog-settings__support-providers">
				{supportProviders.map((option) => {
					const active = option.id === activeProvider?.id;
					return (
						<button key={option.id} className={`button button--size-m ${active ? "button--type-positive" : "button--type-minimal"} button--with-icon button--active-transform`} type="button" aria-haspopup="dialog" aria-label={active ? t("activeProvider", { provider: option.name }) : undefined} disabled={disabled || isSaving} onClick={() => openEditor(option)}>
							<Image src={option.icon} width={option.iconWidth} height={option.iconHeight} alt="" />
							
							{option.name}
						</button>
					);
				})}
			</div>

			<AppModal isOpen={Boolean(editor?.open)} onRequestClose={isSaving ? undefined : closeEditor} closeTimeoutMS={150} className="modal active" overlayClassName="modal-overlay" contentLabel={provider?.name}>
				{provider && (
					<DraftPanelWindow className="version-upload-modal blog-settings__support-modal" motionKey={provider.id}>
						<header className="modal-window__header">
							<h2 className="modal-window__title">{provider.name}</h2>
							
							<button className="icon-button modal-window__close" type="button" aria-label={tCommon("close")} disabled={isSaving} onClick={closeEditor}>
								<svg className="icon" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true">
									<path d="m18 6-12 12M6 6l12 12" />
								</svg>
							</button>
						</header>

						<div className="modal-window__content">
							<form onSubmit={(event) => {
								event.preventDefault();
								if(profileUrl && profileUrl !== currentProfileUrl) save(editor.value.trim());
							}}>
								{activeProvider && !isLinked && (
									<p id="support-provider-replace" className="blog-settings__field-description">{t("replaceProvider", { provider: activeProvider.name })}</p>
								)}

								<label className="blog-settings__field-title" htmlFor="support-provider-profile">{t("profileLabel")}</label>
								<div className="field field--default">
									<div className="field__wrapper">
										<input id="support-provider-profile" className="text-input" type="text" value={editor.value} onChange={changeValue} placeholder={`${provider.origin}/username`} maxLength={128} autoCapitalize="none" autoCorrect="off" spellCheck={false} aria-invalid={invalid} aria-describedby={invalid ? "support-provider-error" : activeProvider && !isLinked ? "support-provider-replace" : undefined} disabled={isSaving} />
									</div>

									<div className="blog-settings__support-feedback" data-visible={showFeedback} aria-hidden={!showFeedback} inert={!showFeedback}>
										<div className="blog-settings__support-feedback-inner">
											{previewUrl ? (
												<a className="blog-settings__support-link" href={previewUrl} target="_blank" rel="noopener noreferrer">
													<Image src={provider.icon} width={provider.iconWidth} height={provider.iconHeight} alt="" />
													{previewUrl}
												</a>
											) : editor.previewValue && (
												<p id="support-provider-error" className="field-error" role="alert">{t("invalidProfile")}</p>
											)}
										</div>
									</div>
								</div>

								<div className="version-upload-actions">
									{isLinked && (
										<button type="button" className="button button--size-m button--type-negative button--active-transform" onClick={() => save("")} disabled={isSaving}>
											{t("disconnect")}
										</button>
									)}

									<button type="submit" className="button button--size-m button--type-primary button--active-transform" disabled={isSaving || !profileUrl || profileUrl === currentProfileUrl}>
										<RollingButtonLabel showAlternate={isSaving} alternateLabel={t("saving")}>{t("save")}</RollingButtonLabel>
									</button>
								</div>
							</form>
						</div>
					</DraftPanelWindow>
				)}
			</AppModal>
		</>
	);
}