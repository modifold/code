use crate::error::AppError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedLicense {
	pub id: String,
	pub name: String,
}

const DEFAULT_ARR_ID: &str = "arr";
const DEFAULT_ARR_NAME: &str = "All Rights Reserved / No License";

/// Validate and normalize a project license against the SPDX registry (plus `arr` and `custom`).
pub fn validate_and_normalize_license(
	raw_id: Option<&str>,
	raw_name: Option<&str>,
) -> Result<ValidatedLicense, AppError> {
	let id_trimmed = raw_id.map(str::trim).unwrap_or("");
	let name_trimmed = raw_name.map(str::trim).unwrap_or("");
	let lower = id_trimmed.to_ascii_lowercase();

	if id_trimmed.is_empty() || lower == "no-license" || lower == DEFAULT_ARR_ID {
		return Ok(ValidatedLicense {
			id: DEFAULT_ARR_ID.to_string(),
			name: DEFAULT_ARR_NAME.to_string(),
		});
	}

	if lower == "custom" {
		let name = if name_trimmed.is_empty() {
			"Custom License".to_string()
		} else {
			name_trimmed.chars().take(255).collect()
		};
		return Ok(ValidatedLicense {
			id: "custom".to_string(),
			name,
		});
	}

	if let Some(lic) = spdx::license_id(id_trimmed).or_else(|| {
		spdx::identifiers::LICENSES
			.iter()
			.find(|(name, _, _)| name.eq_ignore_ascii_case(id_trimmed))
			.and_then(|(name, _, _)| spdx::license_id(name))
	}) {
		let name = if name_trimmed.is_empty() {
			lic.full_name.to_string()
		} else {
			name_trimmed.chars().take(255).collect()
		};
		return Ok(ValidatedLicense {
			id: lic.name.to_string(),
			name,
		});
	}

	if let Ok(expr) = spdx::Expression::parse(id_trimmed) {
		let canonical = expr.to_string();
		let name = if name_trimmed.is_empty() {
			canonical.clone()
		} else {
			name_trimmed.chars().take(255).collect()
		};
		return Ok(ValidatedLicense { id: canonical, name });
	}

	Err(AppError::bad_request("Invalid SPDX license identifier"))
}

/// Fast local lookup of standard SPDX license metadata and text without hitting GitHub API.
pub fn get_local_spdx_license(key: &str) -> Option<(&'static str, &'static str, &'static str)> {
	let trimmed = key.trim();
	let lic = spdx::license_id(trimmed).or_else(|| {
		spdx::identifiers::LICENSES
			.iter()
			.find(|(name, _, _)| name.eq_ignore_ascii_case(trimmed))
			.and_then(|(name, _, _)| spdx::license_id(name))
	})?;
	Some((lic.name, lic.full_name, lic.text()))
}