use crate::error::AppError;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub const DEFAULT_MAX_PAGE: i64 = 500;
pub const DEFAULT_MAX_OFFSET: i64 = 10_000;
pub const DEFAULT_SEARCH_LENGTH: usize = 80;
pub const DEFAULT_FILTER_ITEMS: usize = 8;
pub const DEFAULT_FILTER_ITEM_LENGTH: usize = 64;

#[derive(Clone, Debug)]
pub struct PaginationParams {
	pub limit: i64,
	pub page: i64,
	pub offset: i64,
	pub uses_offset: bool,
}

pub fn parse_int_param(
	raw: Option<&str>,
	name: &str,
	minimum: i64,
	maximum: i64,
	fallback: i64,
	clamp_maximum: bool,
) -> Result<i64, AppError> {
	let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
		return Ok(fallback);
	};
	if !s.chars().all(|c| c.is_ascii_digit()) {
		return Err(AppError::bad_request(format!("Invalid {name}")));
	}
	let parsed = s
		.parse::<i64>()
		.map_err(|_| AppError::bad_request(format!("Invalid {name}")))?;
	if parsed < minimum {
		return Err(AppError::bad_request(format!("Invalid {name}")));
	}
	if parsed > maximum {
		if clamp_maximum {
			return Ok(maximum);
		}
		return Err(AppError::bad_request(format!("{name} is too large")));
	}
	Ok(parsed)
}

pub fn parse_pagination(
	limit_raw: Option<&str>,
	page_raw: Option<&str>,
	offset_raw: Option<&str>,
	cursor_raw: Option<&str>,
	default_limit: i64,
	max_limit: i64,
	allow_offset: bool,
) -> Result<PaginationParams, AppError> {
	let limit = parse_int_param(limit_raw, "limit", 1, max_limit, default_limit, true)?;
	let page = parse_int_param(page_raw, "page", 1, DEFAULT_MAX_PAGE, 1, false)?;
	let offset = if allow_offset && offset_raw.is_some() {
		parse_int_param(offset_raw, "offset", 0, DEFAULT_MAX_OFFSET, 0, false)?
	} else {
		(page - 1) * limit
	};
	if offset > DEFAULT_MAX_OFFSET {
		return Err(AppError::bad_request("offset is too large"));
	}
	Ok(PaginationParams {
		limit,
		page,
		offset,
		uses_offset: cursor_raw.map(str::trim).filter(|s| !s.is_empty()).is_none(),
	})
}

pub fn normalize_enum(
	raw: Option<&str>,
	allowed: &[&str],
	fallback: &str,
	name: &str,
	reject_invalid: bool,
) -> Result<String, AppError> {
	let normalized = raw
		.map(|s| s.trim().to_lowercase())
		.filter(|s| !s.is_empty())
		.unwrap_or_else(|| fallback.to_string());

	if allowed.contains(&normalized.as_str()) {
		return Ok(normalized);
	}
	if reject_invalid {
		return Err(AppError::bad_request(format!("Invalid {name}")));
	}
	Ok(fallback.to_string())
}

pub fn normalize_search(raw: Option<&str>, max_length: usize) -> String {
	raw.unwrap_or_default()
		.split_whitespace()
		.collect::<Vec<_>>()
		.join(" ")
		.chars()
		.take(max_length)
		.collect()
}

pub fn build_boolean_fulltext_search(raw: Option<&str>) -> Option<String> {
	let norm = normalize_search(raw, DEFAULT_SEARCH_LENGTH).to_lowercase();
	let mut tokens = Vec::new();
	let mut current = String::new();
	for c in norm.chars() {
		if c.is_alphanumeric() {
			current.push(c);
		} else if !current.is_empty() {
			if current.chars().count() >= 3 && !tokens.contains(&current) {
				tokens.push(current.clone());
			}
			current.clear();
		}
	}
	if !current.is_empty() && current.chars().count() >= 3 && !tokens.contains(&current) {
		tokens.push(current);
	}
	tokens.truncate(8);
	if tokens.is_empty() {
		None
	} else {
		Some(tokens.into_iter().map(|t| format!("+{t}*")).collect::<Vec<_>>().join(" "))
	}
}

pub fn normalize_csv_filter(
	raw: Option<&str>,
	max_items: usize,
	max_item_length: usize,
	name: &str,
) -> Result<Vec<String>, AppError> {
	let Some(s) = raw.filter(|v| !v.is_empty()) else {
		return Ok(Vec::new());
	};
	let mut items: Vec<String> = s
		.split(',')
		.map(|v| v.trim().to_string())
		.filter(|v| !v.is_empty())
		.collect();
	if items.len() > max_items || items.iter().any(|v| v.len() > max_item_length) {
		return Err(AppError::bad_request(format!("Invalid {name}")));
	}
	items.sort();
	items.dedup();
	Ok(items)
}

pub fn stable_json(value: &Value) -> String {
	match value {
		Value::Array(arr) => {
			let inner: Vec<String> = arr.iter().map(stable_json).collect();
			format!("[{}]", inner.join(","))
		}
		Value::Object(map) => {
			let mut keys: Vec<&String> = map.keys().collect();
			keys.sort();
			let inner: Vec<String> = keys
				.into_iter()
				.map(|k| format!("{}:{}", serde_json::to_string(k).unwrap_or_default(), stable_json(&map[k])))
				.collect();
			format!("{{{}}}", inner.join(","))
		}
		_ => serde_json::to_string(value).unwrap_or_else(|_| "null".to_string()),
	}
}

pub fn create_canonical_cache_key(namespace: &str, normalized_query: &Value) -> String {
	let mut hasher = Sha256::new();
	hasher.update(stable_json(normalized_query).as_bytes());
	let digest = URL_SAFE_NO_PAD.encode(hasher.finalize());
	format!("{namespace}_{}", &digest[..32.min(digest.len())])
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CursorPayload {
	pub v: u8,
	pub sort: String,
	pub value: Value,
	pub id: String,
	pub context: String,
}

pub fn get_cursor_context(filters: &Value) -> String {
	let mut hasher = Sha256::new();
	hasher.update(stable_json(filters).as_bytes());
	let digest = URL_SAFE_NO_PAD.encode(hasher.finalize());
	digest[..20.min(digest.len())].to_string()
}

pub fn encode_cursor(sort: &str, value: Value, id: &str, context: &str, secret: &str) -> Result<String, AppError> {
	if secret.is_empty() {
		return Err(AppError::internal("Pagination cursor secret is not configured"));
	}
	let payload = json!({
		"v": 1,
		"sort": sort,
		"value": value,
		"id": id,
		"context": context,
	});
	let body = URL_SAFE_NO_PAD.encode(stable_json(&payload).as_bytes());
	let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
		.map_err(|e| AppError::internal(format!("HMAC init failed: {e}")))?;
	mac.update(body.as_bytes());
	let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
	Ok(format!("{body}.{sig}"))
}

pub fn decode_cursor(
	cursor: Option<&str>,
	secret: &str,
	expected_sort: &str,
	expected_context: &str,
) -> Result<Option<CursorPayload>, AppError> {
	let Some(raw) = cursor.filter(|s| !s.is_empty()) else {
		return Ok(None);
	};
	if secret.is_empty() {
		return Err(AppError::internal("Pagination cursor secret is not configured"));
	}
	let parts: Vec<&str> = raw.split('.').collect();
	if parts.len() != 2 || parts[0].is_empty() || parts[1].is_empty() {
		return Err(AppError::bad_request("Invalid cursor"));
	}
	let body = parts[0];
	let sig = parts[1];
	let actual = URL_SAFE_NO_PAD
		.decode(sig)
		.map_err(|_| AppError::bad_request("Invalid cursor"))?;
	let body_bytes = URL_SAFE_NO_PAD
		.decode(body)
		.map_err(|_| AppError::bad_request("Invalid cursor"))?;

	let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
		.map_err(|e| AppError::internal(format!("HMAC init failed: {e}")))?;
	mac.update(body.as_bytes());
	if mac.verify_slice(&actual).is_err() {
		return Err(AppError::bad_request("Invalid cursor"));
	}

	let payload: CursorPayload = serde_json::from_slice(&body_bytes)
		.map_err(|_| AppError::bad_request("Invalid cursor"))?;
	if payload.v != 1
		|| payload.id.is_empty()
		|| payload.sort != expected_sort
		|| payload.context != expected_context
	{
		return Err(AppError::bad_request("Invalid cursor"));
	}
	Ok(Some(payload))
}