const { createHash } = require("node:crypto");
const { enqueueJob } = require("./asyncJobs");
const { clickhouse, hasClickHouseConfig } = require("../config/clickhouse");
const { queueStoragePrefixDelete } = require("./storageCleanupJobs");

const PROJECT_ANALYTICS_DELETE_JOB = "analytics.project.delete";

const deleteProjects = async (connection, projects) => {
	if(!projects.length) {
		return;
	}
	const ids = projects.map((project) => project.id);
	const slugs = projects.map((project) => project.slug).filter(Boolean);
	for(const id of ids) {
		await queueStoragePrefixDelete(connection, `projects/${id}`, "public");
		await queueStoragePrefixDelete(connection, `quarantine/projects/${id}`, "private");
	}

	await connection.query("DELETE FROM project_versions WHERE project_id IN (?)", [ids]);
	await connection.query("DELETE FROM project_gallery WHERE project_id IN (?)", [ids]);
	await connection.query("DELETE FROM project_likes WHERE project_id IN (?)", [ids]);
	try {
		await connection.query("DELETE FROM project_ad_impressions WHERE project_id IN (?)", [ids]);
	} catch(error) {
		if(error.code !== "ER_NO_SUCH_TABLE") {
			throw error;
		}
	}
	await connection.query(
		`DELETE FROM notification_events
		WHERE event_type = 'project_collaboration_invite' AND object_type = 'project' AND object_id IN (?)`,
		[ids]
	);
	await connection.query("DELETE FROM projects WHERE id IN (?)", [ids]);

	if(hasClickHouseConfig && slugs.length) {
		const cutoff = Math.floor(Date.now() / 1000);
		const signature = createHash("sha256").update(JSON.stringify([ids, cutoff])).digest("hex");
		await enqueueJob({
			connection,
			jobType: PROJECT_ANALYTICS_DELETE_JOB,
			idempotencyKey: `analytics:delete:${signature}`,
			payload: { slugs, cutoff },
		});
	}
};

const deleteProjectAnalytics = async (job, signal) => {
	if(!clickhouse) {
		throw new Error("ClickHouse is required to clean up project analytics");
	}
	await clickhouse.command({
		query: "ALTER TABLE project_events DELETE WHERE project_slug IN {slugs:Array(String)} AND created_at <= toDateTime({cutoff:UInt32})",
		query_params: { slugs: job.payload.slugs, cutoff: job.payload.cutoff },
		clickhouse_settings: { mutations_sync: 1 },
		abort_signal: signal,
	});
};

module.exports = { PROJECT_ANALYTICS_DELETE_JOB, deleteProjectAnalytics, deleteProjects };