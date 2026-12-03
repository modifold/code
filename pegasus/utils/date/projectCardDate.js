export function formatProjectCardDate(value, locale, relativeTo) {
	if(value == null || value === "") {
		return null;
	}

	const date = new Date(value);
	if(!Number.isFinite(date.getTime())) {
		return null;
	}

	const now = relativeTo ? new Date(relativeTo) : new Date();
	if(!Number.isFinite(now.getTime())) {
		return null;
	}

	const seconds = Math.round((date - now) / 1000);
	const minutes = Math.round(seconds / 60);
	const hours = Math.round(minutes / 60);
	const days = Math.round(hours / 24);
	const months = Math.round(days / 30);
	const years = Math.round(days / 365);
	const [amount, unit] = [
		[seconds, "second", 60],
		[minutes, "minute", 60],
		[hours, "hour", 24],
		[days, "day", 30],
		[months, "month", 12],
		[years, "year", Infinity],
	].find(([count, , limit]) => Math.abs(count) < limit);
	const absolute = new Intl.DateTimeFormat(locale, {
		day: "numeric",
		month: "long",
		hour: "2-digit",
		minute: "2-digit",
		year: date.getFullYear() !== now.getFullYear() ? "numeric" : undefined,
	}).format(date);

	return {
		absolute,
		relative: new Intl.RelativeTimeFormat(locale, { numeric: "auto" }).format(amount, unit),
	};
}