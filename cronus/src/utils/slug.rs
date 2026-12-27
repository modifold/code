use rand::Rng;
use sqlx::MySqlPool;

pub fn normalize_slug_input(value: &str, max_length: usize) -> String {
	value
		.to_lowercase()
		.chars()
		.filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
		.take(max_length)
		.collect()
}

pub struct SlugValidation {
	pub valid: bool,
	pub normalized: String,
	pub reason: Option<&'static str>,
}

pub fn validate_slug(
	value: &str,
	min_length: usize,
	max_length: usize,
	allow_legacy: bool,
) -> SlugValidation {
	let normalized = normalize_slug_input(value, max_length);
	if normalized.is_empty() {
		return SlugValidation {
			valid: false,
			normalized,
			reason: Some("required"),
		};
	}
	if allow_legacy {
		return SlugValidation {
			valid: true,
			normalized,
			reason: None,
		};
	}
	if normalized.len() < min_length {
		return SlugValidation {
			valid: false,
			normalized,
			reason: Some("too_short"),
		};
	}
	if normalized.len() > max_length {
		return SlugValidation {
			valid: false,
			normalized,
			reason: Some("too_long"),
		};
	}
	if normalized.ends_with('-') {
		return SlugValidation {
			valid: false,
			normalized,
			reason: Some("trailing_hyphen"),
		};
	}
	if normalized.starts_with('-') {
		return SlugValidation {
			valid: false,
			normalized,
			reason: Some("leading_hyphen"),
		};
	}
	if normalized.contains("--") {
		return SlugValidation {
			valid: false,
			normalized,
			reason: Some("invalid_format"),
		};
	}
	SlugValidation {
		valid: true,
		normalized,
		reason: None,
	}
}

pub fn get_slug_validation_message(reason: Option<&str>) -> &'static str {
	match reason {
		Some("required") => "Slug is required",
		Some("too_short") => "Slug must be at least 4 characters",
		Some("too_long") => "Slug must be 30 characters or fewer",
		Some("trailing_hyphen") => "Slug cannot end with a hyphen",
		Some("leading_hyphen") => "Slug cannot start with a hyphen",
		_ => "Slug can contain only English letters, numbers, and single hyphens between words",
	}
}

pub fn generate_random_slug() -> String {
	const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
	let mut rng = rand::thread_rng();
	(0..10)
		.map(|_| {
			let idx = rng.gen_range(0..CHARS.len());
			CHARS[idx] as char
		})
		.collect()
}

pub fn slugify_basic(value: &str) -> String {
	let mut out = String::new();
	let mut prev_hyphen = true;
	for c in value.to_lowercase().chars() {
		if c.is_ascii_alphanumeric() {
			out.push(c);
			prev_hyphen = false;
		} else if !prev_hyphen && (c == ' ' || c == '-' || c == '_') {
			out.push('-');
			prev_hyphen = true;
		}
	}
	while out.ends_with('-') {
		out.pop();
	}
	out
}

pub async fn create_unique_slug(db: &MySqlPool, value: &str, fallback_id: Option<i64>) -> String {
	let base = slugify_basic(value);
	let use_random = base.is_empty();
	let mut slug = if use_random {
		generate_random_slug()
	} else {
		base.clone()
	};

	for _ in 0..10 {
		let exists = sqlx::query("SELECT id FROM users WHERE slug = ? LIMIT 1")
			.bind(&slug)
			.fetch_optional(db)
			.await
			.ok()
			.flatten()
			.is_some();
		if !exists {
			return slug;
		}
		if use_random {
			slug = generate_random_slug();
		} else {
			let n: u32 = rand::thread_rng().gen_range(1..=10000);
			slug = format!("{base}-{n}");
		}
	}

	if let Some(id) = fallback_id {
		let fb = format!("id{id}");
		let exists = sqlx::query("SELECT id FROM users WHERE slug = ? LIMIT 1")
			.bind(&fb)
			.fetch_optional(db)
			.await
			.ok()
			.flatten()
			.is_some();
		if !exists {
			return fb;
		}
	}

	generate_random_slug()
}