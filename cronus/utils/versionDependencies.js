const VERSION_DEPENDENCY_TYPES = new Set(["required", "optional", "incompatible", "embedded"]);

const parseDependenciesInput = (dependenciesRaw) => {
	if(dependenciesRaw === undefined || dependenciesRaw === null || dependenciesRaw === "") {
		return [];
	}

	if(Array.isArray(dependenciesRaw)) {
		return dependenciesRaw;
	}

	if(typeof dependenciesRaw === "string") {
		try {
			const parsed = JSON.parse(dependenciesRaw);
			return Array.isArray(parsed) ? parsed : null;
		} catch {
			return null;
		}
	}

	return null;
};

const getVersionDependencyRows = async (connection, versionIds) => {
	const normalizedVersionIds = [...new Set((versionIds || []).map((versionId) => String(versionId || "").trim()).filter(Boolean))];

	if(!normalizedVersionIds.length) {
		return [];
	}

	try {
		const [rows] = await connection.query(`
			SELECT
				d.version_id AS source_version_id,
				d.project_id,
				d.dependency_version_id AS version_id,
				d.dependency_type,
				p.slug AS project_slug,
				p.title AS project_title,
				p.icon_url AS project_icon_url,
				p.project_type AS project_type,
				pv.version_number,
				CASE WHEN p.status = 'approved' AND p.visibility IN ('public', 'unlisted')
					AND pv.moderation_status = 'approved' THEN pv.file_url ELSE NULL END AS file_url,
				pv.file_size,
				CASE WHEN p.status = 'approved' AND p.visibility IN ('public', 'unlisted')
					AND pv.moderation_status = 'approved' THEN pv.file_sha256 ELSE NULL END AS file_sha256
			FROM dependencies d
			LEFT JOIN projects p ON p.id = d.project_id
			LEFT JOIN project_versions pv ON pv.id = d.dependency_version_id
			WHERE d.version_id IN (?)
			ORDER BY d.version_id ASC, d.project_id ASC, d.dependency_version_id ASC
		`, [normalizedVersionIds]);
		return rows;
	} catch (error) {
		const message = String(error?.sqlMessage || error?.message || "").toLowerCase();
		if(error?.code === "ER_NO_SUCH_TABLE" && message.includes("dependencies")) {
			return [];
		}

		throw error;
	}

};

const normalizeDependencyInput = (dependency) => {
	if(!dependency || typeof dependency !== "object") {
		return null;
	}

	const projectId = String(dependency.project_id || dependency.projectId || "").trim();
	const projectSlug = String(dependency.slug || dependency.project_slug || dependency.projectSlug || "").trim().toLowerCase();
	const versionId = String(dependency.version_id || "").trim();
	const dependencyType = String(dependency.type || dependency.dependency_type || dependency.dependencyType || "required").trim().toLowerCase();

	if(!projectId && !projectSlug && !versionId) {
		return null;
	}

	if(!VERSION_DEPENDENCY_TYPES.has(dependencyType)) {
		return null;
	}

	return {
		project_id: projectId,
		project_slug: projectSlug,
		version_id: versionId,
		dependency_type: dependencyType,
	};
};

const resolveVersionDependencies = async ({ connection, dependenciesRaw }) => {
	const parsedDependencies = parseDependenciesInput(dependenciesRaw);
	if(parsedDependencies === null) {
		throw Object.assign(new Error("Invalid dependencies payload"), { statusCode: 400 });
	}

	const normalizedDependencies = parsedDependencies.map((dependency) => normalizeDependencyInput(dependency));
	if(normalizedDependencies.some((dependency) => !dependency)) {
		throw Object.assign(new Error("Dependencies must include valid fields"), { statusCode: 400 });
	}

	if(!normalizedDependencies.length) {
		return [];
	}

	const identifiers = [...new Set(normalizedDependencies.filter((dependency) => !dependency.project_id && dependency.project_slug).map((dependency) => dependency.project_slug))];
	const versionIds = [...new Set(normalizedDependencies.map((dependency) => dependency.version_id).filter(Boolean))];
	const [matchingProjects] = identifiers.length ? await connection.query(
		"SELECT id, slug FROM projects WHERE slug IN (?) OR BINARY id IN (?)", [identifiers, identifiers]
	) : [[]];
	const [matchingVersions] = versionIds.length ? await connection.query(
		"SELECT id, project_id FROM project_versions WHERE id IN (?)", [versionIds]
	) : [[]];
	const projectsBySlug = new Map(matchingProjects.map((project) => [project.slug.toLowerCase(), project.id]));
	const projectsById = new Map(matchingProjects.map((project) => [project.id, project.id]));
	const versions = new Map(matchingVersions.map((version) => [version.id.toLowerCase(), version.project_id]));
	const resolvedDependencies = [];
	const uniqueKeys = new Set();

	for(const dependency of normalizedDependencies) {
		let projectId = dependency.project_id;
		const versionId = dependency.version_id || null;
		if(!projectId && dependency.project_slug) {
			projectId = projectsBySlug.get(dependency.project_slug) || projectsById.get(dependency.project_slug);
			if(!projectId) {
				throw Object.assign(new Error(`Dependency project not found: ${dependency.project_slug}`), { statusCode: 400 });
			}
		}

		if(versionId) {
			const versionProjectId = versions.get(versionId.toLowerCase());
			if(!versionProjectId) {
				throw Object.assign(new Error(`Dependency version not found: ${versionId}`), { statusCode: 400 });
			}
			if(projectId && projectId !== versionProjectId) {
				throw Object.assign(new Error(`Dependency project does not match version_id: ${versionId}`), { statusCode: 400 });
			}
			projectId = versionProjectId;
		}

		const uniqueKey = `${projectId}:${versionId || "__project_only__"}`;
		if(uniqueKeys.has(uniqueKey)) {
			throw Object.assign(new Error("Duplicate dependencies are not allowed"), { statusCode: 400 });
		}
		uniqueKeys.add(uniqueKey);
		resolvedDependencies.push({ project_id: projectId, version_id: versionId, dependency_type: dependency.dependency_type });
	}

	const projectIds = [...new Set(resolvedDependencies.map((dependency) => dependency.project_id))];
	const [existingProjects] = await connection.query("SELECT id FROM projects WHERE id IN (?)", [projectIds]);
	const ids = new Set(existingProjects.map((project) => project.id.toLowerCase()));
	for(const projectId of projectIds) {
		if(!ids.has(projectId.toLowerCase())) {
			throw Object.assign(new Error(`Dependency project not found: ${projectId}`), { statusCode: 400 });
		}
	}

	return resolvedDependencies;
};

const replaceVersionDependencies = async ({ connection, sourceVersionId, dependencies }) => {
	try {
		await connection.query("DELETE FROM dependencies WHERE version_id = ?", [sourceVersionId]);
	} catch (error) {
		const message = String(error?.sqlMessage || error?.message || "").toLowerCase();
		if(error?.code === "ER_NO_SUCH_TABLE" && message.includes("dependencies")) {
			if(!dependencies.length) {
				return;
			}

			throw Object.assign(new Error("Dependencies table is missing. Please apply SQL migration first."), { statusCode: 400 });
		}

		throw error;
	}

	if(!dependencies.length) {
		return;
	}

	const values = dependencies.map((dependency) => [sourceVersionId, dependency.project_id, dependency.version_id, dependency.dependency_type]);
	try {
		await connection.query("INSERT INTO dependencies (version_id, project_id, dependency_version_id, dependency_type) VALUES ?", [values]);
	} catch (error) {
		const message = String(error?.sqlMessage || error?.message || "").toLowerCase();
		if(error?.code === "ER_NO_SUCH_TABLE" && message.includes("dependencies")) {
			throw Object.assign(new Error("Dependencies table is missing. Please apply SQL migration first."), { statusCode: 400 });
		}

		throw error;
	}
};

const formatVersionDependency = (dependency) => ({
	project_id: dependency.project_id,
	version_id: dependency.version_id,
	dependency_type: dependency.dependency_type,
	project_slug: dependency.project_slug,
	project_title: dependency.project_title,
	project_icon_url: dependency.project_icon_url,
	project_type: dependency.project_type,
	version_number: dependency.version_number,
	file_url: dependency.file_url,
	file_size: dependency.file_size,
	file_sha256: dependency.file_url ? dependency.file_sha256 || null : null,
	hashes: dependency.file_url && dependency.file_sha256 ? { sha256: dependency.file_sha256 } : {},
	download_url: dependency.file_url || null,
	primary_file: dependency.file_url ? { url: dependency.file_url, size: dependency.file_size, primary: true, hashes: dependency.file_sha256 ? { sha256: dependency.file_sha256 } : {} } : null,
	files: dependency.file_url ? [{ url: dependency.file_url, size: dependency.file_size, primary: true, hashes: dependency.file_sha256 ? { sha256: dependency.file_sha256 } : {} }] : [],
});

const getVersionDependenciesByVersionIds = async (connection, versionIds) => {
	const rows = await getVersionDependencyRows(connection, versionIds);
	const dependenciesByVersionId = new Map();

	for(const dependency of rows) {
		const sourceVersionId = String(dependency.source_version_id || "").trim();
		if(!dependenciesByVersionId.has(sourceVersionId)) {
			dependenciesByVersionId.set(sourceVersionId, []);
		}

		dependenciesByVersionId.get(sourceVersionId).push(formatVersionDependency(dependency));
	}

	return dependenciesByVersionId;
};

const getVersionDependencies = async (connection, versionId) => {
	const dependenciesByVersionId = await getVersionDependenciesByVersionIds(connection, [versionId]);
	return dependenciesByVersionId.get(String(versionId || "").trim()) || [];
};

module.exports = { getVersionDependencyRows, getVersionDependencies, getVersionDependenciesByVersionIds, resolveVersionDependencies, replaceVersionDependencies };