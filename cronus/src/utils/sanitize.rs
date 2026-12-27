use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use url::Url;

static TAG_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"<[^>]*>").unwrap());
static LEGACY_ENTITY_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)&(lt|gt|amp|quot|#39);").unwrap());

fn strip_control_chars(value: &str) -> String {
	value
		.replace("\r\n", "\n")
		.replace('\r', "\n")
		.chars()
		.filter(|&c| {
			let code = c as u32;
			!(code <= 0x08 || code == 0x0B || code == 0x0C || (0x0E..=0x1F).contains(&code) || code == 0x7F)
		})
		.collect()
}

pub fn escape_html(value: &str) -> String {
	strip_control_chars(value)
		.replace('&', "&amp;")
		.replace('<', "&lt;")
		.replace('>', "&gt;")
		.replace('"', "&quot;")
		.replace('\'', "&#39;")
}

pub fn sanitize_plain_text(value: &str, preserve_newlines: bool) -> String {
	let normalized = strip_control_chars(value);
	let stripped = TAG_RE.replace_all(&normalized, "");
	if preserve_newlines {
		stripped
			.split('\n')
			.map(|line| line.trim_end())
			.collect::<Vec<_>>()
			.join("\n")
			.trim()
			.to_string()
	} else {
		stripped.split_whitespace().collect::<Vec<_>>().join(" ")
	}
}

pub fn contains_emoji_like(value: &str) -> bool {
	value.chars().any(|c| {
		let cp = c as u32;
		(0x1F300..=0x1FAFF).contains(&cp)
			|| (0x2600..=0x27BF).contains(&cp)
			|| cp == 0xFE0F
			|| cp == 0x20E3
	})
}

pub fn sanitize_display_name(value: &str, fallback: &str) -> String {
	let text = sanitize_plain_text(value, false);
	let filtered: String = text
		.chars()
		.filter(|&c| {
			let cp = c as u32;
			!(0x1F300..=0x1FAFF).contains(&cp)
				&& !(0x2600..=0x27BF).contains(&cp)
				&& cp != 0xFE0F
				&& cp != 0x20E3
		})
		.collect();
	let collapsed = filtered.split_whitespace().collect::<Vec<_>>().join(" ");
	if collapsed.is_empty() {
		fallback.to_string()
	} else {
		collapsed
	}
}

fn decode_legacy_escaped_html(value: &str) -> String {
	value
		.replace("&lt;", "<")
		.replace("&gt;", ">")
		.replace("&quot;", "\"")
		.replace("&#39;", "'")
		.replace("&amp;", "&")
}

pub fn sanitize_markdown_text(value: &str) -> String {
	let normalized = strip_control_chars(value);
	let decoded = if LEGACY_ENTITY_RE.is_match(&normalized) {
		decode_legacy_escaped_html(&normalized)
	} else {
		normalized
	};

	let tags: HashSet<&str> = [
		"a", "img", "br", "hr", "p", "div", "span", "details", "summary", "strong", "b", "em",
		"i", "u", "s", "del", "blockquote", "code", "pre", "ul", "ol", "li", "table", "thead",
		"tbody", "tr", "th", "td", "h1", "h2", "h3", "h4", "h5", "h6",
	]
	.into_iter()
	.collect();

	let mut tag_attrs: HashMap<&str, HashSet<&str>> = HashMap::new();
	tag_attrs.insert("a", ["href", "title"].into_iter().collect());
	tag_attrs.insert("img", ["src", "alt", "title", "width", "height"].into_iter().collect());
	tag_attrs.insert("th", ["colspan", "rowspan", "align"].into_iter().collect());
	tag_attrs.insert("td", ["colspan", "rowspan", "align"].into_iter().collect());
	tag_attrs.insert("details", ["open"].into_iter().collect());
	for t in ["p", "div", "span", "h1", "h2", "h3", "h4", "h5", "h6"] {
		tag_attrs.insert(t, ["align"].into_iter().collect());
	}

	let schemes: HashSet<&str> = ["http", "https", "mailto"].into_iter().collect();

	ammonia::Builder::new()
		.tags(tags)
		.tag_attributes(tag_attrs)
		.url_schemes(schemes)
		.link_rel(None)
		.clean(&decoded)
		.to_string()
		.trim()
		.to_string()
}

pub fn sanitize_external_url(value: &str) -> Option<String> {
	let raw = value.trim();
	if raw.is_empty() {
		return None;
	}
	let parsed = Url::parse(raw).ok()?;
	if parsed.scheme() != "https" && parsed.scheme() != "http" {
		return None;
	}
	Some(parsed.to_string())
}

pub fn sanitize_social_links(links: &Value) -> Map<String, Value> {
	let mut out = Map::new();
	let Some(obj) = links.as_object() else {
		return out;
	};
	for (k, v) in obj {
		let key = k.trim();
		if key.is_empty() {
			continue;
		}
		if let Some(s) = v.as_str() {
			if let Some(safe) = sanitize_external_url(s) {
				out.insert(key.to_string(), Value::String(safe));
			}
		}
	}
	out
}