const usernamePattern = /^[a-z0-9_-]{1,64}$/i;
const providers = {
	buy_me_a_coffee: {
		origin: "https://buymeacoffee.com",
		profilePattern: /^(?:https:\/\/)?(?:www\.)?buymeacoffee\.com\/([a-z0-9_-]{1,64})\/?$/i,
		widgetUrl: (username) => `https://buymeacoffee.com/widget/page/${username}`,
	},
	ko_fi: {
		origin: "https://ko-fi.com",
		profilePattern: /^(?:https:\/\/)?(?:www\.)?ko-fi\.com\/([a-z0-9_-]{1,64})\/?$/i,
		widgetUrl: (username) => `https://ko-fi.com/${username}/?hidefeed=true&widget=true&embed=true&preview=true`,
	},
};

function normalizeSupportUsername(provider, input) {
	if(typeof input !== "string") {
		return undefined;
	}

	const value = input.trim();
	if(!value) {
		return null;
	}

	const username = value.match(providers[provider].profilePattern)?.[1] || value;
	return usernamePattern.test(username) ? username.toLowerCase() : undefined;
}

function getAuthorSupportRecipient(user) {
	if(!user?.social_links) {
		return null;
	}

	const links = typeof user.social_links === "string" ? JSON.parse(user.social_links) : user.social_links;
	const provider = Object.keys(providers).find((key) => typeof links?.[key] === "string" && usernamePattern.test(links[key]));
	if(!provider) {
		return null;
	}

	const username = links[provider];
	const { origin, widgetUrl } = providers[provider];
	return {
		name: user.username,
		provider,
		profileUrl: `${origin}/${username}`,
		widgetUrl: widgetUrl(username),
	};
}

module.exports = { getAuthorSupportRecipient, normalizeSupportUsername };