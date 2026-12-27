use once_cell::sync::Lazy;
use regex::Regex;
use std::collections::HashSet;

static BRANCH_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^(\d+\.\d+)(?:\.\d+|\.x)?$").unwrap());

pub fn get_game_version_branch(value: &str) -> String {
	let version = value.trim();
	if let Some(caps) = BRANCH_RE.captures(version) {
		if let Some(m) = caps.get(1) {
			return format!("{}.x", m.as_str());
		}
	}
	version.to_string()
}

pub fn normalize_game_version_branches(versions: &[String]) -> Vec<String> {
	let mut seen = HashSet::new();
	let mut out = Vec::new();
	for v in versions {
		let b = get_game_version_branch(v);
		if !b.is_empty() && seen.insert(b.clone()) {
			out.push(b);
		}
	}
	out
}