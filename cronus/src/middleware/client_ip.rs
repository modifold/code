use crate::config::Config;
use actix_web::HttpRequest;
use std::net::IpAddr;

pub fn get_request_ip(req: &HttpRequest, config: &Config) -> Option<String> {
	if config.cloudflare_integration {
		if let Some(cf) = req.headers().get("cf-connecting-ip").and_then(|v| v.to_str().ok()) {
			let trimmed = cf.trim();
			if trimmed.parse::<IpAddr>().is_ok() {
				return Some(trimmed.trim_start_matches("::ffff:").to_string());
			}
		}
		if let Some(xff) = req.headers().get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
			if let Some(first) = xff.split(',').next().map(str::trim) {
				if first.parse::<IpAddr>().is_ok() {
					return Some(first.trim_start_matches("::ffff:").to_string());
				}
			}
		}
	}

	req.connection_info()
		.realip_remote_addr()
		.and_then(|raw| raw.split(':').next().or(Some(raw)))
		.and_then(|s| s.parse::<IpAddr>().ok().map(|_| s.trim_start_matches("::ffff:").to_string()))
		.or_else(|| req.peer_addr().map(|addr| addr.ip().to_string().trim_start_matches("::ffff:").to_string()))
}

pub fn get_request_country_code(req: &HttpRequest, config: &Config) -> Option<String> {
	if !config.cloudflare_integration {
		return None;
	}
	let raw = req.headers().get("cf-ipcountry")?.to_str().ok()?.trim().to_lowercase();
	if raw.len() == 2 && raw.chars().all(|c| c.is_ascii_lowercase()) {
		Some(raw)
	} else {
		None
	}
}