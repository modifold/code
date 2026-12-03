const JAM_WALL_TIME = /^\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}(?::\d{2})?$/;

export function getJamTime(value, timeZone) {
	if(!value) return NaN;

	if(JAM_WALL_TIME.test(value)) {
		const wallTime = value.replace(" ", "T");
		return new Date(timeZone === "UTC" ? `${wallTime}Z` : wallTime).getTime();
	}

	return new Date(value).getTime();
}

export function toJamDatetimeInput(value) {
	if(!value) return "";
	if(JAM_WALL_TIME.test(value)) return value.replace(" ", "T").slice(0, 16);

	const date = new Date(value);
	if(!Number.isFinite(date.getTime())) return "";

	const [year, month, day, hours, minutes] = [
		date.getFullYear(), date.getMonth() + 1, date.getDate(), date.getHours(), date.getMinutes(),
	].map((part) => String(part).padStart(2, "0"));
	return `${year}-${month}-${day}T${hours}:${minutes}`;
}