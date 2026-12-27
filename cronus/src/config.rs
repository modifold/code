use secrecy::SecretString;
use std::env;

#[derive(Clone, Debug)]
pub struct StorageBucketConfig {
	pub bucket_name: String,
	pub endpoint: String,
	pub force_path_style: bool,
	pub access_key_id: SecretString,
	pub secret_access_key: SecretString,
}

#[derive(Clone, Debug)]
pub struct Config {
	pub server_port: u16,
	pub worker_health_port: u16,
	pub actix_workers: Option<usize>,
	pub rust_log: String,
	pub log_format: String,
	pub sqlx_query_warn_ms: u64,
	pub sentry_dsn: Option<SecretString>,
	pub sentry_environment: String,
	pub sentry_traces_sample_rate: f32,
	pub db_host: String,
	pub db_port: u16,
	pub db_user: String,
	pub db_password: SecretString,
	pub db_name: String,
	pub db_connection_limit: u32,
	pub db_min_connections: u32,
	pub db_queue_limit: u32,
	pub clickhouse_url: Option<String>,
	pub clickhouse_db: Option<String>,
	pub clickhouse_user: Option<String>,
	pub clickhouse_password: Option<SecretString>,
	pub clickhouse_ip_hash_secret: SecretString,
	pub clickhouse_max_open_connections: usize,
	pub redis_url: SecretString,
	pub redis_prefix: String,
	pub typesense_url: Option<String>,
	pub typesense_api_key: Option<SecretString>,
	pub s3_public: Option<StorageBucketConfig>,
	pub s3_private: Option<StorageBucketConfig>,
	pub jwt_secret: SecretString,
	pub api_base: String,
	pub frontend_base_raw: String,
	pub cloudflare_integration: bool,
	pub staging: bool,
	pub rate_limit_enabled: bool,
	pub rate_limit_ignore_key: Option<SecretString>,
	pub rate_limit_rpm: u64,
	pub rate_limit_burst: u64,
	pub rate_limit_projects_rpm: u64,
	pub rate_limit_projects_burst: u64,
	pub rate_limit_imports_rpm: u64,
	pub rate_limit_imports_burst: u64,
	pub github_client_id: String,
	pub github_client_secret: SecretString,
	pub discord_client_id: String,
	pub discord_client_secret: SecretString,
	pub hytale_client_id: String,
	pub hytale_client_secret: SecretString,
	pub hytale_redirect_uri: String,
	pub telegram_bot_token: SecretString,
	pub hcaptcha_secret: SecretString,
	pub hcaptcha_site_key: String,
	pub smtp_host: String,
	pub smtp_port: u16,
	pub smtp_secure: bool,
	pub smtp_user: String,
	pub smtp_pass: SecretString,
	pub smtp_from: String,
	pub curseforge_api_key: SecretString,
	pub curseforge_hytale_game_id: u64,
	pub curseforge_import_skip_ownership_verification: bool,
	pub internal_downloads_secret: SecretString,
	pub beszel_analytics_token: SecretString,
	pub download_page_origins: String,
	pub download_dedupe_limit: u64,
	pub argus_enabled: bool,
	pub argus_base_url: String,
	pub argus_callback_api_base: String,
	pub argus_shared_secret: SecretString,
	pub argus_allowed_file_hosts: String,
	pub argus_telegram_bot_token: SecretString,
	pub argus_telegram_chat_id: String,
	pub hytale_wiki_api_token: SecretString,
	pub hytale_modding_api_key: SecretString,
	pub max_body_bytes: usize,
}

fn env_str(key: &str) -> String {
	env::var(key).unwrap_or_default().trim().to_string()
}

fn env_opt(key: &str) -> Option<String> {
	let val = env_str(key);
	if val.is_empty() {
		None
	} else {
		Some(val)
	}
}

fn env_bool(key: &str, default: bool) -> bool {
	match env_str(key).to_lowercase().as_str() {
		"1" | "true" | "yes" | "on" => true,
		"0" | "false" | "no" | "off" => false,
		_ => default,
	}
}

fn env_u64(key: &str, default: u64) -> u64 {
	env_str(key).parse::<u64>().unwrap_or(default)
}

fn env_secret(key: &str) -> SecretString {
	SecretString::from(env_str(key))
}

fn env_opt_secret(key: &str) -> Option<SecretString> {
	env_opt(key).map(SecretString::from)
}

fn is_unset_storage_value(value: &str) -> bool {
	let lower = value.trim().to_lowercase();
	lower.is_empty() || lower == "none"
}

fn parse_bucket(scope: &str) -> Option<StorageBucketConfig> {
	let upper = scope.to_uppercase();
	let bucket_name = env_str(&format!("S3_{upper}_BUCKET_NAME"));
	let configured_url = env_str(&format!("S3_{upper}_URL"));
	let access_key_id = env_str(&format!("S3_{upper}_ACCESS_TOKEN"));
	let secret_access_key = env_str(&format!("S3_{upper}_SECRET"));

	if [&bucket_name, &configured_url, &access_key_id, &secret_access_key]
		.iter()
		.any(|v| is_unset_storage_value(v))
	{
		return None;
	}

	let endpoint = if configured_url.starts_with("http://") || configured_url.starts_with("https://") {
		configured_url.trim_end_matches('/').to_string()
	} else {
		format!("https://{configured_url}.r2.cloudflarestorage.com")
	};

	Some(StorageBucketConfig {
		bucket_name,
		endpoint,
		force_path_style: env_bool(&format!("S3_{upper}_USES_PATH_STYLE_BUCKET"), false),
		access_key_id: SecretString::from(access_key_id),
		secret_access_key: SecretString::from(secret_access_key),
	})
}

fn parse_body_limit(raw: &str) -> usize {
	let trimmed = raw.trim().to_lowercase();
	if trimmed.is_empty() {
		return 2 * 1024 * 1024;
	}
	if let Some(num) = trimmed.strip_suffix("mb") {
		if let Ok(v) = num.trim().parse::<usize>() {
			return v * 1024 * 1024;
		}
	}
	if let Some(num) = trimmed.strip_suffix("kb") {
		if let Ok(v) = num.trim().parse::<usize>() {
			return v * 1024;
		}
	}
	trimmed.parse::<usize>().unwrap_or(2 * 1024 * 1024)
}

impl Config {
	pub fn from_env() -> Self {
		let _ = dotenvy::dotenv();

		let db_connection_limit = env_opt("SQLX_MAX_CONNECTIONS")
			.and_then(|v| v.parse::<u32>().ok())
			.or_else(|| env_opt("DB_CONNECTION_LIMIT").and_then(|v| v.parse::<u32>().ok()))
			.unwrap_or(50);

		let db_min_connections = env_opt("SQLX_MIN_CONNECTIONS")
			.and_then(|v| v.parse::<u32>().ok())
			.unwrap_or(2);

		let redis_prefix = {
			let p = env_str("REDIS_PREFIX");
			if p.is_empty() {
				"modifold:".to_string()
			} else {
				p
			}
		};

		let redis_url = {
			let u = env_str("REDIS_URL");
			if u.is_empty() {
				"redis://127.0.0.1:6379".to_string()
			} else {
				u
			}
		};

		let rust_log = {
			let l = env_str("RUST_LOG");
			if l.is_empty() {
				"info,sqlx::query=warn".to_string()
			} else {
				l
			}
		};

		let staging = env_bool("STAGING", false);
		let log_format = {
			let f = env_str("LOG_FORMAT").to_lowercase();
			if f == "json" {
				"json".to_string()
			} else {
				"pretty".to_string()
			}
		};
		let sentry_environment = env_opt("SENTRY_ENVIRONMENT").unwrap_or_else(|| {
			if staging {
				"staging".to_string()
			} else {
				"production".to_string()
			}
		});
		let sentry_traces_sample_rate = env_opt("SENTRY_TRACES_SAMPLE_RATE")
			.and_then(|v| v.parse::<f32>().ok())
			.unwrap_or(0.05)
			.clamp(0.0, 1.0);

		Self {
			server_port: env_u64("SERVER_PORT", 4000) as u16,
			worker_health_port: env_u64("WORKER_HEALTH_PORT", 0) as u16,
			actix_workers: env_opt("ACTIX_WORKERS").and_then(|v| v.parse::<usize>().ok()).filter(|&n| n > 0),
			rust_log,
			log_format,
			sqlx_query_warn_ms: env_u64("SQLX_QUERY_WARN_MS", 500),
			sentry_dsn: env_opt_secret("SENTRY_DSN"),
			sentry_environment,
			sentry_traces_sample_rate,
			db_host: env_opt("DB_HOST").unwrap_or_else(|| "127.0.0.1".to_string()),
			db_port: env_u64("DB_PORT", 3306) as u16,
			db_user: env_str("DB_USER"),
			db_password: env_secret("DB_PASSWORD"),
			db_name: env_str("DB_NAME"),
			db_connection_limit,
			db_min_connections,
			db_queue_limit: env_u64("DB_QUEUE_LIMIT", 2000) as u32,
			clickhouse_url: env_opt("CLICKHOUSE_URL"),
			clickhouse_db: env_opt("CLICKHOUSE_DB"),
			clickhouse_user: env_opt("CLICKHOUSE_USER"),
			clickhouse_password: env_opt_secret("CLICKHOUSE_PASSWORD"),
			clickhouse_ip_hash_secret: env_secret("CLICKHOUSE_IP_HASH_SECRET"),
			clickhouse_max_open_connections: env_u64("CLICKHOUSE_MAX_OPEN_CONNECTIONS", 10) as usize,
			redis_url: SecretString::from(redis_url),
			redis_prefix,
			typesense_url: env_opt("TYPESENSE_URL"),
			typesense_api_key: env_opt_secret("TYPESENSE_API_KEY"),
			s3_public: parse_bucket("public"),
			s3_private: parse_bucket("private"),
			jwt_secret: env_secret("JWT_SECRET"),
			api_base: env_str("API_BASE"),
			frontend_base_raw: env_str("FRONTEND_BASE"),
			cloudflare_integration: env_bool("CLOUDFLARE_INTEGRATION", false),
			staging,
			rate_limit_enabled: env_bool("RATE_LIMIT_ENABLED", true),
			rate_limit_ignore_key: env_opt_secret("RATE_LIMIT_IGNORE_KEY"),
			rate_limit_rpm: env_u64("RATE_LIMIT_REQUESTS_PER_MINUTE", 300),
			rate_limit_burst: env_u64("RATE_LIMIT_BURST_SIZE", 120),
			rate_limit_projects_rpm: env_u64("RATE_LIMIT_PROJECTS_REQUESTS_PER_MINUTE", 120),
			rate_limit_projects_burst: env_u64("RATE_LIMIT_PROJECTS_BURST_SIZE", 40),
			rate_limit_imports_rpm: env_u64("RATE_LIMIT_IMPORTS_REQUESTS_PER_MINUTE", 12),
			rate_limit_imports_burst: env_u64("RATE_LIMIT_IMPORTS_BURST_SIZE", 6),
			github_client_id: env_str("GITHUB_CLIENT_ID"),
			github_client_secret: env_secret("GITHUB_CLIENT_SECRET"),
			discord_client_id: env_str("DISCORD_CLIENT_ID"),
			discord_client_secret: env_secret("DISCORD_CLIENT_SECRET"),
			hytale_client_id: env_str("HYTALE_CLIENT_ID"),
			hytale_client_secret: env_secret("HYTALE_CLIENT_SECRET"),
			hytale_redirect_uri: env_str("HYTALE_REDIRECT_URI"),
			telegram_bot_token: env_secret("TELEGRAM_BOT_TOKEN"),
			hcaptcha_secret: env_secret("HCAPTCHA_SECRET"),
			hcaptcha_site_key: env_str("HCAPTCHA_SITE_KEY"),
			smtp_host: env_str("SMTP_HOST"),
			smtp_port: env_u64("SMTP_PORT", 1127) as u16,
			smtp_secure: env_bool("SMTP_SECURE", true),
			smtp_user: env_str("SMTP_USER"),
			smtp_pass: env_secret("SMTP_PASS"),
			smtp_from: env_opt("SMTP_FROM").unwrap_or_else(|| "no-reply@modifold.com".to_string()),
			curseforge_api_key: env_secret("CURSEFORGE_API_KEY"),
			curseforge_hytale_game_id: env_u64("CURSEFORGE_HYTALE_GAME_ID", 0),
			curseforge_import_skip_ownership_verification: env_bool("CURSEFORGE_IMPORT_SKIP_OWNERSHIP_VERIFICATION", false),
			internal_downloads_secret: env_secret("INTERNAL_DOWNLOADS_SECRET"),
			beszel_analytics_token: env_secret("BESZEL_ANALYTICS_TOKEN"),
			download_page_origins: env_opt("DOWNLOAD_PAGE_ORIGINS").unwrap_or_else(|| "https://modifold.com".to_string()),
			download_dedupe_limit: env_u64("DOWNLOAD_DEDUPE_LIMIT", 1),
			argus_enabled: env_bool("ARGUS_ENABLED", false),
			argus_base_url: env_str("ARGUS_BASE_URL"),
			argus_callback_api_base: env_str("ARGUS_CALLBACK_API_BASE"),
			argus_shared_secret: env_secret("ARGUS_SHARED_SECRET"),
			argus_allowed_file_hosts: env_opt("ARGUS_ALLOWED_FILE_HOSTS").unwrap_or_else(|| "cdn.modifold.com".to_string()),
			argus_telegram_bot_token: env_secret("ARGUS_TELEGRAM_BOT_TOKEN"),
			argus_telegram_chat_id: env_str("ARGUS_TELEGRAM_CHAT_ID"),
			hytale_wiki_api_token: env_secret("HYTALE_WIKI_API_TOKEN"),
			hytale_modding_api_key: env_secret("HYTALE_MODDING_API_KEY"),
			max_body_bytes: parse_body_limit(&env_str("EXPRESS_BODY_LIMIT")),
		}
	}

	pub fn has_clickhouse(&self) -> bool {
		self.clickhouse_url.is_some()
			&& self.clickhouse_db.is_some()
			&& self.clickhouse_user.is_some()
			&& self.clickhouse_password.is_some()
	}

	pub fn has_typesense(&self) -> bool {
		self.typesense_url.is_some() && self.typesense_api_key.is_some()
	}
}