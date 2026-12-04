const { db } = require("../config/db");

const getSessionVersion = async (id) => {
	const [[user]] = await db.query("SELECT sessions_revoked_at FROM users WHERE id = ? LIMIT 1", [id]);
	return user ? Number(user.sessions_revoked_at || 0) : null;
};

const isSessionCurrent = async (payload) => {
	const version = await getSessionVersion(payload.id);
	return version !== null && (payload.session_version ?? 0) === version;
};

const updatePassword = async (queryable, { id, hash, previous }) => {
	if(!previous) {
		const [result] = await queryable.query(
			`UPDATE users SET password_hash = ?, sessions_revoked_at = GREATEST(
				COALESCE(sessions_revoked_at, 0) + 1, CAST(UNIX_TIMESTAMP(CURRENT_TIMESTAMP(3)) * 1000 AS UNSIGNED)
			) WHERE id = ?`, [hash, id]
		);
		return result.affectedRows > 0;
	}

	const { hash: oldHash, sessionVersion } = previous;
	const nextVersion = Math.max(Date.now(), sessionVersion + 1);
	const [result] = await queryable.query(
		`UPDATE users SET password_hash = ?, sessions_revoked_at = ?
		WHERE id = ? AND BINARY password_hash = BINARY ? AND COALESCE(sessions_revoked_at, 0) = ?`,
		[hash, nextVersion, id, oldHash, sessionVersion]
	);
	return result.affectedRows ? nextVersion : null;
};

module.exports = { getSessionVersion, isSessionCurrent, updatePassword };
