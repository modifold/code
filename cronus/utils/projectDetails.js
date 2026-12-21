const { db } = require("../config/db");
const { getPrivateObjectDownloadUrl } = require("./fileHosting");
const { sanitizePlainText } = require("./sanitize");

const PROJECT_DETAILS_DEFAULT_VERSION_LIMIT = 100;
const PROJECT_DETAILS_MAX_VERSION_LIMIT = 100;
const PROJECT_DETAILS_MAX_VERSION_OFFSET = 1000;
const PROJECT_COLLABORATOR_ROLE_MAX_LENGTH = 50;

const parseVersionArray = (value) => {
	if(Array.isArray(value)) {
		return value;
	}

	if(!value) {
		return [];
	}

	try {
		const parsed = JSON.parse(value);
		return Array.isArray(parsed) ? parsed : [];
	} catch {
		return [];
	}
};

const parseVersionInteger = (value, { name, fallback, maximum }) => {
	if(value === undefined || value === null || value === "") {
		return fallback;
	}
	
	if(!/^\d+$/.test(String(value).trim())) {
		const error = new Error(`Invalid ${name}`);
		error.statusCode = 400;
		throw error;
	}

	const parsed = Number(value);
	if(!Number.isSafeInteger(parsed) || parsed < 0 || parsed > maximum) {
		const error = new Error(`${name} is too large or invalid`);
		error.statusCode = 400;
		throw error;
	}
	
	return parsed;
};

const getProjectVersionPage = (query = {}) => {
	const requestedLimit = parseVersionInteger(query.versions_limit, {
		name: "versions_limit",
		fallback: PROJECT_DETAILS_DEFAULT_VERSION_LIMIT,
		maximum: Number.MAX_SAFE_INTEGER,
	});
	const limit = Math.min(PROJECT_DETAILS_MAX_VERSION_LIMIT, requestedLimit);
	const offset = parseVersionInteger(query.versions_offset, {
		name: "versions_offset",
		fallback: 0,
		maximum: PROJECT_DETAILS_MAX_VERSION_OFFSET,
	});

	return { limit, offset };
};

const buildVersionsPagination = ({ limit, offset, returned, hasMore }) => ({
	limit,
	offset,
	returned,
	has_more: hasMore,
	next_offset: hasMore ? offset + limit : null,
});

const buildProjectOwnerDto = (project, aggregates, normalizeOwnerRole) => {
	if(project.organization_id) {
		return {
			id: project.organization_id,
			username: project.organization_name,
			slug: project.organization_slug,
			avatar: project.organization_icon_url || "https://modifold.com/images/no-project-icon.svg",
			summary: project.organization_summary || "",
			isVerified: 0,
			type: "organization",
			profile_url: `/organization/${project.organization_slug}`,
			totalProjects: aggregates.totalProjects,
			totalDownloads: aggregates.totalDownloads,
		};
	}

	return {
		id: project.user_id,
		user_id: project.user_id,
		username: project.username,
		slug: project.user_slug,
		avatar: project.avatar,
		isVerified: project.isVerified,
		activeProfileBadge: project.activeProfileBadge,
		role: normalizeOwnerRole(project.owner_role),
		type: "user",
		profile_url: `/user/${project.user_slug}`,
		subscribers: aggregates.subscribers,
		totalProjects: aggregates.totalProjects,
		totalDownloads: aggregates.totalDownloads,
		isSubscribed: aggregates.isSubscribed,
		subscriptionId: aggregates.subscriptionId,
	};
};

const getProjectBySlug = async (slug) => {
    const [rows] = await db.query("SELECT id, user_id, slug, status, visibility, icon_url FROM projects WHERE slug = ? LIMIT 1", [slug]);
    return rows[0] || null;
};

const sanitizeVersionForPublicResponse = (version, { includeModeration = false } = {}) => {
	const { argus_report, moderated_by, moderated_at, quarantine_key, scan_requested_at, scanned_at, moderation_status, moderation_reason, ...safeVersion } = version || {};

	if(includeModeration) {
		return {
			...safeVersion,
			moderation_status,
			moderation_reason,
		};
	}

	return safeVersion;
};

const getVersionFileFields = (version) => {
	const sha256 = version?.file_url && /^[a-f0-9]{64}$/i.test(version?.file_sha256 || "") ? version.file_sha256.toLowerCase() : null;
	const hashes = sha256 ? { sha256 } : {};
	const file = version?.file_url ? { url: version.file_url, size: version.file_size, primary: true, hashes } : null;
	return {
		download_url: version?.file_url || null,
		file_sha256: sha256,
		hashes,
		primary_file: file,
		files: file ? [file] : [],
	};
};

const getVersionWithPrivateFileAccess = async (version, canViewPrivateFile) => {
	if(!canViewPrivateFile || version?.file_url || !version?.quarantine_key) {
		return version;
	}

	return {
		...version,
		file_url: await getPrivateObjectDownloadUrl(version.quarantine_key, { expiresInSeconds: 60 * 60 }),
	};
};

const getPrivateVersionKeys = async (projectId, versions, canViewPrivateVersions) => {
	const versionIds = versions
		.filter((version) => canViewPrivateVersions && !version.file_url && version.moderation_status !== "approved")
		.map((version) => version.id)
		.filter(Boolean);
	if(versionIds.length === 0) {
		return new Map();
	}

	try {
		const [rows] = await db.query(
			`SELECT id, quarantine_key
			FROM project_versions
			WHERE project_id = ? AND id IN (${versionIds.map(() => "?").join(", ")})`,
			[projectId, ...versionIds]
		);
		return new Map(rows.map((row) => [String(row.id), row.quarantine_key || null]));
	} catch(error) {
		if(error?.code !== "ER_BAD_FIELD_ERROR") {
			throw error;
		}

		return new Map();
	}
};

const normalizeBoolean = (value) => value === true || value === 1 || value === "1" || value === "true";

const PROJECT_TYPE_ALIASES = {
	mod: "mod",
	mods: "mod",
	modpack: "modpack",
	modpacks: "modpack",
	world: "world",
	worlds: "world",
	prefab: "prefab",
	prefabs: "prefab",
};

const normalizeProjectType = (projectType) => PROJECT_TYPE_ALIASES[String(projectType || "").toLowerCase()] || null;

const normalizeProjectRole = (value, fallback) => {
	const role = sanitizePlainText(value || "").trim().slice(0, PROJECT_COLLABORATOR_ROLE_MAX_LENGTH);
	return role || fallback;
};

const normalizeProjectOwnerRole = (value) => normalizeProjectRole(value, "Owner");

module.exports = {
	parseVersionArray,
	normalizeBoolean,
	normalizeProjectRole,
	normalizeProjectOwnerRole,
	normalizeProjectType,
	getProjectBySlug,
	getPrivateVersionKeys,
	getVersionFileFields,
	getVersionWithPrivateFileAccess,
	sanitizeVersionForPublicResponse,
	PROJECT_DETAILS_DEFAULT_VERSION_LIMIT,
	PROJECT_DETAILS_MAX_VERSION_LIMIT,
	PROJECT_DETAILS_MAX_VERSION_OFFSET,
	buildProjectOwnerDto,
	buildVersionsPagination,
	getProjectVersionPage,
};