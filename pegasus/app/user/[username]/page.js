import { cache } from "react";
import { getRequestSessionToken } from "@/utils/auth/requestSession";
import { serverApiFetch } from "@/utils/api/server";
import { getLocale, getTranslations } from "next-intl/server";
import ProfilePage from "@/components/pages/ProfilePage";

const apiBase = process.env.API_BASE || process.env.NEXT_PUBLIC_API_BASE;

const getPublicProfile = cache(async (username) => {
    const response = await serverApiFetch(`${apiBase}/users/${encodeURIComponent(username)}`, { cache: "no-store" });
    return response.ok ? response.json() : null;
});

const getProfileBan = cache(async (userId) => {
    const response = await serverApiFetch(`${apiBase}/bans/${userId}`, { cache: "no-store" });
    return response.ok ? response.json() : { isBanned: false };
});

const getProfileDescription = (description, fallback) => {
    const value = typeof description === "string" ? description.trim() : "";

    return value.length > 160 ? `${value.substring(0, 157)}...` : (value || fallback);
};

export async function generateMetadata({ params }) {
    const { username } = await params;
    const resolvedLocale = await getLocale();
    const tProfile = await getTranslations({ locale: resolvedLocale, namespace: "ProfilePage" });

    const user = await getPublicProfile(username);
    if(!user) {
        return { title: tProfile("metadata.notFound") };
    }

    const banData = await getProfileBan(user.id);
    const title = banData.isBanned ? tProfile("metadata.frozen") : tProfile("metadata.title", { username: user.username });

    if(banData.isBanned) {
        return {
            title,
            robots: "noindex, nofollow",
        };
    }

    const description = getProfileDescription(user.description, tProfile("defaultDescription"));
    const avatar = user.avatar || "https://modifold.com/images/no-project-icon.svg";
    const profileUrl = `https://modifold.com/user/${encodeURIComponent(user.slug || username)}`;

    return {
        title,
        description,
        robots: "index, follow",
        alternates: {
            canonical: profileUrl,
            "x-default": profileUrl,
        },
        openGraph: {
            title,
            description,
            images: [
                {
                    url: avatar,
                    alt: tProfile("userAvatarAlt", { username: user.username }),
                },
            ],
            url: profileUrl,
            type: "website",
            locale: "en_US",
        },
        twitter: {
            card: "summary",
            title,
            description,
            images: [avatar],
        },
    };
}

export default async function Page({ params, searchParams }) {
    const { username } = await params;
    const resolvedSearchParams = await searchParams;
    const resolvedLocale = await getLocale();
    const tNotFound = await getTranslations({ locale: resolvedLocale, namespace: "NotFound" });
    const authToken = await getRequestSessionToken();
    const requestedPage = Number(resolvedSearchParams?.page);
    const currentProjectsPage = Number.isFinite(requestedPage) && requestedPage > 0 ? Math.trunc(requestedPage) : 1;
    const requestedSort = typeof resolvedSearchParams?.sort === "string" ? resolvedSearchParams.sort : "";
    const currentProjectsSort = ["downloads", "recent", "updated"].includes(requestedSort) ? requestedSort : "downloads";

    const user = authToken
        ? await serverApiFetch(`${apiBase}/users/${encodeURIComponent(username)}`, {
            headers: { Authorization: `Bearer ${authToken}` },
            cache: "no-store",
        }).then((r) => (r.ok ? r.json() : null))
        : await getPublicProfile(username);
    if(!user) {
        return (
            <div className="layout">
                <div className="view">
                    <div className="not-found-page__dummy">{tNotFound("message")}</div>
                </div>
            </div>
        );
    }

    const projectsFetchOptions = {
        headers: authToken
            ? { Accept: "application/json", Authorization: `Bearer ${authToken}` }
            : { Accept: "application/json" },
        cache: "no-store",
    };

    const profilePath = `${apiBase}/users/${encodeURIComponent(username)}`;
    const [banData, projectsRes, organizationsRes, achievementsRes, subRes] = await Promise.all([
        getProfileBan(user.id),
        serverApiFetch(`${profilePath}/projects?page=${currentProjectsPage}&limit=20&sort=${currentProjectsSort}`, projectsFetchOptions),
        serverApiFetch(`${profilePath}/organizations`, {
            headers: { Accept: "application/json" },
            cache: "no-store",
        }),
        serverApiFetch(`${profilePath}/achievements`, {
            headers: { Accept: "application/json" },
            cache: "no-store",
        }),
        authToken ? serverApiFetch(`${apiBase}/subscriptions/${user.id}`, {
            headers: { Authorization: `Bearer ${authToken}` },
            cache: "no-store",
        }) : null,
    ]);

    const projectsData = projectsRes.ok ? await projectsRes.json() : { projects: [], totalPages: 1, currentPage: currentProjectsPage };
    const organizationsData = organizationsRes.ok ? await organizationsRes.json() : { organizations: [] };
    const achievementsData = achievementsRes.ok ? await achievementsRes.json() : { achievements: [] };

    let isSubscribed = false;
    let subscriptionId = null;

    if(subRes?.ok) {
        const subData = await subRes.json();
        isSubscribed = subData.isSubscribed;
        subscriptionId = subData.subscriptionId;
    }

    return (
        <ProfilePage
            user={user}
            isBanned={banData.isBanned}
            isSubscribed={isSubscribed}
            subscriptionId={subscriptionId}
            authToken={Boolean(authToken)}
            projects={projectsData.projects || []}
            totalProjects={projectsData.totalProjects}
            totalDownloads={projectsData.totalDownloads}
            organizations={organizationsData.organizations || []}
            achievements={achievementsData.achievements || []}
            currentPage={projectsData.currentPage || currentProjectsPage}
            totalPages={projectsData.totalPages || 1}
            currentSort={projectsData.sort || currentProjectsSort}
        />
    );
}