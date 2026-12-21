require("dotenv").config();

const express = require("express");
const cors = require("cors");

const { logger } = require("./packages/shared/logger");
const { db } = require("./config/db");
const { clickhouse } = require("./config/clickhouse");
const { cacheClient } = require("./config/cache");
const auth = require("./middleware/auth");
const { applyAccessIdentity, identifyAccessToken } = auth;
const { createRateLimiter } = require("./middleware/rateLimit");
const { errorHandler, requestObservability } = require("./middleware/requestObservability");
const { closeMailTransport } = require("./utils/smtpMailer");
const { startServiceMetrics } = require("./utils/serviceMetrics");
const { abortArchiveReads } = require("./utils/archiveCache");
const { closeStorageClients, validateStorageConfiguration } = require("./utils/fileHosting");
const authRoutes = require("./routes/v1/auth");
const usersRoutes = require("./routes/v1/users");
const subscriptionRoutes = require("./routes/v1/subscriptions");
const bansRoutes = require("./routes/v1/bans");
const notificationsRouter = require("./routes/v1/notifications");
const projectRoutes = require("./routes/v1/projects");
const versionRoutesV2 = require("./routes/v2/versions");
const discoverRoutesV2 = require("./routes/v2/discover");
const imageRoutesV2 = require("./routes/v2/images");
const prefabRoutesV2 = require("./routes/v2/prefabs");
const iconEditorRoutesV2 = require("./routes/v2/iconEditor");
const moderationTags = require("./routes/v1/moderation");
const usersModerationRouter = require("./routes/v1/users_moderation");
const ApiTokensRouter = require("./routes/v1/api-tokens");
const verificationRoutes = require("./routes/v1/verification");
const reportsRoutes = require("./routes/v1/reports");
const organizationsRoutes = require("./routes/v1/organizations");
const mediaRoutes = require("./routes/v1/media");
const tagsRoutes = require("./routes/v1/tags");
const analyticsRoutes = require("./routes/v1/analytics");
const internalDownloadsRoutes = require("./routes/internal/downloads");
const SERVER_PORT = Number(process.env.SERVER_PORT) || 4000;
const recommendedRoutes = require("./routes/v1/recommended");
const modJamsRoutes = require("./routes/v1/mod-jams");
const importsRoutesV2 = require("./routes/v2/imports");
const launcherRoutesV2 = require("./routes/v2/launcher");

const isIconEditorFileRequest = (req) => (
	req.method === "GET" &&
	/^\/v2\/icon-editor\/[^/?]+\/file(?:[/?]|$)/.test(req.originalUrl || req.url || "")
);

const startServer = async () => {
	validateStorageConfiguration();
	await discoverRoutesV2.initializeDiscover();
	const app = express();

	app.disable("x-powered-by");
	app.set("query parser", "extended");
	// Nginx is the only proxy connected to Cronus and forwards the client IP
	app.set("trust proxy", process.env.CLOUDFLARE_INTEGRATION === "true" ? 1 : false);
	app.use(requestObservability);

	const credentialOrigins = new Set([
		"https://modifold.com", "https://www.modifold.com", "http://localhost:3000", "http://127.0.0.1:3000",
		...(process.env.FRONTEND_BASE || "").split(",").map((value) => value.trim().replace(/\/$/, "")).filter(Boolean),
	]);
	app.use(cors((req, callback) => {
		const origin = req.get("origin");
		const credentialed = credentialOrigins.has(origin);
		callback(null, {
			origin: credentialed ? origin : "*",
			methods: ["GET", "POST", "OPTIONS", "PATCH", "DELETE", "PUT"],
			allowedHeaders: [
				"DNT",
				"User-Agent",
				"X-Requested-With",
				"If-Modified-Since",
				"Cache-Control",
				"Content-Type",
				"Range",
				"Authorization",
				"X-Request-ID",
			],
			exposedHeaders: ["Content-Length", "Content-Range", "Retry-After", "X-Request-ID"],
			credentials: credentialed,
		});
	}));

	app.use(identifyAccessToken);

	const rateLimitEnabled = String(process.env.RATE_LIMIT_ENABLED || "true").toLowerCase() !== "false";
	const globalRateLimiter = createRateLimiter({
		namespace: "global",
		requestsPerMinute: Number(process.env.RATE_LIMIT_REQUESTS_PER_MINUTE) || 300,
		burstSize: Number(process.env.RATE_LIMIT_BURST_SIZE) || 120,
		expirySeconds: 300,
	});
	const projectsRateLimiter = createRateLimiter({
		namespace: "projects",
		requestsPerMinute: Number(process.env.RATE_LIMIT_PROJECTS_REQUESTS_PER_MINUTE) || 120,
		burstSize: Number(process.env.RATE_LIMIT_PROJECTS_BURST_SIZE) || 40,
		expirySeconds: 300,
	});
	const importsRateLimiter = createRateLimiter({
		namespace: "imports",
		requestsPerMinute: Number(process.env.RATE_LIMIT_IMPORTS_REQUESTS_PER_MINUTE) || 12,
		burstSize: Number(process.env.RATE_LIMIT_IMPORTS_BURST_SIZE) || 6,
		expirySeconds: 300,
	});
	const launcherRateLimiter = createRateLimiter({
		namespace: "launcher",
		requestsPerMinute: Number(process.env.RATE_LIMIT_LAUNCHER_REQUESTS_PER_MINUTE) || 60,
		burstSize: Number(process.env.RATE_LIMIT_LAUNCHER_BURST_SIZE) || 20,
		expirySeconds: 300,
		byIp: true,
	});
	if(rateLimitEnabled) {
		app.use((req, res, next) => {
			if(isIconEditorFileRequest(req)) {
				return next();
			}

			return globalRateLimiter(req, res, next);
		});
	}

	const authenticationRateLimiter = createRateLimiter({ namespace: "auth-sensitive", requestsPerMinute: 20, burstSize: 10, byIp: true, failClosed: true });
	const sensitiveAuthRequest = /^\/(?:v1\/)?auth\/(?:email-login|email-register\/(?:start|confirm)|(?:github|discord|telegram)-login|2fa\/(?:verify-login|confirm|disable)|password\/recovery(?:\/|$))/;
	const browserOAuthStart = /^\/(?:v1\/)?auth\/(?:github|discord|telegram|hytale)-start$/;
	if(rateLimitEnabled) {
		app.use((req, res, next) => {
			const sensitive = (req.method === "POST" && sensitiveAuthRequest.test(req.path)) || (req.method === "GET" && browserOAuthStart.test(req.path));
			return sensitive ? authenticationRateLimiter(req, res, next) : next();
		});
	}

	app.use(applyAccessIdentity);

	const bodyLimit = process.env.EXPRESS_BODY_LIMIT || "2mb";
	app.use(express.json({ limit: bodyLimit }));
	app.use(express.urlencoded({ limit: bodyLimit, extended: true }));
	app.use((req, res, next) => {
		req.body ??= {};
		next();
	});

	app.get("/health", (req, res) => {
		res.status(200).json({ status: "OK", uptime: process.uptime() });
	});

	app.get("/ready", async (req, res) => {
		try {
			await Promise.all([
				db.query({ sql: "SELECT file_sha256 FROM project_versions LIMIT 0", timeout: 1500 }),
				db.query({ sql: "SELECT sessions_revoked_at FROM users LIMIT 0", timeout: 1500 }),
			]);
			res.json({ status: "ready" });
		} catch(error) {
			logger.warn({ event: "readiness_failed", error }, "MySQL readiness check failed");
			res.status(503).json({ code: "dependency_unavailable" });
		}
	});

	app.use("/internal/downloads", internalDownloadsRoutes);

	const mountV1Route = (routePath, ...handlers) => {
		app.use(routePath, ...handlers);
		app.use(`/v1${routePath}`, ...handlers);
	};

	const projectsLimiterMiddleware = rateLimitEnabled ? projectsRateLimiter : (req, res, next) => next();
	mountV1Route("/moderation", moderationTags);
	mountV1Route("/projects", projectsLimiterMiddleware, projectRoutes);
	app.use("/v2/version", projectsLimiterMiddleware, versionRoutesV2);
	app.use("/v2/discover", projectsLimiterMiddleware, discoverRoutesV2);
	app.use("/v2/image", projectsLimiterMiddleware, imageRoutesV2);
	app.use("/v2/prefabs", (req, res, next) => {
		if(req.path.startsWith("/assets/")) {
			return next();
		}

		return projectsLimiterMiddleware(req, res, next);
	}, prefabRoutesV2);
	app.use("/v2/icon-editor", (req, res, next) => {
		if(isIconEditorFileRequest(req)) {
			return next();
		}

		return projectsLimiterMiddleware(req, res, next);
	}, iconEditorRoutesV2);
	app.use("/v2/launcher", rateLimitEnabled ? launcherRateLimiter : (req, res, next) => next(), launcherRoutesV2);
	mountV1Route("/auth", authRoutes);
	mountV1Route("/users", usersRoutes);
	mountV1Route("/subscriptions", subscriptionRoutes);
	mountV1Route("/bans", bansRoutes);
	mountV1Route("/notifications", notificationsRouter);
	mountV1Route("/moderation/users", usersModerationRouter);
	mountV1Route("/api-tokens", ApiTokensRouter);
	mountV1Route("/verification", verificationRoutes);
	mountV1Route("/reports", reportsRoutes);
	mountV1Route("/organizations", organizationsRoutes);
	mountV1Route("/media", mediaRoutes);
	mountV1Route("/tags", tagsRoutes);
	mountV1Route("/analytics", analyticsRoutes);
	mountV1Route("/recommended", recommendedRoutes);
	mountV1Route("/mod-jams", modJamsRoutes);
	app.use("/v2/imports", rateLimitEnabled ? importsRateLimiter : (req, res, next) => next(), importsRoutesV2);
	app.use(errorHandler);

	const stopMetrics = startServiceMetrics();
	const server = app.listen(SERVER_PORT, () => {
		logger.info({ event: "server_started", port: SERVER_PORT }, "Server started");
	});

	server.setTimeout(600000);
	server.keepAliveTimeout = 65000;
	server.headersTimeout = 66000;
	if(typeof server.maxRequestsPerSocket === "number") {
		server.maxRequestsPerSocket = Number(process.env.HTTP_MAX_REQUESTS_PER_SOCKET) || 250;
	}

	let shuttingDown = false;
	const shutdown = async (signal) => {
		if(shuttingDown) {
			return;
		}
		shuttingDown = true;
		logger.info({ event: "server_shutdown", signal }, "Closing resources");
		abortArchiveReads();
		stopMetrics();

		const deadline = setTimeout(() => {
			logger.warn({ event: "server_shutdown_timeout" }, "Graceful shutdown timed out");
			server.closeAllConnections?.();
			process.exit(1);
		}, 8000);
		deadline.unref();

		await new Promise((resolve) => server.close(resolve));
		await closeMailTransport();
		const resources = [
			["mysql", () => db.end()],
			["redis", () => cacheClient.quit()],
			["r2", closeStorageClients],
		];
		if(clickhouse) {
			resources.push(["clickhouse", () => clickhouse.close()]);
		}

		const results = await Promise.allSettled(resources.map(([, close]) => Promise.resolve().then(close)));
		results.forEach((result, index) => {
			if(result.status === "rejected") {
				process.exitCode = 1;
				logger.warn({ event: "dependency_close_failed", dependency: resources[index][0], error: result.reason }, "Failed to close dependency");
			}
		});
		clearTimeout(deadline);
	};

	process.once("SIGTERM", () => {
		shutdown("SIGTERM");
	});
	process.once("SIGINT", () => {
		shutdown("SIGINT");
	});
};

startServer().catch((error) => {
	logger.error({ event: "server_start_failed", error }, "Server failed to start");
	process.exit(1);
});