const { logger } = require("../../packages/shared/logger");

const crypto = require("crypto");
const express = require("express");

const { db } = require("../../config/db");
const auth = require("../../middleware/auth");
const { boundImageInput } = require("../../middleware/imageUpload");
const { IMAGE_FORMATS, processImage } = require("../../utils/images");
const { getPublicUrl, uploadBuffer } = require("../../utils/fileHosting");
const { ORG_PROJECT_PERMISSIONS, PROJECT_COLLABORATOR_PERMISSION_KEYS, hasProjectPermission, resolveProjectAccess } = require("../../utils/organizations");
const { canAccessRestrictedProject } = require("../../utils/projectVisibility");

const router = express.Router();

const MAX_IMAGE_BYTES = 10 * 1024 * 1024;
const rawImageBody = boundImageInput(express.raw({
	type: ["application/octet-stream", "image/gif", "image/jpeg", "image/png", "image/webp"],
	limit: MAX_IMAGE_BYTES,
}));

const getProject = async (identifier) => {
	const [projects] = await db.query(
		"SELECT id, slug, user_id, status, visibility, issues_enabled FROM projects WHERE BINARY id = BINARY ? OR slug = ? LIMIT 1",
		[identifier, identifier]
	);

	return projects[0] || null;
};

const authorizeImage = async (req, res, next) => {
	try {
		const context = String(req.query?.context || "").trim().toLowerCase();
		const projectIdentifier = String(req.query?.project_id || "").trim();
		const requestedExtension = String(req.query?.ext || "").trim().replace(/^\./, "").toLowerCase();
		const expectedFormat = requestedExtension === "jpg" ? "jpeg" : requestedExtension;

		if(!["project", "issue"].includes(context)) {
			return res.status(400).json({ message: "Context must be project or issue" });
		}

		if(!projectIdentifier) {
			return res.status(400).json({ message: "project_id is required" });
		}

		if(!Object.hasOwn(IMAGE_FORMATS, expectedFormat)) {
			return res.status(400).json({ message: "Unsupported image extension" });
		}

		const project = await getProject(projectIdentifier);
		if(!project) {
			return res.status(404).json({ message: "Project not found" });
		}

		const access = await resolveProjectAccess(db, project, req.user.id);
		if(context === "issue") {
			const [users] = await db.query("SELECT isRole FROM users WHERE id = ? LIMIT 1", [req.user.id]);
			if(project.issues_enabled === 0 || !canAccessRestrictedProject({ project, userId: req.user.id, userRole: users[0]?.isRole, access })) {
				return res.status(404).json({ message: "Project issues not found" });
			}
		} else if(!hasProjectPermission(access, ORG_PROJECT_PERMISSIONS.EDIT_BODY) && !hasProjectPermission(access, PROJECT_COLLABORATOR_PERMISSION_KEYS.EDIT_VERSION)) {
			return res.status(403).json({ message: "You do not have permission to upload project images" });
		}

		req.imageTarget = { context, project, expectedFormat };
		return next();
	} catch(error) {
		return next(error);
	}
};

router.post("/", auth, authorizeImage, rawImageBody, async (req, res) => {
	const { context, project, expectedFormat } = req.imageTarget;
	if(!Buffer.isBuffer(req.body) || req.body.length === 0) {
		return res.status(400).json({ message: "Image body is required" });
	}

	try {
		const { buffer: optimizedImage, extension, mimeType } = await processImage(req.body, { keepFormat: true, expectedFormat });
		const hash = crypto.createHash("sha1").update(optimizedImage).digest("hex");
		const fileName = `${hash}.${extension}`;
		const objectKey = context === "issue"
			? `projects/${project.id}/issues/${req.user.id}/${fileName}`
			: `projects/${project.id}/cached_images/${fileName}`;
		await uploadBuffer({
			key: objectKey,
			body: optimizedImage,
			contentType: mimeType,
		});
		const url = getPublicUrl(objectKey);

		return res.status(200).json({
			id: hash,
			url,
			raw_url: url,
			size: optimizedImage.length,
			mime_type: mimeType,
			context,
			project_id: project.id,
		});
	} catch(error) {
		if(error.statusCode) {
			return res.status(error.statusCode).json({ message: error.message });
		}

		logger.error("Error uploading project description image:", error);
		return res.status(500).json({ message: "Error uploading image" });
	}
});

router.use((error, req, res, next) => {
	if(error?.type === "entity.too.large") {
		return res.status(413).json({ message: "Image must be 10 MB or smaller" });
	}

	return next(error);
});

module.exports = router;