import { NextResponse } from "next/server";
import { getRequestLocale } from "./i18n/locale";
import { routing } from "./i18n/routing";

export default function proxy(request) {
	const pathname = request.nextUrl.pathname;
	const savedLocale = request.cookies.get(routing.localeCookie.name)?.value;
	const locale = getRequestLocale({
		cookie: savedLocale,
		pathname,
		acceptLanguage: request.headers.get("accept-language") || "",
	});

	const themeCookie = request.cookies.get("theme")?.value;
	const themePreference = ["dark", "light", "system"].includes(themeCookie) ? themeCookie : "light";
	const colorHint = request.headers.get("sec-ch-prefers-color-scheme")?.replaceAll('"', "").toLowerCase();
	const theme = themePreference === "system" ? (colorHint === "dark" ? "dark" : "light") : themePreference;
	const requestHeaders = new Headers(request.headers);
	requestHeaders.set("x-modifold-theme-preference", themePreference);
	requestHeaders.set("x-modifold-theme", theme);
	requestHeaders.set("x-modifold-pathname", pathname);

	const response = NextResponse.next({ request: { headers: requestHeaders } });
	const host = request.nextUrl.hostname;
	if(host.startsWith("staging.")) {
		response.headers.set("X-Robots-Tag", "noindex, nofollow, noarchive, nosnippet, noimageindex");
	}

	if(savedLocale !== locale) {
		response.cookies.set(routing.localeCookie.name, locale, {
			maxAge: routing.localeCookie.maxAge,
			path: routing.localeCookie.path,
			sameSite: "lax",
		});
	}
	response.headers.set("Accept-CH", "Sec-CH-Prefers-Color-Scheme");
	response.headers.set("Critical-CH", "Sec-CH-Prefers-Color-Scheme");

	return response;
}

export const config = {
	matcher: ["/((?!_next/static|_next/image|api|health$|_vercel|.*\\..*).*)"],
};