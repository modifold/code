use crate::clients::db::{row_bool, row_str};
use rand::RngCore;
use sqlx::MySqlPool;
use totp_rs::{Algorithm, Secret, TOTP};

pub async fn get_two_factor_row(db: &MySqlPool, user_id: i64) -> Option<(String, bool)> {
	let row = sqlx::query("SELECT secret, enabled FROM user_two_factor WHERE user_id = ? LIMIT 1")
		.bind(user_id)
		.fetch_optional(db)
		.await
		.ok()
		.flatten()?;
	Some((row_str(&row, "secret"), row_bool(&row, "enabled")))
}

pub fn verify_totp_code(secret_b32: &str, code: &str) -> bool {
	let normalized: String = code.chars().filter(|c| !c.is_whitespace()).collect();
	if normalized.len() != 6 || !normalized.chars().all(|c| c.is_ascii_digit()) {
		return false;
	}
	let Ok(secret) = Secret::Encoded(secret_b32.trim().to_string()).to_bytes() else {
		return false;
	};
	let Ok(totp) = TOTP::new(Algorithm::SHA1, 6, 1, 30, secret, None, String::new()) else {
		return false;
	};
	totp.check_current(&normalized).unwrap_or(false)
}

pub fn generate_totp_secret() -> String {
	let mut bytes = [0u8; 20];
	rand::thread_rng().fill_bytes(&mut bytes);
	Secret::Raw(bytes.to_vec()).to_encoded().to_string()
}

pub fn build_totp_uri(secret_b32: &str, account: &str) -> String {
	format!(
		"otpauth://totp/Modifold:{}?secret={}&issuer=Modifold&algorithm=SHA1&digits=6&period=30",
		url::form_urlencoded::byte_serialize(account.as_bytes()).collect::<String>(),
		secret_b32
	)
}