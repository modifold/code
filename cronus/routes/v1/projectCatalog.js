const { logger } = require("../../packages/shared/logger");
const { requireProjectPermission } = require("../../middleware/projectAccess");
const { db } = require("../../config/db");
const auth = require("../../middleware/auth");
const { ORG_PROJECT_PERMISSIONS, resolveProjectAccess, hasProjectPermission } = require("../../utils/organizations");
const { getProjectPlayersInLastDaysBySlug } = require("../../utils/projectPlayers");
const { getCacheJson, setCacheJson, getCacheGeneration } = require("../../utils/cache");
const { buildBooleanFullTextSearch, buildCursorPage, createCanonicalCacheKey, decodeCursor, getCursorContext, normalizeCsvFilter, normalizeEnum, normalizeSearch, parsePagination } = require("../../utils/queryPagination");
const { getGameVersionBranch, normalizeGameVersionBranches } = require("../../utils/gameVersionBranches");
const { normalizeProjectType, parseVersionArray } = require("../../utils/projectDetails");

const registerProjectCatalogRoutes = (router) => {
	router.get("/", async (req, res) => {
		try {
			const pagination = parsePagination(req.query, { defaultLimit: 20, maxLimit: 50 });
			const normalizedType = req.query.type ? normalizeProjectType(req.query.type) : null;
			const sort = normalizeEnum(req.query.sort, ["downloads", "recent", "updated"], "downloads");
			const order = normalizeEnum(req.query.order, ["asc", "desc"], "desc");
			const search = normalizeSearch(req.query.search);
			const fullTextSearch = buildBooleanFullTextSearch(search);
			const tags = normalizeCsvFilter(req.query.tags, { name: "tags" });
			const gameVersions = normalizeGameVersionBranches(normalizeCsvFilter(req.query.game_versions, { name: "game_versions", maxItems: 128 }));
			const loaders = normalizeCsvFilter(req.query.loaders, { name: "loaders" });
			const normalizedDependencyProject = normalizeSearch(req.query.dependency_project, { maxLength: 120 });
			const normalizedDependencyType = normalizeEnum(req.query.dependency_type, ["required", "optional", "embedded"], "required", {
				name: "dependency type",
				rejectInvalid: req.query.dependency_type !== undefined,
			});

			if(req.query.type && !normalizedType) {
				return res.status(400).json({ message: "Invalid project type" });
			}

			const normalizedFilters = {
				type: normalizedType,
				search,
				tags,
				game_versions: gameVersions,
				loaders,
				dependency_project: normalizedDependencyProject,
				dependency_type: normalizedDependencyProject ? normalizedDependencyType : null,
			};
			const cursorContext = getCursorContext(normalizedFilters);
			const cursor = decodeCursor(req.query.cursor, { sort: `${sort}:${order}`, context: cursorContext });
			const sortConfig = {
				downloads: { expression: "COALESCE(p.downloads, 0)", column: "downloads" },
				recent: { expression: "p.created_at", column: "created_at" },
				updated: { expression: "p.updated_at", column: "updated_at" },
			}[sort];
			const direction = order.toUpperCase();
			const cursorOperator = order === "asc" ? ">" : "<";
			const canonicalQuery = {
				...normalizedFilters,
				sort,
				order,
				limit: pagination.limit,
				page: cursor ? null : pagination.page,
				cursor: cursor ? req.query.cursor : null,
			};
			const cacheable = !search && tags.length === 0 && gameVersions.length === 0 && loaders.length === 0 && !normalizedDependencyProject;
			const cacheGeneration = cacheable ? await getCacheGeneration("projects") : null;
			const cacheKey = cacheable ? createCanonicalCacheKey(`modifold_projects_${cacheGeneration}`, canonicalQuery) : null;

			if(cacheKey) {
				const cachedResponse = await getCacheJson(cacheKey);
				if(cachedResponse) {
					res.set("Cache-Control", "public, max-age=60, s-maxage=60, stale-while-revalidate=30");
					return res.json(cachedResponse);
				}
			}

			let query = `
				SELECT p.id, p.slug, p.title, p.summary, p.icon_url, p.color, COALESCE(p.downloads, 0) AS downloads, p.followers, p.created_at, p.updated_at, p.project_type, p.tags, p.license_id, p.license_name, p.show_players_last_14d,
				u.username, u.slug AS user_slug, u.avatar, u.id AS user_id, u.isVerified, u.active_profile_badge AS activeProfileBadge,
				o.id AS organization_id, o.slug AS organization_slug, o.name AS organization_name, o.icon_url AS organization_icon_url, o.summary AS organization_summary,
				(SELECT display_version.game_versions FROM project_versions display_version WHERE display_version.project_id = p.id AND display_version.moderation_status = 'approved' ORDER BY display_version.created_at DESC, display_version.id DESC LIMIT 1) AS game_versions,
				(SELECT display_version.loaders FROM project_versions display_version WHERE display_version.project_id = p.id AND display_version.moderation_status = 'approved' ORDER BY display_version.created_at DESC, display_version.id DESC LIMIT 1) AS loaders,
				(SELECT url FROM project_gallery WHERE project_id = p.id AND featured = 1 ORDER BY id ASC LIMIT 1) AS featured_image
				FROM projects p
				LEFT JOIN users u ON p.user_id = u.id
				LEFT JOIN organization_projects op ON op.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci
				LEFT JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci
			`;
			let countQuery = "SELECT COUNT(*) AS total FROM projects p";
			let whereClause = " WHERE p.status = 'approved' AND p.is_archived = 0 AND p.visibility = 'public'";
			const params = [];
			const countParams = [];
			const addFilterParams = (...values) => {
				params.push(...values);
				countParams.push(...values);
			};

			if(normalizedType) {
				whereClause += " AND p.project_type = ?";
				addFilterParams(normalizedType);
			}

			if(search) {
				if(fullTextSearch) {
					whereClause += " AND MATCH(p.title, p.summary) AGAINST (? IN BOOLEAN MODE)";
					addFilterParams(fullTextSearch);
				} else {
					const prefixSearch = `${search.replace(/[\\%_]/g, "\\$&")}%`;
					whereClause += " AND p.title LIKE ?";
					addFilterParams(prefixSearch);
				}
			}

			if(tags.length > 0) {
				whereClause += ` AND (${tags.map(() => "FIND_IN_SET(?, p.tags)").join(" OR ")})`;
				addFilterParams(...tags);
			}

			if(gameVersions.length > 0 || loaders.length > 0) {
				const compatibilityWhere = ["compatible_version.project_id = p.id", "compatible_version.moderation_status = 'approved'"];
				const compatibilityParams = [];
				if(gameVersions.length > 0) {
					const [knownVersions] = await db.query("SELECT version FROM game_versions");
					const compatibleValues = [...new Set(gameVersions.flatMap((version) => (
						version.endsWith(".x")
							? [version, version.slice(0, -2), ...knownVersions.map((row) => row.version).filter((known) => getGameVersionBranch(known) === version)]
							: [version]
					)))];
					compatibilityWhere.push(`(${compatibleValues.map(() => "JSON_CONTAINS(compatible_version.game_versions, ?)").join(" OR ")})`);
					compatibilityParams.push(...compatibleValues.map(JSON.stringify));
				}

				if(loaders.length > 0) {
					compatibilityWhere.push(`(${loaders.map(() => "JSON_CONTAINS(compatible_version.loaders, ?)").join(" OR ")})`);
					compatibilityParams.push(...loaders.map(JSON.stringify));
				}

				whereClause += ` AND EXISTS (SELECT 1 FROM project_versions compatible_version WHERE ${compatibilityWhere.join(" AND ")})`;
				addFilterParams(...compatibilityParams);
			}

			if(normalizedDependencyProject) {
				whereClause += ` AND EXISTS (
					SELECT 1 FROM dependencies d
					INNER JOIN project_versions source_version ON source_version.id = d.version_id
					WHERE source_version.project_id = p.id
					AND source_version.moderation_status = 'approved'
					AND d.project_id = ?
					AND d.dependency_type = ?
				)`;
				addFilterParams(normalizedDependencyProject, normalizedDependencyType);
			}

			countQuery += whereClause;
			query += whereClause;
			if(cursor) {
				query += ` AND (${sortConfig.expression} ${cursorOperator} ? OR (${sortConfig.expression} = ? AND p.id ${cursorOperator} ?))`;
				params.push(cursor.value, cursor.value, cursor.id);
			}

			query += ` ORDER BY ${sortConfig.expression} ${direction}, p.id ${direction} LIMIT ?`;
			params.push(pagination.limit + 1);
			if(!cursor) {
				query += " OFFSET ?";
				params.push(pagination.offset);
			}

			const [projectRows] = await db.query(query, params);
			const [[{ total }]] = await db.query(countQuery, countParams);
			const cursorPage = buildCursorPage({
				rows: projectRows,
				limit: pagination.limit,
				sort: `${sort}:${order}`,
				sortColumn: sortConfig.column,
				context: cursorContext,
			});
			const projects = cursorPage.items;

			const projectSlugs = projects.filter((project) => Number(project.show_players_last_14d) === 1).map((project) => project.slug).filter(Boolean);
			const playersLast14DaysBySlug = await getProjectPlayersInLastDaysBySlug({
				projectSlugs,
				days: 14,
			});

			const responseData = {
				projects: projects.map((project) => ({
					id: project.id,
					slug: project.slug,
					title: project.title,
					summary: project.summary,
					icon_url: project.icon_url || "https://modifold.com/images/no-project-icon.svg",
					color: project.color,
					downloads: project.downloads,
					show_players_last_14d: Number(project.show_players_last_14d) === 1,
					players_last_14d: playersLast14DaysBySlug.get(project.slug) || 0,
					followers: project.followers,
					user_id: project.user_id,
					created_at: project.created_at,
					updated_at: project.updated_at,
					project_type: project.project_type,
					license: { id: project.license_id, name: project.license_name },
					tags: project.tags ? project.tags.split(",").map((tag) => tag.trim()) : [],
					game_versions: normalizeGameVersionBranches(parseVersionArray(project.game_versions)),
					loaders: parseVersionArray(project.loaders),
					gallery: project.featured_image ? [{ url: project.featured_image, featured: 1 }] : [],
					owner: project.organization_slug ? {
						id: project.organization_id,
						username: project.organization_name,
						slug: project.organization_slug,
						avatar: project.organization_icon_url || "https://modifold.com/images/no-project-icon.svg",
						summary: project.organization_summary || "",
						isVerified: 0,
						type: "organization",
						profile_url: `/organization/${project.organization_slug}`,
					} : {
						username: project.username,
						slug: project.user_slug,
						avatar: project.avatar,
						isVerified: project.isVerified,
						activeProfileBadge: project.activeProfileBadge,
						type: "user",
						profile_url: `/user/${project.user_slug}`,
					},
				})),
				totalPages: Math.ceil(total / pagination.limit),
				currentPage: pagination.page,
				pagination: {
					mode: cursor ? "cursor" : "offset",
					limit: pagination.limit,
					hasMore: cursorPage.hasMore,
					nextCursor: cursorPage.nextCursor,
				},
			};

			if(cacheKey) {
				await setCacheJson(cacheKey, responseData, 60);
			}

			res.set("Cache-Control", "public, max-age=60, s-maxage=60, stale-while-revalidate=30");
			res.json(responseData);
		} catch (error) {
			if(!error.statusCode) {
				logger.error("Error fetching projects:", error);
			}

			res.status(error.statusCode || 500).json({ message: error.statusCode ? error.message : "Error fetching projects", error: error.statusCode ? undefined : error.message });
		}
	});

	router.put("/:slug/tags", auth, async (req, res) => {
		try {
			const { slug } = req.params;
			const { tags } = req.body;

			if(!Array.isArray(tags)) {
				return res.status(400).json({ message: "Tags must be an array with a maximum of 3 tags" });
			}

			const [projectRows] = await db.query("SELECT id, user_id, project_type FROM projects WHERE slug = ?", [slug]);
			if(!projectRows.length) {
				return res.status(404).json({ message: "Project not found" });
			}

			const project = projectRows[0];
			const access = await requireProjectPermission(res, {
				project,
				userId: req.user.id,
				permission: ORG_PROJECT_PERMISSIONS.EDIT_DETAILS,
			});

			if(!access) {
				return;
			}

			const [tagRows] = await db.query(
				"SELECT name FROM project_tags WHERE project_type = ? AND is_active = 1",
				[project.project_type]
			);
			const validTags = tagRows.map((row) => row.name);
			if(tags.some((tag) => !validTags.includes(tag))) {
				return res.status(400).json({ message: "Invalid tags for project type" });
			}

			await db.query("UPDATE projects SET tags = ? WHERE slug = ?", [tags.join(","), slug]);

			res.json({ success: true, message: "Tags updated", tags });
		} catch (error) {
			logger.error("Error updating tags:", error);
			res.status(500).json({ message: "Error updating tags", error: error.message });
		}
	});

	router.get('/user/projects', auth, async (req, res) => {
		try {
			const { page: normalizedPage, limit: normalizedLimit, offset } = parsePagination(req.query, { defaultLimit: 20, maxLimit: 100 });

			const [projects] = await db.query(
				`
				SELECT DISTINCT
				p.id,
				p.slug,
				p.title,
				p.summary,
				p.icon_url,
				p.downloads,
				p.created_at,
				p.updated_at,
				p.project_type,
				p.tags,
				p.user_id,
				p.is_archived,
				u.username,
				u.slug AS user_slug,
				u.avatar,
				u.isVerified,
				u.active_profile_badge AS activeProfileBadge,
				o.id AS organization_id,
				o.slug AS organization_slug,
				o.name AS organization_name,
				o.icon_url AS organization_icon_url,
				o.summary AS organization_summary
				FROM projects p
				LEFT JOIN users u ON u.id = p.user_id
				LEFT JOIN project_members pm ON pm.project_id = p.id AND pm.user_id = ? AND pm.status IN ('accept', 'accepted')
				LEFT JOIN organization_projects op ON op.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci
				LEFT JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci
				LEFT JOIN organization_members om ON om.organization_id COLLATE utf8mb4_unicode_ci = o.id COLLATE utf8mb4_unicode_ci AND om.user_id = ? AND om.status = 'accepted'
				LEFT JOIN organization_member_project_overrides ompo ON ompo.organization_id = om.organization_id AND ompo.user_id = om.user_id AND ompo.project_id = p.id
				WHERE p.user_id = ? OR pm.user_id = ? OR (om.user_id = ? AND (om.project_access_mode = 'all' OR ompo.id IS NOT NULL))
				ORDER BY p.updated_at DESC
				LIMIT ? OFFSET ?
				`,
				[req.user.id, req.user.id, req.user.id, req.user.id, req.user.id, normalizedLimit, Number(offset)]
			);

			const [[{ total }]] = await db.query(
				`
				SELECT COUNT(DISTINCT p.id) AS total
				FROM projects p
				LEFT JOIN project_members pm ON pm.project_id = p.id AND pm.user_id = ? AND pm.status IN ('accept', 'accepted')
				LEFT JOIN organization_projects op ON op.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci
				LEFT JOIN organization_members om ON om.organization_id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci AND om.user_id = ? AND om.status = 'accepted'
				LEFT JOIN organization_member_project_overrides ompo ON ompo.organization_id = om.organization_id AND ompo.user_id = om.user_id AND ompo.project_id = p.id
				WHERE p.user_id = ? OR pm.user_id = ? OR (om.user_id = ? AND (om.project_access_mode = 'all' OR ompo.id IS NOT NULL))
				`,
				[req.user.id, req.user.id, req.user.id, req.user.id, req.user.id]
			);

			const mappedProjects = [];
			for(const project of projects) {
				const access = await resolveProjectAccess(db, project.id, req.user.id);
				const profileUrl = project.organization_slug ? `/organization/${project.organization_slug}` : `/user/${project.user_slug}`;

				mappedProjects.push({
					id: project.id,
					slug: project.slug,
					title: project.title,
					summary: project.summary,
					icon_url: project.icon_url || "https://modifold.com/images/no-project-icon.svg",
					downloads: project.downloads,
					created_at: project.created_at,
					updated_at: project.updated_at,
					project_type: project.project_type,
					is_archived: Boolean(project.is_archived),
					tags: project.tags ? project.tags.split(",").map((tag) => tag.trim()) : [],
					owner: project.organization_slug ? {
						id: project.organization_id,
						username: project.organization_name,
						slug: project.organization_slug,
						avatar: project.organization_icon_url || "https://modifold.com/images/no-project-icon.svg",
						summary: project.organization_summary || "",
						type: "organization",
						profile_url: profileUrl,
						isVerified: 0,
					} : {
						username: project.username,
						slug: project.user_slug,
						avatar: project.avatar,
						isVerified: project.isVerified,
						activeProfileBadge: project.activeProfileBadge,
						type: "user",
						profile_url: profileUrl,
					},
					permissions: {
						can_edit: hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.EDIT_DETAILS) || hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.EDIT_BODY) || hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.EDIT_GALLERY) || hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.MANAGE_VERSIONS),
					},
				});
			}

			res.json({
				projects: mappedProjects,
				totalPages: Math.ceil(total / normalizedLimit),
				currentPage: normalizedPage,
			});
		} catch (error) {
			if(!error.statusCode) {
				logger.error('Error fetching user projects:', error);
			}
			res.status(error.statusCode || 500).json({ message: error.statusCode ? error.message : 'Error fetching user projects', error: error.statusCode ? undefined : error.message });
		}
	});
};

module.exports = { registerProjectCatalogRoutes };