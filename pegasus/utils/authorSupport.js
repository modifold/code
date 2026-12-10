const usernamePattern = /^[a-z0-9_-]{1,64}$/i;

export const supportProviders = [
	{
		id: "buy_me_a_coffee",
		name: "Buy Me a Coffee",
		origin: "https://buymeacoffee.com",
		profilePattern: /^(?:https:\/\/)?(?:www\.)?buymeacoffee\.com\/([a-z0-9_-]{1,64})\/?$/i,
		icon: "/images/buy-me-a-coffee.svg",
		iconWidth: 14,
		iconHeight: 20,
	},
	{
		id: "ko_fi",
		name: "Ko-fi",
		origin: "https://ko-fi.com",
		profilePattern: /^(?:https:\/\/)?(?:www\.)?ko-fi\.com\/([a-z0-9_-]{1,64})\/?$/i,
		icon: "/images/ko-fi.svg",
		iconWidth: 20,
		iconHeight: 16,
	},
];

export function getSupportProfileUrl(provider, input) {
	const value = input.trim();
	const username = value.match(provider.profilePattern)?.[1] || value;
	return usernamePattern.test(username) ? `${provider.origin}/${username.toLowerCase()}` : null;
}

export function getActiveSupportProvider(socialLinks) {
	return supportProviders.find(({ id }) => typeof socialLinks?.[id] === "string" && usernamePattern.test(socialLinks[id]));
}