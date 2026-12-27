use crate::config::{Config, StorageBucketConfig};
use anyhow::{anyhow, Result};
use aws_credential_types::Credentials;
use aws_sdk_s3::{
	config::{BehaviorVersion, Region},
	presigning::PresigningConfig,
	primitives::ByteStream,
	types::{Delete, ObjectIdentifier},
	Client as S3Client,
};
use rand::RngCore;
use secrecy::ExposeSecret;
use std::path::Path;
use std::time::Duration;

pub const DEFAULT_PUBLIC_BASE: &str = "https://cdn.modifold.com";
pub const IMMUTABLE_CACHE_CONTROL: &str = "public, max-age=31536000, immutable";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageScope {
	Public,
	Private,
}

#[derive(Clone)]
pub struct BucketClient {
	pub name: String,
	pub client: S3Client,
}

#[derive(Clone)]
pub struct StorageClients {
	public: Option<BucketClient>,
	private: Option<BucketClient>,
}

fn build_bucket_client(cfg: &StorageBucketConfig) -> BucketClient {
	let creds = Credentials::new(
		cfg.access_key_id.expose_secret().to_string(),
		cfg.secret_access_key.expose_secret().to_string(),
		None,
		None,
		"modifold-env",
	);

	let s3_cfg = aws_sdk_s3::Config::builder()
		.behavior_version(BehaviorVersion::latest())
		.region(Region::new("auto"))
		.endpoint_url(&cfg.endpoint)
		.force_path_style(cfg.force_path_style)
		.credentials_provider(creds)
		.build();

	BucketClient {
		name: cfg.bucket_name.clone(),
		client: S3Client::from_conf(s3_cfg),
	}
}

impl StorageClients {
	pub fn from_config(config: &Config) -> Self {
		Self {
			public: config.s3_public.as_ref().map(build_bucket_client),
			private: config.s3_private.as_ref().map(build_bucket_client),
		}
	}

	pub fn validate_public(&self) -> Result<()> {
		if self.public.is_none() {
			return Err(anyhow!("S3 public storage is not fully configured"));
		}
		Ok(())
	}

	pub fn bucket(&self, scope: StorageScope) -> Result<&BucketClient> {
		match scope {
			StorageScope::Public => self
				.public
				.as_ref()
				.ok_or_else(|| anyhow!("S3 public storage is not fully configured")),
			StorageScope::Private => self
				.private
				.as_ref()
				.ok_or_else(|| anyhow!("S3 private storage is not fully configured")),
		}
	}

	pub async fn put_bytes(
		&self,
		scope: StorageScope,
		key: &str,
		bytes: Vec<u8>,
		content_type: Option<&str>,
		cache_control: Option<&str>,
	) -> Result<()> {
		let key = normalize_object_key(key)?;
		let bucket = self.bucket(scope)?;
		let mut req = bucket
			.client
			.put_object()
			.bucket(&bucket.name)
			.key(&key)
			.body(ByteStream::from(bytes));

		if let Some(ct) = content_type {
			req = req.content_type(ct);
		}
		if let Some(cc) = cache_control {
			req = req.cache_control(cc);
		}

		req.send().await?;
		Ok(())
	}

	pub async fn get_bytes(&self, scope: StorageScope, key: &str) -> Result<Vec<u8>> {
		let key = normalize_object_key(key)?;
		let bucket = self.bucket(scope)?;
		let out = bucket
			.client
			.get_object()
			.bucket(&bucket.name)
			.key(&key)
			.send()
			.await?;
		let data = out.body.collect().await?;
		Ok(data.into_bytes().to_vec())
	}

	pub async fn delete_object(&self, scope: StorageScope, key: &str) -> Result<()> {
		let key = normalize_object_key(key)?;
		let bucket = self.bucket(scope)?;
		bucket
			.client
			.delete_object()
			.bucket(&bucket.name)
			.key(&key)
			.send()
			.await?;
		Ok(())
	}

	pub async fn delete_objects(&self, scope: StorageScope, keys: &[String]) -> Result<()> {
		if keys.is_empty() {
			return Ok(());
		}
		let bucket = self.bucket(scope)?;
		let mut identifiers = Vec::with_capacity(keys.len());
		for k in keys {
			if let Ok(norm) = normalize_object_key(k) {
				if let Ok(id) = ObjectIdentifier::builder().key(norm).build() {
					identifiers.push(id);
				}
			}
		}
		for chunk in identifiers.chunks(1000) {
			let del = Delete::builder()
				.set_objects(Some(chunk.to_vec()))
				.quiet(true)
				.build()?;
			bucket
				.client
				.delete_objects()
				.bucket(&bucket.name)
				.delete(del)
				.send()
				.await?;
		}
		Ok(())
	}

	pub async fn list_prefix(&self, scope: StorageScope, prefix: &str) -> Result<Vec<String>> {
		let bucket = self.bucket(scope)?;
		let mut keys = Vec::new();
		let mut token: Option<String> = None;

		loop {
			let mut req = bucket
				.client
				.list_objects_v2()
				.bucket(&bucket.name)
				.prefix(prefix);
			if let Some(t) = token.take() {
				req = req.continuation_token(t);
			}
			let resp = req.send().await?;
			for obj in resp.contents() {
				if let Some(k) = obj.key() {
					keys.push(k.to_string());
				}
			}
			if resp.is_truncated() == Some(true) {
				token = resp.next_continuation_token().map(str::to_string);
			} else {
				break;
			}
		}

		Ok(keys)
	}

	pub async fn presign_get_url(
		&self,
		scope: StorageScope,
		key: &str,
		expires_secs: u64,
		response_content_disposition: Option<&str>,
	) -> Result<String> {
		let key = normalize_object_key(key)?;
		let bucket = self.bucket(scope)?;
		let mut req = bucket.client.get_object().bucket(&bucket.name).key(&key);
		if let Some(disp) = response_content_disposition {
			req = req.response_content_disposition(disp);
		}
		let presigning = PresigningConfig::expires_in(Duration::from_secs(expires_secs.max(1)))?;
		let presigned = req.presigned(presigning).await?;
		Ok(presigned.uri().to_string())
	}
}

pub fn normalize_object_key(value: &str) -> Result<String> {
	let cleaned = value.replace('\\', "/");
	let trimmed = cleaned.trim_start_matches('/');
	if trimmed.is_empty() || trimmed.contains('\0') {
		return Err(anyhow!("Invalid storage object key"));
	}
	let mut parts = Vec::new();
	for seg in trimmed.split('/') {
		if seg.is_empty() || seg == "." {
			continue;
		}
		if seg == ".." {
			return Err(anyhow!("Invalid storage object key"));
		}
		parts.push(seg);
	}
	if parts.is_empty() {
		return Err(anyhow!("Invalid storage object key"));
	}
	Ok(parts.join("/"))
}

pub fn build_safe_object_filename(value: &str) -> String {
	let base = Path::new(value)
		.file_name()
		.and_then(|s| s.to_str())
		.unwrap_or("file");
	let p = Path::new(base);
	let raw_stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
	let raw_ext = p.extension().and_then(|s| s.to_str()).unwrap_or("");

	let stem: String = raw_stem
		.chars()
		.map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' })
		.collect();
	let stem = stem.trim_matches(|c| matches!(c, '_' | '-' | '.'));
	let stem = if stem.is_empty() { "file" } else { stem };

	let ext: String = raw_ext
		.chars()
		.filter(|c| c.is_ascii_alphanumeric())
		.collect::<String>()
		.to_lowercase();

	let mut bytes = [0u8; 6];
	rand::thread_rng().fill_bytes(&mut bytes);
	let suffix = hex::encode(bytes);

	if ext.is_empty() {
		format!("{stem}_{suffix}")
	} else {
		format!("{stem}_{suffix}.{ext}")
	}
}

pub fn public_cdn_url(key: &str) -> String {
	let clean = key.trim_start_matches('/');
	format!("{DEFAULT_PUBLIC_BASE}/{clean}")
}