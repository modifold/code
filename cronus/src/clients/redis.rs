use anyhow::{anyhow, Result};
use dashmap::DashMap;
use redis::aio::ConnectionManager;
use std::sync::{
	atomic::{AtomicU64, Ordering},
	Arc,
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone)]
pub struct RedisClient {
	manager: Option<ConnectionManager>,
	prefix: String,
	unavailable_until_ms: Arc<AtomicU64>,
	last_error_logs: Arc<DashMap<String, (u64, u64)>>,
}

const BACKOFF_MS: u64 = 1_000;
const ERROR_LOG_INTERVAL_MS: u64 = 30_000;

fn now_ms() -> u64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map(|d| d.as_millis() as u64)
		.unwrap_or(0)
}

impl RedisClient {
	pub async fn connect(url: &str, prefix: String) -> Self {
		let manager = match redis::Client::open(url) {
			Ok(client) => match tokio::time::timeout(Duration::from_secs(2), ConnectionManager::new(client)).await {
				Ok(Ok(mgr)) => Some(mgr),
				Ok(Err(err)) => {
					tracing::warn!(error = %err, "Redis initial connection failed; operating in degraded mode");
					None
				}
				Err(_) => {
					tracing::warn!("Redis initial connection timed out; operating in degraded mode");
					None
				}
			},
			Err(err) => {
				tracing::warn!(error = %err, "Invalid Redis URL; operating in degraded mode");
				None
			}
		};

		Self {
			manager,
			prefix,
			unavailable_until_ms: Arc::new(AtomicU64::new(0)),
			last_error_logs: Arc::new(DashMap::new()),
		}
	}

	pub fn prefixed(&self, key: &str) -> String {
		if self.prefix.is_empty() {
			key.to_string()
		} else {
			format!("{}{}", self.prefix, key)
		}
	}

	fn log_error(&self, op: &str, err: &str) {
		let now = now_ms();
		let mut entry = self.last_error_logs.entry(op.to_string()).or_insert((0, 0));
		if now.saturating_sub(entry.0) < ERROR_LOG_INTERVAL_MS {
			entry.1 += 1;
			return;
		}
		let suppressed = entry.1;
		entry.0 = now;
		entry.1 = 0;
		tracing::warn!(
			event = "dependency_unavailable",
			operation = op,
			suppressed_count = suppressed,
			error = err,
			"Redis operation unavailable"
		);
	}

	fn conn(&self) -> Result<ConnectionManager> {
		let now = now_ms();
		if now < self.unavailable_until_ms.load(Ordering::Relaxed) {
			return Err(anyhow!("Redis is temporarily unavailable"));
		}
		self.manager
			.clone()
			.ok_or_else(|| anyhow!("Redis connection is not initialized"))
	}

	fn mark_ok(&self) {
		self.unavailable_until_ms.store(0, Ordering::Relaxed);
	}

	fn mark_err(&self, op: &str, err: &dyn std::fmt::Display) {
		let until = now_ms().saturating_add(BACKOFF_MS);
		self.unavailable_until_ms.store(until, Ordering::Relaxed);
		self.log_error(op, &err.to_string());
	}

	pub async fn get_bytes(&self, key: &str) -> Result<Option<Vec<u8>>> {
		let mut conn = self.conn()?;
		let full_key = self.prefixed(key);
		match redis::cmd("GET").arg(&full_key).query_async::<Option<Vec<u8>>>(&mut conn).await {
			Ok(val) => {
				self.mark_ok();
				Ok(val)
			}
			Err(err) => {
				self.mark_err("get", &err);
				Err(err.into())
			}
		}
	}

	pub async fn get(&self, key: &str) -> Result<Option<String>> {
		let mut conn = self.conn()?;
		let full_key = self.prefixed(key);
		match redis::cmd("GET").arg(&full_key).query_async::<Option<String>>(&mut conn).await {
			Ok(val) => {
				self.mark_ok();
				Ok(val)
			}
			Err(err) => {
				self.mark_err("get", &err);
				Err(err.into())
			}
		}
	}

	pub async fn get_del(&self, key: &str) -> Result<Option<Vec<u8>>> {
		let mut conn = self.conn()?;
		let full_key = self.prefixed(key);
		match redis::cmd("GETDEL").arg(&full_key).query_async::<Option<Vec<u8>>>(&mut conn).await {
			Ok(val) => {
				self.mark_ok();
				Ok(val)
			}
			Err(err) => {
				self.mark_err("getAndDelete", &err);
				Err(err.into())
			}
		}
	}

	pub async fn set_ex(&self, key: &str, value: &[u8], expires_seconds: u64, only_if_absent: bool) -> Result<bool> {
		let mut conn = self.conn()?;
		let full_key = self.prefixed(key);
		let mut cmd = redis::cmd("SET");
		cmd.arg(&full_key).arg(value).arg("EX").arg(expires_seconds.max(1));
		if only_if_absent {
			cmd.arg("NX");
		}
		match cmd.query_async::<Option<String>>(&mut conn).await {
			Ok(res) => {
				self.mark_ok();
				Ok(res.is_some())
			}
			Err(err) => {
				self.mark_err("set", &err);
				Err(err.into())
			}
		}
	}

	pub async fn set_px(&self, key: &str, value: &[u8], expires_ms: u64, only_if_absent: bool) -> Result<bool> {
		let mut conn = self.conn()?;
		let full_key = self.prefixed(key);
		let mut cmd = redis::cmd("SET");
		cmd.arg(&full_key).arg(value).arg("PX").arg(expires_ms.max(1));
		if only_if_absent {
			cmd.arg("NX");
		}
		match cmd.query_async::<Option<String>>(&mut conn).await {
			Ok(res) => {
				self.mark_ok();
				Ok(res.is_some())
			}
			Err(err) => {
				self.mark_err("set", &err);
				Err(err.into())
			}
		}
	}

	pub async fn eval_rate_limit(
		&self,
		script: &str,
		key: &str,
		now_ms_val: i64,
		emission_interval_ms: i64,
		burst_size: i64,
		expiry_seconds: i64,
	) -> Result<Vec<i64>> {
		let mut conn = self.conn()?;
		let full_key = self.prefixed(key);
		let res = redis::Script::new(script)
			.key(full_key)
			.arg(now_ms_val)
			.arg(emission_interval_ms)
			.arg(burst_size)
			.arg(expiry_seconds)
			.invoke_async::<Vec<i64>>(&mut conn)
			.await;

		match res {
			Ok(vals) => {
				self.mark_ok();
				Ok(vals)
			}
			Err(err) => {
				self.mark_err("eval", &err);
				Err(err.into())
			}
		}
	}

	pub async fn scan_and_unlink(&self, pattern: &str, count: usize) -> Result<usize> {
		let mut conn = self.conn()?;
		let full_pattern = self.prefixed(pattern);
		let mut cursor: u64 = 0;
		let mut unlinked = 0usize;

		loop {
			let (next_cursor, keys): (u64, Vec<String>) = redis::cmd("SCAN")
				.arg(cursor)
				.arg("MATCH")
				.arg(&full_pattern)
				.arg("COUNT")
				.arg(count)
				.query_async(&mut conn)
				.await?;

			if !keys.is_empty() {
				let mut cmd = redis::cmd("UNLINK");
				for k in &keys {
					cmd.arg(k);
				}
				let n: usize = cmd.query_async(&mut conn).await.unwrap_or(0);
				unlinked += n;
			}

			cursor = next_cursor;
			if cursor == 0 {
				break;
			}
		}

		self.mark_ok();
		Ok(unlinked)
	}
}