const { randomUUID } = require("node:crypto");
const { db } = require("../config/db");

const typesenseUrl = process.env.TYPESENSE_URL?.trim().replace(/\/+$/, "");
const typesenseApiKey = process.env.TYPESENSE_API_KEY;
const COLLECTION = "modifold_projects";
const COLLECTION_PREFIX = `${COLLECTION}_index_`;
const INDEX_LOCK = "modifold:project-search:index";
const INDEX_BATCH_SIZE = 500;
const SEARCH_PAGE_SIZE = 250;
const MAX_SEARCH_MATCHES = 1000;
const PUBLIC_PROJECT_CONDITION = "p.status = 'approved' AND p.is_archived = 0 AND p.visibility = 'public'";

const requestTypesense = async (path, { method = "GET", body, contentType = "application/json", signal, allowMissing = false }) => {
	const headers = { "X-TYPESENSE-API-KEY": typesenseApiKey };
	if(body !== undefined) {
		headers["Content-Type"] = contentType;
	}

	const response = await fetch(`${typesenseUrl}${path}`, { method, headers, body, signal });
	if(allowMissing && response.status === 404) {
		return null;
	}

	if(!response.ok) {
		throw new Error(`Typesense ${method} ${path.split("?")[0]} returned ${response.status}`);
	}

	return contentType === "text/plain" ? response.text() : response.json();
};

const searchProjectIds = async (query, projectType) => {
	if(!typesenseUrl || !typesenseApiKey || !/[\p{L}\p{N}]/u.test(query)) {
		return null;
	}

	const params = new URLSearchParams({
		q: query,
		query_by: "title,slug,summary",
		include_fields: "id",
		highlight_fields: "none",
		drop_tokens_threshold: "0",
		per_page: String(SEARCH_PAGE_SIZE),
	});

	if(typeof projectType === "string") {
		params.set("filter_by", `project_type:=${projectType}`);
	}

	try {
		const signal = AbortSignal.timeout(1000);
		const ids = new Set();
		let total;
		for(let page = 1; page === 1 || ids.size < total; page += 1) {
			params.set("page", String(page));
			const result = await requestTypesense(`/collections/${COLLECTION}/documents/search?${params}`, { signal });
			if(!Number.isInteger(result.found) || result.found < 0 || result.found > MAX_SEARCH_MATCHES || result.search_cutoff) {
				return null;
			}

			total ??= result.found;
			if(result.found !== total || result.hits.length !== Math.min(SEARCH_PAGE_SIZE, total - ids.size)) {
				return null;
			}

			for(const { document } of result.hits) {
				if(typeof document.id !== "string" || !document.id || ids.has(document.id)) {
					return null;
				}

				ids.add(document.id);
			}
		}

		return [...ids];
	} catch {
		return null;
	}
};

const syncProjectSearchIndex = async (signal) => {
	if(!typesenseUrl || !typesenseApiKey || signal.aborted) {
		return;
	}

	const connection = await db.getConnection();
	let locked = false;
	const request = (path, options) => requestTypesense(path, {
		...options,
		signal: AbortSignal.any([signal, AbortSignal.timeout(15000)]),
	});

	try {
		const [[lock]] = await connection.query("SELECT GET_LOCK(?, 0) AS acquired", [INDEX_LOCK]);
		locked = Number(lock.acquired) === 1;
		if(!locked) {
			return;
		}

		const alias = await request(`/aliases/${COLLECTION}`, { allowMissing: true });
		const collections = await request("/collections");
		for(const { name } of collections) {
			if(name.startsWith(COLLECTION_PREFIX) && name !== alias?.collection_name) {
				await request(`/collections/${name}`, { method: "DELETE", allowMissing: true });
			}
		}

		const name = `${COLLECTION_PREFIX}${randomUUID().replaceAll("-", "")}`;
		await request("/collections", {
			method: "POST",
			body: JSON.stringify({
				name,
				fields: [
					{ name: "title", type: "string" },
					{ name: "slug", type: "string" },
					{ name: "summary", type: "string", optional: true },
					{ name: "project_type", type: "string", facet: true },
				],
			}),
		});

		let lastId = "";
		while(true) {
			signal.throwIfAborted();
			const [projects] = await connection.query(
				`SELECT p.id, p.title, p.slug, p.summary, p.project_type
				FROM projects p WHERE ${PUBLIC_PROJECT_CONDITION} AND p.id > ? ORDER BY p.id LIMIT ?`,
				[lastId, INDEX_BATCH_SIZE]
			);

			if(!projects.length) {
				break;
			}

			const results = await request(`/collections/${name}/documents/import`, {
				method: "POST",
				contentType: "text/plain",
				body: projects.map((project) => JSON.stringify(project)).join("\n"),
			});

			const lines = results.trim().split("\n");
			if(lines.length !== projects.length || lines.some((line) => JSON.parse(line).success !== true)) {
				throw new Error("Typesense could not import all projects");
			}

			if(projects.length < INDEX_BATCH_SIZE) {
				break;
			}
			
			lastId = projects.at(-1).id;
		}

		await request(`/aliases/${COLLECTION}`, {
			method: "PUT",
			body: JSON.stringify({ collection_name: name }),
		});
	} finally {
		try {
			if(locked) {
				await connection.query("SELECT RELEASE_LOCK(?)", [INDEX_LOCK]);
			}
		} finally {
			connection.release();
		}
	}
};

module.exports = { PUBLIC_PROJECT_CONDITION, searchProjectIds, syncProjectSearchIndex };