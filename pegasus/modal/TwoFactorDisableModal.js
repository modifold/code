"use client";
import { apiFetch } from "@/utils/api/client";

import { useState } from "react";
import Modal from "@/components/ui/AppModal";
import { toast } from "react-toastify";
import { useTranslations } from "next-intl";
import RollingButtonLabel from "@/components/ui/RollingButtonLabel";
import OneTimeCodeField from "@/components/auth/OneTimeCodeField";
import { isValidOneTimeCode } from "@/utils/auth/oneTimeCode";

export default function TwoFactorDisableModal({ isOpen, authToken, onRequestClose, onDisabled }) {
    const t = useTranslations("SettingsBlogPage");
    const [code, setCode] = useState("");
    const [isLoading, setIsLoading] = useState(false);

    const handleDisable = async (event) => {
		event.preventDefault();
		if(isLoading || !isValidOneTimeCode(code)) return;

        try {
            setIsLoading(true);
            const res = await apiFetch(`/auth/2fa/disable`, {
                method: "POST",
                headers: {
                    "Content-Type": "application/json",
                },
                body: JSON.stringify({ code }),
            });

            const data = await res.json().catch(() => ({}));
            if(!res.ok) {
                throw new Error(data?.message || t("twoFactor.errors.invalidCode"));
            }

            toast.success(t("twoFactor.disabled"));
            onDisabled?.();
            onRequestClose();
        } catch (error) {
            toast.error(error?.message || t("twoFactor.errors.invalidCode"));
        } finally {
            setIsLoading(false);
        }
    };

    return (
        <Modal closeTimeoutMS={150} isOpen={isOpen} onRequestClose={onRequestClose} onAfterClose={() => setCode("")} className="modal active" overlayClassName="modal-overlay">
            <div className="modal-window">
                <div className="modal-window__header">
                    <h2 className="modal-window__title">{t("twoFactor.disableTitle")}</h2>
                    
                    <button className="icon-button modal-window__close" type="button" onClick={onRequestClose} aria-label={t("twoFactor.close")}>
                        <svg className="icon icon--cross" height="24" width="24">
                            <path fillRule="evenodd" clipRule="evenodd" d="M5.293 5.293a1 1 0 0 1 1.414 0L12 10.586l5.293-5.293a1 1 0 0 1 1.414 1.414L13.414 12l5.293 5.293a1 1 0 0 1-1.414 1.414L12 13.414l-5.293 5.293a1 1 0 0 1-1.414-1.414L10.586 12 5.293 6.707a1 1 0 0 1 0-1.414Z" />
                        </svg>
                    </button>
                </div>

                <form className="modal-window__content" onSubmit={handleDisable}>
                    <p style={{ marginBottom: "12px" }}>{t("twoFactor.disableDescription")}</p>

					<OneTimeCodeField
						label={t("twoFactor.step2Title")}
						placeholder={t("twoFactor.codePlaceholder")}
						value={code}
						onChange={setCode}
						disabled={isLoading}
					/>

                    <div style={{ display: "flex", gap: "8px", justifyContent: "flex-end" }}>
                        <button type="button" className="button button--size-m button--type-minimal" onClick={onRequestClose} disabled={isLoading}>
                            {t("twoFactor.cancel")}
                        </button>

                        <button type="submit" className="button button--size-m button--type-primary" disabled={isLoading || !isValidOneTimeCode(code)}>
                            <RollingButtonLabel showAlternate={isLoading} alternateLabel={t("twoFactor.submitting")}>{t("twoFactor.disable")}</RollingButtonLabel>
                        </button>
                    </div>
                </form>
            </div>
        </Modal>
    );
}