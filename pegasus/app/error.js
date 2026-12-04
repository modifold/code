"use client";

import { useTranslations } from "next-intl";
import RouteStatus from "@/components/ui/RouteStatus";

export default function AppError({ reset }) {
	const t = useTranslations("AppError");

	return (
		<RouteStatus title={t("title")}>
			<button type="button" className="button button--size-m button--type-primary" onClick={reset}>
				{t("retry")}
			</button>
		</RouteStatus>
	);
}