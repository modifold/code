export const ONE_TIME_CODE_LENGTH = 6;

export function normalizeOneTimeCode(value) {
	return value.replace(/[^0-9]/g, "");
}

export function isValidOneTimeCode(value) {
	return value.length === ONE_TIME_CODE_LENGTH && /^[0-9]+$/.test(value);
}