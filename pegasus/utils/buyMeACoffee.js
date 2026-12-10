const profilePattern = /^(?:https:\/\/(?:www\.)?buymeacoffee\.com\/([a-z0-9_-]{1,64})\/?|([a-z0-9_-]{1,64}))$/i;

export function getBuyMeACoffeeProfileUrl(input) {
	const match = input.trim().match(profilePattern);
	return match ? `https://buymeacoffee.com/${(match[1] || match[2]).toLowerCase()}` : null;
}