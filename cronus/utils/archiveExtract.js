const { execFile, spawn } = require("node:child_process");
const { promisify } = require("node:util");
const { pipeline } = require("node:stream/promises");
const { archiveShutdownSignal, limitBytes } = require("./archiveCache");

const exec = promisify(execFile);
const maxEntries = 30_000;
const entryAllowed = (entry) => typeof entry === "string" && entry.length > 0 && entry[0] !== "-" && !/[?*\[\x00-\x1f]/.test(entry);

const listZipEntries = async (archive) => {
	const { stdout } = await exec("unzip", ["-Z", "-1", archive], { maxBuffer: 8 * 1024 * 1024, timeout: 8000, signal: archiveShutdownSignal });
	const entries = stdout.replace(/\r?\n$/, "").split(/\r?\n/);
	if(entries.length > maxEntries) {
		throw new Error("Archive contains too many entries");
	}
	const seen = new Set();
	const duplicates = new Set();
	for(const entry of entries) {
		if(seen.has(entry)) {
			duplicates.add(entry);
		}
		seen.add(entry);
	}
	return entries.filter((entry) => entryAllowed(entry) && !duplicates.has(entry));
};

const readZipEntry = async (archive, entry, maxBuffer, signal) => {
	if(!entryAllowed(entry)) {
		throw new Error("Invalid archive entry");
	}
	const { stdout } = await exec("unzip", ["-p", archive, entry], {
		encoding: "buffer", maxBuffer, timeout: 10_000, signal: AbortSignal.any([archiveShutdownSignal, ...(signal ? [signal] : [])]),
	});
	return stdout;
};

const streamZipEntry = async (archive, entry, maximum, res, compression) => {
	if(!entryAllowed(entry)) {
		throw new Error("Invalid archive entry");
	}
	const controller = new AbortController();
	const abort = () => controller.abort();
	res.once("close", abort);
	const signal = AbortSignal.any([controller.signal, archiveShutdownSignal, AbortSignal.timeout(20_000)]);
	const child = spawn("unzip", ["-p", archive, entry], { stdio: ["ignore", "pipe", "ignore"], signal, killSignal: "SIGKILL" });
	const exited = new Promise((resolve, reject) => {
		child.once("error", reject);
		child.once("close", (code) => code === 0 ? resolve() : reject(new Error("Unable to extract archive entry")));
	});
	try {
		await Promise.all([exited, pipeline([child.stdout, limitBytes(maximum), ...(compression ? [compression] : []), res], { signal, end: false })]);
		res.end();
	} catch(error) {
		if(res.headersSent || res.destroyed) {
			res.destroy();
		} else {
			throw error;
		}
	} finally {
		abort();
		res.off("close", abort);
	}
};

module.exports = { listZipEntries, readZipEntry, streamZipEntry };