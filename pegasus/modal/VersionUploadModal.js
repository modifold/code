"use client";

import Modal from "@/components/ui/AppModal";
import { useLayoutEffect, useRef } from "react";
import { useTranslations } from "next-intl";
import DiscardDraftPanel from "./DiscardDraftPanel";
import DraftPanelWindow from "./DraftPanelWindow";
import VersionDependenciesEditor from "./VersionDependenciesEditor";
import GameVersionPopover from "@/components/GameVersionPopover";
import RollingButtonLabel from "@/components/ui/RollingButtonLabel";

export default function VersionUploadModal({ isOpen, onRequestClose, isConfirmingDiscard, onDiscard, onAfterClose, error, uploadLoading, uploadProgress, uploadStep, uploadSteps, uploadFile, isUploadDragActive, uploadFileRef, versionFileAccept, openUploadFilePicker, handleUploadDragOver, handleUploadDragLeave, handleUploadDrop, handleUploadFileChange, formatFileSize, goToUploadCompatibilityStep, goToUploadFilesStep, goToUploadMetadataStepBack, handleSubmit, formData, handleInputChange, releaseChannels, handleSelectReleaseChannel, gameVersionsRef, toggleGameVersionsPopover, isGameVersionsPopoverOpen, gameVersions, handleToggleGameVersion, gameVersionsLabel, dependencyTypes, uploadDependencyDraft, handleUploadDependencyDraftChange, handleAddUploadDependency, handleRemoveUploadDependency, t, tProject }) {
	const tCommon = useTranslations("Common");
	const uploadPhase = uploadLoading ? (uploadProgress === 100 ? "creating" : "uploading") : "idle";
	let uploadLabel = t("versions.modal.actions.create");
	if(uploadPhase === "creating") {
		uploadLabel = t("versions.modal.actions.creating");
	} else if(uploadPhase === "uploading") {
		uploadLabel = t("versions.modal.actions.uploadingProgress", { progress: (uploadProgress ?? 0) / 100 });
	}
	const title = isConfirmingDiscard ? tCommon("discardDraft.title") : t("versions.title");
	const closeRef = useRef(null);
	const stepsRef = useRef(null);
	const previousFocus = useRef(null);
	const previousStep = useRef(uploadStep);

	useLayoutEffect(() => {
		if(isOpen && !isConfirmingDiscard && previousFocus.current) {
			(previousFocus.current.isConnected ? previousFocus.current : closeRef.current)?.focus();
			previousFocus.current = null;
		}
	}, [isOpen, isConfirmingDiscard]);

	useLayoutEffect(() => {
		if(isOpen && previousStep.current !== uploadStep) {
			stepsRef.current?.querySelector('[aria-current="step"]')?.focus();
		}
		previousStep.current = uploadStep;
	}, [isOpen, uploadStep]);

	const requestClose = () => {
		if(!isConfirmingDiscard && !uploadLoading) {
			previousFocus.current = document.activeElement;
		}
		onRequestClose();
	};

	const handleEscape = (event) => {
		if(event.key !== "Escape") {
			return;
		}

		if(isGameVersionsPopoverOpen) {
			event.stopPropagation();
			toggleGameVersionsPopover();
			gameVersionsRef.current?.querySelector("button")?.focus();
		}
	};

    const isFilesStep = uploadStep === uploadSteps.FILES;
    const isMetadataStep = uploadStep === uploadSteps.METADATA;
    const isCompatibilityStep = uploadStep === uploadSteps.COMPATIBILITY;

    const dropzoneClassName = `version-upload-dropzone ${isUploadDragActive || uploadFile ? "version-upload-dropzone--active" : ""} ${uploadFile ? "version-upload-dropzone--selected" : ""}`.trim();

    return (
        <Modal aria={{ modal: true }} contentLabel={title} closeTimeoutMS={150} isOpen={isOpen} onRequestClose={requestClose} onAfterClose={() => { previousFocus.current = null; onAfterClose(); }} className="modal active version-game-versions-modal" overlayClassName="modal-overlay">
            <DraftPanelWindow className="version-upload-modal" motionKey={isConfirmingDiscard ? 3 : isCompatibilityStep ? 2 : isMetadataStep ? 1 : 0} onKeyDownCapture={handleEscape}>
                <div className="modal-window__header">
                    {isConfirmingDiscard ? <h2 className="modal-window__title">{title}</h2> : (
                        <div ref={stepsRef} className="version-upload-steps" role="group" aria-label={title}>
                            <button type="button" className={`version-upload-steps__item version-upload-steps__item--button ${isFilesStep ? "is-active" : "is-complete"}`} onClick={goToUploadFilesStep} disabled={uploadLoading} aria-current={isFilesStep ? "step" : undefined}>
                                {t("versions.modal.steps.files")}
                            </button>

                            <svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" fill="none" stroke="currentColor" strokeLinecap="round" strokeLinejoin="round" strokeWidth="2" viewBox="0 0 24 24" className="version-upload-steps__separator" aria-hidden="true">
                                <path d="m9 18 6-6-6-6"></path>
                            </svg>

                            <button type="button" className={`version-upload-steps__item version-upload-steps__item--button ${isMetadataStep ? "is-active" : isCompatibilityStep ? "is-complete" : ""}`} onClick={goToUploadMetadataStepBack} disabled={uploadLoading || !uploadFile} aria-current={isMetadataStep ? "step" : undefined}>
                                {t("versions.modal.steps.metadata")}
                            </button>

                            <svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" fill="none" stroke="currentColor" strokeLinecap="round" strokeLinejoin="round" strokeWidth="2" viewBox="0 0 24 24" className="version-upload-steps__separator" aria-hidden="true">
                                <path d="m9 18 6-6-6-6"></path>
                            </svg>

                            <button type="button" className={`version-upload-steps__item version-upload-steps__item--button ${isCompatibilityStep ? "is-active" : ""}`} onClick={goToUploadCompatibilityStep} disabled={uploadLoading || !uploadFile} aria-current={isCompatibilityStep ? "step" : undefined}>
                                {t("versions.modal.steps.compatibility")}
                            </button>
                        </div>
					)}

                    <button ref={closeRef} className="icon-button modal-window__close" type="button" onClick={requestClose} disabled={uploadLoading} aria-label={tCommon("close")}>
                        <svg className="icon icon--cross" height="24" width="24">
                            <path fillRule="evenodd" clipRule="evenodd" d="M5.293 5.293a1 1 0 0 1 1.414 0L12 10.586l5.293-5.293a1 1 0 0 1 1.414 1.414L13.414 12l5.293 5.293a1 1 0 0 1-1.414 1.414L12 13.414l-5.293 5.293a1 1 0 0 1-1.414-1.414L10.586 12 5.293 6.707a1 1 0 0 1 0-1.414Z" />
                        </svg>
                    </button>
                </div>

				{isConfirmingDiscard ? <DiscardDraftPanel onContinue={onRequestClose} onDiscard={onDiscard} /> : (
                    <>
                        <div className="version-upload-progress" aria-hidden="true">
                            <div className={`version-upload-progress__bar ${isMetadataStep ? "is-metadata" : ""} ${isCompatibilityStep ? "is-compatibility" : ""}`}></div>
                        </div>

                        <div className="modal-window__content">
                            <form onSubmit={handleSubmit} aria-busy={uploadLoading}>
                                <input
                                    ref={uploadFileRef}
                                    type="file"
                                    name="file"
                                    accept={versionFileAccept}
                                    hidden
                                    onChange={handleUploadFileChange}
                                    disabled={uploadLoading}
                                />

                                {error && <p className="field-error" role="alert">{error}</p>}

                                <div key={uploadStep}>
                                    {isFilesStep ? (
                                        <>
                                            <button type="button" className={dropzoneClassName} disabled={uploadLoading} onClick={openUploadFilePicker} onDragOver={handleUploadDragOver} onDragLeave={handleUploadDragLeave} onDrop={handleUploadDrop} aria-label={tProject("file")}>
                                                <span className="version-upload-dropzone__icon" aria-hidden="true">
                                                    <svg xmlns="http://www.w3.org/2000/svg" width="32" height="32" fill="none" stroke="currentColor" strokeLinecap="round" strokeLinejoin="round" strokeWidth="2" viewBox="0 0 24 24" aria-hidden="true">
                                                        <path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2ZM12 10v6"></path>
                                                        <path d="m9 13 3-3 3 3"></path>
                                                    </svg>
                                                </span>

                                                <span className="version-upload-dropzone__text">
                                                    {uploadFile ? (
                                                        <>
                                                            <strong>{uploadFile.name}</strong>
                                                            <span>{formatFileSize(uploadFile.size)}</span>
                                                        </>
                                                    ) : (
                                                        <>
                                                            <strong>{t("versions.modal.dropzone.uploadTitle")}</strong>
                                                            <span>{t("versions.modal.dropzone.uploadHint")}</span>
                                                        </>
                                                    )}
                                                </span>
                                            </button>

                                            {uploadFile && (
                                                <div className="version-upload-actions">
                                                    <button type="button" className="button button--size-m button--type-primary" onClick={goToUploadMetadataStepBack} disabled={uploadLoading}>
                                                        {t("versions.modal.actions.continue")}
                                                    </button>
                                                </div>
                                            )}
                                        </>
                                    ) : isMetadataStep ? (
                                        <>
                                            <p className="blog-settings__field-title" style={{ marginTop: "0" }}>{t("versions.fields.versionNumber")}</p>
                                            <div className="field field--default">
                                                <label className="field__wrapper">
                                                    <input
                                                        type="text"
                                                        name="version_number"
                                                        aria-label={t("versions.fields.versionNumber")}
                                                        value={formData.version_number}
                                                        onChange={handleInputChange}
                                                        placeholder={t("versions.placeholders.versionNumber")}
                                                        className="text-input"
                                                        required
                                                        disabled={uploadLoading}
                                                    />
                                                </label>
                                            </div>

                                            <p className="blog-settings__field-title">{t("versions.fields.changelog")}</p>
                                            <div className="field field--default textarea">
                                                <label className="field__wrapper">
                                                    <textarea
                                                        name="changelog"
                                                        aria-label={t("versions.fields.changelog")}
                                                        value={formData.changelog}
                                                        onChange={handleInputChange}
                                                        placeholder={t("versions.placeholders.changelog")}
                                                        className="autosize textarea__input"
                                                        style={{ height: "200px" }}
                                                        disabled={uploadLoading}
                                                    />
                                                </label>
                                            </div>

                                            <p className="blog-settings__field-title">{t("versions.fields.releaseChannel")}</p>
                                            <div className="version-release-channel-picker" role="group" aria-label={t("versions.fields.releaseChannel")}>
                                                {releaseChannels.map((channel) => {
                                                    const isActive = formData.release_channel === channel;

                                                    return (
                                                        <button key={channel} type="button" className={`version-release-channel-picker__option ${isActive ? "is-active" : ""}`} onClick={() => handleSelectReleaseChannel(channel)} disabled={uploadLoading} aria-pressed={isActive}>
                                                            <svg className="version-release-channel-picker__check" xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                                                                <path d="M20 6 9 17l-5-5" />
                                                            </svg>

                                                            {t(`versions.releaseChannels.${channel}`)}
                                                        </button>
                                                    );
                                                })}
                                            </div>

                                            <div className="version-upload-actions">
                                                <button type="button" className="button button--size-m button--type-minimal button--with-icon" onClick={goToUploadFilesStep} disabled={uploadLoading}>
                                                    <svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" fill="none" stroke="currentColor" strokeLinecap="round" strokeLinejoin="round" strokeWidth="2" viewBox="0 0 24 24" aria-hidden="true">
                                                        <path d="m12 19-7-7 7-7M19 12H5"></path>
                                                    </svg>

                                                    {t("versions.modal.actions.back")}
                                                </button>

                                                <button type="button" className="button button--size-m button--type-primary" onClick={goToUploadCompatibilityStep} disabled={uploadLoading || !uploadFile}>
                                                    {t("versions.modal.actions.continue")}
                                                </button>
                                            </div>
                                        </>
                                    ) : isCompatibilityStep ? (
                                        <>
                                            <p className="blog-settings__field-title" style={{ marginTop: "0" }}>{t("versions.fields.gameVersions")}</p>
                                            <div className="field field--default" ref={gameVersionsRef}>
                                                <button type="button" className="field__wrapper version-upload-select" disabled={uploadLoading} onClick={toggleGameVersionsPopover} aria-expanded={isGameVersionsPopoverOpen} aria-label={`${t("versions.fields.gameVersions")}: ${gameVersionsLabel}`}>
                                                    <span className="select__selected"><RollingButtonLabel>{gameVersionsLabel}</RollingButtonLabel></span>
                                                </button>

                                                {isGameVersionsPopoverOpen && !uploadLoading && (
                                                    <GameVersionPopover
                                                        floating
                                                        anchorRef={gameVersionsRef}
                                                        gameVersions={gameVersions}
                                                        selectedVersions={formData.game_versions}
                                                        onToggleVersion={handleToggleGameVersion}
                                                        releaseLabel={t("versions.gameVersionGroups.releases")}
                                                        preReleaseLabel={t("versions.gameVersionGroups.preReleases")}
                                                    />
                                                )}
                                            </div>

                                            <div style={{ marginTop: "0" }}>
                                                <VersionDependenciesEditor
                                                    dependencies={formData.dependencies}
                                                    dependencyDraft={uploadDependencyDraft}
                                                    dependencyTypes={dependencyTypes}
                                                    onDraftChange={handleUploadDependencyDraftChange}
                                                    onAddDependency={handleAddUploadDependency}
                                                    onRemoveDependency={handleRemoveUploadDependency}
                                                    disabled={uploadLoading}
                                                />
                                            </div>

                                            <div className="version-upload-actions">
                                                <button type="button" className="button button--size-m button--type-minimal button--with-icon" onClick={goToUploadMetadataStepBack} disabled={uploadLoading}>
                                                    <svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" fill="none" stroke="currentColor" strokeLinecap="round" strokeLinejoin="round" strokeWidth="2" viewBox="0 0 24 24" aria-hidden="true">
                                                        <path d="m12 19-7-7 7-7M19 12H5"></path>
                                                    </svg>

                                                    {t("versions.modal.actions.back")}
                                                </button>

                                                <button type="submit" className="button button--size-m button--type-primary" disabled={uploadLoading || !uploadFile}>
													{uploadLoading && <span className="version-upload-spinner" aria-hidden="true" />}
													<RollingButtonLabel transitionKey={uploadPhase} alternateLabel={t("versions.modal.actions.uploadingProgress", { progress: 1 })}>
														{uploadLabel}
													</RollingButtonLabel>
                                                </button>
                                            </div>
                                        </>
                                    ) : null}
                                </div>
                            </form>
                        </div>
                    </>
				)}
            </DraftPanelWindow>
        </Modal>
    );
}