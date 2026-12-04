import "server-only";
import { cookies } from "next/headers";
import { SESSION_COOKIE } from "./sessionCookies";

export async function getRequestSessionToken(cookieStore) {
	const store = cookieStore || await cookies();
	return store.get(SESSION_COOKIE)?.value || "";
}