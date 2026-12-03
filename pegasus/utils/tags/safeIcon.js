import sanitizeHtml from "sanitize-html";

const options = {
	allowedTags: ["svg", "g", "path", "circle", "ellipse", "rect", "line", "polygon", "polyline", "title", "desc"],
	allowedAttributes: {
		"*": ["class", "fill", "fill-rule", "opacity", "stroke", "stroke-width", "stroke-linecap", "stroke-linejoin", "clip-rule", "transform"],
		svg: ["xmlns", "viewBox", "width", "height", "preserveAspectRatio"],
		path: ["d"],
		circle: ["cx", "cy", "r"],
		ellipse: ["cx", "cy", "rx", "ry"],
		rect: ["x", "y", "width", "height", "rx", "ry"],
		line: ["x1", "x2", "y1", "y2"],
		polygon: ["points"],
		polyline: ["points"],
	},
	parser: { lowerCaseAttributeNames: false },
	transformTags: {
		"*": (tagName, attributes) => {
			const attribs = { ...attributes };
			for(const name of ["fill", "stroke"]) {
				if(/url\s*\(/i.test(attribs[name] || "")) delete attribs[name];
			}
			return { tagName, attribs };
		},
	},
};

export function sanitizeTagIcon(icon) {
	if(typeof icon !== "string" || !/^\s*<svg[\s>]/i.test(icon)) {
		return "";
	}
	return sanitizeHtml(icon, options);
}