require("dotenv").config();

const crypto = require("crypto");
const os = require("os");
const http = require("node:http");

const { cacheClient } = require("../config/cache");
const { recordServiceMetric, startServiceMetrics } = require("../utils/serviceMetrics");
const { closeStorageClients } = require("../utils/fileHosting");
const { logger } = require("../packages/shared/logger");
const { db } = require("../config/db");
const { clickhouse, hasClickHouseConfig } = require("../config/clickhouse");
const { ACTIVE_LEASE, claimJobs, completeJob, completeJobs, releaseJobLease, renewJobLease, retryOrDeadLetterJob } = require("../utils/asyncJobs");
const { awardProjectDownloadAchievements } = require("../utils/achievements");
const { bumpProjectCacheVersion } = require("../utils/projectCache");
const { IMPORT_JOB_TYPE, processImportJob, retryImportJob } = require("../utils/curseForgeImport");
const { PROJECT_ANALYTICS_DELETE_JOB, deleteProjectAnalytics } = require("../utils/projectDeletion");
const { STORAGE_DELETE_JOB, deleteQueuedStorageObject } = require("../utils/storageCleanupJobs");
const { recoverArgusScans } = require("../utils/argus");
const { syncProjectSearchIndex } = require("../utils/projectSearch");

const WORKER_ID = `${os.hostname()}:${process.pid}`;
const BATCH_SIZE = 250;
const FANOUT_BATCH_SIZE = 1000;
const FANOUT_JOB_BATCH_SIZE = 10;
const LEASE_SECONDS = 120;
const IDLE_DELAY_MS = 500;
const CLEANUP_INTERVAL_MS = 5 * 60 * 1000;
const SEARCH_SYNC_INTERVAL_MS = 5 * 60 * 1000;
const SEARCH_SYNC_RETRY_DELAY_MS = 60 * 1000;
const CLEANUP_BATCH_SIZE = 1000;
const COMPLETED_JOB_RETENTION_DAYS = 7;
const FANOUT_JOB_TYPES = ["notification.project_release", "notification.version_release"];

let stopping = false;
let healthServer;
let shutdownDeadline;
const shutdown = new AbortController();
let lastCleanupAt = 0;
let lastArgusRecoveryAt = 0;
let argusRecovery = null;
let nextSearchSyncAt = 0;
let searchSync = null;

const delay = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));
const placeholders = (values) => values.map(() => "?").join(", ");

const groupBy = (values, getKey) => {
	const groups = new Map();
	for(const value of values) {
		const key = getKey(value);
		const group = groups.get(key) || [];
		group.push(value);
		groups.set(key, group);
	}

	return groups;
};

const applyDownloadCounters = async (jobs) => {
	const pendingJobs = jobs.filter((job) => !job.counters_applied_at);
	if(!pendingJobs.length) {
		return;
	}

	const connection = await db.getConnection();
	try {
		await connection.beginTransaction();
		const jobIds = pendingJobs.map((job) => job.id);
		const [lockedRows] = await connection.query(
			`SELECT id, payload
			FROM async_jobs
			WHERE id IN (${placeholders(jobIds)}) AND counters_applied_at IS NULL AND ${ACTIVE_LEASE}
			FOR UPDATE`,
			[...jobIds, jobs[0].leaseId]
		);
		const lockedJobs = lockedRows.map((row) => ({
			id: row.id,
			payload: typeof row.payload === "string" ? JSON.parse(row.payload) : row.payload,
		}));
		const projectGroups = groupBy(lockedJobs, (job) => String(job.payload.projectId));
		const versionGroups = groupBy(lockedJobs, (job) => String(job.payload.versionId));
		const projectIds = [...projectGroups.keys()];

		if(projectIds.length) {
			const [projectRows] = await connection.query(
				`SELECT id, downloads FROM projects WHERE id IN (${placeholders(projectIds)}) FOR UPDATE`,
				projectIds
			);
			const previousTotals = new Map(projectRows.map((row) => [String(row.id), Number(row.downloads || 0)]));

			for(const [versionId, versionJobs] of versionGroups) {
				await connection.query(
					"UPDATE project_versions SET downloads = downloads + ? WHERE id = ?",
					[versionJobs.length, versionId]
				);
			}

			for(const [projectId, projectJobs] of projectGroups) {
				const previousDownloads = previousTotals.get(projectId) || 0;
				const totalDownloads = previousDownloads + projectJobs.length;
				await connection.query("UPDATE projects SET downloads = downloads + ? WHERE id = ?", [projectJobs.length, projectId]);
				await connection.query(
					`UPDATE async_jobs
					SET counters_applied_at = UTC_TIMESTAMP(3), result = JSON_OBJECT('previousDownloads', ?, 'totalDownloads', ?)
					WHERE id IN (${placeholders(projectJobs)}) AND counters_applied_at IS NULL`,
					[previousDownloads, totalDownloads, ...projectJobs.map((job) => job.id)]
				);
			}
		}

		await connection.commit();
	} catch(error) {
		await connection.rollback();
		throw error;
	} finally {
		connection.release();
	}
};

const applyDownloadAnalytics = async (jobs, signal) => {
	const jobIds = jobs.map((job) => job.id);
	const [rows] = await db.query(
		`SELECT id, payload, created_at
		FROM async_jobs
		WHERE id IN (${placeholders(jobIds)})
		AND counters_applied_at IS NOT NULL AND analytics_applied_at IS NULL AND ${ACTIVE_LEASE}`,
		[...jobIds, jobs[0].leaseId]
	);
	if(!rows.length) {
		return;
	}

	if(!hasClickHouseConfig || !clickhouse) {
		throw new Error("ClickHouse is required for durable download analytics");
	}

	await clickhouse.insert({
		table: "project_events",
		abort_signal: signal,
		values: rows.map((row) => {
			const payload = typeof row.payload === "string" ? JSON.parse(row.payload) : row.payload;
			return {
				event_id: row.id,
				created_at: Math.floor(new Date(payload.occurredAt || row.created_at).getTime() / 1000),
				project_slug: payload.projectSlug,
				version_id: String(payload.versionId),
				event_type: "download",
				ip_address: payload.ipAddress,
				country_code: payload.countryCode,
			};
		}),
		format: "JSONEachRow",
	});

	await db.query(
		`UPDATE async_jobs SET analytics_applied_at = UTC_TIMESTAMP(3) WHERE id IN (${placeholders(rows)}) AND ${ACTIVE_LEASE}`,
		[...rows.map((row) => row.id), jobs[0].leaseId]
	);
};

const applyDownloadSideEffects = async (jobs) => {
	const jobIds = jobs.map((job) => job.id);
	const [rows] = await db.query(
		`SELECT id, payload, result
		FROM async_jobs
		WHERE id IN (${placeholders(jobIds)})
		AND counters_applied_at IS NOT NULL AND side_effects_applied_at IS NULL AND ${ACTIVE_LEASE}`,
		[...jobIds, jobs[0].leaseId]
	);
	if(!rows.length) {
		return;
	}

	const parsedRows = rows.map((row) => ({
		...row,
		payload: typeof row.payload === "string" ? JSON.parse(row.payload) : row.payload,
		result: typeof row.result === "string" ? JSON.parse(row.result) : row.result,
	}));
	const projectGroups = groupBy(parsedRows, (row) => String(row.payload.projectId));

	for(const projectRows of projectGroups.values()) {
		const sample = projectRows[0];
		await bumpProjectCacheVersion(sample.payload.projectSlug);
		await awardProjectDownloadAchievements(db, {
			projectId: sample.payload.projectId,
			userId: sample.payload.projectUserId,
			previousTotalDownloads: sample.result?.previousDownloads,
			totalDownloads: sample.result?.totalDownloads,
		});
	}

	await db.query(
		`UPDATE async_jobs SET side_effects_applied_at = UTC_TIMESTAMP(3) WHERE id IN (${placeholders(rows)}) AND ${ACTIVE_LEASE}`,
		[...rows.map((row) => row.id), jobs[0].leaseId]
	);
};

const processDownloadJobs = async (jobs, signal) => {
	await applyDownloadCounters(jobs);
	signal.throwIfAborted();
	await applyDownloadAnalytics(jobs, signal);
	signal.throwIfAborted();
	await applyDownloadSideEffects(jobs);

	const jobIds = jobs.map((job) => job.id);
	const [completedRows] = await db.query(
		`SELECT id FROM async_jobs
		WHERE id IN (${placeholders(jobIds)})
		AND counters_applied_at IS NOT NULL
		AND analytics_applied_at IS NOT NULL
		AND side_effects_applied_at IS NOT NULL AND ${ACTIVE_LEASE}`,
		[...jobIds, jobs[0].leaseId]
	);
	await completeJobs(completedRows.map((row) => row.id), jobs[0].leaseId);
};

const getNotificationDeliveryKey = ({ jobId, recipientUserId, eventType, objectId }) => crypto
	.createHash("sha256")
	.update(`${jobId}:${recipientUserId}:${eventType}:${objectId}`)
	.digest("hex");

const processFanoutJob = async (job) => {
	const payload = job.payload;
	const cursor = String(job.cursor_value || "");
	let recipients;
	let nextCursor;
	let eventType;
	let objectType;
	let objectId;

	if(job.job_type === "notification.version_release") {
		const [rows] = await db.query(
			`SELECT user_id AS recipient_user_id
			FROM project_likes
			WHERE project_id = ? AND user_id <> ? AND user_id > ?
			ORDER BY user_id ASC LIMIT ?`,
			[payload.projectId, payload.actorUserId, cursor || "0", FANOUT_BATCH_SIZE]
		);
		recipients = rows;
		nextCursor = rows.length ? String(rows[rows.length - 1].recipient_user_id) : cursor;
		eventType = "project_version_release";
		objectType = "project_version";
		objectId = String(payload.versionId);
	} else {
		const [rows] = await db.query(
			`SELECT id, author_id AS recipient_user_id
			FROM subs
			WHERE userid = ? AND author_id <> ? AND id > ?
			ORDER BY id ASC LIMIT ?`,
			[payload.projectOwnerUserId, payload.actorUserId, cursor || "0", FANOUT_BATCH_SIZE]
		);
		recipients = rows;
		nextCursor = rows.length ? String(rows[rows.length - 1].id) : cursor;
		eventType = "project_release";
		objectType = "project";
		objectId = String(payload.projectId);
	}

	if(!recipients.length) {
		await completeJob(job);
		return;
	}

	const connection = await db.getConnection();
	try {
		await connection.beginTransaction();
		const [[currentJob]] = await connection.query(
			`SELECT id FROM async_jobs WHERE id = ? AND ${ACTIVE_LEASE} FOR UPDATE`,
			[job.id, job.leaseId]
		);
		if(!currentJob) {
			await connection.rollback();
			return;
		}

		const values = recipients.map((recipient) => [
			String(recipient.recipient_user_id),
			String(payload.actorUserId),
			eventType,
			objectType,
			objectId,
			getNotificationDeliveryKey({
				jobId: job.id,
				recipientUserId: recipient.recipient_user_id,
				eventType,
				objectId,
			}),
			Number(payload.createdAt),
		]);

		await connection.query(
			`INSERT INTO notification_events
			(recipient_user_id, actor_user_id, event_type, object_type, object_id, delivery_key, created_at)
			VALUES ?
			ON DUPLICATE KEY UPDATE
			read_at = IF(created_at < VALUES(created_at), NULL, read_at),
			created_at = GREATEST(created_at, VALUES(created_at))`,
			[values]
		);

		await connection.query(
			"UPDATE async_jobs SET status = 'pending', attempts = 0, cursor_value = ?, locked_at = NULL, locked_until = NULL, locked_by = NULL, last_error = NULL WHERE id = ?",
			[nextCursor, job.id]
		);

		await connection.commit();
	} catch(error) {
		await connection.rollback();
		throw error;
	} finally {
		connection.release();
	}
};

const cleanupNotifications = async () => {
	const connection = await db.getConnection();
	const cleanupQueries = [
		`DELETE FROM notification_events
		WHERE id IN (
			SELECT id FROM (
				SELECT ne.id
				FROM notification_events ne
				LEFT JOIN project_versions pv ON BINARY pv.id = BINARY ne.object_id
				WHERE ne.event_type IN ('project_version_release', 'project_version_approved', 'project_version_rejected')
				AND ne.object_type = 'project_version' AND pv.id IS NULL
				ORDER BY ne.id ASC LIMIT ?
			) stale_versions
		)`,
		`DELETE FROM notification_events
		WHERE id IN (
			SELECT id FROM (
				SELECT ne.id
				FROM notification_events ne
				LEFT JOIN project_members pm
				ON BINARY pm.project_id = BINARY ne.object_id
				AND BINARY pm.user_id = BINARY ne.recipient_user_id
				AND pm.status = 'pending'
				WHERE ne.event_type = 'project_collaboration_invite'
				AND ne.object_type = 'project' AND pm.id IS NULL
				ORDER BY ne.id ASC LIMIT ?
			) stale_invites
		)`,
	];

	try {
		const [[lockRow]] = await connection.query("SELECT GET_LOCK('modifold:async-worker:cleanup', 0) AS acquired");
		if(Number(lockRow?.acquired || 0) !== 1) {
			return;
		}

		for(const query of cleanupQueries) {
			await connection.query(query, [CLEANUP_BATCH_SIZE]);
		}

		await connection.query(
			"DELETE FROM download_dedupe WHERE expires_at < UTC_TIMESTAMP(3) ORDER BY expires_at ASC LIMIT ?",
			[CLEANUP_BATCH_SIZE]
		);

		await connection.query(
			`DELETE FROM async_jobs
			WHERE status = 'completed'
			AND completed_at < DATE_SUB(UTC_TIMESTAMP(3), INTERVAL ? DAY)
			ORDER BY completed_at ASC LIMIT ?`,
			[COMPLETED_JOB_RETENTION_DAYS, CLEANUP_BATCH_SIZE]
		);
	} finally {
		await connection.query("SELECT RELEASE_LOCK('modifold:async-worker:cleanup')").catch(() => undefined);
		connection.release();
	}
};

const processClaim = async (jobs, processJobs) => {
	const startedAt = performance.now();
	let failed = true;
	for(const job of jobs) {
		recordServiceMetric(`job_age:${job.job_type}`, Date.now() - new Date(job.created_at).getTime());
	}

	const lease = new AbortController();
	let running = true;
	let heartbeat;
	let pendingRenewal;
	const renew = () => {
		pendingRenewal = renewJobLease(jobs[0].leaseId, LEASE_SECONDS).then((active) => {
			if(!active) {
				lease.abort(new Error("Job lease is no longer active"));
			}
		}).catch((error) => {
			logger.warn({ event: "job_lease_renewal_failed", error, jobType: jobs[0].job_type }, "Failed to renew job lease");
		}).finally(() => {
			if(running) {
				schedule();
			}
		});
	};

	const schedule = () => {
		heartbeat = setTimeout(renew, Math.floor(LEASE_SECONDS * 1000 / 3));
		heartbeat.unref();
	};

	schedule();

	try {
		const signal = AbortSignal.any([lease.signal, shutdown.signal]);
		signal.throwIfAborted();
		await processJobs(jobs, signal);
		failed = false;
	} finally {
		recordServiceMetric(`job_batch:${jobs[0].job_type}`, performance.now() - startedAt, { failed });
		running = false;
		clearTimeout(heartbeat);
		await pendingRenewal;
		if(shutdown.signal.aborted) {
			await releaseJobLease(jobs[0].leaseId).catch((error) => {
				logger.warn({ event: "worker_release_lease_failed", jobType: jobs[0].job_type, error }, "Could not release job lease");
			});
		}
	}
};

const runLane = async (jobTypes, limit, processJobs) => {
	while(!stopping) {
		let jobs;
		try {
			jobs = await claimJobs({ jobTypes, limit, leaseSeconds: LEASE_SECONDS });
			if(jobs.length) {
				await processClaim(jobs, processJobs);
				continue;
			}
		} catch(error) {
			if(stopping) {
				return;
			}

			logger.error({ event: "worker_lane_failed", jobTypes, error }, "Job worker lane failed");
			for(const job of jobs || []) {
				try {
					if(job.job_type === IMPORT_JOB_TYPE) {
						await retryImportJob(job, error);
					} else {
						await retryOrDeadLetterJob(job, error);
					}
				} catch(retryError) {
					logger.error({ event: "job_retry_failed", jobId: job.id, error: retryError }, "Unable to schedule job retry");
				}
			}
		}

		await delay(IDLE_DELAY_MS);
	}
};

const runMaintenance = async () => {
	while(!stopping) {
		if(!argusRecovery && Date.now() - lastArgusRecoveryAt >= 60 * 1000) {
			lastArgusRecoveryAt = Date.now();
			argusRecovery = recoverArgusScans(shutdown.signal).catch((error) => {
				logger.error("[async-worker] Argus recovery failed:", error.message);
			}).finally(() => { argusRecovery = null; });
		}

		if(!searchSync && Date.now() >= nextSearchSyncAt) {
			nextSearchSyncAt = Date.now() + SEARCH_SYNC_INTERVAL_MS;
			searchSync = syncProjectSearchIndex(shutdown.signal).catch((error) => {
				if(!stopping) {
					nextSearchSyncAt = Date.now() + SEARCH_SYNC_RETRY_DELAY_MS;
					logger.error("[async-worker] project search sync failed:", error.message);
				}
			}).finally(() => { searchSync = null; });
		}

		if(Date.now() - lastCleanupAt >= CLEANUP_INTERVAL_MS) {
			lastCleanupAt = Date.now();
			try {
				await cleanupNotifications();
			} catch(error) {
				logger.error("[async-worker] notification cleanup failed:", error.message);
			}

			try {
			} catch(error) {
				logger.error({ event: "version_upload_cleanup_failed", error }, "Failed to clean archive upload sessions");
			}
		}

		await delay(IDLE_DELAY_MS);
	}

	await Promise.all([argusRecovery, searchSync]);
};

const startWorkerReadiness = async () => {
	const port = Number(process.env.WORKER_HEALTH_PORT);
	if(!port) {
		return;
	}

	healthServer = http.createServer(async (req, res) => {
		if(req.url !== "/ready") {
			res.writeHead(404).end();
			return;
		}

		try {
			shutdown.signal.throwIfAborted();
			await db.query({ sql: "SELECT id FROM async_jobs LIMIT 1", timeout: 1500 });
			res.writeHead(200).end();
		} catch {
			res.writeHead(503).end();
		}
	});

	await new Promise((resolve, reject) => {
		healthServer.once("error", reject);
		healthServer.listen(port, "127.0.0.1", resolve);
	});
};

const run = async () => {
	await db.query("SELECT id FROM async_jobs LIMIT 1");
	await startWorkerReadiness();
	logger.info(`[async-worker] ${WORKER_ID} started`);
	await Promise.all([
		runLane(["download.account"], BATCH_SIZE, processDownloadJobs),
		runLane(FANOUT_JOB_TYPES, FANOUT_JOB_BATCH_SIZE, async (jobs, signal) => {
			for(const job of jobs) {
				signal.throwIfAborted();
				try {
					await processFanoutJob(job);
				} catch(error) {
					logger.error({ event: "notification_job_failed", jobId: job.id, error }, "Unable to deliver notifications");
					await retryOrDeadLetterJob(job, error);
				}
			}
		}),
		runLane([IMPORT_JOB_TYPE], 1, async ([job], signal) => {
			await processImportJob(job, signal);
			await completeJob(job);
		}),
		runLane([STORAGE_DELETE_JOB], 1, async ([job], signal) => {
			await deleteQueuedStorageObject(job, signal);
			await completeJob(job);
		}),
		runLane([PROJECT_ANALYTICS_DELETE_JOB], 1, async ([job], signal) => {
			await deleteProjectAnalytics(job, signal);
			await completeJob(job);
		}),
		runMaintenance(),
	]);
};

const requestShutdown = (signal) => {
	if(stopping) {
		return;
	}

	logger.info(`[async-worker] received ${signal}, stopping`);
	stopping = true;
	shutdown.abort();
	healthServer?.close();
	shutdownDeadline = setTimeout(() => {
		logger.error({ event: "worker_shutdown_timeout" }, "Worker shutdown deadline exceeded");
		process.exit(1);
	}, 8000);
	
	shutdownDeadline.unref();
};

process.once("SIGTERM", () => requestShutdown("SIGTERM"));
process.once("SIGINT", () => requestShutdown("SIGINT"));

const stopMetrics = startServiceMetrics();
run().catch((error) => {
	logger.error("[async-worker] fatal error:", error);
	process.exitCode = 1;
}).finally(async () => {
	healthServer?.close();
	const results = await Promise.allSettled([
		db.end(),
		cacheClient.quit(),
		clickhouse?.close(),
		Promise.resolve().then(closeStorageClients),
	]);
	clearTimeout(shutdownDeadline);
	for(const result of results) {
		if(result.status === "rejected") {
			logger.warn({ event: "worker_dependency_close_failed", error: result.reason }, "Failed to close worker dependency");
			process.exitCode = 1;
		}
	}
});