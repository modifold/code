import "server-only";
import { cache } from "react";
import fs from "node:fs/promises";
import path from "node:path";
import matter from "gray-matter";

const newsDir = path.join(process.cwd(), "data", "news");
let productionIndex;

async function readNewsEntries() {
	const files = await fs.readdir(newsDir);
	const entries = await Promise.all(files.filter((file) => file.endsWith(".md")).map(async (file) => {
		const source = await fs.readFile(path.join(newsDir, file), "utf-8");
		const { data, content } = matter(source);
		return { file, data, content };
	}));

	const bySlug = new Map();
	for(const entry of entries) {
		const slug = entry.data?.slug;
		if(typeof slug !== "string" || !slug.startsWith("/blog/")) continue;
		const candidates = bySlug.get(slug) || [];
		candidates.push(entry);
		bySlug.set(slug, candidates);
	}

	return bySlug;
}

const getNewsEntries = cache(() => {
	if(process.env.NODE_ENV !== "production") return readNewsEntries();

	productionIndex ||= readNewsEntries().catch((error) => {
		productionIndex = undefined;
		throw error;
	});

	return productionIndex;
});

function getLocalizedEntry(entries, locale) {
	return entries.find((entry) => entry.file.endsWith(`-${locale}.md`)) || entries.find((entry) => entry.file.endsWith("-en.md")) || null;
}

export const getNewsIndex = cache(async (locale) => {
	const bySlug = await getNewsEntries();
	const articles = Array.from(bySlug.values(), (entries) => getLocalizedEntry(entries, locale)?.data)
		.filter((data) => data && data.hiddenFromFeed !== true && data.hiddenFromFeed !== "true")
		.map(({ title, description, date, author, slug, image, featured }) => ({ title, description, date, author, slug, image, featured: featured || false }))
		.sort((a, b) => new Date(b.date) - new Date(a.date));
	const featuredArticle = articles.find((article) => article.featured) || articles[0] || null;
	const otherArticles = featuredArticle ? articles.filter((article) => article !== featuredArticle) : articles;

	return { articles, featuredArticle, otherArticles };
});

export const getNewsArticle = cache(async (slug, locale) => {
	const bySlug = await getNewsEntries();
	return getLocalizedEntry(bySlug.get(`/blog/${slug}`) || [], locale);
});