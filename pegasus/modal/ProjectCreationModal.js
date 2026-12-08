"use client";
import { apiClient } from "@/utils/api/client";

import { useId, useLayoutEffect, useRef, useState } from "react";
import Modal from "@/components/ui/AppModal";
import { toast } from "react-toastify";
import { useAuth } from "../components/providers/AuthProvider";
import { useRouter } from "next/navigation";
import { useTranslations } from "next-intl";
import { getProjectPathByType } from "@/utils/projectRoutes";
import CurseForgeImportModal from "./CurseForgeImportModal";
import { containsEmoji } from "@/utils/slug";

import DiscardDraftPanel from "./DiscardDraftPanel";
import DraftPanelWindow from "./DraftPanelWindow";
import RollingButtonLabel from "@/components/ui/RollingButtonLabel";

const emptyDraft = { title: "", summary: "", visibility: "public", project_type: "mod" };

export default function ProjectCreationModal({ isOpen, authToken, onRequestClose }) {
    const t = useTranslations("ProjectCreationModal");
	const tCommon = useTranslations("Common");
    const { isLoggedIn } = useAuth();
    const router = useRouter();
	const id = useId();
	const closeRef = useRef(null);
	const importTriggerRef = useRef(null);
	const previousImportOpen = useRef(false);
	const [formData, setFormData] = useState(emptyDraft);
	const [error, setError] = useState("");
	const [isConfirmingDiscard, setConfirmingDiscard] = useState(false);
	const hasDraft = Boolean(formData.title || formData.summary || formData.project_type !== emptyDraft.project_type);
	const title = isConfirmingDiscard ? tCommon("discardDraft.title") : t("title");
    const [loading, setLoading] = useState(false);
	const [isImportOpen, setIsImportOpen] = useState(false);
    const isFormValid = formData.title.trim().length > 0 && formData.summary.trim().length >= 30;

	useLayoutEffect(() => {
		if(isOpen && previousImportOpen.current && !isImportOpen) {
			const target = isConfirmingDiscard ? closeRef.current : importTriggerRef.current;
			target?.focus({ preventScroll: true });
		}
		previousImportOpen.current = isImportOpen;
	}, [isOpen, isImportOpen, isConfirmingDiscard]);

    if(!isLoggedIn && isOpen) {
        router.push("/");
        return null;
    }

	const resetDraft = () => {
		if(isOpen) {
			return;
		}
		setFormData(emptyDraft);
		setError("");
		setConfirmingDiscard(false);
		setIsImportOpen(false);
	};

	const continueEditing = () => {
		setConfirmingDiscard(false);
		closeRef.current?.focus();
	};

	const requestClose = () => {
		if(loading) {
			return;
		}
		if(isConfirmingDiscard) {
			continueEditing();
		} else if(hasDraft) {
			setConfirmingDiscard(true);
		} else {
			onRequestClose();
		}
	};

	const closeImport = () => {
		if(hasDraft) setIsImportOpen(false);
		requestClose();
	};

    const handleSubmit = async (e) => {
        e.preventDefault();
		if(loading || !isFormValid || containsEmoji(formData.title)) {
			return;
		}
		setError("");
        setLoading(true);

        const data = new FormData();
        data.append("title", formData.title);
        data.append("summary", formData.summary);
        data.append("visibility", formData.visibility);
        data.append("project_type", formData.project_type);

        try {
            const res = await apiClient.post(`/projects`, data, {
                headers: {
                    "Content-Type": "multipart/form-data",
                },
            });

            toast.success(t("success"));
            onRequestClose();
            router.push(`${getProjectPathByType({ slug: res.data.slug, projectType: res.data.project_type })}/settings`);
        } catch (err) {
            setError(err.response?.data?.message || t("errors.generic"));
        } finally {
            setLoading(false);
        }
    };

	const renderModal = ({ content: importContent, title: importTitle, step: importStep }) => (
        <Modal
            contentLabel={isImportOpen ? importTitle : title}
            closeTimeoutMS={150}
            isOpen={isOpen}
            onRequestClose={isImportOpen ? closeImport : requestClose}
            onAfterClose={resetDraft}
            className={isImportOpen ? "modal active curseforge-import-modal" : "modal active"}
            overlayClassName={isImportOpen ? "modal-overlay modal-overlay--version-details-wide" : "modal-overlay"}
        >
            <DraftPanelWindow motionKey={isImportOpen ? importStep + 2 : Number(isConfirmingDiscard)}>
                {isImportOpen ? importContent : (
                <>
                    <div className="modal-window__header">
                        <h2 className="modal-window__title">{title}</h2>
                        
                        <button className="icon-button modal-window__close" ref={closeRef} type="button" onClick={requestClose} aria-label={t("close")} disabled={loading}>
                            <svg className="icon icon--cross" height="24" width="24">
                                <path fillRule="evenodd" clipRule="evenodd" d="M5.293 5.293a1 1 0 0 1 1.414 0L12 10.586l5.293-5.293a1 1 0 0 1 1.414 1.414L13.414 12l5.293 5.293a1 1 0 0 1-1.414 1.414L12 13.414l-5.293 5.293a1 1 0 0 1-1.414-1.414L10.586 12 5.293 6.707a1 1 0 0 1 0-1.414Z"></path>
                            </svg>
                        </button>
                    </div>

					{isConfirmingDiscard ? (
						<DiscardDraftPanel onContinue={continueEditing} onDiscard={onRequestClose} />
					) : (
                    <div className="modal-window__content">
                        <form onSubmit={handleSubmit} aria-busy={loading}>
                            <label className="blog-settings__field-title" htmlFor={`${id}-name`}>{t("name")}</label>
                            <div className="field field--default">
                                <label className="field__wrapper">
									<input id={`${id}-name`} type="text" name="title" placeholder={t("placeholders.name")} value={formData.title} onChange={(e) => setFormData({ ...formData, title: e.target.value })} required className="text-input" maxLength="70" disabled={loading} aria-invalid={containsEmoji(formData.title)} aria-describedby={containsEmoji(formData.title) ? `${id}-name-error` : undefined} />
                                </label>
                            </div>

							{containsEmoji(formData.title) && <p id={`${id}-name-error`} className="field-error" role="alert">{tCommon("nameEmoji")}</p>}

                            <label className="blog-settings__field-title" htmlFor={`${id}-summary`} style={{ marginBottom: "4px" }}>{t("summary")}</label>

                            <p id={`${id}-summary-hint`} style={{ marginBottom: "8px", color: "var(--theme-color-text-secondary)" }}>{t("summaryHint")}</p>
                            
                            <div className="field field--default textarea">
                                <label className="field__wrapper">
                                    <textarea id={`${id}-summary`} aria-describedby={`${id}-summary-hint`} name="summary" value={formData.summary} onChange={(e) => setFormData({ ...formData, summary: e.target.value })} placeholder={t("placeholders.summary")} className="autosize textarea__input" style={{ height: "128px" }} required minLength={30} maxLength={256} disabled={loading} />
                                </label>
                            </div>

                            <p className="blog-settings__field-title">{t("projectType")}</p>
                            <div style={{ display: "flex", flexWrap: "wrap", gap: "10px" }}>
                                <button type="button" className={`button tag-selector__button button--size-m ${formData.project_type === "mod" ? "button--type-primary" : "button--type-minimal"}`} aria-pressed={formData.project_type === "mod"} onClick={() => setFormData({ ...formData, project_type: "mod" })} disabled={loading}>
                                    <div className="tag-selector__icon">
                                        <svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-box-icon lucide-box">
                                            <path d="M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z"/>
                                            <path d="m3.3 7 8.7 5 8.7-5"/>
                                            <path d="M12 22V12"/>
                                        </svg>
                                    </div>

                                    {t("projectTypes.mod")}
                                </button>

                                <button type="button" className={`button tag-selector__button button--size-m ${formData.project_type === "prefab" ? "button--type-primary" : "button--type-minimal"}`} aria-pressed={formData.project_type === "prefab"} onClick={() => setFormData({ ...formData, project_type: "prefab" })} disabled={loading}>
                                    <div className="tag-selector__icon">
                                        <svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-layers-icon lucide-layers">
                                            <path d="M12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83z"/>
                                            <path d="M2 12a1 1 0 0 0 .58.91l8.6 3.91a2 2 0 0 0 1.65 0l8.58-3.9A1 1 0 0 0 22 12"/>
                                            <path d="M2 17a1 1 0 0 0 .58.91l8.6 3.91a2 2 0 0 0 1.65 0l8.58-3.9A1 1 0 0 0 22 17"/>
                                        </svg>
                                    </div>

                                    {t("projectTypes.prefab")}
                                </button>

                                <button type="button" className={`button tag-selector__button button--size-m ${formData.project_type === "world" ? "button--type-primary" : "button--type-minimal"}`} aria-pressed={formData.project_type === "world"} onClick={() => setFormData({ ...formData, project_type: "world" })} disabled={loading}>
                                    <div className="tag-selector__icon">
                                        <svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-map-icon lucide-map">
                                            <path d="M14.106 5.553a2 2 0 0 0 1.788 0l3.659-1.83A1 1 0 0 1 21 4.619v12.764a1 1 0 0 1-.553.894l-4.553 2.277a2 2 0 0 1-1.788 0l-4.212-2.106a2 2 0 0 0-1.788 0l-3.659 1.83A1 1 0 0 1 3 19.381V6.618a1 1 0 0 1 .553-.894l4.553-2.277a2 2 0 0 1 1.788 0z"/>
                                            <path d="M15 5.764v15"/>
                                            <path d="M9 3.236v15"/>
                                        </svg>
                                    </div>

                                    {t("projectTypes.world")}
                                </button>
                            </div>

							{error && <p className="field-error" role="alert">{error}</p>}
                            <div className="draft-discard-panel__actions project-create-actions">
                                <button type="button" className="button button--size-m button--type-minimal" onClick={requestClose} disabled={loading}>
                                    {t("cancel")}
                                </button>
                                
                                <button type="submit" className="button button--size-m button--type-primary" disabled={loading || !isFormValid}>
                                    <RollingButtonLabel showAlternate={loading} alternateLabel={t("creating")}>{t("createProject")}</RollingButtonLabel>
                                </button>
                            </div>

                            <button className="project-creation__import" ref={importTriggerRef} type="button" onClick={() => setIsImportOpen(true)} disabled={loading}>
								<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
									<path d="M12 3v12" />
									<path d="m8 11 4 4 4-4" />
									<path d="M8 5H4a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V7a2 2 0 0 0-2-2h-4" />
								</svg>
                                {t("importFromCurseForge")}
                            </button>
                        </form>
                    </div>
					)}
                </>
                )}
            </DraftPanelWindow>
        </Modal>
	);

    return (
		<CurseForgeImportModal
			isOpen={isOpen && isImportOpen}
			authToken={authToken}
			onBack={() => setIsImportOpen(false)}
			onRequestClose={closeImport}
		>
			{renderModal}
		</CurseForgeImportModal>
    );
}