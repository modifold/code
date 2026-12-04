const { imageUpload } = require("../../middleware/imageUpload");
const { commitRequestImages, processImage, storeImageForRequest } = require("../../utils/images");
const { logger } = require("../../packages/shared/logger");
const { requireProjectPermission } = require("../../middleware/projectAccess");
const { db } = require("../../config/db");
const auth = require("../../middleware/auth");
const { sanitizePlainText } = require("../../utils/sanitize");
const { ORG_PROJECT_PERMISSIONS } = require("../../utils/organizations");
const { bumpProjectCacheVersion } = require("../../utils/projectCache");
const { getProjectBySlug } = require("../../utils/projectDetails");
const { deletePublicUrl, deletePublicUrlWithinPrefix } = require("../../utils/fileHosting");

const getYouTubeVideoId = (value) => {
	if(typeof value !== "string") {
		return null;
	}

	const trimmedValue = value.trim();
	if(!trimmedValue) {
		return null;
	}

	if(/^[a-zA-Z0-9_-]{11}$/.test(trimmedValue)) {
		return trimmedValue;
	}

	let parsedUrl;
	try {
		parsedUrl = new URL(trimmedValue);
	} catch {
		return null;
	}

	const hostname = parsedUrl.hostname.replace(/^www\./i, "").toLowerCase();
	if(hostname === "youtu.be") {
		const videoId = parsedUrl.pathname.split("/").filter(Boolean)[0] || "";
		return /^[a-zA-Z0-9_-]{11}$/.test(videoId) ? videoId : null;
	}

	if(hostname === "youtube.com" || hostname === "m.youtube.com" || hostname === "music.youtube.com") {
		if(parsedUrl.pathname === "/watch") {
			const videoId = parsedUrl.searchParams.get("v") || "";
			return /^[a-zA-Z0-9_-]{11}$/.test(videoId) ? videoId : null;
		}

		const pathParts = parsedUrl.pathname.split("/").filter(Boolean);
		if(["embed", "shorts", "live"].includes(pathParts[0])) {
			const videoId = pathParts[1] || "";
			return /^[a-zA-Z0-9_-]{11}$/.test(videoId) ? videoId : null;
		}
	}

	return null;
};

const normalizeYouTubeVideo = (value) => {
	const videoId = getYouTubeVideoId(value);
	if(!videoId) {
		return null;
	}

	return {
		videoId,
		url: `https://www.youtube.com/watch?v=${videoId}`,
	};
};

const uploadGalleryImage = imageUpload({ maxMiB: 20, fields: ["image"] });

const getNextGalleryOrdering = async (connection, projectId) => {
	await connection.query("SELECT id FROM projects WHERE id = ? FOR UPDATE", [projectId]);
	const [rows] = await connection.query(
		"SELECT COALESCE(MAX(ordering), -1) + 1 AS next_ordering FROM project_gallery WHERE project_id = ?",
		[projectId]
	);

	return Number(rows[0]?.next_ordering) || 0;
};

const normalizeGalleryOrdering = async (connection, projectId) => {
	const [galleryItems] = await connection.query(
		"SELECT id FROM project_gallery WHERE project_id = ? ORDER BY ordering ASC, id ASC",
		[projectId]
	);

	for(let index = 0; index < galleryItems.length; index += 1) {
		await connection.query(
			"UPDATE project_gallery SET ordering = ? WHERE id = ? AND project_id = ?",
			[index, galleryItems[index].id, projectId]
		);
	}
};

const registerProjectGalleryRoutes = (router) => {
	router.post('/:slug/gallery', auth, uploadGalleryImage, async (req, res) => {
		const { title, description, featured } = req.body;
		try {
			const project = await getProjectBySlug(req.params.slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const access = await requireProjectPermission(res, {
				project,
				userId: req.user.id,
				permission: ORG_PROJECT_PERMISSIONS.EDIT_GALLERY,
			});

			if(!access) {
				return;
			}

			if(!req.file) {
				return res.status(400).json({ message: 'No image uploaded' });
			}

			const image = await processImage(req.file.buffer, { keepWebp: true });
			const url = await storeImageForRequest(req, `projects/${project.id}`, image);
			const rawUrl = url;
			const connection = await db.getConnection();

			try {
				await connection.beginTransaction();

				if(featured === 'true') {
					await connection.query('UPDATE project_gallery SET featured = FALSE WHERE project_id = ?', [project.id]);
				}

				const nextOrdering = await getNextGalleryOrdering(connection, project.id);
				const [result] = await connection.query(
					'INSERT INTO project_gallery (project_id, media_type, url, raw_url, title, description, ordering, featured) VALUES (?, ?, ?, ?, ?, ?, ?, ?)',
					[
						project.id,
						'image',
						url,
						rawUrl,
						title ? sanitizePlainText(title) : null,
						description ? sanitizePlainText(description, { preserveNewlines: true }) : null,
						nextOrdering,
						featured === 'true',
					]
				);

				await connection.query("UPDATE projects SET updated_at = NOW() WHERE id = ?", [project.id]);
				await connection.commit();
				commitRequestImages(req);
				await bumpProjectCacheVersion(project.slug).catch((error) => {
					logger.warn(`Failed to bump project cache after adding gallery image: ${error.message}`);
				});

				res.status(201).json({ success: true, id: result.insertId, url, ordering: nextOrdering });
			} catch(error) {
				await connection.rollback();
				throw error;
			} finally {
				connection.release();
			}
		} catch (error) {
			logger.error('Error uploading gallery image:', error);
			res.status(error.statusCode || 500).json({ message: error.statusCode ? error.message : 'Error uploading gallery image' });
		}
	});

	router.post("/:slug/gallery/videos", auth, async (req, res) => {
		const { youtube_url, title, description } = req.body || {};

		try {
			const project = await getProjectBySlug(req.params.slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const access = await requireProjectPermission(res, {
				project,
				userId: req.user.id,
				permission: ORG_PROJECT_PERMISSIONS.EDIT_GALLERY,
			});

			if(!access) {
				return;
			}

			const video = normalizeYouTubeVideo(typeof youtube_url === "string" ? youtube_url.trim() : "");
			if(!video) {
				return res.status(400).json({ message: "Invalid YouTube URL" });
			}

			const connection = await db.getConnection();
			try {
				await connection.beginTransaction();
				const nextOrdering = await getNextGalleryOrdering(connection, project.id);
				const [result] = await connection.query(
					`INSERT INTO project_gallery
						(project_id, media_type, url, raw_url, youtube_url, youtube_video_id, title, description, ordering, featured)
					VALUES (?, 'video', NULL, NULL, ?, ?, ?, ?, ?, FALSE)`,
					[
						project.id,
						video.url,
						video.videoId,
						title ? sanitizePlainText(title) : null,
						description ? sanitizePlainText(description, { preserveNewlines: true }) : null,
						nextOrdering,
					]
				);
				await connection.query("UPDATE projects SET updated_at = NOW() WHERE id = ?", [project.id]);
				await connection.commit();

				await bumpProjectCacheVersion(project.slug).catch((error) => {
					logger.warn(`Failed to bump project cache after adding gallery video: ${error.message}`);
				});

				return res.status(201).json({
					success: true,
					item: {
						id: result.insertId,
						project_id: project.id,
						media_type: "video",
						youtube_url: video.url,
						youtube_video_id: video.videoId,
						title: title ? sanitizePlainText(title) : null,
						description: description ? sanitizePlainText(description, { preserveNewlines: true }) : null,
						ordering: nextOrdering,
						featured: 0,
					},
				});
			} catch(error) {
				await connection.rollback();
				throw error;
			} finally {
				connection.release();
			}
		} catch(error) {
			logger.error("Error adding gallery video:", error);
			return res.status(500).json({ message: "Error adding gallery video", error: error.message });
		}
	});

	router.put("/:slug/gallery/videos/:galleryId", auth, async (req, res) => {
		const { youtube_url, title, description } = req.body || {};

		try {
			const project = await getProjectBySlug(req.params.slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const access = await requireProjectPermission(res, {
				project,
				userId: req.user.id,
				permission: ORG_PROJECT_PERMISSIONS.EDIT_GALLERY,
			});

			if(!access) {
				return;
			}

			const video = normalizeYouTubeVideo(typeof youtube_url === "string" ? youtube_url.trim() : "");
			if(!video) {
				return res.status(400).json({ message: "Invalid YouTube URL" });
			}

			const [galleryItems] = await db.query(
				"SELECT id FROM project_gallery WHERE id = ? AND project_id = ? AND media_type = 'video' LIMIT 1",
				[req.params.galleryId, project.id]
			);
			if(!galleryItems.length) {
				return res.status(404).json({ message: "Gallery video not found" });
			}

			await db.query(
				`UPDATE project_gallery
				SET youtube_url = ?, youtube_video_id = ?, title = ?, description = ?
				WHERE id = ? AND project_id = ?`,
				[
					video.url,
					video.videoId,
					title ? sanitizePlainText(title) : null,
					description ? sanitizePlainText(description, { preserveNewlines: true }) : null,
					req.params.galleryId,
					project.id,
				]
			);
			await db.query("UPDATE projects SET updated_at = NOW() WHERE id = ?", [project.id]);
			await bumpProjectCacheVersion(project.slug).catch((error) => {
				logger.warn(`Failed to bump project cache after updating gallery video: ${error.message}`);
			});

			return res.json({ success: true, message: "Gallery video updated" });
		} catch(error) {
			logger.error("Error updating gallery video:", error);
			return res.status(500).json({ message: "Error updating gallery video", error: error.message });
		}
	});

	router.put("/:slug/gallery/order", auth, async (req, res) => {
		const orderedIds = Array.isArray(req.body?.ordered_ids) ? req.body.ordered_ids.map(Number) : [];
		const uniqueIds = [...new Set(orderedIds.filter(Number.isInteger))];

		if(orderedIds.length !== uniqueIds.length) {
			return res.status(400).json({ message: "Gallery order must contain unique numeric IDs" });
		}

		try {
			const project = await getProjectBySlug(req.params.slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const access = await requireProjectPermission(res, {
				project,
				userId: req.user.id,
				permission: ORG_PROJECT_PERMISSIONS.EDIT_GALLERY,
			});

			if(!access) {
				return;
			}

			const connection = await db.getConnection();
			try {
				await connection.beginTransaction();
				const [galleryItems] = await connection.query(
					"SELECT id FROM project_gallery WHERE project_id = ? ORDER BY ordering ASC, id ASC FOR UPDATE",
					[project.id]
				);
				const existingIds = galleryItems.map((item) => Number(item.id));

				if(existingIds.length !== uniqueIds.length || uniqueIds.some((id) => !existingIds.includes(id))) {
					await connection.rollback();
					return res.status(409).json({ message: "Gallery changed. Refresh it and try again." });
				}

				for(let index = 0; index < uniqueIds.length; index += 1) {
					await connection.query(
						"UPDATE project_gallery SET ordering = ? WHERE id = ? AND project_id = ?",
						[index, uniqueIds[index], project.id]
					);
				}

				await connection.query("UPDATE projects SET updated_at = NOW() WHERE id = ?", [project.id]);
				await connection.commit();
			} catch(error) {
				await connection.rollback();
				throw error;
			} finally {
				connection.release();
			}

			await bumpProjectCacheVersion(project.slug).catch((error) => {
				logger.warn(`Failed to bump project cache after reordering gallery: ${error.message}`);
			});

			return res.json({ success: true, ordered_ids: uniqueIds });
		} catch(error) {
			logger.error("Error reordering gallery:", error);
			return res.status(500).json({ message: "Error reordering gallery", error: error.message });
		}
	});

	router.put('/:slug/gallery/:galleryId', auth, uploadGalleryImage, async (req, res) => {
		const { title, description, featured } = req.body;
		try {
			const project = await getProjectBySlug(req.params.slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const access = await requireProjectPermission(res, {
				project,
				userId: req.user.id,
				permission: ORG_PROJECT_PERMISSIONS.EDIT_GALLERY,
			});

			if(!access) {
				return;
			}

			const [gallery] = await db.query("SELECT id, url, raw_url FROM project_gallery WHERE id = ? AND project_id = ? AND media_type = 'image'", [req.params.galleryId, project.id]);
			if(!gallery.length) {
				return res.status(404).json({ message: 'Gallery image not found' });
			}

			const updates = {};
			if(title !== undefined) {
				updates.title = title ? sanitizePlainText(title) : null;
			}

			if(description !== undefined) {
				updates.description = description ? sanitizePlainText(description, { preserveNewlines: true }) : null;
			}

			if(featured !== undefined) {
					if(featured === 'true') {
					await db.query('UPDATE project_gallery SET featured = FALSE WHERE project_id = ?', [project.id]);
				}

				updates.featured = featured === 'true';
			}

			if(req.file) {
				const image = await processImage(req.file.buffer, { keepWebp: true });
				updates.url = await storeImageForRequest(req, `projects/${project.id}`, image);
				updates.raw_url = updates.url;
			}

			if(Object.keys(updates).length === 0) {
				return res.status(400).json({ message: 'No data to update' });
			}

			await db.query('UPDATE project_gallery SET ? WHERE id = ?', [updates, req.params.galleryId]);
			commitRequestImages(req);

			if(updates.url) {
				const replacedUrls = [...new Set([gallery[0].url, gallery[0].raw_url].filter(Boolean))];
				for(const replacedUrl of replacedUrls) {
					await deletePublicUrlWithinPrefix(replacedUrl, `projects/${project.id}`).catch((error) => {
						logger.warn(`Failed to delete replaced gallery image: ${error.message}`);
					});
				}
			}

			await db.query("UPDATE projects SET updated_at = NOW() WHERE id = ?", [project.id]);
			await bumpProjectCacheVersion(project.slug).catch((error) => {
				logger.warn(`Failed to bump project cache after updating gallery image: ${error.message}`);
			});

			res.json({ success: true, message: 'Gallery image updated' });
		} catch (error) {
			logger.error('Error updating gallery image:', error);
			res.status(error.statusCode || 500).json({ message: error.statusCode ? error.message : 'Error updating gallery image' });
		}
	});

	router.delete("/:slug/gallery/:galleryId", auth, async (req, res) => {
		const { slug, galleryId } = req.params;

		try {
			const project = await getProjectBySlug(slug);
			if(!project) {
				return res.status(404).json({ message: "Project not found" });
			}

			const access = await requireProjectPermission(res, {
				project,
				userId: req.user.id,
				permission: ORG_PROJECT_PERMISSIONS.EDIT_GALLERY,
			});

			if(!access) {
				return;
			}

			const [gallery] = await db.query("SELECT id, media_type, url, raw_url FROM project_gallery WHERE id = ? AND project_id = ?", [galleryId, project.id]);
			if(!gallery.length) {
				return res.status(404).json({ message: "Gallery item not found" });
			}

			const fileUrls = gallery[0].media_type === "image" ? [...new Set([gallery[0].url, gallery[0].raw_url].filter(Boolean))] : [];
			for(const fileUrl of fileUrls) {
				try {
					await deletePublicUrl(fileUrl);
				} catch (fileError) {
					logger.warn(`Failed to delete gallery image ${fileUrl}: ${fileError.message}`);
				}
			}

			const connection = await db.getConnection();
			try {
				await connection.beginTransaction();
				await connection.query("DELETE FROM project_gallery WHERE id = ? AND project_id = ?", [galleryId, project.id]);
				await normalizeGalleryOrdering(connection, project.id);
				await connection.query("UPDATE projects SET updated_at = NOW() WHERE id = ?", [project.id]);
				await connection.commit();
			} catch(error) {
				await connection.rollback();
				throw error;
			} finally {
				connection.release();
			}

			await bumpProjectCacheVersion(project.slug).catch((error) => {
				logger.warn(`Failed to bump project cache after deleting gallery item: ${error.message}`);
			});

			res.json({ success: true, message: "Gallery item deleted successfully" });
		} catch (error) {
			logger.error("Error deleting gallery image:", error);
			res.status(500).json({ message: "Error deleting gallery image", error: error.message });
		}
	});
};

module.exports = { registerProjectGalleryRoutes };