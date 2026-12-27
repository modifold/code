use anyhow::{anyhow, Result};
use dashmap::DashMap;
use serde::Serialize;
use serde_json::Value;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone)]
pub struct ClickHouseClient {
	http: reqwest::Client,
	url: String,
	database: String,
	user: String,
	password: String,
	error_log_state: Arc<DashMap<String, (u64, u64)>>,
}

const ERROR_LOG_INTERVAL_MS: u64 = 30_000;

fn now_ms() -> u64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map(|d| d.as_millis() as u64)
		.unwrap_or(0)
}

impl ClickHouseClient {
	pub fn new(
		http: reqwest::Client,
		url: String,
		database: String,
		user: String,
		password: String,
	) -> Self {
		Self {
			http,
			url: url.trim_end_matches('/').to_string(),
			database,
			user,
			password,
			error_log_state: Arc::new(DashMap::new()),
		}
	}

	fn log_error(&self, operation: &str, table: Option<&str>, err: &str) {
		let now = now_ms();
		let mut entry = self
			.error_log_state
			.entry(operation.to_string())
			.or_insert((0, 0));
		if now.saturating_sub(entry.0) < ERROR_LOG_INTERVAL_MS {
			entry.1 += 1;
			return;
		}
		let suppressed = entry.1;
		entry.0 = now;
		entry.1 = 0;
		tracing::error!(
			operation,
			table = table.unwrap_or(""),
			suppressed_count = suppressed,
			error = err,
			"ClickHouse operation failed"
		);
	}

	pub async fn command(&self, query: &str) -> Result<()> {
		let resp = self
			.http
			.post(&self.url)
			.query(&[("database", self.database.as_str())])
			.basic_auth(&self.user, Some(&self.password))
			.body(query.to_string())
			.send()
			.await;

		match resp {
			Ok(r) if r.status().is_success() => Ok(()),
			Ok(r) => {
				let status = r.status();
				let body = r.text().await.unwrap_or_default();
				let msg = format!("ClickHouse HTTP {status}: {body}");
				self.log_error("command", None, &msg);
				Err(anyhow!(msg))
			}
			Err(e) => {
				self.log_error("command", None, &e.to_string());
				Err(e.into())
			}
		}
	}

	pub async fn query_json(&self, sql: &str) -> Result<Vec<Value>> {
		let full_sql = if sql.trim_end().to_uppercase().contains("FORMAT ") {
			sql.to_string()
		} else {
			format!("{sql} FORMAT JSON")
		};
		let resp = self
			.http
			.post(&self.url)
			.query(&[("database", self.database.as_str())])
			.basic_auth(&self.user, Some(&self.password))
			.body(full_sql)
			.send()
			.await;

		match resp {
			Ok(r) if r.status().is_success() => {
				let v: Value = r.json().await?;
				Ok(v.get("data").and_then(|d| d.as_array()).cloned().unwrap_or_default())
			}
			Ok(r) => {
				let status = r.status();
				let body = r.text().await.unwrap_or_default();
				let msg = format!("ClickHouse query HTTP {status}: {body}");
				self.log_error("query", None, &msg);
				Err(anyhow!(msg))
			}
			Err(e) => {
				self.log_error("query", None, &e.to_string());
				Err(e.into())
			}
		}
	}

	pub async fn insert_json_each_row<T: Serialize>(&self, table: &str, rows: &[T]) -> Result<()> {
		if rows.is_empty() {
			return Ok(());
		}
		let mut body = String::new();
		for row in rows {
			body.push_str(&serde_json::to_string(row)?);
			body.push('\n');
		}
		let query = format!("INSERT INTO {table} FORMAT JSONEachRow");
		let resp = self
			.http
			.post(&self.url)
			.query(&[
				("database", self.database.as_str()),
				("query", query.as_str()),
			])
			.basic_auth(&self.user, Some(&self.password))
			.body(body)
			.send()
			.await;

		match resp {
			Ok(r) if r.status().is_success() => Ok(()),
			Ok(r) => {
				let status = r.status();
				let text = r.text().await.unwrap_or_default();
				let msg = format!("ClickHouse insert HTTP {status}: {text}");
				self.log_error("insert", Some(table), &msg);
				Err(anyhow!(msg))
			}
			Err(e) => {
				self.log_error("insert", Some(table), &e.to_string());
				Err(e.into())
			}
		}
	}
}