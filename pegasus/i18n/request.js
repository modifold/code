import { cookies, headers } from "next/headers";
import { getRequestConfig } from "next-intl/server";
import { DEFAULT_LOCALE, LOCALES, getRequestLocale } from "./locale";

const mergeMessages = (fallbackMessages, localeMessages) => {
	if(!fallbackMessages || typeof fallbackMessages !== "object" || Array.isArray(fallbackMessages)) {
		return localeMessages === undefined ? fallbackMessages : localeMessages;
	}

	const merged = { ...fallbackMessages };
	for(const [key, value] of Object.entries(localeMessages || {})) {
		merged[key] = value && typeof value === "object" && !Array.isArray(value) ? mergeMessages(fallbackMessages[key], value) : value;
	}

	return merged;
};

export default getRequestConfig(async ({ locale, requestLocale }) => {
	let validLocale = locale || await requestLocale;
	if(!LOCALES.includes(validLocale)) {
		const [cookieStore, headerStore] = await Promise.all([cookies(), headers()]);
		validLocale = getRequestLocale({
			cookie: cookieStore.get("NEXT_LOCALE")?.value,
			pathname: headerStore.get("x-modifold-pathname") || "",
			acceptLanguage: headerStore.get("accept-language") || "",
		});
	}

	const messages = (await import(`./messages/${validLocale}.json`)).default;
	const fallback = validLocale === DEFAULT_LOCALE ? messages : (await import("./messages/en.json")).default;

	return { locale: validLocale, messages: mergeMessages(fallback, messages) };
});