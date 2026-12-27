use crate::config::Config;
use anyhow::Result;
use chrono::{DateTime, NaiveDateTime, Utc};
use secrecy::ExposeSecret;
use serde_json::Value;
use sqlx::{
	mysql::{MySqlConnectOptions, MySqlPoolOptions, MySqlRow},
	ConnectOptions, MySqlPool, Row,
};
use std::time::Duration;
use tracing::log::LevelFilter;

pub async fn create_mysql_pool(config: &Config) -> Result<MySqlPool> {
	let options = MySqlConnectOptions::new()
		.host(&config.db_host)
		.port(config.db_port)
		.username(&config.db_user)
		.password(config.db_password.expose_secret())
		.database(&config.db_name)
		.log_statements(LevelFilter::Debug)
		.log_slow_statements(
			LevelFilter::Warn,
			Duration::from_millis(config.sqlx_query_warn_ms),
		);

	let pool = MySqlPoolOptions::new()
		.max_connections(config.db_connection_limit.max(1))
		.min_connections(config.db_min_connections.min(config.db_connection_limit.max(1)))
		.acquire_timeout(Duration::from_secs(10))
		.idle_timeout(Duration::from_secs(60))
		.connect_with(options)
		.await?;

	Ok(pool)
}

pub fn row_i64(row: &MySqlRow, col: &str) -> i64 {
	if let Ok(v) = row.try_get::<i64, _>(col) {
		return v;
	}
	if let Ok(v) = row.try_get::<u64, _>(col) {
		return v as i64;
	}
	if let Ok(v) = row.try_get::<i32, _>(col) {
		return i64::from(v);
	}
	if let Ok(v) = row.try_get::<u32, _>(col) {
		return i64::from(v);
	}
	if let Ok(v) = row.try_get::<i8, _>(col) {
		return i64::from(v);
	}
	if let Ok(v) = row.try_get::<f64, _>(col) {
		return v as i64;
	}
	if let Ok(v) = row.try_get::<sqlx::types::BigDecimal, _>(col) {
		let s = v.to_string();
		if let Ok(parsed) = s.split('.').next().unwrap_or("0").trim().parse::<i64>() {
			return parsed;
		}
	}
	if let Ok(v) = row.try_get::<String, _>(col) {
		if let Ok(parsed) = v.trim().parse::<i64>() {
			return parsed;
		}
		if let Ok(parsed) = v.trim().parse::<f64>() {
			return parsed as i64;
		}
	}
	if let Ok(v) = row.try_get::<Vec<u8>, _>(col) {
		if let Ok(s) = std::str::from_utf8(&v) {
			if let Ok(parsed) = s.trim().parse::<i64>() {
				return parsed;
			}
			if let Ok(parsed) = s.trim().parse::<f64>() {
				return parsed as i64;
			}
		}
	}
	0
}

pub fn row_opt_i64(row: &MySqlRow, col: &str) -> Option<i64> {
	if let Ok(v) = row.try_get::<Option<i64>, _>(col) {
		return v;
	}
	if let Ok(v) = row.try_get::<Option<u64>, _>(col) {
		return v.map(|x| x as i64);
	}
	if let Ok(v) = row.try_get::<Option<i32>, _>(col) {
		return v.map(i64::from);
	}
	if let Ok(v) = row.try_get::<Option<u32>, _>(col) {
		return v.map(i64::from);
	}
	if let Ok(Some(v)) = row.try_get::<Option<sqlx::types::BigDecimal>, _>(col) {
		let s = v.to_string();
		if let Ok(parsed) = s.split('.').next().unwrap_or("0").trim().parse::<i64>() {
			return Some(parsed);
		}
	}
	if let Ok(Some(v)) = row.try_get::<Option<String>, _>(col) {
		if let Ok(parsed) = v.trim().parse::<i64>() {
			return Some(parsed);
		}
	}
	if let Ok(Some(v)) = row.try_get::<Option<Vec<u8>>, _>(col) {
		if let Ok(s) = std::str::from_utf8(&v) {
			if let Ok(parsed) = s.trim().parse::<i64>() {
				return Some(parsed);
			}
		}
	}
	None
}

pub fn row_f64(row: &MySqlRow, col: &str) -> f64 {
	if let Ok(v) = row.try_get::<f64, _>(col) {
		return v;
	}
	if let Ok(v) = row.try_get::<f32, _>(col) {
		return f64::from(v);
	}
	if let Ok(v) = row.try_get::<sqlx::types::BigDecimal, _>(col) {
		if let Ok(parsed) = v.to_string().trim().parse::<f64>() {
			return parsed;
		}
	}
	row_i64(row, col) as f64
}

pub fn row_bool(row: &MySqlRow, col: &str) -> bool {
	if let Ok(v) = row.try_get::<bool, _>(col) {
		return v;
	}
	if let Ok(v) = row.try_get::<i8, _>(col) {
		return v != 0;
	}
	row_i64(row, col) != 0
}

pub fn row_opt_bool(row: &MySqlRow, col: &str) -> Option<bool> {
	if let Ok(v) = row.try_get::<Option<bool>, _>(col) {
		return v;
	}
	if let Ok(v) = row.try_get::<Option<i8>, _>(col) {
		return v.map(|x| x != 0);
	}
	None
}

pub fn row_str(row: &MySqlRow, col: &str) -> String {
	row_opt_str(row, col).unwrap_or_default()
}

pub fn row_opt_str(row: &MySqlRow, col: &str) -> Option<String> {
	if let Ok(v) = row.try_get::<Option<String>, _>(col) {
		return v;
	}
	if let Ok(v) = row.try_get::<Option<Vec<u8>>, _>(col) {
		return v.map(|b| String::from_utf8_lossy(&b).into_owned());
	}
	if let Ok(v) = row.try_get::<Option<i64>, _>(col) {
		return v.map(|n| n.to_string());
	}
	if let Ok(v) = row.try_get::<Option<u64>, _>(col) {
		return v.map(|n| n.to_string());
	}
	None
}

pub fn row_json(row: &MySqlRow, col: &str) -> Option<Value> {
	if let Ok(Some(v)) = row.try_get::<Option<Value>, _>(col) {
		return Some(v);
	}
	if let Ok(Some(s)) = row.try_get::<Option<String>, _>(col) {
		if let Ok(v) = serde_json::from_str::<Value>(&s) {
			return Some(v);
		}
	}
	None
}

pub fn row_opt_dt_utc(row: &MySqlRow, col: &str) -> Option<DateTime<Utc>> {
	if let Ok(Some(dt)) = row.try_get::<Option<DateTime<Utc>>, _>(col) {
		return Some(dt);
	}
	if let Ok(Some(ndt)) = row.try_get::<Option<NaiveDateTime>, _>(col) {
		return Some(DateTime::<Utc>::from_naive_utc_and_offset(ndt, Utc));
	}
	if let Some(s) = row_opt_str(row, col) {
		if let Ok(dt) = DateTime::parse_from_rfc3339(&s) {
			return Some(dt.with_timezone(&Utc));
		}
	}
	None
}

pub fn row_dt_iso(row: &MySqlRow, col: &str) -> Option<String> {
	if let Ok(Some(dt)) = row.try_get::<Option<DateTime<Utc>>, _>(col) {
		return Some(dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
	}
	if let Ok(Some(ndt)) = row.try_get::<Option<NaiveDateTime>, _>(col) {
		let dt = DateTime::<Utc>::from_naive_utc_and_offset(ndt, Utc);
		return Some(dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
	}
	row_opt_str(row, col)
}