const { db } = require("../config/db");
const { hasProjectPermission, resolveProjectAccess } = require("../utils/organizations");

const getUserRole = async (userId) => {
	if(!userId) {
		return null;
	}

	const [users] = await db.query("SELECT isRole FROM users WHERE id = ? LIMIT 1", [userId]);
	return users[0]?.isRole || null;
};

const getProjectAccess = async ({ project, userId }) => {
	if(!project || !userId) {
		return null;
	}

	return resolveProjectAccess(db, project.id, userId);
};

const requireProjectPermission = async (res, { project, userId, permission }) => {
	const access = await getProjectAccess({ project, userId });
	const allowed = hasProjectPermission(access, permission);

	if(!allowed) {
		res.status(403).json({ message: "Unauthorized or project not found" });
		return null;
	}

	return access;
};

module.exports = { getUserRole, getProjectAccess, requireProjectPermission };