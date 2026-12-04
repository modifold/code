const { logger } = require("../../packages/shared/logger");

const express = require("express");
const { db } = require("../../config/db");
const auth = require("../../middleware/auth");
const router = express.Router();

router.get("/:userId", auth, async (req, res) => {
    try {
        const [subscription] = await db.query("SELECT id FROM subs WHERE userid = ? AND author_id = ?", [req.params.userId, req.user.id]);

        res.json({ isSubscribed: !!subscription.length, subscriptionId: subscription[0]?.id || null });
    } catch (error) {
        logger.error(error);
        res.status(500).json({ message: "Error checking subscription", error });
    }
});

router.post("/", auth, async (req, res) => {
	const { userId } = req.body;
	const subscriberId = req.user.id;
	const now = Math.floor(Date.now() / 1000);

	let connection;
	try {
		connection = await db.getConnection();
		await connection.beginTransaction();
		const [[subscriber]] = await connection.query("SELECT id FROM users WHERE id = ? FOR UPDATE", [subscriberId]);
		if(!subscriber) {
			await connection.rollback();
			return res.status(401).json({ message: "User not found" });
		}
		const [[existing]] = await connection.query("SELECT id FROM subs WHERE userid = ? AND author_id = ? LIMIT 1", [userId, subscriberId]);
		if(existing) {
			await connection.rollback();
			return res.status(400).json({ message: "You are already subscribed" });
		}

		const [subscription] = await connection.query(
			"INSERT INTO subs (userid, author_id, type, date) VALUES (?, ?, 'user', ?)",
			[userId, subscriberId, now]
		);
		if(String(userId) !== String(subscriberId)) {
			await connection.query(
				`INSERT INTO notification_events
				(recipient_user_id, actor_user_id, event_type, object_type, object_id, created_at)
				VALUES (?, ?, 'follow', 'user', '', ?)
				ON DUPLICATE KEY UPDATE created_at = VALUES(created_at)`,
				[userId, subscriberId, now]
			);
		}

		await connection.commit();
		return res.json({ subscriptionId: subscription.insertId });
	} catch(error) {
		await connection?.rollback().catch(() => undefined);
		logger.error(error);
		return res.status(500).json({ message: "Error during subscription", error });
	} finally {
		connection?.release();
	}
});

router.delete("/:id", auth, async (req, res) => {
	const subscriberId = req.user.id;

	let connection;
	try {
		connection = await db.getConnection();
		await connection.beginTransaction();
		await connection.query("SELECT id FROM users WHERE id = ? FOR UPDATE", [subscriberId]);
		const [[subscription]] = await connection.query("SELECT userid FROM subs WHERE id = ? AND author_id = ?", [req.params.id, subscriberId]);
		if(!subscription) {
			await connection.rollback();
			return res.status(404).json({ message: "Subscription not found" });
		}

		await connection.query("DELETE FROM subs WHERE id = ? AND author_id = ?", [req.params.id, subscriberId]);
		const [[remaining]] = await connection.query("SELECT id FROM subs WHERE userid = ? AND author_id = ? LIMIT 1", [subscription.userid, subscriberId]);
		if(!remaining) {
			await connection.query(
				`DELETE FROM notification_events
				WHERE recipient_user_id = ?
				AND actor_user_id = ?
				AND event_type = 'follow'
				AND object_type = 'user'
				AND object_id = ''`,
				[subscription.userid, subscriberId]
			);
		}

		await connection.commit();
		return res.json({ message: "Subscription deleted" });
	} catch(error) {
		await connection?.rollback().catch(() => undefined);
		logger.error(error);
		return res.status(500).json({ message: "Error when unsubscribing", error });
	} finally {
		connection?.release();
	}
});

module.exports = router;