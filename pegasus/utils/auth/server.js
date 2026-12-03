import { getRequestSessionToken } from "@/utils/auth/requestSession";
import "server-only";
import { cache } from "react";
import { getServerApiBase, serverApiFetch } from "@/utils/api/server";

const VIEWER_FIELDS = [
	"id", "slug", "username", "avatar", "cover", "description", "created_at", "isRole", "isVerified",
	"activeProfileBadge", "social_links", "hytale_linked_at", "hytale_profile_username", "hytale_profile_uuid",
];

export const loadViewer = cache(async (token) => {
	if(!token) return { status: 401, user: null };

	try {
		const response = await serverApiFetch(`${getServerApiBase()}/auth/user`, {
			headers: { Authorization: `Bearer ${token}` },
			cache: "no-store",
			timeout: 8_000,
		});
		if(!response.ok) return { status: response.status, user: null };

		const data = await response.json();
		if(!data.success || !data.user?.id) return { status: 502, user: null };
		const user = Object.fromEntries(VIEWER_FIELDS.filter((field) => Object.hasOwn(data.user, field)).map((field) => [field, data.user[field]]));
		return { status: 200, user };
	} catch {
		return { status: 502, user: null };
	}
});

export const getViewerForRequest = cache(async () => loadViewer(await getRequestSessionToken()));

export function isModerationViewer(user) {
	return user?.isRole === "admin" || user?.isRole === "moderator";
}