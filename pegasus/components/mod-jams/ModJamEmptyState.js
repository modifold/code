export default function ModJamEmptyState({ hasJams, t }) {
	return (
		<div className="mod-jams-empty">
			<h2>{hasJams ? t("emptyFilteredTitle") : t("emptyTitle")}</h2>
			
			<p>{hasJams ? t("emptyFilteredDescription") : t("emptyDescription")}</p>
		</div>
	);
}