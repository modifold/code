const { getRequestCountryCode, getRequestIpAddress } = require("../../utils/clientIp");
const { logger } = require("../../packages/shared/logger");
const { getProjectAccess, getUserRole } = require("../../middleware/projectAccess");
const { db } = require("../../config/db");
const { clickhouse, hasClickHouseConfig } = require("../../config/clickhouse");
const auth = require("../../middleware/auth");
const { PROJECT_COLLABORATOR_PERMISSION_KEYS, hasProjectPermission } = require("../../utils/organizations");
const { getCacheJson, setCacheJson } = require("../../utils/cache");
const { bumpProjectCacheVersion } = require("../../utils/projectCache");
const { getProjectBySlug } = require("../../utils/projectDetails");

const assertClickHouseConfigured = () => {
	if(!hasClickHouseConfig || !clickhouse) {
		throw new Error("ClickHouse is not configured");
	}
};

const insertProjectEvent = async ({ projectSlug, versionId = null, eventType, ipAddress = null, countryCode = null }) => {
	assertClickHouseConfigured();

	await clickhouse.insert({
		table: "project_events",
		values: [{
			project_slug: projectSlug,
			version_id: versionId === null || versionId === undefined ? null : String(versionId),
			event_type: eventType,
			ip_address: ipAddress,
			country_code: countryCode,
		}],
		format: "JSONEachRow",
	});
};

const hasRecentProjectEvent = async ({ projectSlug, eventType, ipAddress, windowMinutes }) => {
	assertClickHouseConfigured();

	const resultSet = await clickhouse.query({
		query: `
			SELECT 1 AS has_recent
			FROM project_events
			WHERE project_slug = {project_slug:String}
			AND event_type = {event_type:String}
			AND ip_address = {ip_address:String}
			AND created_at >= now() - toIntervalMinute({window_minutes:UInt32})
			LIMIT 1
		`,
		query_params: {
			project_slug: projectSlug,
			event_type: eventType,
			ip_address: ipAddress,
			window_minutes: windowMinutes,
		},
		format: "JSONEachRow",
	});

	const rows = await resultSet.json();
	return rows.length > 0;
};

const getProjectEventRows = async ({ projectSlugs, timeRange }) => {
	assertClickHouseConfigured();

	if(!projectSlugs.length) {
		return [];
	}

	let intervalClause = "INTERVAL 30 DAY";
	if(timeRange === "3d") {
		intervalClause = "INTERVAL 3 DAY";
	} else if(timeRange === "7d") {
		intervalClause = "INTERVAL 7 DAY";
	} else if(timeRange === "1y") {
		intervalClause = "INTERVAL 1 YEAR";
	}

	const resultSet = await clickhouse.query({
		query: `
			SELECT
			project_slug,
			toDate(created_at, 'UTC') AS date,
			event_type,
			countIf(event_id IS NULL OR event_type != 'download') + uniqExactIf(event_id, event_id IS NOT NULL AND event_type = 'download') AS count
			FROM project_events
			WHERE project_slug IN {slugs:Array(String)}
			AND created_at >= now() - ${intervalClause}
			GROUP BY project_slug, event_type, date
			ORDER BY project_slug ASC, date ASC
		`,
		query_params: { slugs: projectSlugs },
		format: "JSONEachRow",
	});

	return await resultSet.json();
};

const PROJECT_ANALYTICS_TIME_RANGES = {
	"3d": { days: 3 },
	"7d": { days: 7 },
	"30d": { days: 30 },
	"90d": { days: 90 },
};

const getProjectAnalyticsTimeRange = (timeRange) => PROJECT_ANALYTICS_TIME_RANGES[timeRange] ? timeRange : "7d";

const formatUtcDate = (date) => {
	const year = date.getUTCFullYear();
	const month = `${date.getUTCMonth() + 1}`.padStart(2, "0");
	const day = `${date.getUTCDate()}`.padStart(2, "0");
	return `${year}-${month}-${day}`;
};

const buildEmptyDailySeries = (days) => {
	const endDate = new Date();
	endDate.setUTCHours(0, 0, 0, 0);

	const points = [];
	for(let index = days - 1; index >= 0; index -= 1) {
		const pointDate = new Date(endDate);
		pointDate.setUTCDate(endDate.getUTCDate() - index);
		points.push({
			date: formatUtcDate(pointDate),
			count: 0,
		});
	}

	return points;
};

const getProjectEventSeries = async ({ projectSlug, eventType, days }) => {
	assertClickHouseConfigured();

	const resultSet = await clickhouse.query({
		query: `
			SELECT
			toDate(created_at, 'UTC') AS date,
			countIf(event_id IS NULL) + uniqExactIf(event_id, event_id IS NOT NULL) AS count
			FROM project_events
			WHERE project_slug = {project_slug:String}
			AND event_type = {event_type:String}
			AND created_at >= now() - toIntervalDay({interval_days:UInt32})
			GROUP BY date
			ORDER BY date ASC
		`,
		query_params: {
			project_slug: projectSlug,
			event_type: eventType,
			interval_days: days,
		},
		format: "JSONEachRow",
	});

	const rows = await resultSet.json();
	const countsByDate = new Map(rows.map((row) => [String(row.date), Number(row.count) || 0]));

	return buildEmptyDailySeries(days).map((point) => ({
		...point,
		count: countsByDate.get(point.date) || 0,
	}));
};

const getProjectDownloadCountries = async ({ projectSlug, days }) => {
	assertClickHouseConfigured();

	const resultSet = await clickhouse.query({
		query: `
			SELECT
			lower(country_code) AS country_code,
			countIf(event_id IS NULL OR event_type != 'download') + uniqExactIf(event_id, event_id IS NOT NULL AND event_type = 'download') AS count
			FROM project_events
			WHERE project_slug = {project_slug:String}
			AND event_type = 'download'
			AND created_at >= now() - toIntervalDay({interval_days:UInt32})
			AND country_code IS NOT NULL
			AND country_code != ''
			GROUP BY country_code
			ORDER BY count DESC, country_code ASC
			LIMIT 50
		`,
		query_params: {
			project_slug: projectSlug,
			interval_days: days,
		},
		format: "JSONEachRow",
	});

	const rows = await resultSet.json();

	return rows.map((row) => ({
		country_code: String(row.country_code || "").toLowerCase(),
		count: Number(row.count) || 0,
	})).filter((row) => /^[a-z]{2}$/.test(row.country_code));
};

const registerProjectAnalyticsRoutes = (router) => {
	router.post('/:slug/view', async (req, res) => {
		const { slug } = req.params;
		const ipAddress = getRequestIpAddress(req);
		const countryCode = getRequestCountryCode(req);

		try {
			const [project] = await db.query('SELECT id, slug FROM projects WHERE slug = ?', [slug]);
			if(!project.length) {
				return res.status(404).json({ message: 'Project not found' });
			}

			const projectSlug = project[0].slug;
			const windowMinutes = 360;
			const shouldCount = ipAddress ? !(await hasRecentProjectEvent({
				projectSlug,
				eventType: "view",
				ipAddress,
				windowMinutes,
			})) : false;

			if(shouldCount) {
				await insertProjectEvent({
					projectSlug,
					eventType: 'view',
					ipAddress,
					countryCode,
				});
				await db.query('UPDATE projects SET views = views + 1 WHERE id = ?', [project[0].id]);
				await bumpProjectCacheVersion(projectSlug);
			}

			const [[{ totalViews }]] = await db.query(
				'SELECT views AS totalViews FROM projects WHERE id = ?',
				[project[0].id]
			);

			res.json({ success: true, counted: shouldCount, windowMinutes, totalViews });
		} catch (error) {
			logger.error('Error tracking view:', error);
			res.status(500).json({ message: 'Error tracking view', error: error.message });
		}
	});

	router.get('/user/projects/analytics', auth, async (req, res) => {
		try {
			const { time_range = '30d', project_id } = req.query;
			const userId = req.user.id;

			const params = [userId];
			let query = `
				SELECT p.id, p.slug, p.title
				FROM projects p
				WHERE p.user_id = ? AND p.status = 'approved'
			`;

			if(project_id) {
				query += ' AND p.id = ?';
				params.push(project_id);
			}

			query += ' ORDER BY p.id ASC';

			const [projects] = await db.query(query, params);

			const projectsMap = {};
			const projectSlugToId = new Map();

			projects.forEach((projectRow) => {
				projectsMap[projectRow.id] = {
					id: projectRow.id,
					slug: projectRow.slug,
					title: projectRow.title,
					data: [],
				};
				projectSlugToId.set(projectRow.slug, projectRow.id);
			});

			const analyticsRows = await getProjectEventRows({
				projectSlugs: projects.map((projectRow) => projectRow.slug),
				timeRange: time_range,
			});

			analyticsRows.forEach((row) => {
				const projectId = projectSlugToId.get(row.project_slug);
				if(!projectId || !projectsMap[projectId]) {
					return;
				}

				projectsMap[projectId].data.push({
					date: row.date,
					type: row.event_type,
					count: Number(row.count),
				});
			});

			res.json({ analytics: Object.values(projectsMap) });
		} catch (error) {
			logger.error('Error fetching project analytics:', error);
			res.status(500).json({ message: 'Error fetching project analytics', error: error.message });
		}
	});

	router.get("/:slug/analytics", auth, async (req, res) => {
		try {
			const { slug } = req.params;
			const userId = req.user.id;
			const normalizedTimeRange = getProjectAnalyticsTimeRange(String(req.query.time_range || "7d"));

			const project = await getProjectBySlug(slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const [access, userRole] = await Promise.all([
				getProjectAccess({ project, userId }),
				getUserRole(userId),
			]);
			const isModerator = userRole === "admin" || userRole === "moderator";
			const canAccess = isModerator
				|| hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.VIEW_ANALYTICS);

			if(!canAccess) {
				return res.status(403).json({
					message: "Access denied. You do not have permissions to view this project analytics.",
				});
			}

			const cacheKey = `modifold_project_settings_analytics_${slug}_${normalizedTimeRange}`;
			const cachedAnalytics = await getCacheJson(cacheKey);
			if(cachedAnalytics) {
				return res.json(cachedAnalytics);
			}

			const { days } = PROJECT_ANALYTICS_TIME_RANGES[normalizedTimeRange];

			const [downloads, views, countries] = await Promise.all([
				getProjectEventSeries({ projectSlug: slug, eventType: "download", days }),
				getProjectEventSeries({ projectSlug: slug, eventType: "view", days }),
				getProjectDownloadCountries({ projectSlug: slug, days }),
			]);

			const responseData = {
				slug,
				time_range: normalizedTimeRange,
				downloads,
				views,
				countries,
				totals: {
					downloads: downloads.reduce((sum, point) => sum + point.count, 0),
					views: views.reduce((sum, point) => sum + point.count, 0),
					countries: countries.reduce((sum, country) => sum + country.count, 0),
				},
			};

			await setCacheJson(cacheKey, responseData, 60 * 5);

			res.json(responseData);
		} catch (error) {
			logger.error("Error fetching project analytics page data:", error);
			res.status(500).json({ message: "Error fetching project analytics", error: error.message });
		}
	});
};

module.exports = { registerProjectAnalyticsRoutes };