"use client";

import { useState, useEffect } from "react";
import Link from "@/components/ui/AppLink";
import { usePathname } from "next/navigation";
import ConsentAnalytics from "./ConsentAnalytics";
import { COOKIE_PREFERENCES_KEY, parseCookiePreferences } from "@/utils/cookiePreferences";
import { useTranslations } from 'next-intl';

export default function CookieBanner() {
    const t = useTranslations("CookieBanner");
    const pathname = usePathname();
    const [isSettingsOpen, setIsSettingsOpen] = useState(false);
    const [draftAnalytics, setDraftAnalytics] = useState(false);
    const [preferences, setPreferences] = useState(undefined);

    useEffect(() => {
        try {
            setPreferences(parseCookiePreferences(localStorage.getItem(COOKIE_PREFERENCES_KEY)));
        } catch {
            setPreferences(null);
        }

        const onStorage = (event) => {
            if(event.key === COOKIE_PREFERENCES_KEY || event.key === null) {
                setPreferences(parseCookiePreferences(event.newValue));
            }
        };
        window.addEventListener("storage", onStorage);
        return () => window.removeEventListener("storage", onStorage);
    }, []);

    const savePreferences = (analytics) => {
        const next = { essential: true, analytics };
        try {
            localStorage.setItem(COOKIE_PREFERENCES_KEY, JSON.stringify(next));
        } catch {}
        setPreferences(next);
        setIsSettingsOpen(false);
    };

    const analyticsEnabled = preferences?.analytics === true && Boolean(pathname) && !/^\/auth(?:\/|$)/.test(pathname);

    return (
        <>
            <ConsentAnalytics enabled={analyticsEnabled} />
            {preferences === null && (
                <div className="cookie-banner">
                    <div className="cookie-banner__content">
                        <p>
                            {t("message")}{" "}
                            <Link prefetch={false} href="/legal/privacy" className="cookie-banner__link">
                                {t("learnMore")}
                            </Link>
                        </p>

                        {isSettingsOpen ? (
                            <div className="cookie-banner__settings">
                                <label>
                                    <input type="checkbox" checked disabled />
                                    {t("essentialCookies")}
                                </label>

                                <label>
                                    <input type="checkbox" checked={draftAnalytics} onChange={(event) => setDraftAnalytics(event.target.checked)} />
                                    {t("analyticsCookies")}
                                </label>

                                <button type="button" className="button button--size-m button--type-primary" onClick={() => savePreferences(draftAnalytics)}>
                                    {t("savePreferences")}
                                </button>
                            </div>
                        ) : (
                            <div className="cookie-banner__actions">
                                <button type="button" className="button button--size-m button--type-secondary" onClick={() => savePreferences(false)}>
                                    {t("essentialOnly")}
                                </button>

                                <button type="button" className="button button--size-m button--type-primary" onClick={() => savePreferences(true)}>
                                    {t("acceptAll")}
                                </button>

                                <button type="button" className="button button--size-m button--type-minimal" onClick={() => setIsSettingsOpen(true)}>
                                    {t("customize")}
                                </button>
                            </div>
                        )}
                    </div>
                </div>
            )}
        </>
    );
}