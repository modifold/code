use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Value};

static USERNAME_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^[a-z0-9_-]{1,64}$").unwrap());
static BMC_RE: Lazy<Regex> =
	Lazy::new(|| Regex::new(r"(?i)^(?:https://)?(?:www\.)?buymeacoffee\.com/([a-z0-9_-]{1,64})/?$").unwrap());
static KOFI_RE: Lazy<Regex> =
	Lazy::new(|| Regex::new(r"(?i)^(?:https://)?(?:www\.)?ko-fi\.com/([a-z0-9_-]{1,64})/?$").unwrap());

pub fn normalize_support_username(provider: &str, input: Option<&str>) -> Option<Option<String>> {
	let raw = input?;
	let trimmed = raw.trim();
	if trimmed.is_empty() {
		return Some(None);
	}
	let extracted = match provider {
		"buy_me_a_coffee" => BMC_RE
			.captures(trimmed)
			.and_then(|c| c.get(1))
			.map(|m| m.as_str())
			.unwrap_or(trimmed),
		"ko_fi" => KOFI_RE
			.captures(trimmed)
			.and_then(|c| c.get(1))
			.map(|m| m.as_str())
			.unwrap_or(trimmed),
		_ => return None,
	};
	if USERNAME_RE.is_match(extracted) {
		Some(Some(extracted.to_lowercase()))
	} else {
		None
	}
}

pub fn get_author_support_recipient(username: &str, social_links: Option<&Value>) -> Option<Value> {
	let links = social_links?.as_object()?;
	for provider in ["buy_me_a_coffee", "ko_fi"] {
		if let Some(val) = links.get(provider).and_then(|v| v.as_str()) {
			if USERNAME_RE.is_match(val) {
				let (profile_url, widget_url) = match provider {
					"buy_me_a_coffee" => (
						format!("https://buymeacoffee.com/{val}"),
						format!("https://buymeacoffee.com/widget/page/{val}"),
					),
					"ko_fi" => (
						format!("https://ko-fi.com/{val}"),
						format!("https://ko-fi.com/{val}/?hidefeed=true&widget=true&embed=true&preview=true"),
					),
					_ => continue,
				};
				return Some(json!({
					"name": username,
					"provider": provider,
					"profileUrl": profile_url,
					"widgetUrl": widget_url,
				}));
			}
		}
	}
	None
}