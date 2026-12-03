export const LOCALES = ["ru", "en", "es", "pt", "uk", "tr"];
export const DEFAULT_LOCALE = "en";

export function getRequestLocale({ cookie, pathname = "", acceptLanguage = "" } = {}) {
	if(LOCALES.includes(cookie)) {
		return cookie;
	}

	const pathLocale = pathname.split("/")[1];
	if(LOCALES.includes(pathLocale)) {
		return pathLocale;
	}

	const candidates = acceptLanguage.toLowerCase().split(",").map((candidate) => {
		const [language, ...parameters] = candidate.split(";").map((part) => part.trim());
		const qValue = parameters.find((part) => part.startsWith("q="));
		return { language, weight: qValue ? Number(qValue.slice(2)) : 1 };
	}).sort((first, second) => second.weight - first.weight);

	for(const { language, weight } of candidates) {
		const locale = language.split("-")[0];
		if(weight > 0 && weight <= 1 && LOCALES.includes(locale)) {
			return locale;
		}
	}

	return DEFAULT_LOCALE;
}