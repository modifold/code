"use client";

import { createContext, useContext, useState } from "react";
import Link from "@/components/ui/AppLink";
import { useTranslations } from "next-intl";
import { useAuth } from "@/components/providers/AuthProvider";
import { DeferredLoginModal, DeferredProjectCreationModal, preloadLoginModal } from "@/components/ui/DeferredDialogs";

const DialogContext = createContext(null);

export function HomeAuthActions({ authToken, children }) {
	const [active, setActive] = useState(null);
	const close = () => setActive(null);
	return (
		<DialogContext.Provider value={setActive}>
			{children}
			<DeferredLoginModal isOpen={active === "login"} onClose={close} />
			<DeferredProjectCreationModal isOpen={active === "project"} authToken={authToken} onRequestClose={close} />
		</DialogContext.Provider>
	);
}

export function HomePublishButton({ children, ...props }) {
	const setActive = useContext(DialogContext);
	const { isLoggedIn } = useAuth();
	return <button {...props} onClick={() => setActive(isLoggedIn ? "project" : "login")}>{children}</button>;
}

export function HomeAccountAction() {
	const setActive = useContext(DialogContext);
	const { isLoggedIn } = useAuth();
	const t = useTranslations("HomePage");
	const openLogin = () => setActive("login");
	return isLoggedIn ? (
		<Link prefetch={false} href="/dashboard" className="button button--size-xl button--type-secondary button--with-icon button--active-transform">
			<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
				<rect width="7" height="18" x="3" y="3" rx="1"/>
				<rect width="7" height="7" x="14" y="3" rx="1"/>
				<rect width="7" height="7" x="14" y="14" rx="1"/>
			</svg>

			{t("dashboardCta")}
		</Link>
	) : (
		<button className="button button--size-xl button--type-secondary button--with-icon button--active-transform" type="button" onClick={openLogin} onFocus={preloadLoginModal} onPointerEnter={preloadLoginModal}>
			<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
				<path d="m10 17 5-5-5-5"/>
				<path d="M15 12H3"/>
				<path d="M15 3h4a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2h-4"/>
			</svg>

			{t("loginCta")}
		</button>
	);
}