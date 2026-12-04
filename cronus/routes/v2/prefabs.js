const { logger } = require("../../packages/shared/logger");

const { createGzip } = require("zlib");
const express = require("express");
const fs = require("fs").promises;
const path = require("path");
const { Readable } = require("node:stream");
const { pipeline } = require("node:stream/promises");

const { db } = require("../../config/db");
const { withLocalReadableObject, getPublicBase, getPublicObjectKeyFromUrl } = require("../../utils/fileHosting");

const { listZipEntries, readZipEntry, streamZipEntry } = require("../../utils/archiveExtract");

const router = express.Router();
const PREFAB_FILE_PATTERN = /\.prefab\.json$/i;
const MAX_PREFAB_BYTES = 128 * 1024 * 1024;
const ALLOWED_ASSET_EXTENSIONS = new Set([".blockymodel", ".json", ".jpg", ".jpeg", ".png", ".webp"]);
const PREFAB_VALIDATION_CACHE_LIMIT = 100;
const prefabValidationCache = new Map();
let activePrefabValidations = 0;

const withArchive = async (projectId, fileUrl, use) => {
	let fileName = "";

	try {
		fileName = path.basename(new URL(fileUrl).pathname);
	} catch {
		fileName = path.basename(String(fileUrl || ""));
	}

	if(!fileName || fileName !== path.basename(fileName)) {
		return null;
	}

	const objectKey = getPublicObjectKeyFromUrl(fileUrl) || `projects/${projectId}/${fileName}`;
	return withLocalReadableObject(objectKey, "public", use);
};

const getSinglePrefabEntry = async (archivePath) => {
	const entries = await listZipEntries(archivePath);

	const prefabEntries = entries.filter((entry) => (
		PREFAB_FILE_PATTERN.test(entry) &&
		!entry.startsWith("/") &&
		!entry.split("/").includes("..")
	));

	return prefabEntries.length === 1 ? prefabEntries[0] : null;
};

const hasCoordinates = (value) => (
	value &&
	typeof value === "object" &&
	Number.isFinite(Number(value.x)) &&
	Number.isFinite(Number(value.y)) &&
	Number.isFinite(Number(value.z))
);

const isPrefabDocument = (document) => {
	if(!document || typeof document !== "object" || Array.isArray(document)) {
		return false;
	}

	if(!Object.hasOwn(document, "version") || !Object.hasOwn(document, "blockIdVersion")) {
		return false;
	}

	if(![document.anchorX, document.anchorY, document.anchorZ].every((value) => Number.isFinite(Number(value)))) {
		return false;
	}

	const blocks = Object.hasOwn(document, "blocks") ? document.blocks : [];
	const fluids = Object.hasOwn(document, "fluids") ? document.fluids : [];
	const entities = Object.hasOwn(document, "entities") ? document.entities : [];

	if(!Array.isArray(blocks) || !Array.isArray(fluids) || !Array.isArray(entities)) {
		return false;
	}

	return (
		blocks.some((block) => hasCoordinates(block) && typeof block.name === "string" && block.name.length > 0) ||
		fluids.some((fluid) => hasCoordinates(fluid) && typeof fluid.name === "string" && fluid.name.length > 0) ||
		entities.length > 0
	);
};

const getValidatedEntry = async (archivePath, archiveStat) => {
	const cacheKey = `${archivePath}:${archiveStat.size}:${archiveStat.mtimeMs}`;
	if(prefabValidationCache.has(cacheKey)) {
		return prefabValidationCache.get(cacheKey);
	}

	if(activePrefabValidations >= 2) {
		throw Object.assign(new Error("Prefab preview is busy"), { statusCode: 503 });
	}
	activePrefabValidations++;
	const validation = (async () => {
		try {
			const entry = await getSinglePrefabEntry(archivePath);
			if(entry) {
				const contents = await readZipEntry(archivePath, entry, MAX_PREFAB_BYTES);
				if(isPrefabDocument(JSON.parse(contents.toString("utf8")))) {
					return entry;
				}
			}
		} catch {
			return null;
		} finally {
			activePrefabValidations--;
		}
		return null;
	})();

	prefabValidationCache.set(cacheKey, validation);
	if(prefabValidationCache.size > PREFAB_VALIDATION_CACHE_LIMIT) {
		prefabValidationCache.delete(prefabValidationCache.keys().next().value);
	}

	return validation;
};

const getLatestPrefab = async (slug, use) => {
	const [rows] = await db.query(
		`SELECT
		p.id AS project_id,
		p.slug AS project_slug,
		v.id AS version_id,
		v.version_number,
		v.file_url,
		v.created_at
		FROM projects p
		INNER JOIN project_versions v ON v.project_id = p.id
		WHERE p.slug = ?
		AND p.project_type = 'prefab'
		AND p.status = 'approved'
		AND p.visibility IN ('public', 'unlisted')
		AND v.moderation_status = 'approved'
		ORDER BY v.created_at DESC
		LIMIT 1`,
		[slug]
	);

	if(!rows.length) {
		return null;
	}

	const prefab = rows[0];
	let serving = false;
	return withArchive(prefab.project_id, prefab.file_url, async (archivePath) => {
		const archiveStat = await fs.stat(archivePath);
		const entry = await getValidatedEntry(archivePath, archiveStat);
		if(!entry) {
			return null;
		}
		serving = true;
		return use({ ...prefab, archivePath, entry });
	}).catch((error) => {
		if(serving || error.statusCode === 503) {
			throw error;
		}
		return null;
	});
};

const normalizeAssetPath = (value) => {
	const decoded = String(value || "").replace(/\\/g, "/").replace(/^\/+/, "");
	const normalized = path.posix.normalize(decoded);
	const extension = path.posix.extname(normalized).toLowerCase();

	if(!normalized || normalized === "." || normalized.startsWith("../") || normalized.includes("\0") || !ALLOWED_ASSET_EXTENSIONS.has(extension)) {
		return null;
	}

	return normalized;
};

router.get("/assets/*assetPath", async (req, res) => {
	let assetPath = null;
	try {
		assetPath = normalizeAssetPath(req.params.assetPath.join("/"));
	} catch {
		return res.status(400).json({ message: "Invalid Hytale asset path" });
	}

	if(!assetPath) {
		return res.status(400).json({ message: "Invalid Hytale asset path" });
	}

	const controller = new AbortController();
	const abort = () => controller.abort();
	res.once("close", abort);
	try {
		const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(30000)]);
		const remote = await fetch(`${getPublicBase()}/hytale-assets/${assetPath.split("/").map(encodeURIComponent).join("/")}`, {
			signal, redirect: "error",
		});
		if(!remote.ok || !remote.body) {
			await remote.body?.cancel().catch(() => undefined);
			return res.status(remote.ok ? 502 : remote.status).json({ message: "Hytale asset is unavailable" });
		}

		res.status(remote.status);
		res.setHeader("Content-Type", remote.headers.get("content-type") || "application/octet-stream");
		res.setHeader("Cache-Control", "public, max-age=86400, stale-while-revalidate=604800");
		const length = remote.headers.get("content-length");
		if(length && !remote.headers.has("content-encoding")) {
			res.setHeader("Content-Length", length);
		}
		await pipeline(Readable.fromWeb(remote.body, { signal }), res);
	} catch(error) {
		if(res.headersSent || res.destroyed) {
			res.destroy();
			return;
		}
		return res.status(502).json({ message: "Hytale asset is unavailable" });
	} finally {
		res.off("close", abort);
	}
});

router.get("/:slug/preview", async (req, res) => {
	res.setHeader("Cache-Control", "no-store");
	try {
		const prefab = await getLatestPrefab(req.params.slug, (prefab) => prefab);
		if(!prefab) {
			return res.status(404).json({ message: "The latest version does not contain exactly one valid prefab file" });
		}

		return res.json({
			project_slug: prefab.project_slug,
			version_id: prefab.version_id,
			version_number: prefab.version_number,
			file_name: path.posix.basename(prefab.entry),
			url: `/v2/prefabs/${encodeURIComponent(prefab.project_slug)}/preview/file`,
		});
	} catch(error) {
		logger.error("Error finding prefab preview:", error);
		return res.status(error.statusCode || 500).json({ message: "Error finding prefab preview" });
	}
});

router.get("/:slug/preview/file", async (req, res) => {
	try {
		const streamed = await getLatestPrefab(req.params.slug, async (prefab) => {
			res.status(200);
			res.setHeader("Content-Type", "application/json; charset=utf-8");
			res.setHeader("Cache-Control", "no-store");
			res.setHeader("Content-Disposition", `inline; filename="${path.posix.basename(prefab.entry).replace(/"/g, "")}"`);
			const acceptsGzip = /(?:^|,)\s*gzip\s*(?:,|$)/i.test(String(req.headers["accept-encoding"] || ""));
			const gzip = acceptsGzip ? createGzip({ level: 6 }) : null;
			if(gzip) {
				res.setHeader("Content-Encoding", "gzip");
				res.setHeader("Vary", "Accept-Encoding");
			}
			await streamZipEntry(prefab.archivePath, prefab.entry, MAX_PREFAB_BYTES, res, gzip);
			return true;
		});
		if(!streamed) {
			return res.status(404).json({ message: "The latest version does not contain exactly one valid prefab file" });
		}
	} catch(error) {
		logger.error("Error streaming prefab preview:", error);
		if(res.headersSent || res.destroyed) {
			return res.destroy();
		}
		return res.status(error.statusCode || 500).json({ message: "Error streaming prefab preview" });
	}
});

module.exports = router;