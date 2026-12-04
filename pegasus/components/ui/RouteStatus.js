export default function RouteStatus({ title, children }) {
	return (
		<main className="layout">
			<div className="view">
				<section className="content content--padding" role="status">
					<h2>{title}</h2>
					{children}
				</section>
			</div>
		</main>
	);
}