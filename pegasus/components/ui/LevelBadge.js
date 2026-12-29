"use client";

/*
	pick telegram-style svg badge shape by level
	0 -> squircle (level-2), 1-9 -> unique shapes, 10-99 -> per decade, 100+ -> level-90
*/
function getBadgeShape(level) {
	if(level <= 0) return "2";
	if(level <= 9) return String(level);
	const decade = Math.min(90, Math.floor(level / 10) * 10);
	return String(decade);
}

function getOpticalOffset(shape) {
	if(shape === "1" || shape === "3" || shape === "10" || shape === "90") return "up";
	if(shape === "20" || shape === "40" || shape === "50") return "down";
	return "center";
}

export default function LevelBadge({ level = 0, size = 24, className = "" }) {
	const safeLevel = Math.max(0, Math.floor(Number(level) || 0));
	const label = String(safeLevel);
	const shape = getBadgeShape(safeLevel);
	const offset = getOpticalOffset(shape);
	const digits = Math.min(4, label.length);
	const src = `/images/level-badges/level-${shape}.svg`;

	return (
		<span
			aria-hidden="true"
			className={`level-badge level-badge--shape-${shape} level-badge--offset-${offset}${className ? ` ${className}` : ""}`}
			style={{ width: size, height: size, "--level-badge-size": `${size}px` }}
		>
			<span
				className="level-badge__shape"
				style={{
					WebkitMaskImage: `url(${src})`,
					maskImage: `url(${src})`,
				}}
			/>
			<span className={`level-badge__number level-badge__number--d${digits}`}>
				{label}
			</span>
		</span>
	);
}