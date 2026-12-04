const { createHash } = require("node:crypto");
const { clickhouse, hasClickHouseConfig } = require("../config/clickhouse");
const { getCacheJson, setCacheJson } = require("./cache");
const { logger } = require("../packages/shared/logger");

const getProjectPlayersInLastDaysBySlug = async ({ projectSlugs, days }) => {
	const normalizedProjectSlugs = Array.isArray(projectSlugs) ? [...new Set(projectSlugs.map((slug) => String(slug || "").trim()).filter(Boolean))].sort() : [];
	const safeDays = Math.max(1, Number.parseInt(String(days || 14), 10) || 14);
	const countsBySlug = new Map(normalizedProjectSlugs.map((slug) => [slug, 0]));

	if(!normalizedProjectSlugs.length || !hasClickHouseConfig || !clickhouse) {
		return countsBySlug;
	}

	const playersCacheKeySeed = `v3_unique_server:${safeDays}:${normalizedProjectSlugs.join(",")}`;
	const playersCacheHash = createHash("sha1").update(playersCacheKeySeed).digest("hex");
	const playersCacheKey = `modifold_project_players_period_${playersCacheHash}`;
	const cachedPlayersBySlug = await getCacheJson(playersCacheKey);
	if(cachedPlayersBySlug && typeof cachedPlayersBySlug === "object") {
		for(const slug of normalizedProjectSlugs) {
			countsBySlug.set(slug, Math.max(0, Number(cachedPlayersBySlug[slug]) || 0));
		}

		return countsBySlug;
	}

	try {
		const resultSet = await clickhouse.query({
			query: `
				SELECT
				project_slug,
				count() AS count
				FROM (
					SELECT
					project_slug,
					server_uuid,
					max(players_online) AS max_players
					FROM mod_server_updates
					WHERE project_slug IN {slugs:Array(String)}
					AND event_at >= toUInt32(toUnixTimestamp(now()) - ({interval_days:UInt32} * 86400))
					AND event_at <= now()
					GROUP BY project_slug, server_uuid
					HAVING max_players > 0
				)
				GROUP BY project_slug
			`,
			query_params: {
				interval_days: safeDays,
				slugs: normalizedProjectSlugs,
			},
			format: "JSONEachRow",
		});

		const rows = await resultSet.json();
		for(const row of rows) {
			const slug = String(row.project_slug || "").trim();
			if(!slug) {
				continue;
			}

			countsBySlug.set(slug, Math.max(0, Number(row.count) || 0));
		}

		await setCacheJson(playersCacheKey, Object.fromEntries(countsBySlug.entries()), 60 * 5);
	} catch (error) {
		logger.warn("Failed to fetch project players for period:", error.message);
	}

	return countsBySlug;
};

module.exports = { getProjectPlayersInLastDaysBySlug };