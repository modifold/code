const multer = require("multer");

const MAX_ACTIVE_UPLOADS = 4;
let active = 0;

const boundImageInput = (parse) => (req, res, next) => {
	if(active >= MAX_ACTIVE_UPLOADS) {
		res.set("Retry-After", "1");
		return res.status(429).json({ message: "Too many concurrent image requests" });
	}
	active += 1;
	let released = false;
	const release = () => {
		if(!released) {
			released = true;
			active -= 1;
		}
	};
	res.once("finish", release);
	res.once("close", release);
	return parse(req, res, (error) => {
		if(error?.code === "LIMIT_FILE_SIZE" || error?.type === "entity.too.large") {
			return res.status(413).json({ message: "Image exceeds the size limit" });
		}
		if(error instanceof multer.MulterError) {
			return res.status(400).json({ message: "Invalid image form data" });
		}
		return next(error);
	});
};

const imageUpload = ({ maxMiB, fields }) => {
	const parser = multer({
		storage: multer.memoryStorage(),
		limits: { files: fields.length, fileSize: maxMiB * 1024 * 1024, fields: 30, parts: 34, fieldSize: 1024 * 1024 },
	});
	const shape = fields.map((name) => ({ name, maxCount: 1 }));
	return boundImageInput(shape.length === 1 ? parser.single(shape[0].name) : parser.fields(shape));
};

module.exports = { boundImageInput, imageUpload };