use crate::{clients::clickhouse::ClickHouseClient, config::Config};
use prometheus::{IntCounterVec, IntGauge, Opts, Registry};
use secrecy::ExposeSecret;
use serde::Serialize;
use sqlx::MySqlPool;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

const CHANNEL_CAPACITY: usize = 4096;
const FLUSH_BATCH_SIZE: usize = 250;
const FLUSH_INTERVAL: Duration = Duration::from_secs(3);

const REC_CHANNEL_CAPACITY: usize = 16_384;
const REC_FLUSH_BATCH_SIZE: usize = 1_000;
const REC_FLUSH_INTERVAL: Duration = Duration::from_secs(2);
const REC_MAX_PENDING_ROWS: usize = 16_384;
const REC_FAILURE_BACKOFF: Duration = Duration::from_secs(5);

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

#[derive(Clone, Debug, Serialize)]
pub struct RecommendationEventRow {
	pub day_utc: String,
	pub project_id: String,
	pub viewer: u64,
	pub seen: u8,
	pub clicked: u8,
}

#[derive(Clone)]
pub struct TelemetrySink {
	http_tx: mpsc::Sender<HttpRequestLogRow>,
	download_tx: mpsc::Sender<DownloadAuditRow>,
	rec_tx: mpsc::Sender<RecommendationEventRow>,
	downloads_total: IntCounterVec,
	rec_events_total: IntCounterVec,
}

/*
	collapse duplicate (day, project, viewer) events in memory before sending a batch to clickhouse
	returns false if the buffer is capped and the new key had to be dropped
*/
fn merge_recommendation_row(
	pending: &mut HashMap<(String, String, u64), (u8, u8)>,
	row: RecommendationEventRow,
	max_pending: usize,
) -> bool {
	let key = (row.day_utc, row.project_id, row.viewer);
	if let Some(flags) = pending.get_mut(&key) {
		flags.0 |= row.seen;
		flags.1 |= row.clicked;
		return true;
	}
	if pending.len() < max_pending {
		pending.insert(key, (row.seen, row.clicked));
		true
	} else {
		false
	}
}

async fn flush_recommendation_batch(
	ch: &ClickHouseClient,
	pending: &mut HashMap<(String, String, u64), (u8, u8)>,
	counter: &IntCounterVec,
) -> bool {
	if pending.is_empty() {
		return true;
	}

	let drained: Vec<((String, String, u64), (u8, u8))> = pending.drain().collect();
	let batch: Vec<RecommendationEventRow> = drained
		.iter()
		.map(|((day_utc, project_id, viewer), (seen, clicked))| RecommendationEventRow {
			day_utc: day_utc.clone(),
			project_id: project_id.clone(),
			viewer: *viewer,
			seen: *seen,
			clicked: *clicked,
		})
		.collect();

	match ch.insert_json_each_row("recommendation_events", &batch).await {
		Ok(()) => {
			counter.with_label_values(&["flushed"]).inc_by(batch.len() as u64);
			true
		}
		Err(_) => {
			counter.with_label_values(&["failed"]).inc_by(batch.len() as u64);
			for ((day_utc, project_id, viewer), (seen, clicked)) in drained {
				if !merge_recommendation_row(
					pending,
					RecommendationEventRow {
						day_utc,
						project_id,
						viewer,
						seen,
						clicked,
					},
					REC_MAX_PENDING_ROWS,
				) {
					counter.with_label_values(&["dropped"]).inc();
				}
			}
			false
		}
	}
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
		let rec_events_total = IntCounterVec::new(
			Opts::new(
				"cronus_recommendation_events_total",
				"Recommendation impression/click events handled by the ClickHouse sink",
			),
			&["outcome"],
		)
		.expect("valid counter");

		let _ = registry.register(Box::new(pool_total.clone()));
		let _ = registry.register(Box::new(pool_idle.clone()));
		let _ = registry.register(Box::new(pool_active.clone()));
		let _ = registry.register(Box::new(downloads_total.clone()));
		let _ = registry.register(Box::new(rec_events_total.clone()));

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
		let (rec_tx, mut rec_rx) = mpsc::channel::<RecommendationEventRow>(REC_CHANNEL_CAPACITY);

		let ch_for_logs = clickhouse.clone();
		tokio::spawn(async move {
			let Some(ch) = ch_for_logs else {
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

		/* dedicated task for recommendation events so bursts don't stall http/download logs */
		let rec_counter = rec_events_total.clone();
		tokio::spawn(async move {
			let Some(ch) = clickhouse else {
				while rec_rx.recv().await.is_some() {}
				return;
			};

			let mut backoff_until: Option<Instant> = None;
			let mut pending: HashMap<(String, String, u64), (u8, u8)> =
				HashMap::with_capacity(REC_FLUSH_BATCH_SIZE);
			let mut ticker = tokio::time::interval(REC_FLUSH_INTERVAL);
			ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

			loop {
				tokio::select! {
					maybe_row = rec_rx.recv() => {
						match maybe_row {
							Some(row) => {
								if !merge_recommendation_row(&mut pending, row, REC_MAX_PENDING_ROWS) {
									rec_counter.with_label_values(&["dropped"]).inc();
								}
								let can_flush = backoff_until.map_or(true, |until| Instant::now() >= until);
								if can_flush && pending.len() >= REC_FLUSH_BATCH_SIZE {
									if flush_recommendation_batch(&ch, &mut pending, &rec_counter).await {
										backoff_until = None;
									} else {
										backoff_until = Some(Instant::now() + REC_FAILURE_BACKOFF);
									}
								}
							}
							None => {
								let _ = flush_recommendation_batch(&ch, &mut pending, &rec_counter).await;
								break;
							}
						}
					}
					_ = ticker.tick() => {
						let can_flush = backoff_until.map_or(true, |until| Instant::now() >= until);
						if can_flush {
							if flush_recommendation_batch(&ch, &mut pending, &rec_counter).await {
								backoff_until = None;
							} else {
								backoff_until = Some(Instant::now() + REC_FAILURE_BACKOFF);
							}
						}
					}
				}
			}
		});

		Self {
			http_tx,
			download_tx,
			rec_tx,
			downloads_total,
			rec_events_total,
		}
	}

	pub fn record_http_request(&self, row: HttpRequestLogRow) {
		let _ = self.http_tx.try_send(row);
	}

	pub fn record_recommendation_event(&self, row: RecommendationEventRow) {
		match self.rec_tx.try_send(row) {
			Ok(()) => self.rec_events_total.with_label_values(&["enqueued"]).inc(),
			Err(_) => self.rec_events_total.with_label_values(&["dropped"]).inc(),
		}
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

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn merge_recommendation_row_dedupes_and_merges_flags() {
		let mut pending = HashMap::new();
		merge_recommendation_row(
			&mut pending,
			RecommendationEventRow {
				day_utc: "2026-12-29".into(),
				project_id: "p1".into(),
				viewer: 42,
				seen: 1,
				clicked: 0,
			},
			10,
		);
		merge_recommendation_row(
			&mut pending,
			RecommendationEventRow {
				day_utc: "2026-12-29".into(),
				project_id: "p1".into(),
				viewer: 42,
				seen: 0,
				clicked: 1,
			},
			10,
		);
		assert_eq!(pending.len(), 1);
		assert_eq!(pending.get(&("2026-12-29".into(), "p1".into(), 42)), Some(&(1, 1)));
	}

	#[test]
	fn merge_recommendation_row_respects_max_pending_cap() {
		let mut pending = HashMap::new();
		for viewer in 0..5u64 {
			merge_recommendation_row(
				&mut pending,
				RecommendationEventRow {
					day_utc: "2026-12-29".into(),
					project_id: "p1".into(),
					viewer,
					seen: 1,
					clicked: 0,
				},
				2,
			);
		}
		assert_eq!(pending.len(), 2);
	}
}