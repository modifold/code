const { randomUUID } = require("node:crypto");
const fs = require("node:fs/promises");
const { createWriteStream } = require("node:fs");
const { tmpdir } = require("node:os");
const path = require("node:path");
const { Transform } = require("node:stream");
const { pipeline } = require("node:stream/promises");

const { MAX_ARCHIVE_BYTES } = require("./versionArchive");

const maxEntries = 5;
const ttl = 15 * 60 * 1000;
const entries = new Map();
const directory = path.join(tmpdir(), `cronus-archive-read-${randomUUID()}`);
const shutdown = new AbortController();

const removeEntry = async (key, entry) => {
	clearTimeout(entry.timer);
	await fs.rm(entry.path, { force: true });
	if(entries.get(key) === entry) {
		entries.delete(key);
	}
};

const releaseEntry = (key, entry) => {
	entry.active--;
	if(!entry.active && entries.get(key) === entry) {
		entry.timer = setTimeout(() => {
			if(!entry.active) {
				entry.removing ??= removeEntry(key, entry).catch(() => { entry.removing = null; });
			}
		}, ttl);
		entry.timer.unref?.();
	}
};

const limitBytes = (maximum) => {
	let bytes = 0;
	return new Transform({
		transform(chunk, encoding, callback) {
			bytes += chunk.length;
			if(bytes > maximum) {
				callback(new Error("Archive exceeds byte limit"));
			} else {
				callback(null, chunk);
			}
		},
	});
};

const download = async (entry, open) => {
	const signal = AbortSignal.any([shutdown.signal, AbortSignal.timeout(30_000)]);
	await fs.mkdir(directory, { mode: 0o700, recursive: true });
	const { Body, ContentLength } = await open(signal);
	if(!Body || ContentLength > MAX_ARCHIVE_BYTES) {
		Body?.destroy();
		throw new Error("Archive exceeds byte limit");
	}
	await pipeline(Body, limitBytes(MAX_ARCHIVE_BYTES), createWriteStream(entry.path, { flags: "wx", mode: 0o600 }), { signal });
};

const withCachedArchive = async (key, open, use) => {
	let entry = entries.get(key);
	while(entry?.removing) {
		await entry.removing;
		entry = entries.get(key);
	}
	if(!entry) {
		if(entries.size >= maxEntries) {
			const eviction = [...entries].find(([, item]) => !item.active && !item.removing);
			if(!eviction) {
				throw Object.assign(new Error("Archive cache is busy"), { statusCode: 503 });
			}
			const [oldKey, oldEntry] = eviction;
			oldEntry.removing = removeEntry(oldKey, oldEntry).catch((error) => {
				oldEntry.removing = null;
				throw error;
			});
			await oldEntry.removing;
			return withCachedArchive(key, open, use);
		}

		entry = { path: path.join(directory, randomUUID() + ".zip"), active: 0 };
		entries.set(key, entry);
		entry.ready = download(entry, open).catch(async (error) => {
			entry.removing = removeEntry(key, entry).catch(() => { entry.removing = null; });
			await entry.removing;
			throw error;
		});
	}
	entry.active++;
	clearTimeout(entry.timer);
	entries.delete(key);
	entries.set(key, entry);
	try {
		await entry.ready;
		return await use(entry.path);
	} finally {
		releaseEntry(key, entry);
	}
};

const abortArchiveReads = () => shutdown.abort();

const closeArchiveCache = async () => {
	abortArchiveReads();
	for(const entry of entries.values()) {
		clearTimeout(entry.timer);
	}
	await Promise.allSettled([...entries.values()].map((entry) => entry.ready));
	await fs.rm(directory, { recursive: true, force: true });
	entries.clear();
};

module.exports = { abortArchiveReads, archiveShutdownSignal: shutdown.signal, closeArchiveCache, limitBytes, withCachedArchive };