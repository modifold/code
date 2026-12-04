const { createHistogram, monitorEventLoopDelay } = require("node:perf_hooks");
const { logger } = require("../packages/shared/logger");

const windows = new Map();
const maxGroups = 200;
const intervalMs = 60_000;
let recording = false;

const recordServiceMetric = (group, durationMs, { failed = false, bytes = 0 } = {}) => {
	if(!recording || !Number.isFinite(durationMs)) {
		return;
	}
	const name = windows.has(group) || windows.size < maxGroups ? group : "other";
	let stats = windows.get(name);
	if(!stats) {
		stats = { latency: createHistogram(), errors: 0, bytes: 0 };
		windows.set(name, stats);
	}
	stats.latency.record(Math.max(1, Math.round(durationMs * 1000)));
	stats.errors += Number(failed);
	stats.bytes += Number.isFinite(bytes) && bytes > 0 ? bytes : 0;
};

const startServiceMetrics = () => {
	const lag = monitorEventLoopDelay({ resolution: 20 });
	lag.enable();
	recording = true;
	const timer = setInterval(() => {
		for(const [group, { latency, errors, bytes }] of windows) {
			logger.info({
				event: "service_metrics",
				group,
				intervalMs,
				count: latency.count,
				errors,
				bytes,
				p50Ms: latency.percentile(50) / 1000,
				p95Ms: latency.percentile(95) / 1000,
				p99Ms: latency.percentile(99) / 1000,
			}, "Service metrics");
		}
		windows.clear();
		logger.info({
			event: "process_metrics",
			rssBytes: process.memoryUsage.rss(),
			eventLoopP95Ms: lag.percentile(95) / 1e6,
		}, "Process metrics");
		lag.reset();
	}, intervalMs);
	timer.unref();
	return () => {
		recording = false;
		clearInterval(timer);
		lag.disable();
	};
};

module.exports = { recordServiceMetric, startServiceMetrics };