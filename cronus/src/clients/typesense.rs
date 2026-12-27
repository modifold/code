use anyhow::{anyhow, Result};
use serde_json::Value;

#[derive(Clone)]
pub struct TypesenseClient {
	http: reqwest::Client,
	base_url: Option<String>,
	api_key: Option<String>,
}

impl TypesenseClient {
	pub fn new(http: reqwest::Client, base_url: Option<String>, api_key: Option<String>) -> Self {
		Self {
			http,
			base_url: base_url.map(|u| u.trim_end_matches('/').to_string()),
			api_key,
		}
	}

	pub fn is_configured(&self) -> bool {
		self.base_url.is_some() && self.api_key.is_some()
	}

	fn auth_pair(&self) -> Result<(&str, &str)> {
		match (self.base_url.as_deref(), self.api_key.as_deref()) {
			(Some(u), Some(k)) => Ok((u, k)),
			_ => Err(anyhow!("Typesense is not configured")),
		}
	}

	pub async fn get_collection(&self, name: &str) -> Result<Option<Value>> {
		let (base, key) = self.auth_pair()?;
		let resp = self
			.http
			.get(format!("{base}/collections/{name}"))
			.header("X-TYPESENSE-API-KEY", key)
			.send()
			.await?;
		if resp.status().as_u16() == 404 {
			return Ok(None);
		}
		if !resp.status().is_success() {
			let status = resp.status();
			let text = resp.text().await.unwrap_or_default();
			return Err(anyhow!("Typesense get_collection {status}: {text}"));
		}
		Ok(Some(resp.json().await?))
	}

	pub async fn create_collection(&self, schema: &Value) -> Result<Value> {
		let (base, key) = self.auth_pair()?;
		let resp = self
			.http
			.post(format!("{base}/collections"))
			.header("X-TYPESENSE-API-KEY", key)
			.json(schema)
			.send()
			.await?;
		if !resp.status().is_success() {
			let status = resp.status();
			let text = resp.text().await.unwrap_or_default();
			return Err(anyhow!("Typesense create_collection {status}: {text}"));
		}
		Ok(resp.json().await?)
	}

	pub async fn delete_collection(&self, name: &str) -> Result<()> {
		let (base, key) = self.auth_pair()?;
		let resp = self
			.http
			.delete(format!("{base}/collections/{name}"))
			.header("X-TYPESENSE-API-KEY", key)
			.send()
			.await?;
		if resp.status().as_u16() == 404 || resp.status().is_success() {
			return Ok(());
		}
		let status = resp.status();
		let text = resp.text().await.unwrap_or_default();
		Err(anyhow!("Typesense delete_collection {status}: {text}"))
	}

	pub async fn upsert_document(&self, collection: &str, doc: &Value) -> Result<()> {
		let (base, key) = self.auth_pair()?;
		let resp = self
			.http
			.post(format!("{base}/collections/{collection}/documents?action=upsert"))
			.header("X-TYPESENSE-API-KEY", key)
			.json(doc)
			.send()
			.await?;
		if !resp.status().is_success() {
			let status = resp.status();
			let text = resp.text().await.unwrap_or_default();
			return Err(anyhow!("Typesense upsert_document {status}: {text}"));
		}
		Ok(())
	}

	pub async fn delete_document(&self, collection: &str, id: &str) -> Result<()> {
		let (base, key) = self.auth_pair()?;
		let resp = self
			.http
			.delete(format!("{base}/collections/{collection}/documents/{id}"))
			.header("X-TYPESENSE-API-KEY", key)
			.send()
			.await?;
		if resp.status().as_u16() == 404 || resp.status().is_success() {
			return Ok(());
		}
		let status = resp.status();
		let text = resp.text().await.unwrap_or_default();
		Err(anyhow!("Typesense delete_document {status}: {text}"))
	}

	pub async fn import_jsonl(&self, collection: &str, docs: &[Value]) -> Result<String> {
		if docs.is_empty() {
			return Ok(String::new());
		}
		let (base, key) = self.auth_pair()?;
		let mut body = String::new();
		for doc in docs {
			body.push_str(&serde_json::to_string(doc)?);
			body.push('\n');
		}
		let resp = self
			.http
			.post(format!("{base}/collections/{collection}/documents/import?action=upsert"))
			.header("X-TYPESENSE-API-KEY", key)
			.header("Content-Type", "text/plain")
			.body(body)
			.send()
			.await?;
		if !resp.status().is_success() {
			let status = resp.status();
			let text = resp.text().await.unwrap_or_default();
			return Err(anyhow!("Typesense import_jsonl {status}: {text}"));
		}
		Ok(resp.text().await?)
	}

	pub async fn search(&self, collection: &str, params: &[(&str, String)]) -> Result<Value> {
		let (base, key) = self.auth_pair()?;
		let resp = self
			.http
			.get(format!("{base}/collections/{collection}/documents/search"))
			.header("X-TYPESENSE-API-KEY", key)
			.query(params)
			.send()
			.await?;
		if !resp.status().is_success() {
			let status = resp.status();
			let text = resp.text().await.unwrap_or_default();
			return Err(anyhow!("Typesense search {status}: {text}"));
		}
		Ok(resp.json().await?)
	}
}