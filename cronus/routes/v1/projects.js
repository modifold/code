const { imageUpload } = require("../../middleware/imageUpload");
const { commitRequestImages, processImage, storeImageForRequest } = require("../../utils/images");
const { logger } = require("../../packages/shared/logger");
const { getProjectAccess, getUserRole, requireProjectPermission } = require("../../middleware/projectAccess");
const { registerProjectVersionRoutes } = require("./projectVersions");
const { registerProjectGalleryRoutes } = require("./projectGallery");
const { registerProjectIssuesRoutes } = require("./projectIssues");
const { registerProjectCatalogRoutes } = require("./projectCatalog");
const { registerProjectCollaboratorsRoutes, getProjectOrganizationSettings } = require("./projectCollaborators");
const { registerProjectAnalyticsRoutes } = require("./projectAnalytics");

const express = require('express');
const { db } = require('../../config/db');
const auth = require('../../middleware/auth');
const slugify = require('slugify');
const crypto = require('crypto');
const { sanitizeExternalUrl, sanitizeMarkdownText, sanitizePlainText, containsEmoji } = require('../../utils/sanitize');
const { validateSlug, getSlugValidationMessage } = require("../../utils/slug");
const { ORG_PERMISSIONS, ORG_PROJECT_PERMISSIONS, PROJECT_COLLABORATOR_PERMISSION_KEYS, DEFAULT_ORGANIZATION_PROJECT_PERMISSIONS, parsePermissions, resolveProjectAccess, getOrganizationMemberAccess, hasProjectPermission, hasOrganizationPermission, logOrganizationAudit } = require("../../utils/organizations");
const optionalAuth = require('../../middleware/optionalAuth');
const { getProjectPlayersInLastDaysBySlug } = require("../../utils/projectPlayers");
const { getCacheJson, setCacheJson, bumpCacheGeneration } = require("../../utils/cache");
const { getProjectCacheVersion, bumpProjectCacheVersion, bumpProjectCacheVersionById, bumpProjectCacheAfterMutation } = require("../../utils/projectCache");
const { fanoutProjectReleaseNotifications, sendProjectModerationOwnerNotification } = require("../../utils/versionNotifications");
const { queueArgusScan } = require("../../utils/argus");
const { awardFirstApprovedProjectAchievement } = require("../../utils/achievements");
const { deleteProjects } = require("../../utils/projectDeletion");
const { getVersionDependenciesByVersionIds } = require("../../utils/versionDependencies");
const { getProjectDisclosureState } = require("../../utils/projectDisclosures");
const { buildVisibleVersionWhereClause, canAccessRestrictedProject, canReadProject, canViewPrivateProjectVersions } = require("../../utils/projectVisibility");
const {
	buildProjectOwnerDto, buildVersionsPagination, getProjectVersionPage, getProjectBySlug, getPrivateVersionKeys,
	getVersionFileFields, getVersionWithPrivateFileAccess, sanitizeVersionForPublicResponse,
	normalizeBoolean, normalizeProjectOwnerRole, normalizeProjectType, parseVersionArray,
} = require("../../utils/projectDetails");
const { getAuthorSupportRecipient } = require("../../utils/authorSupport");
const { normalizeGameVersionBranches } = require("../../utils/gameVersionBranches");
const { deletePublicUrlWithinPrefix } = require("../../utils/fileHosting");
const router = express.Router();

const DISCLOSURE_TEXT_LIMIT = 2000;
const DISCLOSURE_LIST_LIMIT = 12;
const DISCLOSURE_LIST_ITEM_LIMIT = 240;
const TELEMETRY_CONSENT_VALUES = new Set(["opt_in", "opt_out", "always_active"]);

const normalizeDisclosureText = (value, { maxLength = DISCLOSURE_TEXT_LIMIT } = {}) => {
	const safeValue = sanitizePlainText(value || "", { preserveNewlines: true });
	return safeValue.slice(0, maxLength);
};

const normalizeDisclosureList = (value) => {
	if(!Array.isArray(value)) {
		return [];
	}

	return [...new Set(value.map((item) => normalizeDisclosureText(item, { maxLength: DISCLOSURE_LIST_ITEM_LIMIT })).filter(Boolean))].slice(0, DISCLOSURE_LIST_LIMIT);
};

const PROJECT_DETAIL_BASE_QUERY = `SELECT p.*,
    u.username,
    u.slug AS user_slug,
    u.avatar,
    u.isVerified,
    u.active_profile_badge AS activeProfileBadge,
    o.id AS organization_id,
    o.slug AS organization_slug,
    o.name AS organization_name,
    o.summary AS organization_summary,
    o.icon_url AS organization_icon_url
    FROM projects p
    LEFT JOIN users u ON p.user_id = u.id
    LEFT JOIN organization_projects op
        ON op.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci
    LEFT JOIN organizations o
        ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci
    WHERE BINARY p.id = BINARY ? OR p.slug = ?
    ORDER BY (BINARY p.id = BINARY ?) DESC
    LIMIT 1`;

const resolveProjectIdentifier = async (req, res, next, identifier) => {
	try {
		const requestPath = String(req.path || "").split("?")[0];
		const isProjectDetailRequest = ["GET", "HEAD"].includes(String(req.method || "").toUpperCase()) && requestPath === `/${identifier}`;
		const identifierQuery = `SELECT id, slug
			FROM projects
			WHERE BINARY id = BINARY ? OR slug = ?
			ORDER BY (BINARY id = BINARY ?) DESC
			LIMIT 1`;
		const [projects] = await db.query(
			isProjectDetailRequest ? PROJECT_DETAIL_BASE_QUERY : identifierQuery,
			[identifier, identifier, identifier]
		);

		if(projects.length) {
			req.params.slug = projects[0].slug;
			req.project = isProjectDetailRequest ? projects[0] : null;
			req.projectIdentifier = {
				id: projects[0].id,
				slug: projects[0].slug,
				requested: identifier,
			};
		}

		next();
	} catch(error) {
		logger.error("Error resolving project identifier:", error);
		res.status(500).json({ message: "Error resolving project identifier", error: error.message });
	}
};
router.param("slug", resolveProjectIdentifier);

const uploadProjectIcon = imageUpload({ maxMiB: 20, fields: ["icon"] });

const generateId = () => crypto.randomBytes(4).toString('base64url');

const getProjectById = async (projectId) => {
    const [rows] = await db.query("SELECT id, user_id, slug, status, icon_url FROM projects WHERE id = ? LIMIT 1", [projectId]);
    return rows[0] || null;
};

const isProjectSlugTaken = async (slug, projectId) => {
	const [rows] = await db.query("SELECT 1 FROM projects WHERE slug = ? AND id <> ? LIMIT 1", [slug, projectId]);
	return rows.length > 0;
};

const projectSlugTakenError = { code: "slug_taken", message: "Slug is already taken" };

router.get("/:id/slug-availability/:candidate", auth, async (req, res) => {
	res.set("Cache-Control", "no-store");
	try {
		const project = await getProjectById(req.params.id);
		if(!project) return res.status(404).json({ message: "Project not found" });

		const access = await requireProjectPermission(res, {
			project,
			userId: req.user.id,
			permission: ORG_PROJECT_PERMISSIONS.EDIT_DETAILS,
		});
		if(!access) return;

		const validation = validateSlug(req.params.candidate, { allowLegacy: req.params.candidate === project.slug });
		const { normalized } = validation;
		if(!validation.valid) {
			return res.json({ available: false, normalized, reason: validation.reason, message: getSlugValidationMessage(validation.reason) });
		}

		if(req.params.candidate !== project.slug && await isProjectSlugTaken(normalized, project.id)) {
			return res.json({ available: false, normalized, reason: projectSlugTakenError.code, message: projectSlugTakenError.message });
		}

		return res.json({ available: true, normalized, reason: null, message: null });
	} catch(error) {
		logger.error("Error checking project slug availability:", error);
		return res.status(500).json({ message: "Error checking slug availability" });
	}
});

router.use("/:slug", bumpProjectCacheAfterMutation);

const getModJamLifecycleFromDates = (jam) => {
    const now = Date.now();
    const startsAt = new Date(jam.starts_at).getTime();
    const submissionsStartAt = new Date(jam.submissions_start_at || jam.starts_at).getTime();
    const submissionsEndAt = new Date(jam.submissions_end_at).getTime();
    const votingStartsAt = new Date(jam.voting_starts_at || jam.submissions_end_at).getTime();
    const votingEndAt = new Date(jam.voting_end_at).getTime();

    if(!Number.isFinite(startsAt) || !Number.isFinite(submissionsStartAt) || !Number.isFinite(submissionsEndAt) || !Number.isFinite(votingStartsAt) || !Number.isFinite(votingEndAt)) {
        return "draft";
    }

    if(now < startsAt) {
        return "upcoming";
    }

    if(now < submissionsStartAt) {
        return "running";
    }

    if(now <= submissionsEndAt) {
        return "submissions_open";
    }

    if(now < votingStartsAt) {
        return "voting_pending";
    }

    if(now <= votingEndAt) {
        return "voting_open";
    }

    return "completed";
};

const extractHytaleWikiSlug = (urlValue) => {
    if(!urlValue || typeof urlValue !== "string") {
        return null;
    }

    try {
        const parsedUrl = new URL(urlValue);
        const normalizedHost = parsedUrl.hostname.toLowerCase();
        if(normalizedHost !== "wiki.hytalemodding.dev") {
            return null;
        }

        const pathParts = parsedUrl.pathname.split("/").filter(Boolean);
        const modIndex = pathParts.findIndex((part) => part.toLowerCase() === "mod");
        if(modIndex === -1 || !pathParts[modIndex + 1]) {
            return null;
        }

        const slug = pathParts[modIndex + 1].trim().toLowerCase();
        if(!/^[a-z0-9-]+$/.test(slug)) {
            return null;
        }

        return slug;
    } catch {
        return null;
    }
};

const sanitizeOptionalProjectLink = (value) => {
    if(value === undefined) {
        return { provided: false, value: null, invalid: false };
    }

    const raw = typeof value === "string" ? value.trim() : "";
    if(!raw) {
        return { provided: true, value: null, invalid: false };
    }

    const safeUrl = sanitizeExternalUrl(raw);
    if(!safeUrl) {
        return { provided: true, value: null, invalid: true };
    }

    return { provided: true, value: safeUrl, invalid: false };
};

const fetchHytaleWikiApi = async (pathname) => {
    const cacheKey = `modifold_hytale_wiki_api_${Buffer.from(pathname).toString("base64url")}`;
    const cachedJson = await getCacheJson(cacheKey);
    if(cachedJson) {
        return cachedJson;
    }

    const url = `https://wiki.hytalemodding.dev/api${pathname}`;
    const response = await fetch(url, {
        headers: {
            Accept: "application/json",
            Authorization: `Bearer ${process.env.HYTALE_WIKI_API_TOKEN}`,
        },
    });

    if(!response.ok) {
        const error = new Error(`Hytale wiki request failed (${response.status})`);
        error.statusCode = response.status;
        throw error;
    }

    const json = await response.json();
    await setCacheJson(cacheKey, json, 60);
    return json;
};

const flattenWikiPages = (pages = []) => {
    const flat = [];
    const walk = (nodes = []) => {
        for(const node of nodes) {
            flat.push(node);
            if(node?.children?.length) {
                walk(node.children);
            }
        }
    };

    walk(pages);
    return flat;
};

const getProjectWikiData = async ({ projectSlug, pageSlug, userId }) => {
    const [rows] = await db.query(
        "SELECT id, user_id, slug, title, summary, status, visibility, hytale_wiki_slug FROM projects WHERE slug = ? LIMIT 1",
        [projectSlug]
    );
    const project = rows[0];

    if(!(await canReadProject(db, project, userId))) {
        return { error: "project_not_found", statusCode: 404 };
    }

    if(!project.hytale_wiki_slug) {
        return { error: "wiki_not_configured", statusCode: 404 };
    }

    const slug = project.hytale_wiki_slug.toString().trim();
    const details = await fetchHytaleWikiApi(`/mods/${encodeURIComponent(slug)}`);
    const targetMod = details?.mod || null;

    if(!targetMod?.id) {
        return { error: "wiki_mod_not_found", statusCode: 404 };
    }
    
    const pages = Array.isArray(details?.pages) ? details.pages : [];
    const allPages = flattenWikiPages(pages);
    const fallbackSlug = targetMod?.index?.slug || allPages?.[0]?.slug || targetMod?.slug || null;
    const selectedPageSlug = (pageSlug || fallbackSlug || "").toString().trim().toLowerCase();
    const selectedPageMeta = allPages.find((node) => (node?.slug || "").toLowerCase() === selectedPageSlug) || null;

    if(!selectedPageSlug) {
        return {
            project,
            mod: details?.mod || targetMod,
            pages,
            page: null,
            selectedPageSlug: null,
        };
    }

    const pageData = await fetchHytaleWikiApi(`/mods/${targetMod.id}/${encodeURIComponent(selectedPageSlug)}`);

    return {
        project,
        mod: details?.mod || targetMod,
        pages,
        page: pageData,
        selectedPageMeta,
        selectedPageSlug,
    };
};

const getProjectCreatorAggregates = async (project, viewerUserId) => {
	if(project.organization_id) {
		const [[aggregates = {}]] = await db.query(
			`SELECT
			COUNT(*) AS totalProjects,
			COALESCE(SUM(p.downloads), 0) AS totalDownloads,
			(SELECT COUNT(*) FROM project_likes WHERE project_id = ?) AS followersCount,
			(SELECT 1 FROM project_likes WHERE project_id = ? AND user_id = ? LIMIT 1) AS isLiked,
			(SELECT COUNT(*) FROM project_issues WHERE project_id = ?) AS issuesCount
			FROM organization_projects op
			INNER JOIN projects p
				ON p.id COLLATE utf8mb4_unicode_ci = op.project_id COLLATE utf8mb4_unicode_ci
			WHERE op.organization_id = ? AND p.status = 'approved'`,
			[project.id, project.id, viewerUserId || null, project.id, project.organization_id]
		);

		return {
			subscribers: 0,
			totalProjects: Number(aggregates.totalProjects || 0),
			totalDownloads: Number(aggregates.totalDownloads || 0),
			isSubscribed: false,
			subscriptionId: null,
			followersCount: Number(aggregates.followersCount || 0),
			isLiked: Boolean(aggregates.isLiked),
			issuesCount: Number(aggregates.issuesCount || 0),
		};
	}

	const [[aggregates = {}]] = await db.query(
		`SELECT
		(SELECT COUNT(*) FROM subs WHERE userid = ?) AS subscribers,
		(SELECT id FROM subs WHERE userid = ? AND author_id = ? LIMIT 1) AS subscriptionId,
		(SELECT COUNT(*) FROM project_likes WHERE project_id = ?) AS followersCount,
		(SELECT 1 FROM project_likes WHERE project_id = ? AND user_id = ? LIMIT 1) AS isLiked,
		(SELECT COUNT(*) FROM project_issues WHERE project_id = ?) AS issuesCount,
		COUNT(DISTINCT p.id) AS totalProjects,
		COALESCE(SUM(p.downloads), 0) AS totalDownloads
		FROM projects p
		WHERE p.status = 'approved'
		AND (
			p.user_id = ?
			OR EXISTS (
				SELECT 1 FROM project_members pm
				WHERE pm.project_id = p.id
				AND pm.user_id = ?
				AND pm.status IN ('accept', 'accepted')
			)
			OR EXISTS (
				SELECT 1
				FROM organization_projects member_organization_project
				INNER JOIN organization_members organization_member
					ON organization_member.organization_id COLLATE utf8mb4_unicode_ci = member_organization_project.organization_id COLLATE utf8mb4_unicode_ci
				LEFT JOIN organization_member_project_overrides project_override
					ON project_override.organization_id = organization_member.organization_id
					AND project_override.user_id = organization_member.user_id
					AND project_override.project_id COLLATE utf8mb4_unicode_ci = member_organization_project.project_id COLLATE utf8mb4_unicode_ci
				WHERE member_organization_project.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci
				AND organization_member.user_id = ?
				AND organization_member.status = 'accepted'
				AND (organization_member.project_access_mode = 'all' OR project_override.id IS NOT NULL)
			)
		)`,
		[
			project.user_id,
			project.user_id,
			viewerUserId || null,
			project.id,
			project.id,
			viewerUserId || null,
			project.id,
			project.user_id,
			project.user_id,
			project.user_id,
		]
	);

	return {
		subscribers: Number(aggregates.subscribers || 0),
		totalProjects: Number(aggregates.totalProjects || 0),
		totalDownloads: Number(aggregates.totalDownloads || 0),
		isSubscribed: Boolean(aggregates.subscriptionId),
		subscriptionId: aggregates.subscriptionId || null,
		followersCount: Number(aggregates.followersCount || 0),
		isLiked: Boolean(aggregates.isLiked),
		issuesCount: Number(aggregates.issuesCount || 0),
	};
};

registerProjectVersionRoutes(router);

registerProjectCatalogRoutes(router);

router.post("/", auth, uploadProjectIcon, async (req, res) => {
    const { title, summary, visibility, project_type } = req.body;
    const normalizedProjectType = normalizeProjectType(project_type);
    const defaultLicenseId = "arr";
    const defaultLicenseName = "All Rights Reserved / No License";

    if(!title || !summary || !normalizedProjectType) {
        return res.status(400).json({ message: "Missing required fields or invalid project type" });
    }

    try {
        const safeTitle = sanitizePlainText(title);
        const safeSummary = sanitizePlainText(summary);
		if(containsEmoji(safeTitle)) {
			return res.status(400).json({ code: "name_emoji", message: "Names cannot contain emoji" });
		}
        if(!safeTitle || !safeSummary) {
            return res.status(400).json({ message: "Title and summary cannot be empty" });
        }

        if(safeTitle.length > 70) {
            return res.status(400).json({ message: "Title must be 70 characters or fewer" });
        }

        if(safeSummary.length < 30) {
            return res.status(400).json({ message: `Summary must be at least 30 characters` });
        }

        if(safeSummary.length > 256) {
            return res.status(400).json({ message: `Summary must be 256 characters or fewer` });
        }

        let slug = slugify(safeTitle, { replacement: '-', lower: true, strict: true, remove: /[^a-zA-Z0-9\s]/g });
        const fallbackRandomLength = 10;
        const generateRandomSlug = () => Array.from({ length: fallbackRandomLength }, () => {
            const chars = "abcdefghijklmnopqrstuvwxyz0123456789";
            return chars.charAt(Math.floor(Math.random() * chars.length));
        }).join("");
        const useRandomFallback = !slug;

        if(useRandomFallback) {
            slug = generateRandomSlug();
        }

        let slugIsUnique = false;
        let attempts = 0;
        const maxAttempts = 10;

        while(!slugIsUnique && attempts < maxAttempts) {
            const [existing] = await db.query("SELECT id FROM projects WHERE slug = ?", [slug]);
            if(existing.length > 0) {
                if(useRandomFallback) {
                    slug = generateRandomSlug();
                } else {
                    slug = `${slug}-${Math.floor(Math.random() * 10000) + 1}`;
                }
                attempts++;
            } else {
                slugIsUnique = true;
            }
        }

        if(!slugIsUnique) {
            return res.status(400).json({ message: "Unable to generate unique slug" });
        }

        const projectId = generateId();
        let iconUrl = "https://modifold.com/images/no-project-icon.svg";
        let projectColor = null;

        if(req.file) {
            const image = await processImage(req.file.buffer, { color: true, keepWebp: true });
            projectColor = image.color;
            iconUrl = await storeImageForRequest(req, `projects/${projectId}`, image);
        }

        const sql = "INSERT INTO projects (id, slug, user_id, title, summary, visibility, project_type, icon_url, color, license_id, license_name) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";
		const values = [projectId, slug, req.user.id, safeTitle, safeSummary, visibility, normalizedProjectType, iconUrl, projectColor, defaultLicenseId, defaultLicenseName];

		await db.query(sql, values);
		commitRequestImages(req);

		res.json({ id: projectId, slug, title: safeTitle, summary: safeSummary, visibility, project_type: normalizedProjectType, icon_url: iconUrl, color: projectColor, success: true });
    } catch (error) {
        logger.error("Error creating project:", error);
        res.status(error.statusCode || 500).json({ message: error.statusCode ? error.message : "Error creating project" });
    }
});

router.put('/:slug/settings', auth, async (req, res) => {
    const { title, summary, visibility, show_players_last_14d } = req.body;
    try {
        const project = await getProjectBySlug(req.params.slug);
        if(!project) {
            return res.status(404).json({ message: "Project not found" });
        }

        const access = await requireProjectPermission(res, {
            project,
            userId: req.user.id,
            permission: ORG_PROJECT_PERMISSIONS.EDIT_DETAILS,
        });

        if(!access) {
            return;
        }

        const updates = {};
        if(title) {
            updates.title = sanitizePlainText(title);
			if(containsEmoji(updates.title)) {
				return res.status(400).json({ code: "name_emoji", message: "Names cannot contain emoji" });
			}
        }

        if(summary !== undefined) {
            const safeSummary = sanitizePlainText(summary);
            if(!safeSummary) {
                return res.status(400).json({ message: "Summary cannot be empty" });
            }

            if(safeSummary.length < 30) {
                return res.status(400).json({ message: `Summary must be at least 30 characters` });
            }

            if(safeSummary.length > 256) {
                return res.status(400).json({ message: `Summary must be 256 characters or fewer` });
            }

            updates.summary = safeSummary;
        }

        if(visibility) {
            updates.visibility = visibility;
        }

        if(show_players_last_14d !== undefined) {
            if(show_players_last_14d === true || show_players_last_14d === "true" || show_players_last_14d === "1" || show_players_last_14d === 1) {
                updates.show_players_last_14d = 1;
            } else if(show_players_last_14d === false || show_players_last_14d === "false" || show_players_last_14d === "0" || show_players_last_14d === 0) {
                updates.show_players_last_14d = 0;
            } else {
                return res.status(400).json({ message: "show_players_last_14d must be a boolean" });
            }
        }

        if(Object.keys(updates).length === 0) {
            return res.status(400).json({ message: 'No data to update' });
        }

        await db.query('UPDATE projects SET ? WHERE id = ?', [updates, project.id]);
        res.json({ success: true, message: 'Project settings updated' });
    } catch (error) {
        logger.error('Error updating project:', error);
        res.status(error.statusCode || 500).json({ message: error.statusCode ? error.message : 'Error updating project' });
    }
});

router.put('/:slug/description', auth, async (req, res) => {
    const { description } = req.body;

    try {
        const project = await getProjectBySlug(req.params.slug);
        if(!project) {
            return res.status(404).json({ message: "Project not found" });
        }

        const access = await requireProjectPermission(res, {
            project,
            userId: req.user.id,
            permission: ORG_PROJECT_PERMISSIONS.EDIT_BODY,
        });

        if(!access) {
            return;
        }

        await db.query('UPDATE projects SET description = ? WHERE id = ?', [sanitizeMarkdownText(description || ""), project.id]);
        res.json({ success: true, message: 'Project description updated' });
    } catch (error) {
        logger.error('Error updating description:', error);
        res.status(500).json({ message: 'Error updating description', error: error.message });
    }
});

router.put('/:slug/license', auth, async (req, res) => {
    const { license_id, license_name } = req.body;
    const defaultLicenseId = "arr";
    const defaultLicenseName = "All Rights Reserved / No License";
    
    try {
        const project = await getProjectBySlug(req.params.slug);
        if(!project) {
            return res.status(404).json({ message: "Project not found" });
        }

        const access = await requireProjectPermission(res, {
            project,
            userId: req.user.id,
            permission: ORG_PROJECT_PERMISSIONS.EDIT_DETAILS,
        });

        if(!access) {
            return;
        }

        const updates = {};
        if(license_id !== undefined) {
            updates.license_id = (!license_id || license_id === "no-license") ? defaultLicenseId : license_id;
        }

        if(license_name !== undefined) {
            updates.license_name = (!license_name || license_id === "no-license") ? defaultLicenseName : license_name;
        }

        if(Object.keys(updates).length === 0) {
            return res.status(400).json({ message: 'No data to update' });
        }

        await db.query('UPDATE projects SET ? WHERE id = ?', [updates, project.id]);
        res.json({ success: true, message: 'Project license updated' });
    } catch (error) {
        logger.error('Error updating license:', error);
        res.status(500).json({ message: 'Error updating license', error: error.message });
    }
});

router.put('/:slug/links', auth, async (req, res) => {
    const { issue_url, source_url, wiki_url, discord_url, hytale_wiki_url } = req.body;
    try {
        const project = await getProjectBySlug(req.params.slug);
        if(!project) {
            return res.status(404).json({ message: "Project not found" });
        }

        const access = await requireProjectPermission(res, {
            project,
            userId: req.user.id,
            permission: ORG_PROJECT_PERMISSIONS.EDIT_DETAILS,
        });

        if(!access) {
            return;
        }

        const updates = {};
        if(issue_url !== undefined) {
            const result = sanitizeOptionalProjectLink(issue_url);
            if(result.invalid) {
                return res.status(400).json({ message: "Invalid Issue Tracker URL" });
            }

            updates.issue_url = result.value;
        }

        if(source_url !== undefined) {
            const result = sanitizeOptionalProjectLink(source_url);
            if(result.invalid) {
                return res.status(400).json({ message: "Invalid Source Code URL" });
            }

            updates.source_url = result.value;
        }

        if(wiki_url !== undefined) {
            const result = sanitizeOptionalProjectLink(wiki_url);
            if(result.invalid) {
                return res.status(400).json({ message: "Invalid Wiki URL" });
            }

            updates.wiki_url = result.value;
        }

        if(discord_url !== undefined) {
            const result = sanitizeOptionalProjectLink(discord_url);
            if(result.invalid) {
                return res.status(400).json({ message: "Invalid Discord URL" });
            }

            updates.discord_url = result.value;
        }

        if(hytale_wiki_url !== undefined) {
            const sanitizedHytaleWikiUrl = sanitizeExternalUrl(hytale_wiki_url) || null;
            if(!sanitizedHytaleWikiUrl) {
                updates.hytale_wiki_slug = null;
            } else {
                const hytaleWikiSlug = extractHytaleWikiSlug(sanitizedHytaleWikiUrl);
                if(!hytaleWikiSlug) {
                    return res.status(400).json({ message: "Invalid HytaleModding Wiki URL" });
                }

                updates.hytale_wiki_slug = hytaleWikiSlug;
            }
        }

        if(Object.keys(updates).length === 0) {
            return res.status(400).json({ message: 'No data to update' });
        }

        await db.query('UPDATE projects SET ? WHERE id = ?', [updates, project.id]);
        res.json({ success: true, message: 'Project links updated' });
    } catch (error) {
        logger.error('Error updating links:', error);
        res.status(500).json({ message: 'Error updating links', error: error.message });
    }
});

router.put('/:slug/icon', auth, uploadProjectIcon, async (req, res) => {
    try {
        const project = await getProjectBySlug(req.params.slug);
        if(!project) {
            return res.status(404).json({ message: "Project not found" });
        }

        const access = await requireProjectPermission(res, {
            project,
            userId: req.user.id,
            permission: ORG_PROJECT_PERMISSIONS.EDIT_DETAILS,
        });

        if(!access) {
            return;
        }

        if(!req.file) {
            return res.status(400).json({ message: 'No file uploaded' });
        }

        const image = await processImage(req.file.buffer, { color: true, keepWebp: true });
        const projectColor = image.color;
        const iconUrl = await storeImageForRequest(req, `projects/${project.id}`, image);
        
        await db.query('UPDATE projects SET icon_url = ?, color = ? WHERE id = ?', [iconUrl, projectColor, project.id]);
		commitRequestImages(req);
		await deletePublicUrlWithinPrefix(project.icon_url, `projects/${project.id}`).catch((error) => {
			logger.warn(`Failed to delete replaced project icon: ${error.message}`);
		});
        res.json({ success: true, icon_url: iconUrl, color: projectColor });
    } catch (error) {
        logger.error('Error uploading icon:', error);
        res.status(error.statusCode || 500).json({ message: error.statusCode ? error.message : 'Error uploading icon' });
    }
});

registerProjectGalleryRoutes(router);

router.get("/:slug/wiki{/:pageSlug}", optionalAuth, async (req, res) => {
    try {
        const { slug, pageSlug } = req.params;
        const wikiData = await getProjectWikiData({ projectSlug: slug, pageSlug, userId: req.user?.id });

        if(wikiData?.error) {
            return res.status(wikiData.statusCode || 500).json({ message: wikiData.error });
        }

        if(!wikiData.page && !wikiData.selectedPageSlug) {
            return res.status(404).json({ message: "wiki_page_not_found" });
        }

        return res.json({
            project: {
                id: wikiData.project.id,
                slug: wikiData.project.slug,
                title: wikiData.project.title,
                summary: wikiData.project.summary,
                hytale_wiki_slug: wikiData.project.hytale_wiki_slug,
            },
            mod: wikiData.mod,
            pages: wikiData.pages,
            page: wikiData.page,
            selected_page: wikiData.selectedPageMeta,
            selected_page_slug: wikiData.selectedPageSlug,
            hytale_wiki_url: `https://wiki.hytalemodding.dev/mod/${wikiData.project.hytale_wiki_slug}`,
        });
    } catch (error) {
        logger.error("Error loading project wiki:", error);
        res.status(500).json({ message: "Error loading project wiki", error: error.message });
    }
});

router.get("/moderation", auth, async (req, res) => {
	try {
		const role = await getUserRole(req.user.id);
		if(role !== "admin" && role !== "moderator") {
			return res.status(403).json({ message: "Unauthorized" });
		}

		const [projects] = await db.query("SELECT id, slug, title, summary, project_type, status, tags, icon_url AS icon FROM projects WHERE status IN ('queued', 'pending')");
		res.json({ projects });
    } catch (error) {
        logger.error("Error fetching projects for moderation:", error);
        res.status(500).json({ message: "Error fetching projects", error: error.message });
    }
});

router.get("/:projectId/support", optionalAuth, async (req, res) => {
	res.set("Cache-Control", "no-store");

	const [[project]] = await db.query(
		`SELECT p.id, p.user_id, p.status, p.visibility, u.username, u.social_links, o.id AS organization_id
		FROM projects p
		LEFT JOIN users u ON u.id = p.user_id
		LEFT JOIN organization_projects op
			ON op.project_id COLLATE utf8mb4_unicode_ci = p.id COLLATE utf8mb4_unicode_ci
		LEFT JOIN organizations o
			ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci
		WHERE p.id = ? AND BINARY p.id = BINARY ?
		LIMIT 1`,
		[req.params.projectId, req.params.projectId]
	);
	if(!project) {
		return res.status(404).json({ message: "Project not found" });
	}
	if(!await canReadProject(db, project, req.user?.id)) {
		return res.status(403).json({ message: "You do not have permission to view this project" });
	}

	res.json({ recipient: project.organization_id ? null : getAuthorSupportRecipient(project) });
});

router.get('/:slug', optionalAuth, async (req, res) => {
    try {
        const { slug } = req.params;
        const userId = req.user?.id;
		const { limit: versionsLimit, offset: versionsOffset } = getProjectVersionPage(req.query);
		const cacheVersion = await getProjectCacheVersion(slug);
		const cacheKey = `modifold_project_details_publicsafe_v5_${slug}_${userId || "anon"}_${versionsLimit}_${versionsOffset}_${cacheVersion}`;
        const shouldUseProjectCache = !userId;

		const projectData = req.project;
		if(!projectData) {
			return res.status(404).json({ message: 'Project not found' });
		}

		const [access, userRole] = await Promise.all([
			userId ? resolveProjectAccess(db, projectData, userId) : null,
			getUserRole(userId),
		]);
		if(!canAccessRestrictedProject({ project: projectData, userId, userRole, access })) {
			return res.status(403).json({ message: "You do not have permission to view this project" });
		}

		if(shouldUseProjectCache) {
			const cachedProject = await getCacheJson(cacheKey);
			if(cachedProject) {
				return res.json(cachedProject);
			}
		}

		const canViewModerationFields = canViewPrivateProjectVersions({
			userId,
			userRole,
			access,
			hasManageVersionsPermission: hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.MANAGE_VERSIONS),
		});
		const versionVisibility = buildVisibleVersionWhereClause(canViewModerationFields);
		const versionsPromise = versionsLimit === 0 ? Promise.resolve([[]]) : db.query(
			`SELECT
			v.id,
			v.project_id,
			v.downloads,
			v.version_number,
			v.changelog,
			v.release_channel,
			v.file_url,
			v.file_size,
			v.file_sha256,
			v.created_at,
			v.game_versions,
			v.moderation_status,
			v.moderation_reason
			FROM project_versions v
			WHERE v.project_id = ? AND ${versionVisibility.sql}
			ORDER BY v.created_at DESC
			LIMIT ? OFFSET ?`,
			[projectData.id, ...versionVisibility.params, versionsLimit + 1, versionsOffset]
		);
		const modJamParticipationsPromise = db.query(
			`SELECT mj.id, mj.slug, mj.title, mj.summary, mj.avatar_url, mj.cover_url, mj.starts_at, mj.submissions_start_at, mj.submissions_end_at, mj.voting_starts_at, mj.voting_end_at,
			mjs.id AS submission_id, mjs.submitter_user_id,
			(SELECT COALESCE(SUM(COALESCE(mjv.vote_weight, 1)), 0) FROM mod_jam_votes mjv WHERE mjv.submission_id = mjs.id) AS votes_count,
			(SELECT user_vote.submission_id FROM mod_jam_votes user_vote WHERE user_vote.jam_id = mj.id AND user_vote.user_id = ? LIMIT 1) AS user_voted_submission_id
			FROM mod_jam_submissions mjs
			LEFT JOIN mod_jams mj ON mj.id = mjs.jam_id
			WHERE mjs.project_id = ? AND mjs.status = 'submitted' AND mj.status = 'approved'
			ORDER BY mj.voting_end_at DESC`,
			[userId || null, projectData.id]
		).then(([rows]) => rows).catch((error) => {
			if(error?.code === "ER_NO_SUCH_TABLE") {
				return [];
			}
			throw error;
		});
		const [creatorAggregates, versionsResult, galleryResult, membersResult, modJamParticipations, disclosureState] = await Promise.all([
			getProjectCreatorAggregates(projectData, userId),
			versionsPromise,
			db.query('SELECT * FROM project_gallery WHERE project_id = ? ORDER BY ordering ASC, id ASC', [projectData.id]),
			db.query(
				`SELECT pm.user_id, pm.role, pm.status, u.username, u.slug, u.avatar, u.isVerified, u.active_profile_badge AS activeProfileBadge
				FROM project_members pm
				LEFT JOIN users u ON pm.user_id = u.id
				WHERE pm.project_id = ? AND pm.user_id <> ? AND pm.show_as_author = 1 AND pm.status IN ('accept', 'accepted')`,
				[projectData.id, projectData.user_id]
			),
			modJamParticipationsPromise,
			getProjectDisclosureState(db, projectData.id, projectData),
		]);
		const rawVersions = versionsResult[0] || [];
		const hasMoreVersions = versionsLimit > 0 && rawVersions.length > versionsLimit;
		const versions = hasMoreVersions ? rawVersions.slice(0, versionsLimit) : rawVersions;
		const gallery = galleryResult[0] || [];
		const members = membersResult[0] || [];
		const privateVersionKeys = await getPrivateVersionKeys(projectData.id, versions, canViewModerationFields);
		const versionsWithPrivateKeys = versions.map((version) => ({
			...version,
			quarantine_key: privateVersionKeys.get(String(version.id)) || null,
		}));
		const versionDependencies = await getVersionDependenciesByVersionIds(db, versions.map((version) => version.id));

		const formattedVersions = await Promise.all(versionsWithPrivateKeys.map(async (version) => {
			const gameVersions = normalizeGameVersionBranches(parseVersionArray(version.game_versions)).join(",");
			const versionWithFileAccess = await getVersionWithPrivateFileAccess(version, canViewModerationFields);

			return sanitizeVersionForPublicResponse({
				...versionWithFileAccess,
				game_versions: gameVersions,
				...getVersionFileFields(versionWithFileAccess),
				dependencies: versionDependencies.get(String(version.id || "").trim()) || [],
			}, { includeModeration: canViewModerationFields });
		}));

        const shouldShowPlayersLast14Days = Number(projectData.show_players_last_14d) === 1;
        const playersLast14DaysBySlug = shouldShowPlayersLast14Days ? await getProjectPlayersInLastDaysBySlug({
            projectSlugs: [projectData.slug],
            days: 14,
        }) : new Map([[projectData.slug, 0]]);

        const responseData = {
            id: projectData.id,
            slug: projectData.slug,
            project_type: projectData.project_type,
            title: projectData.title,
            summary: projectData.summary,
            description: projectData.description,
            visibility: projectData.visibility,
			issues_enabled: projectData.issues_enabled === 0 ? false : true,
			issues_count: creatorAggregates.issuesCount,
            created_at: projectData.created_at,
            updated_at: projectData.updated_at,
            status: projectData.status,
            license: { id: projectData.license_id, name: projectData.license_name },
            issue_url: projectData.issue_url,
            source_url: projectData.source_url,
            wiki_url: projectData.wiki_url,
            discord_url: projectData.discord_url,
            hytale_wiki_slug: projectData.hytale_wiki_slug || null,
            hytale_wiki_url: projectData.hytale_wiki_slug ? `https://wiki.hytalemodding.dev/mod/${projectData.hytale_wiki_slug}` : null,
            icon_url: projectData.icon_url || "https://modifold.com/images/no-project-icon.svg",
            downloads: projectData.downloads,
            show_players_last_14d: shouldShowPlayersLast14Days,
            players_last_14d: playersLast14DaysBySlug.get(projectData.slug) || 0,
			followers: creatorAggregates.followersCount,
            color: projectData.color,
			game_versions: projectData.game_versions ? normalizeGameVersionBranches(projectData.game_versions.split(',')) : [],
			versions: formattedVersions,
			versions_pagination: buildVersionsPagination({
				limit: versionsLimit,
				offset: versionsOffset,
				returned: formattedVersions.length,
				hasMore: hasMoreVersions,
			}),
			gallery,
            tags: projectData.tags,
            user_id: projectData.user_id,
            showProjectBackground: projectData.showProjectBackground,
			show_owner_as_author: Boolean(projectData.show_owner_as_author),
			owner: buildProjectOwnerDto(projectData, creatorAggregates, normalizeProjectOwnerRole),
			original_author: {
				id: projectData.user_id,
				user_id: projectData.user_id,
				username: projectData.username,
				slug: projectData.user_slug,
				avatar: projectData.avatar,
				isVerified: projectData.isVerified,
				activeProfileBadge: projectData.activeProfileBadge,
				role: normalizeProjectOwnerRole(projectData.owner_role),
				type: "user",
				profile_url: `/user/${projectData.user_slug}`,
			},
			organization: projectData.organization_id ? {
				id: projectData.organization_id,
				slug: projectData.organization_slug,
				name: projectData.organization_name,
				summary: projectData.organization_summary || "",
				icon_url: projectData.organization_icon_url || "https://modifold.com/images/no-project-icon.svg",
			} : null,
			disclosures: disclosureState.disclosures,
			archive: disclosureState.archive,
            members: members.map(member => ({
                user_id: member.user_id,
                role: member.role,
                status: member.status,
                username: member.username,
                slug: member.slug,
                avatar: member.avatar,
                isVerified: member.isVerified,
                activeProfileBadge: member.activeProfileBadge,
            })),
            mod_jam_participations: modJamParticipations.map((jam) => ({
                ...(() => {
                    const lifecycle = getModJamLifecycleFromDates(jam);
                    const userVotedSubmissionId = jam.user_voted_submission_id || null;

                    return {
                        lifecycle,
                        user_voted_submission_id: userVotedSubmissionId,
                        user_voted_this_submission: Boolean(userVotedSubmissionId && Number(userVotedSubmissionId) === Number(jam.submission_id)),
                        can_vote: Boolean(userId && lifecycle === "voting_open" && !userVotedSubmissionId && Number(jam.submitter_user_id) !== Number(userId)),
                    };
                })(),
                id: jam.id,
                slug: jam.slug,
                title: jam.title,
                summary: jam.summary,
                avatar_url: jam.avatar_url || "https://modifold.com/images/no-project-icon.svg",
                cover_url: jam.cover_url || null,
                starts_at: jam.starts_at ? new Date(jam.starts_at).toISOString() : null,
                submissions_start_at: (jam.submissions_start_at || jam.starts_at) ? new Date(jam.submissions_start_at || jam.starts_at).toISOString() : null,
                submissions_end_at: jam.submissions_end_at ? new Date(jam.submissions_end_at).toISOString() : null,
                voting_starts_at: (jam.voting_starts_at || jam.submissions_end_at) ? new Date(jam.voting_starts_at || jam.submissions_end_at).toISOString() : null,
                voting_end_at: jam.voting_end_at ? new Date(jam.voting_end_at).toISOString() : null,
                submission_id: jam.submission_id,
                votes_count: Number(jam.votes_count) || 0,
            })),
			is_liked: creatorAggregates.isLiked,
            permissions: {
				is_owner: Boolean(access?.isOwner),
				can_manage_collaborators: hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.MANAGE_INVITES)
					|| hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.EDIT_MEMBERS)
					|| hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.REMOVE_MEMBERS),
				can_manage_invites: hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.MANAGE_INVITES),
				can_edit_members: hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.EDIT_MEMBERS),
				can_remove_members: hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.REMOVE_MEMBERS),
                can_edit_details: hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.EDIT_DETAILS),
                can_edit_body: hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.EDIT_BODY),
                can_edit_gallery: hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.EDIT_GALLERY),
                can_manage_versions: hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.MANAGE_VERSIONS),
				can_upload_versions: hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.UPLOAD_VERSION),
				can_edit_versions: hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.EDIT_VERSION),
				can_delete_versions: hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.DELETE_VERSION),
				can_view_analytics: hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.VIEW_ANALYTICS),
                can_delete_project: hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.DELETE_PROJECT),
            },
        };

        if(shouldUseProjectCache) {
            await setCacheJson(cacheKey, responseData, 30);
        }
        res.json(responseData);
    } catch (error) {
		if(!error.statusCode) {
			logger.error('Error fetching project:', error);
		}
		res.status(error.statusCode || 500).json({ message: error.statusCode ? error.message : 'Error fetching project', error: error.statusCode ? undefined : error.message });
    }
});

router.delete("/:slug", auth, async (req, res) => {
    try {
        const project = await getProjectBySlug(req.params.slug);
        if(!project) {
            return res.status(404).json({ message: "Project not found" });
        }

        const access = await requireProjectPermission(res, {
            project,
            userId: req.user.id,
            permission: ORG_PROJECT_PERMISSIONS.DELETE_PROJECT,
        });

        if(!access) {
            return;
        }

		const connection = await db.getConnection();
		try {
			await connection.beginTransaction();
			const [projects] = await connection.query("SELECT id, slug FROM projects WHERE id = ? FOR UPDATE", [project.id]);
			if(!projects.length) {
				await connection.rollback();
				return res.status(404).json({ message: "Project not found" });
			}
			await deleteProjects(connection, projects);
			await connection.commit();
		} catch(error) {
			await connection.rollback();
			throw error;
		} finally {
			connection.release();
		}

        res.json({ success: true, message: "Project deleted and file cleanup queued" });
    } catch (error) {
        logger.error("Error deleting project:", error);
        res.status(500).json({ message: "Error deleting project", error: error.message });
    }
});

router.put('/:id', auth, uploadProjectIcon, async (req, res) => {
    const { id } = req.params;
    const { title, summary, visibility, slug, issues_enabled, show_players_last_14d } = req.body;
    const userId = req.user.id;

    try {
        const project = await getProjectById(id);
        if(!project) {
            return res.status(404).json({ message: 'Project not found' });
        }

        const access = await requireProjectPermission(res, {
            project,
            userId,
            permission: ORG_PROJECT_PERMISSIONS.EDIT_DETAILS,
        });

        if(!access) {
            return;
        }

        const [projectMetaRows] = await db.query('SELECT icon_url, slug, color FROM projects WHERE id = ?', [id]);
        const projectMeta = projectMetaRows[0];

        const safeTitle = sanitizePlainText(title);
        const safeSummary = sanitizePlainText(summary);

		if(containsEmoji(safeTitle)) {
			return res.status(400).json({ code: "name_emoji", message: "Names cannot contain emoji" });
		}

        if(!safeTitle) {
            return res.status(400).json({ message: "Title cannot be empty" });
        }

        if(safeTitle.length > 70) {
            return res.status(400).json({ message: "Title must be 70 characters or fewer" });
        }

        if(!safeSummary) {
            return res.status(400).json({ message: "Summary cannot be empty" });
        }

        if(safeSummary.length < 30) {
            return res.status(400).json({ message: `Summary must be at least 30 characters` });
        }

        if(safeSummary.length > 256) {
            return res.status(400).json({ message: `Summary must be 256 characters or fewer` });
        }

		let nextSlug = projectMeta.slug;
        if(slug && slug !== projectMeta.slug) {
            const validation = validateSlug(slug);
            if(!validation.valid) {
                return res.status(400).json({ message: validation.reason === "too_short" ? "Slug must be at least 4 characters" : "Slug must be 4-30 characters, lowercase, alphanumeric, or hyphens" });
            }

			if(await isProjectSlugTaken(validation.normalized, id)) {
				return res.status(400).json(projectSlugTakenError);
            }
			nextSlug = validation.normalized;
        }

        let iconUrl = projectMeta.icon_url || "https://modifold.com/images/no-project-icon.svg";
        let projectColor = projectMeta.color;
        if(req.file) {
            const image = await processImage(req.file.buffer, { color: true, keepWebp: true });
            projectColor = image.color;
            iconUrl = await storeImageForRequest(req, `projects/${id}`, image);
        }

        let normalizedIssuesEnabled = null;
        if(issues_enabled !== undefined) {
            if(issues_enabled === true || issues_enabled === "true" || issues_enabled === "1" || issues_enabled === 1) {
                normalizedIssuesEnabled = 1;
            } else if(issues_enabled === false || issues_enabled === "false" || issues_enabled === "0" || issues_enabled === 0) {
                normalizedIssuesEnabled = 0;
            } else {
                return res.status(400).json({ message: "issues_enabled must be a boolean" });
            }
        }

        let normalizedShowPlayersLast14Days = null;
        if(show_players_last_14d !== undefined) {
            if(show_players_last_14d === true || show_players_last_14d === "true" || show_players_last_14d === "1" || show_players_last_14d === 1) {
                normalizedShowPlayersLast14Days = 1;
            } else if(show_players_last_14d === false || show_players_last_14d === "false" || show_players_last_14d === "0" || show_players_last_14d === 0) {
                normalizedShowPlayersLast14Days = 0;
            } else {
                return res.status(400).json({ message: "show_players_last_14d must be a boolean" });
            }
        }

		try {
			await db.query(
				'UPDATE projects SET title = ?, summary = ?, visibility = ?, icon_url = ?, color = ?, slug = ?, issues_enabled = COALESCE(?, issues_enabled), show_players_last_14d = COALESCE(?, show_players_last_14d) WHERE id = ?',
				[safeTitle, safeSummary, visibility, iconUrl, projectColor, nextSlug, normalizedIssuesEnabled, normalizedShowPlayersLast14Days, id]
			);
		} catch(error) {
			if(error.code === "ER_DUP_ENTRY" && nextSlug !== projectMeta.slug) {
				return res.status(400).json(projectSlugTakenError);
			}
			throw error;
		}

		commitRequestImages(req);
		if(req.file && projectMeta.icon_url !== iconUrl) {
			await deletePublicUrlWithinPrefix(projectMeta.icon_url, `projects/${id}`).catch((error) => {
				logger.warn(`Failed to delete replaced project icon: ${error.message}`);
			});
		}

        if(nextSlug !== projectMeta.slug) {
            await Promise.all([
                bumpProjectCacheVersion(projectMeta.slug),
                bumpProjectCacheVersion(nextSlug),
            ]);
        } else {
            await bumpProjectCacheVersion(projectMeta.slug);
        }

        res.json({ success: true, message: 'Project updated', slug: nextSlug });
    } catch (error) {
        logger.error('Error updating project:', error);
        res.status(error.statusCode || 500).json({ message: error.statusCode ? error.message : 'Error updating project' });
    }
});

router.post("/:id/moderate", auth, async (req, res) => {
	const { id } = req.params;
	const { status, moderator_message } = req.body;

    if(!["approved", "rejected"].includes(status)) {
        return res.status(400).json({ message: "Invalid status" });
	}

	try {
		const role = await getUserRole(req.user.id);
		if(role !== "admin" && role !== "moderator") {
			return res.status(403).json({ message: "Unauthorized" });
		}

		const createdAt = Math.floor(Date.now() / 1000);
		const connection = await db.getConnection();
		let projectBeforeUpdate;
		let statusChanged = false;
		try {
			await connection.beginTransaction();
			const [projectRowsBeforeUpdate] = await connection.query(
				"SELECT id, user_id, status FROM projects WHERE id = ? LIMIT 1 FOR UPDATE",
				[id]
			);
			projectBeforeUpdate = projectRowsBeforeUpdate[0] || null;
			statusChanged = Boolean(projectBeforeUpdate && projectBeforeUpdate.status !== status);
			await connection.query("UPDATE projects SET status = ? WHERE id = ?", [status, id]);

			if(status === "approved" && projectBeforeUpdate && statusChanged) {
				await fanoutProjectReleaseNotifications({
					connection,
					projectOwnerUserId: projectBeforeUpdate.user_id,
					actorUserId: projectBeforeUpdate.user_id,
					projectId: projectBeforeUpdate.id,
					createdAt,
				});
			}

			await connection.commit();
		} catch(error) {
			await connection.rollback();
			throw error;
		} finally {
			connection.release();
		}

        await bumpProjectCacheVersionById(db, id);

		if(projectBeforeUpdate && statusChanged) {
			await sendProjectModerationOwnerNotification({
				projectOwnerUserId: projectBeforeUpdate.user_id,
				actorUserId: projectBeforeUpdate.user_id,
				projectId: projectBeforeUpdate.id,
				approved: status === "approved",
				createdAt,
			});
		}

		if(status === "approved" && projectBeforeUpdate) {
			if(projectBeforeUpdate) {
				await awardFirstApprovedProjectAchievement(db, {
					projectId: projectBeforeUpdate.id,
					userId: projectBeforeUpdate.user_id,
					awardedByUserId: req.user.id,
				});
			}
		}

        res.json({ success: true });
    } catch (error) {
        logger.error("Error moderating project:", error);
        res.status(500).json({ message: "Error moderating project", error: error.message });
    }
});

router.post('/:slug/submit', auth, async (req, res) => {
    const { slug } = req.params;
    const { status } = req.body;

    if(status !== "queued") {
        return res.status(400).json({ message: 'Invalid status' });
    }

    try {
        const project = await getProjectBySlug(slug);
        if(!project) {
            return res.status(404).json({ message: "Project not found" });
        }

        const access = await requireProjectPermission(res, {
            project,
            userId: req.user.id,
            permission: ORG_PROJECT_PERMISSIONS.EDIT_DETAILS,
        });

        if(!access) {
            return;
        }

        const [projectMetaRows] = await db.query(
            'SELECT icon_url, summary, description FROM projects WHERE id = ?',
            [project.id]
        );

        const projectMeta = projectMetaRows[0];

		const [versions] = await db.query('SELECT id, file_url, quarantine_key, file_size, moderation_status FROM project_versions WHERE project_id = ?', [project.id]);
        if(!projectMeta.icon_url || !projectMeta.summary || !projectMeta.description || versions.length === 0) {
            return res.status(400).json({ message: 'Project missing required fields: icon, description, summary or versions' });
        }

        const draftVersions = versions.filter((version) => version.moderation_status === "draft");
        const connection = await db.getConnection();

        try {
            await connection.beginTransaction();

            await connection.query("UPDATE projects SET status = ?, updated_at = NOW() WHERE id = ?", [status, project.id]);

            if(draftVersions.length > 0) {
                await connection.query(
                    `UPDATE project_versions
                    SET moderation_status = 'pending',
                    moderation_reason = NULL,
                    moderated_by = NULL,
                    moderated_at = NULL,
                    scan_requested_at = NOW(),
                    scanned_at = NULL,
                    argus_report = NULL
                    WHERE project_id = ? AND moderation_status = 'draft'`,
                    [project.id]
                );
            }

            await connection.query(`
                INSERT INTO project_moderation_logs
                (project_id, action, moderator_id, reason, created_at)
                VALUES (?, ?, NULL, NULL, NOW())
            `, [project.id, status]);

            await connection.commit();
        } catch (error) {
            await connection.rollback();
            throw error;
        } finally {
            connection.release();
        }

        draftVersions.forEach((version) => {
			queueArgusScan({
				versionId: version.id,
				project,
				quarantineKey: version.quarantine_key,
				fileUrl: version.file_url,
				fileName: (version.quarantine_key || version.file_url)?.split("/").pop() || version.id,
                fileSize: version.file_size,
            });
        });

        res.json({ success: true });
    } catch (error) {
        logger.error('Error submitting project for moderation:', error);
        res.status(500).json({ message: 'Error submitting project', error: error.message });
    }
});

registerProjectCollaboratorsRoutes(router);

registerProjectIssuesRoutes(router);

router.post('/:slug/like', auth, async (req, res) => {
    const { slug } = req.params;
    const userId = req.user.id;

    try {
        const [project] = await db.query('SELECT id, user_id FROM projects WHERE slug = ? AND status = "approved"', [slug]);
        if(!project.length) {
            return res.status(404).json({ message: 'Project not found' });
        }

        const projectId = project[0].id;

        const [existingLike] = await db.query('SELECT 1 FROM project_likes WHERE project_id = ? AND user_id = ?', [projectId, userId]);
        if(existingLike.length) {
            return res.status(400).json({ message: 'You have already liked this project' });
        }

        await db.query('INSERT INTO project_likes (project_id, user_id, created_at) VALUES (?, ?, ?)', [projectId, userId, Math.floor(Date.now() / 1000)]);
		await bumpCacheGeneration(`user_likes:${userId}`);

        await db.query('UPDATE projects SET followers = followers + 1 WHERE id = ?', [projectId]);

        if(project[0].user_id && project[0].user_id !== userId) {
            await db.query(
                `INSERT INTO notification_events
                (recipient_user_id, actor_user_id, event_type, object_type, object_id, created_at)
                VALUES (?, ?, 'project_like', 'project', ?, ?)
                ON DUPLICATE KEY UPDATE created_at = VALUES(created_at)`,
                [project[0].user_id, userId, String(projectId), Math.floor(Date.now() / 1000)]
            );
        }

        const [[{ followers }]] = await db.query('SELECT COUNT(*) AS followers FROM project_likes WHERE project_id = ?', [projectId]);

        res.json({ success: true, message: 'Project liked', followers, is_liked: true });
    } catch (error) {
        logger.error('Error liking project:', error);
        res.status(500).json({ message: 'Error liking project', error: error.message });
    }
});

router.delete('/:slug/like', auth, async (req, res) => {
    const { slug } = req.params;
    const userId = req.user.id;

    try {
        const [project] = await db.query('SELECT id, user_id FROM projects WHERE slug = ? AND status = "approved"', [slug]);
        if(!project.length) {
            return res.status(404).json({ message: 'Project not found' });
        }

        const projectId = project[0].id;

        const [existingLike] = await db.query('SELECT 1 FROM project_likes WHERE project_id = ? AND user_id = ?', [projectId, userId]);
        if(!existingLike.length) {
            return res.status(400).json({ message: 'You have not liked this project' });
        }

        await db.query('DELETE FROM project_likes WHERE project_id = ? AND user_id = ?', [projectId, userId]);
		await bumpCacheGeneration(`user_likes:${userId}`);

        await db.query('UPDATE projects SET followers = followers - 1 WHERE id = ?', [projectId]);

        if(project[0].user_id && project[0].user_id !== userId) {
            await db.query(
                `DELETE FROM notification_events
                WHERE recipient_user_id = ?
                AND actor_user_id = ?
                AND event_type = 'project_like'
                AND object_type = 'project'
                AND object_id = ?`,
                [project[0].user_id, userId, String(projectId)]
            );
        }

        const [[{ followers }]] = await db.query('SELECT COUNT(*) AS followers FROM project_likes WHERE project_id = ?', [projectId]);

        res.json({ success: true, message: 'Project unliked', followers, is_liked: false });
    } catch (error) {
        logger.error('Error unliking project:', error);
        res.status(500).json({ message: 'Error unliking project', error: error.message });
    }
});

registerProjectAnalyticsRoutes(router);

router.get("/:slug/settings", auth, async (req, res) => {
    try {
        const { slug } = req.params;
        const userId = req.user.id;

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
			|| hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.EDIT_DETAILS)
			|| hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.EDIT_BODY)
			|| hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.EDIT_GALLERY)
			|| hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.MANAGE_VERSIONS)
			|| hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.VIEW_ANALYTICS)
			|| hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.MANAGE_INVITES)
			|| hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.EDIT_MEMBERS)
			|| hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.REMOVE_MEMBERS)
			|| hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.DELETE_PROJECT);
        
        if(!canAccess) {
            return res.status(403).json({
                message: "Access denied. You do not have permissions to edit this project.",
            });
        }

        const [rows] = await db.query("SELECT *, (SELECT COUNT(*) FROM project_versions WHERE project_id = projects.id) AS versions_count FROM projects WHERE id = ? LIMIT 1", [project.id]);
        const projectRow = rows[0];

		const organizationSettings = await getProjectOrganizationSettings({
			projectId: project.id,
			userId: req.user.id,
		});

        const disclosureState = await getProjectDisclosureState(db, project.id);

        res.json({
            ...projectRow,
			license: { id: projectRow.license_id, name: projectRow.license_name },
			organization: organizationSettings.organization,
			organization_options: organizationSettings.organizationOptions,
			disclosures: disclosureState.disclosures,
			archive: disclosureState.archive,
            permissions: {
				is_owner: Boolean(access?.isOwner),
				can_manage_collaborators: hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.MANAGE_INVITES)
					|| hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.EDIT_MEMBERS)
					|| hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.REMOVE_MEMBERS),
				can_manage_invites: hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.MANAGE_INVITES),
				can_edit_members: hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.EDIT_MEMBERS),
				can_remove_members: hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.REMOVE_MEMBERS),
                can_edit_details: hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.EDIT_DETAILS),
                can_edit_body: hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.EDIT_BODY),
                can_edit_gallery: hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.EDIT_GALLERY),
                can_manage_versions: hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.MANAGE_VERSIONS),
				can_upload_versions: hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.UPLOAD_VERSION),
				can_edit_versions: hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.EDIT_VERSION),
				can_delete_versions: hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.DELETE_VERSION),
				can_view_analytics: hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.VIEW_ANALYTICS),
                can_delete_project: hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.DELETE_PROJECT),
            },
        });
    } catch (error) {
        logger.error("Error fetching project settings:", error);
        res.status(500).json({ message: "Server error" });
    }
});

router.put("/:slug/disclosures", auth, async (req, res) => {
	try {
		const project = await getProjectBySlug(req.params.slug);
		if(!project) {
			return res.status(404).json({ message: "Project not found" });
		}

		const access = await requireProjectPermission(res, {
			project,
			userId: req.user.id,
			permission: ORG_PROJECT_PERMISSIONS.EDIT_DETAILS,
		});

		if(!access) {
			return;
		}

		const source = req.body?.disclosures && typeof req.body.disclosures === "object" ? req.body.disclosures : {};
		const archiveSource = req.body?.archive && typeof req.body.archive === "object" ? req.body.archive : {};
		const licenseSource = req.body?.license && typeof req.body.license === "object" ? req.body.license : null;
		const hasLicenseUpdate = Boolean(licenseSource && (licenseSource.id !== undefined || licenseSource.name !== undefined));
		const defaultLicenseId = "arr";
		const defaultLicenseName = "All Rights Reserved / No License";
		const licenseId = hasLicenseUpdate ? String(licenseSource.id || defaultLicenseId).trim().slice(0, 100) || defaultLicenseId : null;
		const licenseName = hasLicenseUpdate ? normalizeDisclosureText(licenseSource.name || defaultLicenseName, { maxLength: 255 }) || defaultLicenseName : null;
		const aiGenerated = normalizeBoolean(source.ai_generated);
		const aiCode = aiGenerated && normalizeBoolean(source.ai_code);
		const aiAssets = aiGenerated && normalizeBoolean(source.ai_assets);
		const aiText = aiGenerated && normalizeBoolean(source.ai_text);
		const aiFunctionality = aiGenerated && normalizeBoolean(source.ai_functionality);
		const containsPaidFeatures = normalizeBoolean(source.contains_paid_features);
		const containsTelemetry = normalizeBoolean(source.contains_telemetry);
		const photosensitivityWarning = normalizeBoolean(source.photosensitivity_warning);
		const isArchived = normalizeBoolean(archiveSource.is_archived);
		const aiExplanation = aiGenerated ? normalizeDisclosureText(source.ai_explanation) : "";
		const paidFeatures = containsPaidFeatures ? normalizeDisclosureList(source.paid_features) : [];
		const telemetryConsent = containsTelemetry && TELEMETRY_CONSENT_VALUES.has(source.telemetry_consent) ? source.telemetry_consent : null;
		const telemetryData = containsTelemetry ? normalizeDisclosureList(source.telemetry_data) : [];
		const photosensitivityExplanation = photosensitivityWarning ? normalizeDisclosureText(source.photosensitivity_explanation) : "";
		const archiveExplanation = isArchived ? normalizeDisclosureText(archiveSource.explanation) : "";

		if(aiGenerated && ![aiCode, aiAssets, aiText, aiFunctionality].some(Boolean)) {
			return res.status(400).json({ message: "Select at least one way generative AI is used" });
		}

		if(containsPaidFeatures && paidFeatures.length === 0) {
			return res.status(400).json({ message: "List at least one paid feature" });
		}

		if(containsTelemetry && (!telemetryConsent || telemetryData.length === 0)) {
			return res.status(400).json({ message: "Select a telemetry consent model and list the collected data" });
		}

		if(photosensitivityWarning && !photosensitivityExplanation) {
			return res.status(400).json({ message: "Add an explanation for the photosensitivity warning" });
		}

		const connection = await db.getConnection();
		try {
			await connection.beginTransaction();

			await connection.query(
				`INSERT INTO project_disclosures (
				project_id, ai_generated, ai_code, ai_assets, ai_text, ai_functionality, ai_explanation,
				contains_paid_features, paid_features,
				contains_telemetry, telemetry_consent, telemetry_data, photosensitivity_warning,
				photosensitivity_explanation
				) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
				ON DUPLICATE KEY UPDATE
				ai_generated = VALUES(ai_generated), ai_code = VALUES(ai_code), ai_assets = VALUES(ai_assets),
				ai_text = VALUES(ai_text), ai_functionality = VALUES(ai_functionality), ai_explanation = VALUES(ai_explanation),
				contains_paid_features = VALUES(contains_paid_features), paid_features = VALUES(paid_features),
				contains_telemetry = VALUES(contains_telemetry), telemetry_consent = VALUES(telemetry_consent),
				telemetry_data = VALUES(telemetry_data), photosensitivity_warning = VALUES(photosensitivity_warning),
				photosensitivity_explanation = VALUES(photosensitivity_explanation)`,
				[
					project.id, aiGenerated, aiCode, aiAssets, aiText, aiFunctionality, aiExplanation || null,
					containsPaidFeatures, JSON.stringify(paidFeatures),
					containsTelemetry, telemetryConsent, JSON.stringify(telemetryData), photosensitivityWarning,
					photosensitivityExplanation || null,
				]
			);

			if(hasLicenseUpdate) {
				await connection.query(
					`UPDATE projects
					SET license_id = ?, license_name = ?
					WHERE id = ?`,
					[licenseId, licenseName, project.id]
				);
			}

			await connection.query(
				`UPDATE projects
				SET is_archived = ?, archive_explanation = ?
				WHERE id = ?`,
				[isArchived, archiveExplanation || null, project.id]
			);

			await connection.commit();
		} catch (error) {
			await connection.rollback();
			throw error;
		} finally {
			connection.release();
		}

		await Promise.all([
			bumpProjectCacheVersion(project.slug),
			bumpCacheGeneration("projects"),
			bumpCacheGeneration("discover"),
			bumpCacheGeneration("user_likes"),
		]);

		const disclosureState = await getProjectDisclosureState(db, project.id);
		return res.json({
			success: true,
			...disclosureState,
			license: hasLicenseUpdate ? { id: licenseId, name: licenseName } : undefined,
		});
	} catch (error) {
		logger.error("Error updating project disclosures:", error);
		return res.status(500).json({ message: "Error updating project disclosures", error: error.message });
	}
});

router.get("/:slug/moderation-history", auth, async (req, res) => {
    const { slug } = req.params;

    try {
        const [project] = await db.query(
            "SELECT id, user_id FROM projects WHERE slug = ?",
            [slug]
        );

        if(project.length === 0) {
            return res.status(404).json({ message: "Project not found" });
        }

        const access = await getProjectAccess({ project: project[0], userId: req.user.id });
        if(!hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.EDIT_DETAILS)) {
            return res.status(403).json({ message: "You do not have permission to view this project's moderation history" });
        }

        const projectId = project[0].id;

		const [logs] = await db.query(`
			SELECT 
			ml.id,
			ml.action,
			ml.reason,
			ml.created_at
			FROM project_moderation_logs ml
			WHERE ml.project_id = ?
			ORDER BY ml.created_at DESC
		`, [projectId]);

		const history = logs.map(log => ({
			id: log.id,
			action: log.action,
			reason: log.reason,
			createdAt: log.created_at,
		}));

        res.json({
            success: true,
            history
        });
    } catch (error) {
        logger.error("Error fetching moderation history:", error);
        res.status(500).json({ 
            message: "Failed to fetch moderation history",
            error: error.message 
        });
    }
});

router.get("/license/:licenseKey", async (req, res) => {
    const { licenseKey } = req.params;

    try {
        const githubRes = await fetch(`https://api.github.com/licenses/${licenseKey.toLowerCase()}`, {
            headers: {
                Accept: "application/vnd.github.v3+json",
                "User-Agent": "Modifold/1.0 (support@modifold.com)",
            },
        });

        if(!githubRes.ok) {
            if(githubRes.status === 404) {
                return res.status(404).json({ message: "License not found" });
            }

            throw new Error("GitHub API error");
        }

        const data = await githubRes.json();

        res.json({
            key: data.key,
            name: data.name,
            spdx_id: data.spdx_id,
            body: data.body,
            html_url: data.html_url,
        });
    } catch (err) {
        logger.error("License fetch error:", err);
        res.status(500).json({ message: "Failed to fetch license text" });
    }
});

router.get("/:slug/organization-options", auth, async (req, res) => {
    try {
        const project = await getProjectBySlug(req.params.slug);
        if(!project) {
            return res.status(404).json({ message: "Project not found" });
        }

        const projectAccess = await requireProjectPermission(res, {
            project,
            userId: req.user.id,
            permission: ORG_PROJECT_PERMISSIONS.EDIT_DETAILS,
        });

        if(!projectAccess) {
            return;
        }

        const [rows] = await db.query(
            `SELECT
            o.id,
            o.slug,
            o.name,
            o.summary,
            o.icon_url,
            o.owner_user_id,
            om.organization_permissions
            FROM organization_members om
            INNER JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = om.organization_id COLLATE utf8mb4_unicode_ci
            WHERE om.user_id = ?
            AND om.status = 'accepted'
            ORDER BY o.updated_at DESC`,
            [req.user.id]
        );

        const organizations = rows.filter((row) => {
            if(Number(row.owner_user_id) === Number(req.user.id)) {
                return true;
            }

            const permissions = new Set(parsePermissions(row.organization_permissions));
            return permissions.has(ORG_PERMISSIONS.ADD_PROJECT);
        }).map((row) => ({
            id: row.id,
            slug: row.slug,
            name: row.name,
            summary: row.summary || "",
            icon_url: row.icon_url || "https://modifold.com/images/no-project-icon.svg",
        }));

        return res.json({ organizations });
    } catch (error) {
        logger.error("Error fetching project organization options:", error);
        return res.status(500).json({ message: "Error fetching organizations" });
    }
});

router.put("/:slug/organization", auth, async (req, res) => {
    try {
        const project = await getProjectBySlug(req.params.slug);
        if(!project) {
            return res.status(404).json({ message: "Project not found" });
        }

        const targetOrganizationSlug = sanitizePlainText(req.body?.organization_slug || "");
        const now = Math.floor(Date.now() / 1000);

        const [currentRows] = await db.query(
            `SELECT op.organization_id, o.slug AS organization_slug
            FROM organization_projects op
            INNER JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = op.organization_id COLLATE utf8mb4_unicode_ci
            WHERE op.project_id = ?
            LIMIT 1`,
            [project.id]
        );

        const current = currentRows[0] || null;

        if(!targetOrganizationSlug) {
            if(!current) {
                return res.json({ success: true, organization: null });
            }

            const projectAccess = await resolveProjectAccess(db, project.id, req.user.id);
            const currentOrgAccess = await getOrganizationMemberAccess(db, current.organization_id, req.user.id);
            const canRemove = projectAccess.isOwner || hasOrganizationPermission(currentOrgAccess, ORG_PERMISSIONS.REMOVE_PROJECT);

            if(!canRemove) {
                return res.status(403).json({ message: "You do not have permission to remove this project from organization" });
            }

            await db.query("DELETE FROM organization_projects WHERE project_id = ?", [project.id]);
			await db.query(
				"DELETE FROM organization_member_project_overrides WHERE organization_id = ? AND project_id = ?",
				[current.organization_id, project.id]
			);
            await logOrganizationAudit(db, {
                organizationId: current.organization_id,
                actorUserId: req.user.id,
                action: "organization_project_detached",
                targetType: "project",
                targetId: project.id,
                metadata: { project_slug: project.slug },
            });

            await bumpProjectCacheVersion(project.slug);

            return res.json({ success: true, organization: null });
        }

        const projectAccess = await requireProjectPermission(res, {
            project,
            userId: req.user.id,
            permission: ORG_PROJECT_PERMISSIONS.EDIT_DETAILS,
        });

        if(!projectAccess) {
            return;
        }

        const [targetOrgRows] = await db.query(
            "SELECT id, slug, name, summary, icon_url FROM organizations WHERE slug = ? LIMIT 1",
            [targetOrganizationSlug]
        );

        if(!targetOrgRows.length) {
            return res.status(404).json({ message: "Organization not found" });
        }

        const targetOrganization = targetOrgRows[0];

        const targetOrgAccess = await getOrganizationMemberAccess(db, targetOrganization.id, req.user.id);
        const canAddToTarget = hasOrganizationPermission(targetOrgAccess, ORG_PERMISSIONS.ADD_PROJECT);
        if(!canAddToTarget) {
            return res.status(403).json({ message: "You do not have permission to add projects to this organization" });
        }

        if(current && current.organization_id !== targetOrganization.id) {
            const currentOrgAccess = await getOrganizationMemberAccess(db, current.organization_id, req.user.id);
            const canRemoveFromCurrent = projectAccess.isOwner || hasOrganizationPermission(currentOrgAccess, ORG_PERMISSIONS.REMOVE_PROJECT);
            if(!canRemoveFromCurrent) {
                return res.status(403).json({ message: "You do not have permission to move project between organizations" });
            }
        }

        await db.query(
            `INSERT INTO organization_projects (organization_id, project_id, attached_by_user_id, created_at)
            VALUES (?, ?, ?, ?)
            ON DUPLICATE KEY UPDATE
            organization_id = VALUES(organization_id),
            attached_by_user_id = VALUES(attached_by_user_id),
            created_at = VALUES(created_at)`,
            [targetOrganization.id, project.id, req.user.id, now]
        );
		await db.query(
			"DELETE FROM organization_member_project_overrides WHERE project_id = ? AND organization_id <> ?",
			[project.id, targetOrganization.id]
		);
		await db.query(
			`INSERT INTO organization_member_project_overrides
			(organization_id, user_id, project_id, role, project_permissions, created_at, updated_at)
			SELECT om.organization_id, om.user_id, ?, NULL, ?, ?, ?
			FROM organization_members om
			INNER JOIN organizations o ON o.id COLLATE utf8mb4_unicode_ci = om.organization_id COLLATE utf8mb4_unicode_ci
			WHERE om.organization_id = ?
			AND om.status = 'accepted'
			AND om.user_id <> o.owner_user_id
			ON DUPLICATE KEY UPDATE updated_at = VALUES(updated_at)`,
			[
				project.id,
				JSON.stringify(DEFAULT_ORGANIZATION_PROJECT_PERMISSIONS),
				now,
				now,
				targetOrganization.id,
			]
		);

        await logOrganizationAudit(db, {
            organizationId: targetOrganization.id,
            actorUserId: req.user.id,
            action: current ? "organization_project_moved_in" : "organization_project_attached",
            targetType: "project",
            targetId: project.id,
            metadata: {
                project_slug: project.slug,
                from_organization_id: current?.organization_id || null,
            },
        });

        if(current && current.organization_id !== targetOrganization.id) {
            await logOrganizationAudit(db, {
                organizationId: current.organization_id,
                actorUserId: req.user.id,
                action: "organization_project_moved_out",
                targetType: "project",
                targetId: project.id,
                metadata: {
                    project_slug: project.slug,
                    to_organization_id: targetOrganization.id,
                },
            });
        }

        await bumpProjectCacheVersion(project.slug);

        return res.json({
            success: true,
            organization: {
                id: targetOrganization.id,
                slug: targetOrganization.slug,
                name: targetOrganization.name,
                summary: targetOrganization.summary || "",
                icon_url: targetOrganization.icon_url || "https://modifold.com/images/no-project-icon.svg",
            },
        });
    } catch (error) {
        logger.error("Error attaching organization to project:", error);
        return res.status(500).json({ message: "Error updating project organization" });
    }
});

module.exports = router;