export function getPageMetadata({ path, title, description, robots, canonical = true }) {
	const url = `https://modifold.com${path}`;
	const images = [{ url: "https://modifold.com/images/banner.png?v=3", width: 1200, height: 630, alt: "Modifold" }];

	return {
		title,
		description,
		robots,
		alternates: canonical ? { canonical: url } : undefined,
		openGraph: { type: "website", siteName: "Modifold", title, description, url, images },
		twitter: { card: "summary_large_image", title, description, images, site: "@modifold" },
	};
}