use crate::{
	clients::storage::{StorageClients, StorageScope},
	error::AppError,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};
use zip::ZipArchive;

pub const MAX_ARCHIVE_BYTES: usize = 512 * 1024 * 1024;
const MAX_ENTRIES: usize = 30_000;
const MAX_REFERENCE_DOCUMENT_BYTES: usize = 1024 * 1024;
const MAX_REFERENCE_DOCUMENTS: usize = 240;
const MAX_ICON_ASSETS: usize = 72;
const MAX_TEXTURE_OVERRIDES: usize = 240;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IconAssetItem {
	pub id: String,
	pub kind: String,
	pub name: String,
	pub model_path: String,
	pub texture_path: String,
	pub thumbnail_path: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TextureOverrideItem {
	pub id: String,
	pub name: String,
	pub texture_path: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IconArchiveInspection {
	pub assets: Vec<IconAssetItem>,
	#[serde(rename = "textureOverrides")]
	pub texture_overrides: Vec<TextureOverrideItem>,
	pub entries: HashSet<String>,
	pub stats_models: usize,
	pub stats_textures: usize,
}

pub fn normalize_archive_entry(value: &str) -> Option<String> {
	let cleaned = value.replace('\\', "/");
	let trimmed = cleaned.trim_start_matches('/');
	if trimmed.is_empty() || trimmed.contains('\0') {
		return None;
	}
	let mut parts = Vec::new();
	for seg in trimmed.split('/') {
		if seg.is_empty() || seg == "." {
			continue;
		}
		if seg == ".." {
			return None;
		}
		parts.push(seg);
	}
	if parts.is_empty() {
		None
	} else {
		Some(parts.join("/"))
	}
}

pub async fn download_archive_bytes(
	storage: &StorageClients,
	scope: StorageScope,
	key: &str,
) -> Result<Vec<u8>, AppError> {
	let bytes = storage
		.get_bytes(scope, key)
		.await
		.map_err(|_| AppError::not_found("Archive not found"))?;
	if bytes.len() > MAX_ARCHIVE_BYTES {
		return Err(AppError::bad_request("Archive exceeds byte limit"));
	}
	Ok(bytes)
}

pub fn list_zip_entries_from_bytes(bytes: &[u8]) -> Result<Vec<String>, AppError> {
	let mut archive = ZipArchive::new(Cursor::new(bytes))
		.map_err(|_| AppError::bad_request("Invalid zip archive"))?;
	if archive.len() > MAX_ENTRIES {
		return Err(AppError::bad_request("Archive contains too many entries"));
	}
	let mut seen = HashSet::new();
	let mut dups = HashSet::new();
	let mut raw_entries = Vec::with_capacity(archive.len());
	for i in 0..archive.len() {
		if let Ok(file) = archive.by_index(i) {
			let name = file.name().to_string();
			if !seen.insert(name.clone()) {
				dups.insert(name.clone());
			}
			raw_entries.push(name);
		}
	}
	Ok(raw_entries
		.into_iter()
		.filter(|e| !dups.contains(e) && !e.starts_with('-') && !e.contains('\0'))
		.collect())
}

pub fn read_zip_entry_from_bytes(
	bytes: &[u8],
	entry_name: &str,
	max_bytes: usize,
) -> Result<Vec<u8>, AppError> {
	let mut archive = ZipArchive::new(Cursor::new(bytes))
		.map_err(|_| AppError::bad_request("Invalid zip archive"))?;
	let mut file = archive
		.by_name(entry_name)
		.map_err(|_| AppError::not_found("Archive entry not found"))?;
	if file.size() as usize > max_bytes {
		return Err(AppError::bad_request("Archive entry exceeds byte limit"));
	}
	let mut out = Vec::with_capacity(file.size().min(max_bytes as u64) as usize);
	let mut handle = (&mut file).take((max_bytes + 1) as u64);
	handle
		.read_to_end(&mut out)
		.map_err(|_| AppError::internal("Failed to read archive entry"))?;
	if out.len() > max_bytes {
		return Err(AppError::bad_request("Archive entry exceeds byte limit"));
	}
	Ok(out)
}

pub fn humanize_asset_name(value: &str) -> String {
	let base = value.rsplit('/').next().unwrap_or(value);
	let stem = match base.rfind('.') {
		Some(idx) => &base[..idx],
		None => base,
	};
	let mut s = stem.to_string();
	for prefix in ["SSJP_", "JPT_", "HT_", "Hytale_", "ssjp_", "jpt_", "ht_", "hytale_"] {
		if let Some(rest) = s.strip_prefix(prefix) {
			s = rest.to_string();
			break;
		}
	}
	for suffix in ["_Textures", "_Texture", "_textures", "_texture"] {
		if let Some(rest) = s.strip_suffix(suffix) {
			s = rest.to_string();
			break;
		}
	}
	let replaced = s.replace('_', " ");
	let mut out = String::new();
	let chars: Vec<char> = replaced.chars().collect();
	for (i, &c) in chars.iter().enumerate() {
		if i > 0 && c.is_ascii_uppercase() && (chars[i - 1].is_ascii_lowercase() || chars[i - 1].is_ascii_digit()) {
			out.push(' ');
		}
		out.push(c);
	}
	out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_renderable_asset_path(entry: &str) -> bool {
	let lower = entry.to_lowercase();
	let starts_common = lower.starts_with("common/blocks/")
		|| lower.starts_with("common/blocktextures/")
		|| lower.starts_with("common/characters/")
		|| lower.starts_with("common/items/")
		|| lower.starts_with("common/npc/")
		|| lower.starts_with("common/resources/");
	starts_common && !lower.contains("/icons/") && !lower.contains("/icon/") && !lower.starts_with("icons/")
}

fn is_primary_texture_path(entry: &str) -> bool {
	let fname = entry.rsplit('/').next().unwrap_or("").to_lowercase();
	fname != "empty.png" && !fname.starts_with("eye_") && !fname.starts_with("eyes_") && !fname.starts_with("eye-") && !fname.starts_with("eyes-")
}

fn comparable_name(value: &str) -> String {
	let h = humanize_asset_name(value).to_lowercase();
	h.split_whitespace()
		.filter(|w| !matches!(*w, "model" | "texture" | "textures" | "mesh" | "icon" | "generated" | "old" | "off" | "on"))
		.collect::<Vec<_>>()
		.join(" ")
}

fn name_tokens(value: &str) -> HashSet<String> {
	comparable_name(value)
		.split_whitespace()
		.filter(|w| w.len() > 2)
		.map(str::to_string)
		.collect()
}

fn texture_score(model_entry: &str, texture_entry: &str) -> i32 {
	let m_stem = model_entry.strip_suffix(".blockymodel").unwrap_or(model_entry).to_lowercase();
	let t_stem = texture_entry.strip_suffix(".png").unwrap_or(texture_entry).to_lowercase();
	let m_dir = model_entry.rsplit_once('/').map(|(d, _)| d).unwrap_or("").to_lowercase();
	let t_dir = texture_entry.rsplit_once('/').map(|(d, _)| d).unwrap_or("").to_lowercase();
	let m_name = comparable_name(model_entry);
	let t_name = comparable_name(texture_entry);
	let mut score = 0;

	if t_stem == m_stem {
		score += 320;
	}
	if t_stem == format!("{m_stem}_texture") || t_stem == format!("{m_stem}_textures") {
		score += 340;
	}
	if !m_name.is_empty() && m_name == t_name {
		score += 260;
	}
	if !m_name.is_empty() && m_name.replace(' ', "") == t_name.replace(' ', "") {
		score += 250;
	}
	if t_dir == m_dir {
		score += 80;
	} else if !m_dir.is_empty() && t_dir.starts_with(&format!("{m_dir}/")) {
		score += 48;
	}

	let m_toks = name_tokens(model_entry);
	let t_toks = name_tokens(texture_entry);
	let shared = m_toks.intersection(&t_toks).count() as i32;
	if shared > 0 {
		score += shared * 42;
		let denom = m_toks.len().max(t_toks.len()).max(1) as f32;
		score += ((shared as f32 / denom) * 70.0).round() as i32;
	}
	score
}

fn thumbnail_score(model_entry: &str, image_entry: &str) -> i32 {
	let m_name = comparable_name(model_entry);
	let i_name = comparable_name(image_entry);
	let mut score = if image_entry.contains("/Icons/ItemsGenerated/") { 80 } else { 0 };
	if !m_name.is_empty() && m_name == i_name {
		score += 300;
	}
	let m_toks = name_tokens(model_entry);
	let i_toks = name_tokens(image_entry);
	let shared = m_toks.intersection(&i_toks).count() as i32;
	if shared > 0 {
		score += shared * 44;
		let denom = m_toks.len().max(i_toks.len()).max(1) as f32;
		score += ((shared as f32 / denom) * 80.0).round() as i32;
	}
	score
}

fn create_asset_id(parts: &[&str]) -> String {
	use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
	let mut h = Sha256::new();
	h.update(parts.join("\0").as_bytes());
	let b64 = URL_SAFE_NO_PAD.encode(h.finalize());
	b64[..16.min(b64.len())].to_string()
}

fn collect_refs(val: &Value, entries: &HashSet<String>, refs: &mut HashMap<String, String>, depth: usize) {
	if depth > 12 {
		return;
	}
	if let Some(obj) = val.as_object() {
		let m_val = obj
			.get("Model")
			.or_else(|| obj.get("model"))
			.or_else(|| obj.get("CustomModel"))
			.or_else(|| obj.get("customModel"))
			.or_else(|| obj.get("ItemModel"))
			.or_else(|| obj.get("itemModel"))
			.and_then(|v| v.as_str());
		let t_val = obj
			.get("Texture")
			.or_else(|| obj.get("texture"))
			.or_else(|| obj.get("CustomModelTexture"))
			.or_else(|| obj.get("customModelTexture"))
			.or_else(|| obj.get("ItemTexture"))
			.or_else(|| obj.get("itemTexture"))
			.and_then(|v| v.as_str());

		if let (Some(ms), Some(ts)) = (m_val, t_val) {
			if let (Some(mn), Some(tn)) = (normalize_archive_entry(ms), normalize_archive_entry(ts)) {
				let mp = if mn.to_lowercase().starts_with("common/") { mn } else { format!("Common/{mn}") };
				let tp = if tn.to_lowercase().starts_with("common/") { tn } else { format!("Common/{tn}") };
				if mp.to_lowercase().ends_with(".blockymodel")
					&& tp.to_lowercase().ends_with(".png")
					&& is_primary_texture_path(&tp)
					&& entries.contains(&mp)
					&& entries.contains(&tp)
					&& !refs.contains_key(&mp)
				{
					refs.insert(mp, tp);
				}
			}
		}
		for v in obj.values() {
			collect_refs(v, entries, refs, depth + 1);
		}
	} else if let Some(arr) = val.as_array() {
		for v in arr {
			collect_refs(v, entries, refs, depth + 1);
		}
	}
}

pub fn inspect_icon_archive_bytes(bytes: &[u8]) -> Result<IconArchiveInspection, AppError> {
	let all_entries = list_zip_entries_from_bytes(bytes)?;
	let entries: Vec<String> = all_entries
		.into_iter()
		.filter(|e| normalize_archive_entry(e).as_deref() == Some(e.as_str()))
		.collect();
	let entry_set: HashSet<String> = entries.iter().cloned().collect();

	let mut referenced_textures = HashMap::new();
	let json_docs: Vec<&String> = entries
		.iter()
		.filter(|e| {
			let l = e.to_lowercase();
			(l.starts_with("server/") || l.starts_with("common/")) && l.ends_with(".json")
		})
		.take(MAX_REFERENCE_DOCUMENTS)
		.collect();

	for doc in json_docs {
		if let Ok(raw) = read_zip_entry_from_bytes(bytes, doc, MAX_REFERENCE_DOCUMENT_BYTES) {
			if let Ok(parsed) = serde_json::from_slice::<Value>(&raw) {
				collect_refs(&parsed, &entry_set, &mut referenced_textures, 0);
			}
		}
	}

	let models: Vec<&String> = entries
		.iter()
		.filter(|e| {
			let l = e.to_lowercase();
			l.ends_with(".blockymodel")
				&& is_renderable_asset_path(e)
				&& (!(l.starts_with("common/characters/") || l.starts_with("common/npc/"))
					|| referenced_textures.contains_key(*e))
		})
		.collect();

	let textures: Vec<&String> = entries
		.iter()
		.filter(|e| e.to_lowercase().ends_with(".png") && is_renderable_asset_path(e) && is_primary_texture_path(e))
		.collect();

	let generated_icons: Vec<&String> = entries
		.iter()
		.filter(|e| {
			let l = e.to_lowercase();
			(l.contains("/icons/itemsgenerated/") || l.contains("/icons/modelsgenerated/")) && l.ends_with(".png")
		})
		.collect();

	let mut assets = Vec::new();
	let mut used_textures = HashSet::new();
	for model_path in &models {
		if assets.len() >= MAX_ICON_ASSETS {
			break;
		}
		let thumb = generated_icons
			.iter()
			.map(|c| (c, thumbnail_score(model_path, c)))
			.filter(|(_, s)| *s > 132)
			.max_by_key(|(_, s)| *s)
			.map(|(c, _)| (*c).clone());

		let tex = referenced_textures
			.get(*model_path)
			.cloned()
			.or_else(|| {
				textures
					.iter()
					.map(|c| (c, texture_score(model_path, c)))
					.filter(|(_, s)| *s > 92)
					.max_by_key(|(_, s)| *s)
					.map(|(c, _)| (*c).clone())
			})
			.or_else(|| {
				thumb.as_ref().and_then(|tp| {
					textures
						.iter()
						.map(|c| (c, thumbnail_score(tp, c)))
						.filter(|(_, s)| *s > 118)
						.max_by_key(|(_, s)| *s)
						.map(|(c, _)| (*c).clone())
				})
			});

		if let Some(texture_path) = tex {
			used_textures.insert(texture_path.clone());
			assets.push(IconAssetItem {
				id: create_asset_id(&[model_path, &texture_path]),
				kind: "model".to_string(),
				name: humanize_asset_name(model_path),
				model_path: (*model_path).clone(),
				texture_path,
				thumbnail_path: thumb,
			});
		}
	}

	let texture_overrides: Vec<TextureOverrideItem> = textures
		.iter()
		.filter(|t| !used_textures.contains(t.as_str()))
		.take(MAX_TEXTURE_OVERRIDES)
		.map(|tp| TextureOverrideItem {
			id: create_asset_id(&["texture", tp]),
			name: humanize_asset_name(tp),
			texture_path: (*tp).clone(),
		})
		.collect();

	Ok(IconArchiveInspection {
		assets,
		texture_overrides,
		entries: entry_set,
		stats_models: models.len(),
		stats_textures: textures.len(),
	})
}