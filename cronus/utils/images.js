const crypto = require("node:crypto");
const sharp = require("sharp");
const { deleteObject, getPublicUrl, uploadBuffer } = require("./fileHosting");
const { logger } = require("../packages/shared/logger");

const IMAGE_FORMATS = {
	gif: { extension: "gif", mimeType: "image/gif" },
	jpeg: { extension: "jpg", mimeType: "image/jpeg" },
	png: { extension: "png", mimeType: "image/png" },
	webp: { extension: "webp", mimeType: "image/webp" },
};

const MAX_DECODED_PIXELS = 40_000_000;
const MAX_FRAMES = 120;
const MAX_OUTPUT_BYTES = 20 * 1024 * 1024;
const MAX_DECODERS = 2;
const MAX_QUEUE = 8;
const waiting = [];
let decoders = 0;

const imageError = (message, statusCode = 415) => Object.assign(new Error(message), { statusCode });

const acquireDecoder = async () => {
	if(decoders < MAX_DECODERS) {
		decoders += 1;
		return;
	}

	if(waiting.length >= MAX_QUEUE) {
		throw imageError("Image processing is busy", 429);
	}
	await new Promise((resolve) => waiting.push(resolve));
};

const processImage = async (buffer, {
	keepWebp = false, keepFormat = false, expectedFormat, color = false, resize, flattenAnimation = false,
} = {}) => {
	if(!Buffer.isBuffer(buffer) || !buffer.length) {
		throw imageError("Image body is required");
	}

	await acquireDecoder();
	try {
		const input = sharp(buffer, { animated: true, limitInputPixels: MAX_DECODED_PIXELS, failOn: "warning" });
		const { format, width, height, pageHeight, pages = 1 } = await input.metadata();
		if(!Object.hasOwn(IMAGE_FORMATS, format) || (expectedFormat && format !== expectedFormat)) {
			throw imageError("Image content does not match an allowed format");
		}
		if(!width || !height || pages > MAX_FRAMES || width * (pageHeight || height) * pages > MAX_DECODED_PIXELS) {
			throw imageError("Image dimensions or frame count exceed the limit");
		}

		const outputFormat = keepFormat || (!flattenAnimation && format === "gif") || (keepWebp && format === "webp") ? format : "webp";
		const animated = pages > 1 && !flattenAnimation && ["gif", "webp"].includes(outputFormat);
		const transformation = sharp(buffer, { animated, limitInputPixels: MAX_DECODED_PIXELS, failOn: "warning" }).rotate();
		if(resize) {
			transformation.resize(resize);
		}
		const encoding = {
			jpeg: { quality: 85, mozjpeg: true },
			png: { compressionLevel: 9 },
			webp: { quality: keepFormat ? 85 : 82, effort: 4 },
			gif: { effort: 4 },
		};
		const output = await transformation.toFormat(outputFormat, encoding[outputFormat]).toBuffer();
		if(output.length > MAX_OUTPUT_BYTES) {
			throw imageError("Processed image exceeds the size limit", 413);
		}

		let dominantColor = null;
		if(color) {
			const { data, info } = await sharp(output, { limitInputPixels: MAX_DECODED_PIXELS })
				.resize(1, 1, { fit: "cover" }).removeAlpha().raw().toBuffer({ resolveWithObject: true });
			if(info.channels >= 3) {
				dominantColor = (data[0] << 16) | (data[1] << 8) | data[2];
			}
		}

		return { buffer: output, color: dominantColor, ...IMAGE_FORMATS[outputFormat] };
	} catch(error) {
		throw error.statusCode ? error : imageError("Invalid or unsupported image file");
	} finally {
		const next = waiting.shift();
		if(next) {
			next();
		} else {
			decoders -= 1;
		}
	}
};

const storeImageForRequest = async (req, prefix, image) => {
	const key = `${prefix}/${crypto.randomUUID()}.${image.extension}`;
	if(!req.uncommittedImageKeys) {
		req.uncommittedImageKeys = [];
		req.res.once("finish", () => {
			void Promise.allSettled(req.uncommittedImageKeys.map(async (objectKey) => {
				try {
					await deleteObject(objectKey, "public", { signal: AbortSignal.timeout(10000) });
				} catch(error) {
					logger.warn({ event: "image_cleanup_failed", objectKey, error }, "Failed to clean up uncommitted image");
				}
			}));
		});
	}
	req.uncommittedImageKeys.push(key);
	await uploadBuffer({ key, body: image.buffer, contentType: image.mimeType, signal: AbortSignal.timeout(15000) });
	return getPublicUrl(key);
};

const commitRequestImages = (req) => {
	if(req.uncommittedImageKeys) {
		req.uncommittedImageKeys.length = 0;
	}
};

const readImageStream = async (body, maximumBytes) => {
	const chunks = [];
	let size = 0;
	for await (const chunk of body) {
		size += chunk.length;
		if(size > maximumBytes) {
			throw imageError("Image exceeds the size limit", 413);
		}
		chunks.push(chunk);
	}
	return Buffer.concat(chunks, size);
};

module.exports = { IMAGE_FORMATS, commitRequestImages, processImage, readImageStream, storeImageForRequest };