import { forbidden, notFound, redirect } from "next/navigation";
import { getLocale, getTranslations } from "next-intl/server";
import RouteStatus from "@/components/ui/RouteStatus";
import ProjectAnalyticsSettingsPage from "@/components/project/settings/ProjectAnalyticsSettingsPage";
import { getServerApiBase, serverApiFetch } from "@/utils/api/server";
import { getProjectBasePath, isBuildContentProjectType } from "@/utils/projectRoutes";
import { getProjectForRequest } from "@/utils/projects/server";

const serverApiBase = getServerApiBase();

const ALLOWED_TIME_RANGES = new Set(["3d", "7d", "30d", "90d"]);
const ONLINE_RANGE_DAYS = { "3d": 3, "7d": 7, "30d": 30, "90d": 90 };

const getNormalizedTimeRange = (value) => {
    const timeRange = Array.isArray(value) ? value[0] : value;
    return ALLOWED_TIME_RANGES.has(timeRange) ? timeRange : "7d";
};

async function fetchOnlineAnalytics(path) {
    try {
        const response = await serverApiFetch(path, {
            next: { revalidate: 60 },
            timeout: 5_000,
        });
        return response.ok ? await response.json() : null;
    } catch {
        return null;
    }
}

export async function generateMetadata({ params }) {
    const { slug } = await params;
    const resolvedLocale = await getLocale();
    const tSettings = await getTranslations({ locale: resolvedLocale, namespace: "SettingsProjectPage" });
	const { project } = await getProjectForRequest(slug);
    return { title: tSettings("analytics.metadataTitle", { title: project.title }) };
}

export default async function Page({ params, searchParams }) {
    const { slug } = await params;
    const resolvedSearchParams = await searchParams;
    const requestedTimeRange = Array.isArray(resolvedSearchParams?.time_range) ? resolvedSearchParams.time_range[0] : resolvedSearchParams?.time_range;
    const timeRange = getNormalizedTimeRange(resolvedSearchParams?.time_range);
    const { project, authToken } = await getProjectForRequest(slug);

    if(!authToken) {
        redirect("/");
    }

    const projectPath = `${serverApiBase}/projects/${encodeURIComponent(slug)}`;
    const analyticsResponse = await serverApiFetch(`${projectPath}/analytics?time_range=${timeRange}`, {
        headers: { Authorization: `Bearer ${authToken}` },
        timeout: 8_000,
    }).catch(() => null);

    if(analyticsResponse?.status === 401 || analyticsResponse?.status === 403) forbidden();
    if(analyticsResponse?.status === 404) notFound();

    const analytics = analyticsResponse?.ok ? await analyticsResponse.json().catch(() => null) : null;
    if(!analytics) {
        const t = await getTranslations("AppError");
        return <RouteStatus title={t("title")} />;
    }

	const isBuildContentProject = isBuildContentProjectType(project.project_type);
    let onlineSeries = [];
    let onlineSummary = null;

	if(!isBuildContentProject) {
        const onlinePath = `${serverApiBase}/analytics/${encodeURIComponent(slug)}`;
        const [onlineNowPayload, onlineSeriesPayload] = await Promise.all([
            fetchOnlineAnalytics(`${onlinePath}/online-now`),
            fetchOnlineAnalytics(`${onlinePath}/chart/daily-joins?days=${ONLINE_RANGE_DAYS[timeRange]}`),
        ]);
        onlineSeries = Array.isArray(onlineSeriesPayload?.points) ? onlineSeriesPayload.points.map((point) => ({
            date: String(point.day || "").slice(0, 19),
            players: Number(point.players ?? point.joins) || 0,
            servers: Number(point.servers) || 0,
        })).filter((point) => Boolean(point.date)) : [];
        onlineSummary = {
            playersOnlineNow: Number(onlineNowPayload?.playersOnlineNow ?? onlineNowPayload?.onlineNow) || 0,
            activeServersNow: Number(onlineNowPayload?.activeServersNow) || 0,
        };
    }

	const basePath = getProjectBasePath(project.project_type);

    if(requestedTimeRange === "7d") {
        redirect(`${basePath}/${slug}/settings/analytics`);
    }

    return (
		<ProjectAnalyticsSettingsPage
			project={project}
			analytics={analytics}
			selectedTimeRange={timeRange}
			onlineSummary={onlineSummary}
			onlineSeries={onlineSeries}
		/>
	);
}