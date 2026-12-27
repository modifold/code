use crate::{
	clients::{
		clickhouse::ClickHouseClient, mail::Mailer, redis::RedisClient, storage::StorageClients,
		typesense::TypesenseClient,
	},
	config::Config,
	utils::telemetry::TelemetrySink,
};
use dashmap::DashMap;
use prometheus::Registry;
use serde_json::Value;
use sqlx::MySqlPool;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::Notify;

#[derive(Clone)]
pub struct SingleFlightCache {
	inflight: Arc<DashMap<String, Arc<Notify>>>,
	local_values: Arc<DashMap<String, (Instant, Value)>>,
}

impl SingleFlightCache {
	pub fn new() -> Self {
		Self {
			inflight: Arc::new(DashMap::new()),
			local_values: Arc::new(DashMap::new()),
		}
	}

	pub fn get_cached(&self, key: &str) -> Option<Value> {
		if let Some(entry) = self.local_values.get(key) {
			if Instant::now() < entry.0 {
				return Some(entry.1.clone());
			}
		}
		None
	}

	pub fn set_cached(&self, key: &str, value: Value, ttl: std::time::Duration) {
		self.local_values.insert(key.to_string(), (Instant::now() + ttl, value));
	}

	pub fn invalidate(&self, key: &str) {
		self.local_values.remove(key);
	}

	pub fn invalidate_prefix(&self, prefix: &str) {
		let keys: Vec<String> = self
			.local_values
			.iter()
			.filter(|e| e.key().starts_with(prefix))
			.map(|e| e.key().clone())
			.collect();
		for k in keys {
			self.local_values.remove(&k);
		}
	}

	pub fn inflight_map(&self) -> &DashMap<String, Arc<Notify>> {
		&self.inflight
	}
}

impl Default for SingleFlightCache {
	fn default() -> Self {
		Self::new()
	}
}

#[derive(Clone)]
pub struct AppState {
	pub config: Arc<Config>,
	pub db: MySqlPool,
	pub redis: RedisClient,
	pub clickhouse: Option<ClickHouseClient>,
	pub typesense: TypesenseClient,
	pub storage: StorageClients,
	pub mailer: Option<Mailer>,
	pub http: reqwest::Client,
	pub single_flight: SingleFlightCache,
	pub telemetry: TelemetrySink,
	pub metrics_registry: Registry,
	pub started_at: Instant,
}

impl AppState {
	#[allow(clippy::too_many_arguments)]
	pub fn new(
		config: Arc<Config>,
		db: MySqlPool,
		redis: RedisClient,
		clickhouse: Option<ClickHouseClient>,
		typesense: TypesenseClient,
		storage: StorageClients,
		mailer: Option<Mailer>,
		http: reqwest::Client,
		telemetry: TelemetrySink,
		metrics_registry: Registry,
	) -> Self {
		Self {
			config,
			db,
			redis,
			clickhouse,
			typesense,
			storage,
			mailer,
			http,
			single_flight: SingleFlightCache::new(),
			telemetry,
			metrics_registry,
			started_at: Instant::now(),
		}
	}
}