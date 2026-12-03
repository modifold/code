const dateOnly = /^\d{4}-\d{2}-\d{2}$/;

export function formatAnalyticsDate(value, locale, { includeTime = false, utcDateOnly = false } = {}) {
	if(value == null || value === "") return "";
	const date = new Date(dateOnly.test(value) ? `${value}T00:00:00${utcDateOnly ? "Z" : ""}` : value);
	if(Number.isNaN(date.getTime())) return "";

	const options = { day: "numeric", month: "short" };
	return includeTime ? date.toLocaleString(locale, { ...options, hour: "2-digit", minute: "2-digit" }) : date.toLocaleDateString(locale, options);
}