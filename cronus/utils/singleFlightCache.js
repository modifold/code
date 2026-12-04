const crypto = require("crypto");

const RELEASE_LOCK_SCRIPT = `
	if redis.call("GET", KEYS[1]) == ARGV[1] then
		return redis.call("DEL", KEYS[1])
	end
	return 0
`;

const EXTEND_LOCK_SCRIPT = `
	if redis.call("GET", KEYS[1]) == ARGV[1] then
		return redis.call("PEXPIRE", KEYS[1], ARGV[2])
	end
	return 0
`;

const WRITE_LOCKED_SNAPSHOT_SCRIPT = `
	if redis.call("GET", KEYS[1]) == ARGV[1] then
		return redis.call("SET", KEYS[2], ARGV[2], "EX", ARGV[3])
	end
	return false
`;

const MAX_SNAPSHOT_ENTRIES = 32;
const MAX_SNAPSHOT_BYTES = 2 * 1024 * 1024;
const COLD_POLL_INTERVAL_MS = 250;

const sleep = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));

const createSingleFlightCache = ({ cacheClient, now = Date.now, random = Math.random } = {}) => {
	const memorySnapshots = new Map();
	const localFlights = new Map();
	const coldWaits = new Map();

	const getMemorySnapshot = (key) => {
		const snapshot = memorySnapshots.get(key);
		memorySnapshots.delete(key);
		if(!snapshot || snapshot.staleUntil <= now()) {
			return null;
		}

		memorySnapshots.set(key, snapshot);
		return snapshot;
	};

	const rememberSnapshot = (key, snapshot, size) => {
		memorySnapshots.delete(key);
		if(size > MAX_SNAPSHOT_BYTES) {
			return;
		}

		memorySnapshots.set(key, snapshot);
		if(memorySnapshots.size > MAX_SNAPSHOT_ENTRIES) {
			memorySnapshots.delete(memorySnapshots.keys().next().value);
		}
	};

	const readSnapshot = async (key) => {
		try {
			const { value } = await cacheClient.get(key);
			if(value) {
				const snapshot = JSON.parse(value.toString());
				if(snapshot && typeof snapshot === "object" && "value" in snapshot && snapshot.staleUntil > now()) {
					rememberSnapshot(key, snapshot, value.length);
					return snapshot;
				}
			}
		} catch {
			// A recently read snapshot can still be used while Redis is unavailable.
		}

		return getMemorySnapshot(key);
	};

	const writeSnapshot = async (key, value, freshTtlSeconds, staleTtlSeconds, jitterRatio, lockKey, lockToken) => {
		const jitterMultiplier = 1 + ((random() * 2) - 1) * jitterRatio;
		const freshForSeconds = Math.max(1, Math.round(freshTtlSeconds * jitterMultiplier));
		const expires = freshForSeconds + staleTtlSeconds;
		const snapshot = {
			value,
			freshUntil: now() + freshForSeconds * 1000,
			staleUntil: now() + expires * 1000,
		};
		const encoded = JSON.stringify(snapshot);

		if(lockToken) {
			try {
				const result = await cacheClient.eval(WRITE_LOCKED_SNAPSHOT_SCRIPT, [lockKey, key], [lockToken, encoded, String(expires)]);
				if(result !== "OK") {
					return;
				}
			} catch {
				// Keep a bounded fallback when Redis disappears mid-refresh.
			}
		}

		rememberSnapshot(key, snapshot, Buffer.byteLength(encoded));
	};

	const acquireLock = async (lockKey, lockTtlMs) => {
		const token = crypto.randomBytes(18).toString("base64url");
		try {
			const result = await cacheClient.set(lockKey, token, {
				expiresMilliseconds: lockTtlMs,
				onlyIfAbsent: true,
			});

			return result === "OK" ? token : null;
		} catch(error) {
			return undefined;
		}
	};

	const releaseLock = async (lockKey, token) => {
		if(!token) {
			return;
		}
		try {
			await cacheClient.eval(RELEASE_LOCK_SCRIPT, [lockKey], [token]);
		} catch(error) {
			// expiration is the final safety net when Redis disappears mid-refresh
		}
	};

	const withLockHeartbeat = async (lockKey, token, lockTtlMs, callback) => {
		const intervalMs = Math.max(1000, Math.floor(lockTtlMs / 3));
		let stopped = false;
		let heartbeat;

		const extend = async () => {
			await cacheClient.eval(EXTEND_LOCK_SCRIPT, [lockKey], [token, String(lockTtlMs)]).catch(() => undefined);
			if(!stopped) {
				schedule();
			}
		};
		const schedule = () => {
			heartbeat = setTimeout(extend, intervalMs);
			heartbeat.unref?.();
		};
		schedule();

		try {
			return await callback();
		} finally {
			stopped = true;
			clearTimeout(heartbeat);
			await releaseLock(lockKey, token);
		}
	};

	const runFlight = (flights, key, callback) => {
		if(flights.has(key)) {
			return flights.get(key);
		}

		const flight = Promise.resolve().then(callback).finally(() => flights.delete(key));
		flights.set(key, flight);
		return flight;
	};

	const refresh = ({ key, lockKey, lockToken, build, freshTtlSeconds, staleTtlSeconds, jitterRatio, lockTtlMs }) => {
		const existing = localFlights.get(key);
		if(existing) {
			void releaseLock(lockKey, lockToken);
			return existing;
		}

		return runFlight(localFlights, key, () => {
			const buildAndStore = async () => {
				const value = await build();
				await writeSnapshot(key, value, freshTtlSeconds, staleTtlSeconds, jitterRatio, lockKey, lockToken);
				return value;
			};

			return lockToken ? withLockHeartbeat(lockKey, lockToken, lockTtlMs, buildAndStore) : buildAndStore();
		});
	};

	const getOrRefresh = async ({
		key,
		build,
		freshTtlSeconds,
		staleTtlSeconds,
		jitterRatio = 0.15,
		lockTtlMs = 60000,
		coldWaitMs = 2000,
	}) => {
		const snapshot = await readSnapshot(key);
		if(snapshot && snapshot.freshUntil > now()) {
			return { value: snapshot.value, cacheStatus: "fresh" };
		}

		const lockKey = `cache-refresh-lock:${key}`;
		const lockToken = await acquireLock(lockKey, lockTtlMs);

		if(snapshot) {
			if(lockToken || lockToken === undefined) {
				refresh({ key, lockKey, lockToken, build, freshTtlSeconds, staleTtlSeconds, jitterRatio, lockTtlMs }).catch(() => {});
			}

			return { value: snapshot.value, cacheStatus: lockToken || lockToken === undefined ? "stale-refreshing" : "stale" };
		}

		if(lockToken) {
			const value = await refresh({ key, lockKey, lockToken, build, freshTtlSeconds, staleTtlSeconds, jitterRatio, lockTtlMs });
			return { value, cacheStatus: "miss" };
		}

		if(lockToken === undefined) {
			const value = await refresh({ key, lockKey, lockToken, build, freshTtlSeconds, staleTtlSeconds, jitterRatio, lockTtlMs });
			return { value, cacheStatus: "uncached" };
		}

		return runFlight(coldWaits, key, async () => {
			const waitDeadline = now() + coldWaitMs;
			while(now() < waitDeadline) {
				await sleep(Math.min(COLD_POLL_INTERVAL_MS, Math.max(1, waitDeadline - now())));
				const filledSnapshot = await readSnapshot(key);
				if(filledSnapshot) {
					return { value: filledSnapshot.value, cacheStatus: "coalesced" };
				}
			}

			const value = await runFlight(localFlights, key, build);
			return { value, cacheStatus: "uncached" };
		});
	};

	return {
		getOrRefresh,
	};
};

module.exports = {
	createSingleFlightCache,
	RELEASE_LOCK_SCRIPT,
	EXTEND_LOCK_SCRIPT,
};