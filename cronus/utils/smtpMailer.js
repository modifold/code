const nodemailer = require("nodemailer");

const smtpTimeoutMs = 15_000;
const maxPendingMessages = 24;
const pendingMessages = new Set();
let transport;
let closing = false;

const getTransport = () => {
	if(transport) {
		return transport;
	}
	const host = process.env.SMTP_HOST;
	const port = Number(process.env.SMTP_PORT) || 1127;
	const secure = String(process.env.SMTP_SECURE || "true").toLowerCase() !== "false";
	const user = process.env.SMTP_USER;
	const pass = process.env.SMTP_PASS;
	if(!host || !user || !pass) {
		throw Object.assign(new Error("SMTP is not configured"), { code: "smtp_not_configured" });
	}
	transport = nodemailer.createTransport({
		host,
		port,
		secure,
		requireTLS: !secure,
		auth: { user, pass },
		authMethod: "LOGIN",
		name: "modifold.com",
		pool: true,
		maxConnections: 2,
		maxRequeues: 0,
		connectionTimeout: smtpTimeoutMs,
		socketTimeout: smtpTimeoutMs,
		disableFileAccess: true,
		disableUrlAccess: true,
	});
	return transport;
};

const sendMail = async ({ to, subject, html, text }) => {
	if(closing || pendingMessages.size >= maxPendingMessages) {
		throw Object.assign(new Error("SMTP queue is unavailable"), { code: "smtp_busy" });
	}
	const address = process.env.SMTP_FROM || "no-reply@modifold.com";
	const delivery = getTransport().sendMail({
		from: { name: "Modifold", address },
		to: { address: to },
		subject,
		html,
		text,
		signal: AbortSignal.timeout(smtpTimeoutMs),
	});
	pendingMessages.add(delivery);
	try {
		return await delivery;
	} finally {
		pendingMessages.delete(delivery);
	}
};

const closeMailTransport = async () => {
	closing = true;
	transport?.close({ force: true });
	await Promise.allSettled(pendingMessages);
};

module.exports = { closeMailTransport, sendMail };