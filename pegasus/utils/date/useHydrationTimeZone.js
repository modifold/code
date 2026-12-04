"use client";

import { useSyncExternalStore } from "react";

const subscribe = () => () => {};
const getClientTimeZone = () => undefined;
const getServerTimeZone = () => "UTC";

// use UTC initially, then switch to the viewer's local time after hydration
export function useHydrationTimeZone() {
	return useSyncExternalStore(subscribe, getClientTimeZone, getServerTimeZone);
}