const { logger } = require("../packages/shared/logger");

const crypto = require("crypto");

const { db } = require("../config/db");

const createJobId = () => crypto.randomUUID();
const ACTIVE_LEASE = "locked_by = ? AND status = 'processing' AND locked_until > UTC_TIMESTAMP(3)";

const enqueueJob = async ({
	connection = db,
	jobType,
	idempotencyKey,
	payload,
	maxAttempts = 10,
	availableAt = null,
}) => {
	const jobId = createJobId();
	const [result] = await connection.query(
		`INSERT IGNORE INTO async_jobs
		(id, job_type, idempotency_key, payload, max_attempts, available_at)
		VALUES (?, ?, ?, ?, ?, COALESCE(?, UTC_TIMESTAMP(3)))`,
		[
			jobId,
			jobType,
			idempotencyKey,
			JSON.stringify(payload),
			Math.max(1, Number(maxAttempts) || 10),
			availableAt,
		]
	);

	if(result.affectedRows === 1) {
		return { created: true, jobId };
	}

	const [[existingJob]] = await connection.query(
		"SELECT id, status FROM async_jobs WHERE idempotency_key = ? LIMIT 1",
		[idempotencyKey]
	);

	return {
		created: false,
		jobId: existingJob?.id || null,
		status: existingJob?.status || null,
	};
};

const claimJobs = async ({ jobTypes, limit = 100, leaseSeconds = 60 }) => {
	const normalizedTypes = [...new Set(jobTypes.map((value) => String(value || "").trim()).filter(Boolean))];
	if(!normalizedTypes.length) {
		return [];
	}

	const connection = await db.getConnection();
	const typePlaceholders = normalizedTypes.map(() => "?").join(", ");
	const leaseId = crypto.randomUUID();

	try {
		await connection.beginTransaction();
		const [rows] = await connection.query(
			`SELECT *
			FROM async_jobs
			WHERE job_type IN (${typePlaceholders})
			AND status IN ('pending', 'processing')
			AND available_at <= UTC_TIMESTAMP(3)
			AND (locked_until IS NULL OR locked_until < UTC_TIMESTAMP(3))
			ORDER BY created_at ASC
			LIMIT ?
			FOR UPDATE SKIP LOCKED`,
			[...normalizedTypes, Math.max(1, Number(limit) || 100)]
		);

		if(rows.length) {
			const placeholders = rows.map(() => "?").join(", ");
			await connection.query(
				`UPDATE async_jobs
				SET status = 'processing',
				locked_at = UTC_TIMESTAMP(3),
				locked_until = DATE_ADD(UTC_TIMESTAMP(3), INTERVAL ? SECOND),
				locked_by = ?
				WHERE id IN (${placeholders})`,
				[Math.max(10, Number(leaseSeconds) || 60), leaseId, ...rows.map((row) => row.id)]
			);
		}

		const jobs = rows.map((row) => ({
			...row,
			leaseId,
			payload: typeof row.payload === "string" ? JSON.parse(row.payload) : row.payload,
			result: typeof row.result === "string" ? JSON.parse(row.result) : row.result,
		}));
		await connection.commit();
		return jobs;
	} catch(error) {
		await connection.rollback();
		throw error;
	} finally {
		connection.release();
	}
};

const renewJobLease = async (leaseId, leaseSeconds) => {
	const [result] = await db.query(
		`UPDATE async_jobs
		SET locked_until = DATE_ADD(UTC_TIMESTAMP(3), INTERVAL ? SECOND)
		WHERE ${ACTIVE_LEASE}`,
		[leaseSeconds, leaseId]
	);
	return result.affectedRows > 0;
};

const releaseJobLease = (leaseId) => db.query(
	`UPDATE async_jobs SET status = 'pending', locked_at = NULL, locked_until = NULL, locked_by = NULL
	WHERE ${ACTIVE_LEASE}`,
	[leaseId]
);

const completeJobs = async (jobIds, leaseId) => {
	if(!jobIds.length) {
		return;
	}

	const placeholders = jobIds.map(() => "?").join(", ");
	await db.query(
		`UPDATE async_jobs
		SET status = 'completed', completed_at = UTC_TIMESTAMP(3),
		locked_at = NULL, locked_until = NULL, locked_by = NULL, last_error = NULL
		WHERE id IN (${placeholders}) AND ${ACTIVE_LEASE}`,
		[...jobIds, leaseId]
	);
};

const completeJob = (job) => completeJobs([job.id], job.leaseId);

const retryOrDeadLetterJob = async (job, error, connection = db) => {
	const attempts = Number(job.attempts || 0) + 1;
	const maxAttempts = Math.max(1, Number(job.max_attempts) || 10);
	const dead = attempts >= maxAttempts;
	const baseDelaySeconds = Math.min(1800, Math.max(1, 2 ** Math.min(attempts, 10)));
	const delaySeconds = Math.max(1, Math.floor(baseDelaySeconds * (0.5 + Math.random())));

	const [result] = await connection.query(
		`UPDATE async_jobs
		SET status = ?, attempts = ?,
		available_at = IF(? = 'dead', available_at, DATE_ADD(UTC_TIMESTAMP(3), INTERVAL ? SECOND)),
		locked_at = NULL, locked_until = NULL, locked_by = NULL, last_error = ?
		WHERE id = ? AND ${ACTIVE_LEASE}`,
		[
			dead ? "dead" : "pending",
			attempts,
			dead ? "dead" : "pending",
			delaySeconds,
			String(error?.message || error || "Unknown worker error").slice(0, 1000),
			job.id,
			job.leaseId,
		]
	);

	if(dead && result.affectedRows) {
		logger.error(`[async-worker] job ${job.id} moved to DLQ after ${attempts} attempts`);
	}

	return { dead: dead && result.affectedRows > 0 };
};

module.exports = {
	ACTIVE_LEASE,
	claimJobs,
	completeJob,
	completeJobs,
	createJobId,
	enqueueJob,
	releaseJobLease,
	renewJobLease,
	retryOrDeadLetterJob,
};