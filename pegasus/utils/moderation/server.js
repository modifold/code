import { getRequestSessionToken } from "@/utils/auth/requestSession";
import "server-only";
import { cache } from "react";
import { forbidden, redirect } from "next/navigation";
import { isModerationViewer, loadViewer } from "@/utils/auth/server";

export const requireModerationSession = cache(async () => {
	const authToken = await getRequestSessionToken();
	if(!authToken) forbidden();

	const { status, user } = await loadViewer(authToken);
	if(status !== 200) redirect("/");
	if(!isModerationViewer(user)) forbidden();

	return { authToken, user };
});