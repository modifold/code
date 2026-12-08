"use client";

import { useEffect, useRef, useState } from "react";
import Modal from "@/components/ui/AppModal";
import { useTranslations } from "next-intl";
import GameVersionPopover from "@/components/GameVersionPopover";
import RollingButtonLabel from "@/components/ui/RollingButtonLabel";

export default function CreateApiTokenModal({ isOpen, onRequestClose, form, onInputChange, onSelectDuration, onSubmit, isCreatingToken }) {
    const t = useTranslations("SettingsAPIPage");
    const [isDurationPopoverOpen, setIsDurationPopoverOpen] = useState(false);
    const durationRef = useRef(null);
    const triggerRef = useRef(null);

    const durations = [
        { value: "1w", label: t("durations.week") },
        { value: "1m", label: t("durations.month") },
        { value: "3m", label: t("durations.quarter") },
        { value: "1y", label: t("durations.year") },
        { value: "forever", label: t("durations.forever") },
    ];

    const currentDurationLabel = durations.find((d) => d.value === form.duration)?.label;

    useEffect(() => {
        const handleClickOutside = (event) => {
            if(durationRef.current && !durationRef.current.contains(event.target) && !event.target.closest(".token-duration-popover .floating-game-version-popover")) {
                setIsDurationPopoverOpen(false);
            }
        };

        document.addEventListener("mousedown", handleClickOutside);
        return () => document.removeEventListener("mousedown", handleClickOutside);
    }, []);

    const handleClose = () => {
        setIsDurationPopoverOpen(false);
        onRequestClose();
    };

    const handleDurationSelect = (value) => {
        setIsDurationPopoverOpen(false);
        onSelectDuration(value);
        triggerRef.current?.focus();
    };

    const handleKeyDown = (event) => {
        if(event.key === "Escape" && isDurationPopoverOpen) {
            event.stopPropagation();
            setIsDurationPopoverOpen(false);
            triggerRef.current?.focus();
        }
    };

    return (
        <Modal aria={{ modal: true }} contentLabel={t("createToken")} closeTimeoutMS={150} isOpen={isOpen} onRequestClose={handleClose} className="modal active version-game-versions-modal token-duration-popover" overlayClassName="modal-overlay">
            <div className="modal-window version-upload-modal" onKeyDownCapture={handleKeyDown}>
                <div className="modal-window__header">
                    <span style={{ fontSize: "18px", fontWeight: "500" }}>{t("createToken")}</span>
                    
                    <button className="icon-button modal-window__close" type="button" onClick={handleClose} aria-label={t("close")}>
                        <svg className="icon icon--cross" height="24" width="24">
                            <path fillRule="evenodd" clipRule="evenodd" d="M5.293 5.293a1 1 0 0 1 1.414 0L12 10.586l5.293-5.293a1 1 0 0 1 1.414 1.414L13.414 12l5.293 5.293a1 1 0 0 1-1.414 1.414L12 13.414l-5.293 5.293a1 1 0 0 1-1.414-1.414L10.586 12 5.293 6.707a1 1 0 0 1 0-1.414Z" />
                        </svg>
                    </button>
                </div>

                <div className="modal-window__content">
                    <form onSubmit={onSubmit}>
                        <label className="blog-settings__field-title" htmlFor="api-token-name">{t("tokenName")}</label>
                        <div className="field field--default">
                            <label style={{ marginBottom: "10px" }} className="field__wrapper">
                                <input id="api-token-name" type="text" name="name" value={form.name} onChange={onInputChange} placeholder={t("placeholders.tokenName")} className="text-input" maxLength={60} required disabled={isCreatingToken} />
                            </label>
                        </div>

                        <p className="blog-settings__field-title" id="token-duration-label">{t("expiration")}</p>
                        <div className="field field--default" ref={durationRef}>
                            <button ref={triggerRef} type="button" className="field__wrapper token-duration-trigger" aria-labelledby="token-duration-label token-duration-value" aria-expanded={isDurationPopoverOpen} aria-haspopup="true" disabled={isCreatingToken} onClick={() => setIsDurationPopoverOpen((open) => !open)}>
                                <span className="field__wrapper-body">
                                    <span className="select">
                                        <span className="select__selected" id="token-duration-value"><RollingButtonLabel>{currentDurationLabel}</RollingButtonLabel></span>
                                    </span>
                                </span>
                            </button>

                            {isDurationPopoverOpen && (
                                <GameVersionPopover floating anchorRef={durationRef} gameVersions={durations.map(({ value, label }) => ({ version: value, label }))} selectedVersions={[form.duration]} onToggleVersion={handleDurationSelect} />
                            )}
                        </div>

                        <div style={{ display: "flex", justifyContent: "flex-end", gap: "10px", marginTop: "16px" }}>
                            <button type="button" className="button button--size-m button--type-minimal" onClick={handleClose} disabled={isCreatingToken}>
                                {t("cancel")}
                            </button>

                            <button type="submit" className="button button--size-m button--type-primary" disabled={isCreatingToken}>
                                <RollingButtonLabel showAlternate={isCreatingToken} alternateLabel={t("creating")}>{t("createToken")}</RollingButtonLabel>
                            </button>
                        </div>
                    </form>
                </div>
            </div>
        </Modal>
    );
}