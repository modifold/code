const Redis = require("ioredis");
const { recordServiceMetric } = require("../utils/serviceMetrics");
const { createLogger } = require("../packages/shared/logger");

const logger = createLogger("redis");

const redisUrl = process.env.REDIS_URL || "redis://127.0.0.1:6379";
const redisPrefix = process.env.REDIS_PREFIX || "modifold:";

const redis = new Redis(redisUrl, {
	keyPrefix: redisPrefix,
	lazyConnect: true,
	connectTimeout: 1_000,
	commandTimeout: 2_000,
	maxRetriesPerRequest: Number(process.env.REDIS_MAX_RETRIES_PER_REQUEST) || 1,
	enableOfflineQueue: false,
});

const redisRetryBackoffMs = 1_000;
const redisErrorLogIntervalMs = 30_000;
const lastErrorLogs = new Map();
let unavailableUntil = 0;

const logRedisError = (operation, error) => {
	const now = Date.now();
	const previous = lastErrorLogs.get(operation) || { loggedAt: 0, suppressed: 0 };

	if(now - previous.loggedAt < redisErrorLogIntervalMs) {
		lastErrorLogs.set(operation, {
			...previous,
			suppressed: previous.suppressed + 1,
		});
		return;
	}

	logger.warn({
		event: "dependency_unavailable",
		operation,
		suppressedCount: previous.suppressed,
		error,
	}, "Redis operation unavailable");
	lastErrorLogs.set(operation, { loggedAt: now, suppressed: 0 });
};

redis.on("error", (error) => {
	unavailableUntil = Math.max(unavailableUntil, Date.now() + redisRetryBackoffMs);
	logRedisError("client", error);
});

let connectPromise = null;
const ensureConnected = async () => {
	if(redis.status === "ready") {
		return;
	}

	if(Date.now() < unavailableUntil) {
		throw new Error("Redis is temporarily unavailable");
	}

	if(connectPromise) {
		return connectPromise;
	}

	if(redis.status !== "wait") {
		throw new Error("Redis connection is not ready");
	}

	connectPromise = redis.connect().finally(() => {
		connectPromise = null;
	});
	return connectPromise;
};

const runRedisOperation = async (operation, callback) => {
	const startedAt = performance.now();
	try {
		const result = await callback();
		unavailableUntil = 0;
		recordServiceMetric(`redis:${operation}`, performance.now() - startedAt);
		return result;
	} catch(error) {
		unavailableUntil = Math.max(unavailableUntil, Date.now() + redisRetryBackoffMs);
		logRedisError(operation, error);
		recordServiceMetric(`redis:${operation}`, performance.now() - startedAt, { failed: true });
		throw error;
	}
};

const cacheClient = {
	get: async (key) => {
		return runRedisOperation("get", async () => {
			await ensureConnected();
			const value = await redis.getBuffer(key);
			return { value: value || null };
		});
	},
	getAndDelete: async (key) => {
		return runRedisOperation("getAndDelete", async () => {
			await ensureConnected();
			return redis.getdelBuffer(key);
		});
	},
	set: async (key, value, options = {}) => {
		return runRedisOperation("set", async () => {
			await ensureConnected();
			const commandArguments = [key, value];
			if(options.expiresMilliseconds) {
				commandArguments.push("PX", Math.max(1, Number(options.expiresMilliseconds)));
			} else {
				const expires = Number(options.expires) || 60;
				commandArguments.push("EX", Math.max(1, expires));
			}
			if(options.onlyIfAbsent) {
				commandArguments.push("NX");
			}

			return redis.set(...commandArguments);
		});
	},
	eval: async (script, keys = [], args = []) => {
		return runRedisOperation("eval", async () => {
			await ensureConnected();
			return redis.eval(script, keys.length, ...keys, ...args);
		});
	},
	scan: async (cursor, pattern, count) => {
		return runRedisOperation("scan", async () => {
			await ensureConnected();
			return redis.scan(cursor, "MATCH", pattern, "COUNT", count);
		});
	},
	unlink: async (keys) => {
		if(!Array.isArray(keys) || keys.length === 0) {
			return 0;
		}

		return runRedisOperation("unlink", async () => {
			await ensureConnected();
			return redis.unlink(...keys);
		});
	},
	quit: async () => {
		return runRedisOperation("quit", async () => {
			if(redis.status === "ready") {
				await redis.quit();
			} else {
				redis.disconnect();
			}
		});
	},
};

module.exports = { cacheClient };