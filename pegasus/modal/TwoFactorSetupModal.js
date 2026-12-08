"use client";
import { apiFetch } from "@/utils/api/client";

import { useEffect, useEffectEvent, useLayoutEffect, useRef, useState } from "react";
import Modal from "@/components/ui/AppModal";
import { toast } from "react-toastify";
import { useTranslations } from "next-intl";
import RollingButtonLabel from "@/components/ui/RollingButtonLabel";
import DraftPanelWindow from "./DraftPanelWindow";

export default function TwoFactorSetupModal({ isOpen, authToken, onRequestClose, onEnabled }) {
    const t = useTranslations("SettingsBlogPage");
    const [step, setStep] = useState(1);
    const [secret, setSecret] = useState("");
    const [qrDataUrl, setQrDataUrl] = useState("");
    const [code, setCode] = useState("");
    const [isLoading, setIsLoading] = useState(false);
	const continueRef = useRef(null);
	const codeRef = useRef(null);
	const previousStep = useRef(step);
	const reportSetupError = useEffectEvent((error) => {
		toast.error(error?.message || t("twoFactor.errors.setup"));
		onRequestClose();
	});

	useLayoutEffect(() => {
		if(isOpen && previousStep.current !== step) {
			const target = step === 1 ? continueRef.current : codeRef.current;
			target?.focus({ preventScroll: true });
		}
		previousStep.current = step;
	}, [isOpen, step]);

    useEffect(() => {
        if(!isOpen) {
            return;
        }

        setStep(1);
        setSecret("");
        setQrDataUrl("");
        setCode("");

		const controller = new AbortController();

        const fetchSetup = async () => {
            try {
                setIsLoading(true);
                const res = await apiFetch(`/auth/2fa/setup`, {
                    method: "POST",
					signal: controller.signal,
                    headers: {
                        "Content-Type": "application/json",
                    },
                });

                const data = await res.json().catch(() => ({}));
                if(!res.ok) {
                    throw new Error(data?.message);
                }

                if(controller.signal.aborted) return;
                setSecret(data.secret || "");
                if(data.otpauth) {
                    const { default: QRCode } = await import("qrcode");
                    const qr = await QRCode.toDataURL(data.otpauth, { width: 220, margin: 1 });
                    if(!controller.signal.aborted) setQrDataUrl(qr);
                }
            } catch (error) {
                if(!controller.signal.aborted) reportSetupError(error);
            } finally {
                if(!controller.signal.aborted) setIsLoading(false);
            }
        };

        fetchSetup();
		return () => controller.abort();
    }, [isOpen, authToken]);

	const resetSetup = () => {
		setStep(1);
		setSecret("");
		setQrDataUrl("");
		setCode("");
	};

    const handleConfirm = async () => {
        if(!code.trim()) {
            toast.error(t("twoFactor.errors.missingCode"));
            return;
        }

        try {
            setIsLoading(true);
            const res = await apiFetch(`/auth/2fa/confirm`, {
                method: "POST",
                headers: {
                    "Content-Type": "application/json",
                },
                body: JSON.stringify({ code: code.trim() }),
            });

            const data = await res.json().catch(() => ({}));
            if(!res.ok) {
                throw new Error(data?.message || t("twoFactor.errors.invalidCode"));
            }

            toast.success(t("twoFactor.success"));
            onEnabled?.();
            onRequestClose();
        } catch (error) {
            toast.error(error?.message || t("twoFactor.errors.invalidCode"));
        } finally {
            setIsLoading(false);
        }
    };

    return (
        <Modal closeTimeoutMS={150} isOpen={isOpen} onRequestClose={onRequestClose} onAfterClose={resetSetup} className="modal active" overlayClassName="modal-overlay">
            <DraftPanelWindow motionKey={step}>
                <div className="modal-window__header">
                    <h2 className="modal-window__title">{t("twoFactor.modalTitle")}</h2>
                    
                    <button className="icon-button modal-window__close" type="button" onClick={onRequestClose} aria-label={t("twoFactor.close")}>
                        <svg className="icon icon--cross" height="24" width="24">
                            <path fillRule="evenodd" clipRule="evenodd" d="M5.293 5.293a1 1 0 0 1 1.414 0L12 10.586l5.293-5.293a1 1 0 0 1 1.414 1.414L13.414 12l5.293 5.293a1 1 0 0 1-1.414 1.414L12 13.414l-5.293 5.293a1 1 0 0 1-1.414-1.414L10.586 12 5.293 6.707a1 1 0 0 1 0-1.414Z" />
                        </svg>
                    </button>
                </div>

                <div className="modal-window__content">
                    {step === 1 ? (
                        <div>
                            <p style={{ marginBottom: "14px" }}>{t("twoFactor.step1")}</p>
                            
                            {qrDataUrl && (
                                <img src={qrDataUrl} alt="QR" width="220" height="220" style={{ borderRadius: "12px", marginBottom: "12px" }} />
                            )}

                            {!!secret && (
                                <div style={{ marginBottom: "18px" }}>
                                    {t("twoFactor.manualKey")}: <span style={{ fontWeight: "500" }}>{secret}</span>
                                </div>
                            )}

                            <div style={{ display: "flex", gap: "8px", justifyContent: "flex-end" }}>
                                <button type="button" className="button button--size-m button--type-minimal" onClick={onRequestClose} disabled={isLoading}>
                                    {t("twoFactor.cancel")}
                                </button>

                                <button type="button" className="button button--size-m button--type-primary" ref={continueRef} onClick={() => setStep(2)} disabled={isLoading || !secret}>
                                    {t("twoFactor.continue")}
                                </button>
                            </div>
                        </div>
                    ) : (
                        <div>
                            <p className="blog-settings__field-title">{t("twoFactor.step2Title")}</p>
                            <p style={{ marginBottom: "12px", color: "var(--theme-color-text-secondary)" }}>{t("twoFactor.step2Description")}</p>
                           
                            <div className="field field--default">
                                <label style={{ marginBottom: "16px" }} className="field__wrapper">
                                    <input ref={codeRef} type="text" inputMode="numeric" autoComplete="one-time-code" aria-label={t("twoFactor.step2Title")} value={code} onChange={(event) => setCode(event.target.value)} placeholder={t("twoFactor.codePlaceholder")} className="text-input" />
                                </label>
                            </div>

                            <div style={{ display: "flex", gap: "8px", justifyContent: "flex-end" }}>
                                <button type="button" className="button button--size-m button--type-minimal" onClick={() => setStep(1)} disabled={isLoading}>
                                    {t("twoFactor.back")}
                                </button>

                                <button type="button" className="button button--size-m button--type-primary" onClick={handleConfirm} disabled={isLoading}>
                                    <RollingButtonLabel showAlternate={isLoading} alternateLabel={t("twoFactor.submitting")}>{t("twoFactor.confirm")}</RollingButtonLabel>
                                </button>
                            </div>
                        </div>
                    )}
                </div>
            </DraftPanelWindow>
        </Modal>
    );
}