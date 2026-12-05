import createNextIntlPlugin from "next-intl/plugin";
import { normalizeApiBase } from "./utils/api/base.js";
import { OPTIMIZED_IMAGE_HOSTS } from "./utils/projects/optimizedImages.js";

const withNextIntl = createNextIntlPlugin();
const isStaging = process.env.STAGING === "true";
const publicApiBase = normalizeApiBase(isStaging ? "https://staging-api.modifold.com" : (process.env.NEXT_PUBLIC_API_BASE || process.env.PUBLIC_API_BASE || "https://api.modifold.com"));

const nextConfig = {
    allowedDevOrigins: ['staging.modifold.com'],
    output: 'standalone',
    devIndicators: false,
	experimental: {
		authInterrupts: true,
	},
	async headers() {
		const internalRoutes = [
			"/:area(auth|dashboard|moderation|settings|notifications|403)/:path*",
			"/:type(mod|modpack|prefab|world|jams|organization)/:slug/settings/:path*",
		];
		return (isStaging ? ["/:path*"] : internalRoutes).map((source) => ({
			source,
			headers: [{ key: "X-Robots-Tag", value: "noindex, nofollow" }],
		}));
	},
    async redirects() {
        return [
            {
                source: '/news',
                destination: '/blog',
                permanent: true,
            },
            {
                source: '/news/:path*',
                destination: '/blog/:path*',
                permanent: true,
            },
        ];
    },
    images: {
        remotePatterns: OPTIMIZED_IMAGE_HOSTS.map((hostname) => ({ protocol: "https", hostname, port: "" })),
        minimumCacheTTL: 14_400,
    },
    env: {
        NEXT_PUBLIC_API_BASE: publicApiBase,
		NEXT_PUBLIC_STAGING: String(isStaging || new URL(publicApiBase).hostname === "staging-api.modifold.com"),
    }
};

export default withNextIntl(nextConfig);