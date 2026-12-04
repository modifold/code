"use client";

import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { useRouter } from "next/navigation";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslations } from "next-intl";
import { toast } from "react-toastify";
import { apiFetch } from "@/utils/api/client";
import { clearBrowserSession, getBrowserSessionToken, setBrowserSessionToken } from "@/utils/auth/sessionCookies";
import { consumeSignInState } from "@/utils/auth/signInState";
import { commitPendingSignInProvider } from "@/utils/authSignInProvider";

const AuthContext = createContext(null);

export function AuthProvider({ children, userData }) {
	const [user, setUser] = useState(userData);
	const pending = useRef(Promise.resolve());
	const revision = useRef(0);
	const telegramHandled = useRef(false);
	const router = useRouter();
	const queryClient = useQueryClient();
	const t = useTranslations();

	const changeSession = useCallback((operation) => {
		const current = ++revision.current;
		const isCurrent = () => current === revision.current;
		const task = pending.current.catch(() => undefined).then(() => operation(isCurrent));
		pending.current = task;
		return task;
	}, []);

	const completeLogin = useCallback((token) => changeSession(async (isCurrent) => {
		if(!isCurrent()) return null;

		const response = await apiFetch("/auth/user", {
			headers: { Accept: "application/json", Authorization: `Bearer ${token}` },
			cache: "no-store",
		});
		const data = await response.json().catch(() => null);
		if(!response.ok || !data?.success || !data.user) throw new TypeError("Could not establish session");
		if(!isCurrent()) return null;

		await queryClient.cancelQueries();
		if(!isCurrent()) return null;

		queryClient.clear();
		setBrowserSessionToken(token);
		setUser(data.user);
		router.refresh();
		return data.user;
	}), [changeSession, queryClient, router]);

	const renewSession = useCallback(async (previousToken, token) => {
		const current = revision.current;
		await pending.current.catch(() => undefined);
		if(current === revision.current && previousToken === getBrowserSessionToken()) {
			setBrowserSessionToken(token);
			router.refresh();
		}
	}, [router]);

	const logout = useCallback(() => changeSession(async (isCurrent) => {
		if(!isCurrent()) return;

		try {
			await queryClient.cancelQueries();
			if(!isCurrent()) return;

			queryClient.clear();
			clearBrowserSession();
			setUser(null);
			window.location.reload();
		} catch {
			if(isCurrent()) toast.error(t("AppError.title"));
		}
	}), [changeSession, queryClient, t]);

	useEffect(() => {
		const handleTelegramAuthResult = async () => {
			if(telegramHandled.current || !window.location.hash.startsWith("#tgAuthResult=")) return;
			telegramHandled.current = true;

			const encoded = window.location.hash.slice("#tgAuthResult=".length);
			const fallbackPath = `${window.location.pathname}${window.location.search}`;
			window.history.replaceState(window.history.state, "", fallbackPath);
			try {
				const nextPath = consumeSignInState(null, { telegramFragment: true });
				if(!nextPath) throw new Error("Telegram sign-in state is missing");
				const normalized = encoded.replaceAll("-", "+").replaceAll("_", "/");
				const decoded = atob(normalized.padEnd(Math.ceil(normalized.length / 4) * 4, "="));
				const telegramData = JSON.parse(new TextDecoder().decode(Uint8Array.from(decoded, (value) => value.charCodeAt(0))));
				const response = await fetch(`${process.env.NEXT_PUBLIC_API_BASE}/auth/telegram-login`, {
					method: "POST",
					headers: { "Content-Type": "application/json" },
					body: JSON.stringify(telegramData),
				});
				const data = await response.json();
				if(!response.ok || !data.success) return;

				if(data.twoFactorRequired && data.twoFactorToken) {
					const hash = new URLSearchParams({ token: data.twoFactorToken, next: nextPath });
					window.location.replace(`/auth/two-factor#${hash}`);
					return;
				}

				if(await completeLogin(data.token)) {
					commitPendingSignInProvider("telegram");
					window.location.replace(nextPath);
				}
			} catch {
				toast.error(t("LoginModal.errors.telegramProcessing"));
			}
		};

		handleTelegramAuthResult();
	}, [completeLogin, t]);

	const context = useMemo(() => ({ isLoggedIn: Boolean(user), user, setUser, completeLogin, renewSession, logout }), [user, completeLogin, renewSession, logout]);
	return <AuthContext.Provider value={context}>{children}</AuthContext.Provider>;
}

export function useAuth() {
	return useContext(AuthContext);
}
