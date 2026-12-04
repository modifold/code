export function formatIssueTimestamp(timestamp, locale, now, timeZone, includeTime = false) {
	if(!timestamp) return "";
	const date = new Date(Number(timestamp));
	if(!Number.isFinite(date.getTime())) return "";

	const yearOf = timeZone === "UTC" ? (value) => value.getUTCFullYear() : (value) => value.getFullYear();
	const options = { day: "numeric", month: "short", timeZone };
	if(now && yearOf(date) !== yearOf(now)) options.year = "numeric";
	if(includeTime) {
		options.hour = "2-digit";
		options.minute = "2-digit";
	}
	
	return new Intl.DateTimeFormat(locale, options).format(date);
}