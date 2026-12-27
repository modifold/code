use crate::{clients::clickhouse::ClickHouseClient, config::Config};
use prometheus::{IntCounterVec, IntGauge, Opts, Registry};
use secrecy::ExposeSecret;
use serde::Serialize;
use sqlx::MySqlPool;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

const CHANNEL_CAPACITY: usize = 4096;
const FLUSH_BATCH_SIZE: usize = 250;
const FLUSH_INTERVAL: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, Serialize)]
pub struct HttpRequestLogRow {
	pub ts: String,
	pub request_id: String,
	pub method: String,
	pub route: String,
	pub path: String,
	pub status: u16,
	pub duration_ms: f64,
	pub country: String,
	pub client_ip: String,
	pub user_agent: String,
	pub referer: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct DownloadAuditRow {
	pub ts: String,
	pub project_id: String,
	pub project_slug: String,
	pub version_id: String,
	pub country: String,
	pub client_ip: String,
	pub user_agent: String,
	pub referer: String,
	pub counted: u8,
	pub reason: String,
	pub source: String,
}

#[derive(Clone)]
pub struct TelemetrySink {
	http_tx: mpsc::Sender<HttpRequestLogRow>,
	download_tx: mpsc::Sender<DownloadAuditRow>,
	downloads_total: IntCounterVec,
}

impl TelemetrySink {
	pub fn start(
		clickhouse: Option<ClickHouseClient>,
		db: MySqlPool,
		registry: &Registry,
	) -> Self {
		let pool_total = IntGauge::new(
			"cronus_db_pool_connections",
			"Total MySQL connections currently in the sqlx pool",
		)
		.expect("valid gauge");
		let pool_idle = IntGauge::new(
			"cronus_db_pool_idle",
			"Idle MySQL connections in the sqlx pool",
		)
		.expect("valid gauge");
		let pool_active = IntGauge::new(
			"cronus_db_pool_active",
			"Active MySQL connections in use in the sqlx pool",
		)
		.expect("valid gauge");
		let downloads_total = IntCounterVec::new(
			Opts::new(
				"cronus_downloads_total",
				"Total download requests processed by source, outcome, and country",
			),
			&["source", "counted", "country"],
		)
		.expect("valid counter");

		let _ = registry.register(Box::new(pool_total.clone()));
		let _ = registry.register(Box::new(pool_idle.clone()));
		let _ = registry.register(Box::new(pool_active.clone()));
		let _ = registry.register(Box::new(downloads_total.clone()));

		tokio::spawn(async move {
			let mut interval = tokio::time::interval(Duration::from_secs(5));
			loop {
				interval.tick().await;
				let total = db.size() as i64;
				let idle = db.num_idle() as i64;
				pool_total.set(total);
				pool_idle.set(idle);
				pool_active.set((total - idle).max(0));
			}
		});

		let (http_tx, mut http_rx) = mpsc::channel::<HttpRequestLogRow>(CHANNEL_CAPACITY);
		let (download_tx, mut download_rx) = mpsc::channel::<DownloadAuditRow>(CHANNEL_CAPACITY);

		tokio::spawn(async move {
			let Some(ch) = clickhouse else {
				while http_rx.recv().await.is_some() {}
				return;
			};

			let _ = ch
				.command(
					"CREATE TABLE IF NOT EXISTS http_request_logs (\
						ts DateTime64(3, 'UTC'), \
						request_id String, \
						method LowCardinality(String), \
						route LowCardinality(String), \
						path String, \
						status UInt16, \
						duration_ms Float64, \
						country LowCardinality(String), \
						client_ip String, \
						user_agent String, \
						referer String\
					) ENGINE = MergeTree() \
					ORDER BY (ts, route, status) \
					TTL toDateTime(ts) + INTERVAL 30 DAY",
				)
				.await;

			let _ = ch
				.command(
					"CREATE TABLE IF NOT EXISTS download_audit_logs (\
						ts DateTime64(3, 'UTC'), \
						project_id String, \
						project_slug LowCardinality(String), \
						version_id String, \
						country LowCardinality(String), \
						client_ip String, \
						user_agent String, \
						referer String, \
						counted UInt8, \
						reason LowCardinality(String), \
						source LowCardinality(String)\
					) ENGINE = MergeTree() \
					ORDER BY (ts, project_slug, country, client_ip) \
					TTL toDateTime(ts) + INTERVAL 90 DAY",
				)
				.await;

			let mut http_buf = Vec::with_capacity(FLUSH_BATCH_SIZE);
			let mut dl_buf = Vec::with_capacity(FLUSH_BATCH_SIZE);
			let mut ticker = tokio::time::interval(FLUSH_INTERVAL);
			loop {
				tokio::select! {
					maybe_row = http_rx.recv() => {
						match maybe_row {
							Some(row) => {
								http_buf.push(row);
								if http_buf.len() >= FLUSH_BATCH_SIZE {
									let batch = std::mem::take(&mut http_buf);
									let _ = ch.insert_json_each_row("http_request_logs", &batch).await;
								}
							}
							None => break,
						}
					}
					maybe_dl = download_rx.recv() => {
						match maybe_dl {
							Some(row) => {
								dl_buf.push(row);
								if dl_buf.len() >= FLUSH_BATCH_SIZE {
									let batch = std::mem::take(&mut dl_buf);
									let _ = ch.insert_json_each_row("download_audit_logs", &batch).await;
								}
							}
							None => break,
						}
					}
					_ = ticker.tick() => {
						if !http_buf.is_empty() {
							let batch = std::mem::take(&mut http_buf);
							let _ = ch.insert_json_each_row("http_request_logs", &batch).await;
						}
						if !dl_buf.is_empty() {
							let batch = std::mem::take(&mut dl_buf);
							let _ = ch.insert_json_each_row("download_audit_logs", &batch).await;
						}
					}
				}
			}
		});

		Self {
			http_tx,
			download_tx,
			downloads_total,
		}
	}

	pub fn record_http_request(&self, row: HttpRequestLogRow) {
		let _ = self.http_tx.try_send(row);
	}

	pub fn record_download_audit(&self, row: DownloadAuditRow) {
		let counted_label = if row.counted == 1 { "true" } else { "false" };
		let country_label = if row.country.is_empty() {
			"XX"
		} else {
			row.country.as_str()
		};
		self.downloads_total
			.with_label_values(&[row.source.as_str(), counted_label, country_label])
			.inc();
		let _ = self.download_tx.try_send(row);
	}
}

pub fn init_sentry(config: &Config) -> Option<sentry::ClientInitGuard> {
	let dsn = config
		.sentry_dsn
		.as_ref()
		.map(ExposeSecret::expose_secret)
		.map(str::trim)
		.filter(|s| !s.is_empty())?;

	let guard = sentry::init((
		dsn,
		sentry::ClientOptions {
			release: sentry::release_name!(),
			environment: Some(config.sentry_environment.clone().into()),
			traces_sample_rate: config.sentry_traces_sample_rate,
			send_default_pii: false,
			before_send: Some(Arc::new(|mut event| {
				if let Some(ref mut req) = event.request {
					for key in [
						"authorization",
						"cookie",
						"x-internal-secret",
						"x-ratelimit-key",
					] {
						req.headers.remove(key);
					}
				}
				Some(event)
			})),
			..Default::default()
		},
	));

	if guard.is_enabled() {
		tracing::info!(
			environment = %config.sentry_environment,
			"Sentry error reporting initialized"
		);
		Some(guard)
	} else {
		None
	}
}