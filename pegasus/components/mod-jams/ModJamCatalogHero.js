export default function ModJamCatalogHero({ t, onCreate }) {
	return (
		<section className="mod-jams-catalog-hero">
			<div className="mod-jams-catalog-hero__copy">				
				<h1>{t("title")}</h1>
				
				<p>{t("description")}</p>
				
				<div className="mod-jams-catalog-hero__actions">
					<button className="button button--size-m button--type-secondary button--active-transform button--with-icon" type="button" onClick={onCreate}>
						<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
							<path d="M5 12h14"/>
							<path d="M12 5v14"/>
						</svg>
						
						{t("create")}
					</button>
				</div>
			</div>

			<img alt="" src="/images/modjam-minigames.webp" className="mod-jams-catalog-hero__golem" />

			<img alt="" src="/images/modjam-background.svg" className="mod-jams-background" />
		</section>
	);
}