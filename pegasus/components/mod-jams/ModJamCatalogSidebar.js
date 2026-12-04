export default function ModJamCatalogSidebar({ filters, activeFilter, title, statusLabel, onFilterSelect }) {
	return (
		<aside className="issues-left-rail">
			<div className="sidebar--browse mod-jams-filters">
				<div className="browse-sidebar-header">
					<h2 className="browse-sidebar-title">
						<svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
							<path d="M4 21v-7m0-4V3m8 18v-9m0-4V3m8 18v-5m0-4V3M1 14h6m2-6h6m2 8h6" transform="rotate(90 12 12)"/>
						</svg>

						{title}
					</h2>
				</div>

				<fieldset className="browse-filter-section mod-jams-filters__status">
					<legend>{statusLabel}</legend>
					<ul className="category-list">
						{filters.map((item) => {
							const isActive = activeFilter === item.key;
							return (
								<li key={item.key} className="category-list__item">
									<label className="checkbox-control browse-filter-choice mod-jams-filters__choice">
										<input type="radio" name="mod-jam-status" value={item.key} checked={isActive} onChange={() => onFilterSelect(item.key)} />
										
										<span className={`checkbox-control__box ${isActive ? "checkbox-control__box--checked" : ""}`} aria-hidden="true">
											{isActive && <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="3" strokeLinecap="round" strokeLinejoin="round"><path d="M20 6 9 17l-5-5"/></svg>}
										</span>
										
										<span>{item.label}</span>

										<span className="mod-jams-filters__count">{item.count}</span>
									</label>
								</li>
							);
						})}
					</ul>
				</fieldset>
			</div>
		</aside>
	);
}