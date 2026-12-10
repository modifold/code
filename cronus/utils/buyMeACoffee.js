const usernamePattern = /^[a-z0-9_-]{1,64}$/i;
const profilePattern = /^https:\/\/(?:www\.)?buymeacoffee\.com\/([a-z0-9_-]{1,64})\/?$/i;

function normalizeBuyMeACoffeeUsername(input) {
	if(typeof input !== "string") {
		return undefined;
	}

	const value = input.trim();
	if(!value) {
		return null;
	}

	const username = value.match(profilePattern)?.[1] || value;
	return usernamePattern.test(username) ? username.toLowerCase() : undefined;
}

function getBuyMeACoffeeRecipient(user) {
	if(!user?.social_links) {
		return null;
	}

	const links = typeof user.social_links === "string" ? JSON.parse(user.social_links) : user.social_links;
	const username = links?.buy_me_a_coffee;
	if(typeof username !== "string" || !usernamePattern.test(username)) {
		return null;
	}

	return {
		name: user.username,
		profileUrl: `https://buymeacoffee.com/${username}`,
		widgetUrl: `https://buymeacoffee.com/widget/page/${username}`,
	};
}

module.exports = { getBuyMeACoffeeRecipient, normalizeBuyMeACoffeeUsername };