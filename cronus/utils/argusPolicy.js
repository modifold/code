const hasObfuscationPolicyFinding = (report) => {
	if(typeof report === "string") {
		try {
			report = JSON.parse(report);
		} catch {
			return false;
		}
	}

	return Array.isArray(report?.findings) && report.findings.some((finding) => finding?.type === "obfuscation_policy");
};

const argusModerationStatus = (verdict, notificationFailure, report) => {
	if(verdict === "error" && !notificationFailure) {
		return "error";
	}

	return "needs_review";
};

const canApproveScannedVersion = (status, scannedAt, report) => {
	try {
		const parsed = typeof report === "string" ? JSON.parse(report) : report;
		if(parsed?.mock === true) {
			return false;
		}
	} catch {
		return false;
	}

	return Boolean(scannedAt) && (
		status === "needs_review" || (status === "blocked" && hasObfuscationPolicyFinding(report))
	);
};

module.exports = { hasObfuscationPolicyFinding, argusModerationStatus, canApproveScannedVersion };