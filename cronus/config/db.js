const mysql = require("mysql2/promise");
const { recordServiceMetric } = require("../utils/serviceMetrics");

const db = mysql.createPool({
	host: process.env.DB_HOST,
	port: Number(process.env.DB_PORT) || 3306,
	user: process.env.DB_USER,
	password: process.env.DB_PASSWORD,
	database: process.env.DB_NAME,
	connectionLimit: Number(process.env.DB_CONNECTION_LIMIT) || 50,
	maxIdle: Number(process.env.DB_MAX_IDLE) || 20,
	idleTimeout: 60_000,
	enableKeepAlive: true,
	keepAliveInitialDelay: 0,
	waitForConnections: true,
	queueLimit: Number(process.env.DB_QUEUE_LIMIT) || 2000
});

const connect = db.getConnection.bind(db);
db.getConnection = async () => {
	const startedAt = performance.now();
	try {
		const connection = await connect();
		recordServiceMetric("mysql:acquire", performance.now() - startedAt);
		return connection;
	} catch(error) {
		recordServiceMetric("mysql:acquire", performance.now() - startedAt, { failed: true });
		throw error;
	}
};
db.on("enqueue", () => recordServiceMetric("mysql:pool_queue", 0));

module.exports = { db };