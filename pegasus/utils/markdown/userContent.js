import rehypeRaw from "rehype-raw";
import rehypeSanitize, { defaultSchema } from "rehype-sanitize";

const alignment = ["left", "right", "center", "justify"];
const textAlign = ["style", /^text-align\s*:\s*(left|right|center|justify)\s*;?$/i];
const schema = {
	...defaultSchema,
	tagNames: [...new Set([...defaultSchema.tagNames, "details", "summary", "u", "s", "kbd"])],
	attributes: {
		...defaultSchema.attributes,
		"*": [...defaultSchema.attributes["*"], ["align", ...alignment], textAlign],
		img: [...defaultSchema.attributes.img, "width", "height"],
		details: [...(defaultSchema.attributes.details || []), "open"],
	},
	protocols: { ...defaultSchema.protocols, href: ["https", "http", "mailto"], src: ["https", "http"] },
};

export const userMarkdownPlugins = [rehypeRaw, [rehypeSanitize, schema]];