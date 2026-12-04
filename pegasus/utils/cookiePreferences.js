export const COOKIE_PREFERENCES_KEY = "cookiePreferences";

export function parseCookiePreferences(value) {
	try {
		const preferences = JSON.parse(value);
		if(preferences?.essential === true && typeof preferences.analytics === "boolean") {
			return { essential: true, analytics: preferences.analytics };
		}
	} catch {}
	
	return null;
}