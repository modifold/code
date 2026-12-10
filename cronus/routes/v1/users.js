const { getAuthorSupportRecipient, normalizeSupportUsername } = require("../../utils/authorSupport");
const { imageUpload } = require("../../middleware/imageUpload");
const { commitRequestImages, processImage, storeImageForRequest } = require("../../utils/images");
const { logger } = require("../../packages/shared/logger");

const express = require("express");
const { db } = require("../../config/db");
const auth = require("../../middleware/auth");
const { getProjectPlayersInLastDaysBySlug } = require("../../utils/projectPlayers");
const { getCacheJson, setCacheJson, getCacheGeneration } = require("../../utils/cache");
const router = express.Router();
const { sanitizePlainText, sanitizeSocialLinks, containsEmoji } = require("../../utils/sanitize");
const { normalizeSlugInput, validateSlug, getSlugValidationMessage } = require("../../utils/slug");
const { getUnlockedProfileBadges, getVisibleProfileBadge, normalizeProfileBadgeCode } = require("../../utils/profileBadges");
const { deleteProjects } = require("../../utils/projectDeletion");
const { queueStorageDelete, queueStoragePrefixDelete } = require("../../utils/storageCleanupJobs");
const { deleteObject, getPublicObjectKeyFromUrl } = require("../../utils/fileHosting");
const { buildBooleanFullTextSearch, buildCursorPage, createCanonicalCacheKey, decodeCursor, getCursorContext, normalizeEnum, normalizeSearch, parsePagination } = require("../../utils/queryPagination");

const deleteUserMediaUrl = async (url, userId) => {
	const objectKey = getPublicObjectKeyFromUrl(url);
	if(objectKey && (!objectKey.includes("/") || objectKey.startsWith(`users/${userId}/`))) {
		await deleteObject(objectKey);
	}
};

const uploadProfileImages = imageUpload({ maxMiB: 10, fields: ["avatar", "cover"] });

router.put("/me", auth, uploadProfileImages, async (req, res) => {
    const { username, slug, description, social_links, buy_me_a_coffee, ko_fi } = req.body;
	const updatesBuyMeACoffee = buy_me_a_coffee !== undefined;
	const updatesKoFi = ko_fi !== undefined;
	const buyMeACoffeeUsername = normalizeSupportUsername("buy_me_a_coffee", buy_me_a_coffee);
	const koFiUsername = normalizeSupportUsername("ko_fi", ko_fi);
	if(updatesBuyMeACoffee && buyMeACoffeeUsername === undefined) {
		return res.status(400).json({ code: "invalid_buy_me_a_coffee", message: "Invalid Buy Me a Coffee profile" });
	}
	if(updatesKoFi && koFiUsername === undefined) {
		return res.status(400).json({ code: "invalid_ko_fi", message: "Invalid Ko-fi profile" });
	}
	if(buyMeACoffeeUsername && koFiUsername) {
		return res.status(400).json({ code: "multiple_support_providers", message: "Choose one support provider" });
	}
    let avatarFile = req.files?.avatar?.[0];
    let coverFile = req.files?.cover?.[0];

    try {
        if(avatarFile) {
            avatarFile = await processImage(avatarFile.buffer);
        }

        if(coverFile) {
            coverFile = await processImage(coverFile.buffer);
        }

        const [currentUserRows] = await db.query("SELECT slug, avatar, cover FROM users WHERE id = ? LIMIT 1", [req.user.id]);
        const currentUser = currentUserRows[0];

        if(!currentUser) {
            return res.status(404).json({ message: "User not found" });
        }

        const updates = {};

        if(username) {
            updates.username = sanitizePlainText(username);
			if(containsEmoji(updates.username)) {
				return res.status(400).json({ code: "name_emoji", message: "Names cannot contain emoji" });
			}
        }

        if(avatarFile) {
            updates.avatar = await storeImageForRequest(req, `users/${req.user.id}/avatar`, avatarFile);
        }

        if(coverFile) {
            updates.cover = await storeImageForRequest(req, `users/${req.user.id}/cover`, coverFile);
        }

        if(description !== undefined) {
            updates.description = description ? sanitizePlainText(description, { preserveNewlines: true }) : "";
        }

        if(slug !== undefined) {
            const currentSlug = String(currentUser.slug || "").toLowerCase();
            const normalizedSlug = normalizeSlugInput(slug);

            if(normalizedSlug !== currentSlug) {
                const validation = validateSlug(normalizedSlug);
                if(!validation.valid) {
                    return res.status(400).json({ message: getSlugValidationMessage(validation.reason), code: validation.reason });
                }

                const [slugRows] = await db.query("SELECT 1 FROM users WHERE slug = ? AND id <> ? LIMIT 1", [validation.normalized, req.user.id]);
                if(slugRows.length > 0) {
                    return res.status(400).json({ message: "This URL is already taken", code: "slug_taken" });
                }

                updates.slug = validation.normalized;
            }
        }

		const assignments = [];
		const values = [];
		if(Object.keys(updates).length) {
			assignments.push("?");
			values.push(updates);
		}

		if(social_links || updatesBuyMeACoffee || updatesKoFi) {
			const parsedLinks = typeof social_links === "string" ? JSON.parse(social_links) : social_links;
			const sanitizedLinks = sanitizeSocialLinks(parsedLinks);
			delete sanitizedLinks.buy_me_a_coffee;
			delete sanitizedLinks.ko_fi;

			// replace the previous provider atomically and preserve support when clients only update social links
			const currentLinks = "IF(JSON_VALID(social_links), social_links, JSON_OBJECT())";
			assignments.push(`social_links = JSON_MERGE_PATCH(
				COALESCE(?, ${currentLinks}),
				JSON_OBJECT(
					'buy_me_a_coffee', IF(?, ?, JSON_UNQUOTE(JSON_EXTRACT(${currentLinks}, '$.buy_me_a_coffee'))),
					'ko_fi', IF(?, ?, JSON_UNQUOTE(JSON_EXTRACT(${currentLinks}, '$.ko_fi')))
				)
			)`);
			values.push(
				social_links ? JSON.stringify(sanitizedLinks) : null,
				updatesBuyMeACoffee || Boolean(koFiUsername), buyMeACoffeeUsername ?? null,
				updatesKoFi || Boolean(buyMeACoffeeUsername), koFiUsername ?? null
			);
		}

		if(!assignments.length) {
			return res.status(400).json({ message: "No data available for update" });
		}

		try {
			await db.query(`UPDATE users SET ${assignments.join(", ")} WHERE id = ?`, [...values, req.user.id]);
		} catch(error) {
			if(updates.slug && error.code === "ER_DUP_ENTRY") {
				return res.status(400).json({ message: "This URL is already taken", code: "slug_taken" });
			}
			throw error;
		}
		commitRequestImages(req);

		if(updates.avatar && currentUser.avatar !== updates.avatar) {
			await deleteUserMediaUrl(currentUser.avatar, req.user.id).catch((error) => {
				logger.warn(`Failed to delete replaced user avatar: ${error.message}`);
			});
		}
		if(updates.cover && currentUser.cover !== updates.cover) {
			await deleteUserMediaUrl(currentUser.cover, req.user.id).catch((error) => {
				logger.warn(`Failed to delete replaced user cover: ${error.message}`);
			});
		}

        const [updatedUser] = await db.query("SELECT id, username, slug, avatar, cover, description, created_at, isVerified, isRole, active_profile_badge, hytale_profile_uuid, hytale_profile_username, hytale_linked_at, social_links FROM users WHERE id = ?", [req.user.id]);

        if(updatedUser[0]?.social_links) {
            updatedUser[0].social_links = JSON.parse(updatedUser[0].social_links);
        }

        updatedUser[0].activeProfileBadge = await getVisibleProfileBadge(db, updatedUser[0]);
        delete updatedUser[0].active_profile_badge;

        res.json(updatedUser[0]);
    } catch (error) {
        logger.error("Error updating user:", error);
        res.status(error.statusCode || 500).json({ message: error.statusCode ? error.message : "Error updating user" });
    }
});

router.put("/me/profile-badge", auth, async (req, res) => {
	try {
		const rawBadge = req.body?.badge;
		const hasBadgeValue = rawBadge !== null && rawBadge !== undefined && String(rawBadge).trim() !== "";
		const nextBadge = normalizeProfileBadgeCode(rawBadge);

		if(hasBadgeValue && !nextBadge) {
			return res.status(400).json({ message: "Invalid profile badge" });
		}

		const [users] = await db.query("SELECT id, username, slug, avatar, cover, description, created_at, isVerified, isRole, active_profile_badge, hytale_profile_uuid, hytale_profile_username, hytale_linked_at, social_links FROM users WHERE id = ? LIMIT 1", [req.user.id]);
		const user = users[0];

		if(!user) {
			return res.status(404).json({ message: "User not found" });
		}

		if(nextBadge) {
			const unlockedBadges = await getUnlockedProfileBadges(db, user);
			if(!unlockedBadges.includes(nextBadge)) {
				return res.status(403).json({ message: "Profile badge is not available" });
			}
		}

		await db.query("UPDATE users SET active_profile_badge = ? WHERE id = ?", [nextBadge, req.user.id]);

		const updatedUser = {
			...user,
			activeProfileBadge: nextBadge,
			social_links: user.social_links ? JSON.parse(user.social_links) : {},
		};

		delete updatedUser.active_profile_badge;

		return res.json(updatedUser);
	} catch (error) {
		logger.error("Error updating profile badge:", error);
		return res.status(500).json({ message: "Error updating profile badge", error: error.message });
	}
});

router.get("/slug-availability/:slug", auth, async (req, res) => {
	res.set("Cache-Control", "no-store");
    try {
        const candidateSlug = normalizeSlugInput(req.params.slug);

        const [currentUserRows] = await db.query("SELECT slug FROM users WHERE id = ? LIMIT 1", [req.user.id]);
        const currentSlug = String(currentUserRows[0]?.slug || "").toLowerCase();
        const allowLegacy = Boolean(candidateSlug && candidateSlug === currentSlug);
        const validation = validateSlug(candidateSlug, { allowLegacy });

        if(!validation.valid) {
            return res.json({
                available: false,
                normalized: validation.normalized,
                reason: validation.reason,
                message: getSlugValidationMessage(validation.reason),
            });
        }

        if(validation.normalized === currentSlug) {
            return res.json({
                available: true,
                normalized: validation.normalized,
                reason: null,
                message: null,
            });
        }

        const [rows] = await db.query("SELECT 1 FROM users WHERE slug = ? AND id <> ? LIMIT 1", [validation.normalized, req.user.id]);
        if(rows.length > 0) {
            return res.json({
                available: false,
                normalized: validation.normalized,
                reason: "slug_taken",
                message: "This URL is already taken",
            });
        }

        return res.json({
            available: true,
            normalized: validation.normalized,
            reason: null,
            message: null,
        });
    } catch (error) {
        logger.error("Error checking user slug availability:", error);
        return res.status(500).json({ message: "Error checking slug availability" });
    }
});

router.get("/me/likes", auth, async (req, res) => {
	try {
		const { page, limit, offset } = parsePagination(req.query, { defaultLimit: 20, maxLimit: 50 });
		const userId = req.user.id;
		const context = getCursorContext({ userId });
		const cursor = decodeCursor(req.query.cursor, { sort: "liked:desc", context });
		const [globalGeneration, userGeneration] = await Promise.all([
			getCacheGeneration("user_likes"),
			getCacheGeneration(`user_likes:${userId}`),
		]);
		const cacheKey = createCanonicalCacheKey(`user_likes_${globalGeneration}_${userGeneration}_${userId}`, {
			page: cursor ? null : page,
			limit,
			cursor: cursor ? req.query.cursor : null,
		});
		const cachedResponse = await getCacheJson(cacheKey);

		if(cachedResponse) {
			return res.json(cachedResponse);
		}

		let listQuery =
			`SELECT
				p.id,
				p.slug,
				p.title,
				p.summary,
				p.icon_url,
				p.downloads,
				p.project_type,
				p.tags,
				p.updated_at,
				p.created_at,
				p.show_players_last_14d,
				pl.created_at AS liked_at,
				u.username,
				u.slug AS user_slug,
				u.avatar,
				u.isVerified,
				u.active_profile_badge AS activeProfileBadge,
				ANY_VALUE(o.id) AS organization_id,
				ANY_VALUE(o.slug) AS organization_slug,
				ANY_VALUE(o.name) AS organization_name,
				ANY_VALUE(o.icon_url) AS organization_icon_url,
				ANY_VALUE(o.summary) AS organization_summary
			FROM project_likes pl
			INNER JOIN projects p ON p.id = pl.project_id
			LEFT JOIN users u ON p.user_id = u.id
			LEFT JOIN organization_projects op ON op.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci
			LEFT JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci
				WHERE pl.user_id = ?
				AND p.status = 'approved'
			`;
		const listParams = [userId];
		if(cursor) {
			listQuery += " AND (pl.created_at < ? OR (pl.created_at = ? AND p.id < ?))";
			listParams.push(cursor.value, cursor.value, cursor.id);
		}
        
		listQuery += " GROUP BY p.id, pl.created_at ORDER BY pl.created_at DESC, p.id DESC LIMIT ?";
		listParams.push(limit + 1);
		if(!cursor) {
			listQuery += " OFFSET ?";
			listParams.push(offset);
		}

		const [projectRows] = await db.query(listQuery, listParams);
		const cursorPage = buildCursorPage({ rows: projectRows, limit, sort: "liked:desc", sortColumn: "liked_at", context });
		const projects = cursorPage.items;

		const projectSlugs = projects.filter((project) => Number(project.show_players_last_14d) === 1).map((project) => project.slug).filter(Boolean);
		const playersLast14DaysBySlug = await getProjectPlayersInLastDaysBySlug({
			projectSlugs,
			days: 14,
		});

		const [[{ total }]] = await db.query(
			`SELECT COUNT(*) AS total
			FROM project_likes pl
				INNER JOIN projects p ON p.id = pl.project_id
				WHERE pl.user_id = ?
				AND p.status = 'approved'`,
			[userId]
		);

		const responseData = {
			projects: projects.map((project) => ({
				id: project.id,
				slug: project.slug,
				title: project.title,
				summary: project.summary || "",
				icon_url: project.icon_url || "https://modifold.com/images/no-project-icon.svg",
				downloads: Number(project.downloads || 0),
				project_type: project.project_type,
				tags: project.tags ? project.tags.split(",").map((tag) => tag.trim()).filter(Boolean) : [],
				created_at: project.created_at,
				updated_at: project.updated_at,
				liked_at: project.liked_at,
				players_last_14d: playersLast14DaysBySlug.get(project.slug) || 0,
				show_players_last_14d: project.show_players_last_14d === 1 || project.show_players_last_14d === true,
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
			totalPages: Math.ceil(Number(total || 0) / limit),
			currentPage: page,
			pagination: {
				mode: cursor ? "cursor" : "offset",
				limit,
				hasMore: cursorPage.hasMore,
				nextCursor: cursorPage.nextCursor,
			},
		};

		await setCacheJson(cacheKey, responseData, 60);
		return res.json(responseData);
	} catch (error) {
		if(!error.statusCode) {
			logger.error("Error fetching liked projects:", error);
		}

		return res.status(error.statusCode || 500).json({ message: error.statusCode ? error.message : "Error fetching liked projects", error: error.statusCode ? undefined : error.message });
	}
});

router.get("/search", auth, async (req, res) => {
	const query = normalizeSearch(req.query.q, { maxLength: 64 });
	if(query.length < 2) {
		return res.json({ users: [] });
	}

	try {
		const escapedQuery = query.replace(/[\\%_]/g, "\\$&");
		const prefixQuery = `${escapedQuery}%`;
		const fullTextQuery = buildBooleanFullTextSearch(query);
		const searchPredicate = fullTextQuery ? "MATCH(username) AGAINST (? IN BOOLEAN MODE) OR slug LIKE ?" : "username LIKE ? OR slug LIKE ?";
		const [users] = await db.query(
			`SELECT id, username, slug, avatar, isVerified, active_profile_badge AS activeProfileBadge
			FROM users
			WHERE id <> ?
			AND (${searchPredicate})
			ORDER BY
				CASE
					WHEN username = ? OR slug = ? THEN 0
					WHEN username LIKE ? OR slug LIKE ? THEN 1
					ELSE 2
				END,
				username ASC,
				id ASC
			LIMIT 8`,
			[req.user.id, fullTextQuery || prefixQuery, prefixQuery, query, query, prefixQuery, prefixQuery]
		);

		return res.json({
			users: users.map((user) => ({
				...user,
				isVerified: Number(user.isVerified || 0),
			})),
		});
	} catch (error) {
		logger.error("Error searching users:", error);
		return res.status(500).json({ message: "Error searching users", error: error.message });
	}
});

router.get("/:username/projects", async (req, res) => {
    try {
        const { username } = req.params;
		const pagination = parsePagination(req.query, { defaultLimit: 20, maxLimit: 50 });
		const sort = normalizeEnum(req.query.sort, ["downloads", "recent", "updated"], "downloads");
		const order = normalizeEnum(req.query.order, ["asc", "desc"], "desc");
		const sortConfig = {
			downloads: { expression: "COALESCE(p.downloads, 0)", column: "downloads" },
			recent: { expression: "p.created_at", column: "created_at" },
			updated: { expression: "p.updated_at", column: "updated_at" },
		}[sort];
		const context = getCursorContext({ username, sort, order });
		const cursor = decodeCursor(req.query.cursor, { sort: `${sort}:${order}`, context });
		const direction = order.toUpperCase();
		const cursorOperator = order === "asc" ? ">" : "<";

        let query = `
            SELECT p.id, p.slug, p.title, p.summary, p.icon_url, p.downloads, p.created_at, p.updated_at, p.project_type, p.tags,
            u.username, u.slug AS user_slug, u.avatar, u.isVerified, u.active_profile_badge AS activeProfileBadge,
            o.id AS organization_id, o.slug AS organization_slug, o.name AS organization_name, o.icon_url AS organization_icon_url, o.summary AS organization_summary,
            (SELECT url FROM project_gallery WHERE project_id = p.id AND featured = 1 LIMIT 1) AS featured_image
            FROM projects p
            LEFT JOIN users u ON p.user_id = u.id
			LEFT JOIN organization_projects op ON op.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci
			LEFT JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci
			WHERE p.status = 'approved'
				AND (
                u.slug = ?
                OR EXISTS (
                    SELECT 1
                    FROM project_members pm
                    INNER JOIN users member_user ON member_user.id = pm.user_id
                    WHERE pm.project_id = p.id AND member_user.slug = ? AND pm.status IN ('accept', 'accepted')
                )
				OR EXISTS (
					SELECT 1
					FROM organization_projects member_organization_project
					INNER JOIN organization_members organization_member
						ON organization_member.organization_id COLLATE utf8mb4_unicode_ci = member_organization_project.organization_id COLLATE utf8mb4_unicode_ci
					INNER JOIN users organization_member_user
						ON organization_member_user.id = organization_member.user_id
					LEFT JOIN organization_member_project_overrides project_override
						ON project_override.organization_id = organization_member.organization_id
						AND project_override.user_id = organization_member.user_id
						AND project_override.project_id COLLATE utf8mb4_unicode_ci = member_organization_project.project_id COLLATE utf8mb4_unicode_ci
					WHERE member_organization_project.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci
						AND organization_member_user.slug = ?
						AND organization_member.status = 'accepted'
						AND (organization_member.project_access_mode = 'all' OR project_override.id IS NOT NULL)
				)
            )
        `;

        let statsQuery = `
            SELECT COUNT(DISTINCT p.id) as total, COALESCE(SUM(p.downloads), 0) AS totalDownloads
			FROM projects p
			LEFT JOIN users u ON p.user_id = u.id
			WHERE p.status = 'approved'
				AND (
                u.slug = ?
                OR EXISTS (
                    SELECT 1
                    FROM project_members pm
                    INNER JOIN users member_user ON member_user.id = pm.user_id
                    WHERE pm.project_id = p.id AND member_user.slug = ? AND pm.status IN ('accept', 'accepted')
                )
				OR EXISTS (
					SELECT 1
					FROM organization_projects member_organization_project
					INNER JOIN organization_members organization_member
						ON organization_member.organization_id COLLATE utf8mb4_unicode_ci = member_organization_project.organization_id COLLATE utf8mb4_unicode_ci
					INNER JOIN users organization_member_user
						ON organization_member_user.id = organization_member.user_id
					LEFT JOIN organization_member_project_overrides project_override
						ON project_override.organization_id = organization_member.organization_id
						AND project_override.user_id = organization_member.user_id
						AND project_override.project_id COLLATE utf8mb4_unicode_ci = member_organization_project.project_id COLLATE utf8mb4_unicode_ci
					WHERE member_organization_project.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci
						AND organization_member_user.slug = ?
						AND organization_member.status = 'accepted'
						AND (organization_member.project_access_mode = 'all' OR project_override.id IS NOT NULL)
				)
            )
        `;

		const params = [username, username, username];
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

		const statsParams = [username, username, username];

		const [projectRows] = await db.query(query, params);
		const [[{ total, totalDownloads }]] = await db.query(statsQuery, statsParams);
		const cursorPage = buildCursorPage({
			rows: projectRows,
			limit: pagination.limit,
			sort: `${sort}:${order}`,
			sortColumn: sortConfig.column,
			context,
		});
		const projects = cursorPage.items;

        res.json({
            projects: projects.map((project) => ({
                id: project.id,
                slug: project.slug,
                title: project.title,
                summary: project.summary,
                icon_url: project.icon_url || "https://modifold.com/images/no-project-icon.svg",
                downloads: project.downloads,
                created_at: project.created_at,
                updated_at: project.updated_at,
                project_type: project.project_type,
                tags: project.tags ? project.tags.split(",").map((tag) => tag.trim()) : [],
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
            totalProjects: Number(total || 0),
            totalDownloads: Number(totalDownloads || 0),
			currentPage: pagination.page,
			sort,
			pagination: {
				mode: cursor ? "cursor" : "offset",
				limit: pagination.limit,
				hasMore: cursorPage.hasMore,
				nextCursor: cursorPage.nextCursor,
			},
        });
    } catch (error) {
		if(!error.statusCode) {
			logger.error("Error fetching user projects:", error);
		}

		res.status(error.statusCode || 500).json({ message: error.statusCode ? error.message : "Error fetching user projects", error: error.statusCode ? undefined : error.message });
    }
});

router.get("/:username/follows", async (req, res) => {
    try {
        const { username } = req.params;
		const type = normalizeEnum(req.query.type, ["subscriptions", "subscribers"], "subscribers");
		const { limit, offset } = parsePagination(req.query, { defaultLimit: 15, maxLimit: 15, allowOffset: true });
		const context = getCursorContext({ username, type });
		const cursor = decodeCursor(req.query.cursor, { sort: "follows:desc", context });
		const cacheKey = createCanonicalCacheKey("modifold_user_follows", { username, type, limit, offset: cursor ? null : offset, cursor: cursor ? req.query.cursor : null });

        const cachedResponse = await getCacheJson(cacheKey);
        if(cachedResponse) {
            return res.json(cachedResponse);
        }

        const [userRows] = await db.query("SELECT id FROM users WHERE slug = ? LIMIT 1", [username]);
        if(!userRows.length) {
            return res.status(404).json({ message: "User not found" });
        }

        const profileUserId = userRows[0].id;

        const joinColumn = type === "subscribers" ? "s.author_id" : "s.userid";
        const whereColumn = type === "subscribers" ? "s.userid" : "s.author_id";

		let listQuery = `SELECT u.id, u.username, u.slug, u.avatar, u.isVerified, u.active_profile_badge AS activeProfileBadge, s.date AS cursor_sort, s.id AS cursor_id
			FROM subs s
			INNER JOIN users u ON u.id = ${joinColumn}
			WHERE ${whereColumn} = ? AND s.type = 'user'`;
		const listParams = [profileUserId];
		if(cursor) {
			listQuery += " AND (s.date < ? OR (s.date = ? AND s.id < ?))";
			listParams.push(cursor.value, cursor.value, cursor.id);
		}

		listQuery += " ORDER BY s.date DESC, s.id DESC LIMIT ?";
		listParams.push(limit + 1);
		if(!cursor) {
			listQuery += " OFFSET ?";
			listParams.push(offset);
		}

		const [rows] = await db.query(listQuery, listParams);
		const cursorPage = buildCursorPage({ rows, limit, sort: "follows:desc", sortColumn: "cursor_sort", idColumn: "cursor_id", context });
		const items = cursorPage.items.map((item) => ({
			id: item.id,
            username: item.username,
            slug: item.slug,
            avatar: item.avatar,
            isVerified: item.isVerified,
            activeProfileBadge: item.activeProfileBadge,
        }));

        const responseData = {
            type,
            users: items,
            pagination: {
                limit,
                offset,
                nextOffset: offset + items.length,
				hasMore: cursorPage.hasMore,
				nextCursor: cursorPage.nextCursor,
			},
        };

        await setCacheJson(cacheKey, responseData, 30);

        res.json(responseData);
	} catch (error) {
		if(!error.statusCode) {
			logger.error("Error fetching user follow list:", error);
		}

		res.status(error.statusCode || 500).json({ message: error.statusCode ? error.message : "Error fetching user follow list", error: error.statusCode ? undefined : error.message });
	}
});

router.get("/:username/organizations", async (req, res) => {
    try {
        const { username } = req.params;
        const [userRows] = await db.query("SELECT id FROM users WHERE slug = ? LIMIT 1", [username]);
        if(!userRows.length) {
            return res.status(404).json({ message: "User not found" });
        }

        const userId = userRows[0].id;
        const [rows] = await db.query(
            `SELECT
            o.id,
            o.slug,
            o.name,
            o.summary,
            o.icon_url,
            (SELECT COUNT(*) FROM organization_members om2 WHERE om2.organization_id COLLATE utf8mb4_unicode_ci = o.id COLLATE utf8mb4_unicode_ci AND om2.status = 'accepted') AS members_count
            FROM organization_members om
            INNER JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = om.organization_id COLLATE utf8mb4_unicode_ci
            WHERE om.user_id = ?
            AND om.status = 'accepted'
            ORDER BY o.updated_at DESC`,
            [userId]
        );

        return res.json({
            organizations: rows.map((row) => ({
                id: row.id,
                slug: row.slug,
                name: row.name,
                summary: row.summary || "",
                icon_url: row.icon_url || "https://modifold.com/images/no-project-icon.svg",
                members_count: Number(row.members_count || 0),
            })),
        });
    } catch (error) {
        logger.error("Error fetching user organizations:", error);
        return res.status(500).json({ message: "Error fetching user organizations", error: error.message });
    }
});

router.get("/:username/achievements", async (req, res) => {
	try {
		const { username } = req.params;
		const [userRows] = await db.query("SELECT id FROM users WHERE slug = ? LIMIT 1", [username]);
		if(!userRows.length) {
			return res.status(404).json({ message: "User not found" });
		}

		const [rows] = await db.query(
			`SELECT
			ua.id,
			ua.awarded_at,
			ua.context_type,
			ua.context_id,
			ua.note,
			a.code,
			a.name,
			a.description,
			a.icon_url
			FROM user_achievements ua
			INNER JOIN achievements a ON a.id = ua.achievement_id
			WHERE ua.user_id = ?
			AND a.is_active = 1
			ORDER BY ua.id ASC`,
			[userRows[0].id]
		);

		return res.json({
			achievements: rows.map((row) => ({
				id: row.id,
				code: row.code,
				name: row.name,
				description: row.description,
				icon_url: row.icon_url,
				awarded_at: Number(row.awarded_at || 0),
				context_type: row.context_type || null,
				context_id: row.context_id || null,
				note: row.note || null,
			})),
		});
	} catch (error) {
		logger.error("Error fetching user achievements:", error);
		return res.status(500).json({ message: "Error fetching user achievements", error: error.message });
	}
});

router.get("/:username/support", async (req, res) => {
	res.set("Cache-Control", "no-store");

	const [[user]] = await db.query("SELECT username, social_links FROM users WHERE slug = ? LIMIT 1", [req.params.username]);
	if(!user) {
		return res.status(404).json({ message: "User not found" });
	}

	res.json({ recipient: getAuthorSupportRecipient(user) });
});

router.get("/:username", async (req, res) => {
    try {
        const [user] = await db.query("SELECT id, username, slug, description, avatar, cover, created_at, isVerified, isRole, active_profile_badge, hytale_profile_uuid, hytale_profile_username, hytale_linked_at, social_links FROM users WHERE slug = ?", [req.params.username]);

        if(!user.length) {
            return res.status(404).json({ message: "User not found" });
        }

        const userId = user[0].id;

        const [subs] = await db.query("SELECT COUNT(*) as count FROM subs WHERE userid = ?", [userId]);
        const [userSubs] = await db.query("SELECT COUNT(*) as count FROM subs WHERE author_id = ?", [userId]);

        const activeProfileBadge = await getVisibleProfileBadge(db, user[0]);
        const userWithoutSensitiveData = {
            id: user[0].id,
            username: user[0].username,
            slug: user[0].slug,
            description: user[0].description,
            avatar: user[0].avatar,
            cover: user[0].cover,
            created_at: user[0].created_at,
            isVerified: user[0].isVerified,
            isRole: user[0].isRole,
            activeProfileBadge,
            hytale_profile_uuid: user[0].hytale_profile_uuid,
            hytale_profile_username: user[0].hytale_profile_username,
            hytale_linked_at: user[0].hytale_linked_at,
            subscribers: subs[0].count,
            subscriptions: userSubs[0].count,
            social_links: user[0].social_links ? JSON.parse(user[0].social_links) : {},
        };

        res.json(userWithoutSensitiveData);
    } catch (error) {
        res.status(500).json({ message: "Error receiving user", error });
    }
});

router.delete("/me", auth, async (req, res) => {
	const userId = req.user.id;
	const connection = await db.getConnection();
	try {
		await connection.beginTransaction();
		const [[user]] = await connection.query("SELECT avatar, cover FROM users WHERE id = ? FOR UPDATE", [userId]);
		if(user) {
			const [projects] = await connection.query("SELECT id, slug FROM projects WHERE user_id = ? ORDER BY id FOR UPDATE", [userId]);
			await deleteProjects(connection, projects);

			await queueStoragePrefixDelete(connection, `users/${userId}`, "public");
			for(const mediaUrl of [user.avatar, user.cover].filter(Boolean)) {
				const key = getPublicObjectKeyFromUrl(mediaUrl);
				if(key && !key.includes("/")) {
					await queueStorageDelete(connection, key, "public");
				}
			}

			await connection.query("DELETE FROM api_tokens WHERE user_id = ?", [userId]);
			await connection.query("DELETE FROM users WHERE id = ?", [userId]);
		}
		await connection.commit();
		return res.json({ success: true, message: "Account deleted and related data cleanup queued" });
	} catch(error) {
		await connection.rollback();
		logger.error("Error deleting account:", error);
		return res.status(500).json({ success: false, message: "Failed to delete account" });
	} finally {
		connection.release();
	}
});

module.exports = router;