import { EVENT_LIKE_CHARACTER, EVENT_LIKE_DURATION_MS } from "@/utils/projects/eventLikeAnimation";

const RAY_ANGLES = [0, 45, 90, 135, 180, 225, 270, 315];

export default function EventLikeAnimation({ heart, size, className }) {
	const style = {
		width: size,
		height: size,
		fontSize: size,
		"--mf-event-like-duration": `${EVENT_LIKE_DURATION_MS}ms`,
		"--mf-event-like-character": `url("${EVENT_LIKE_CHARACTER.src}")`,
		"--mf-event-like-character-size": `${EVENT_LIKE_CHARACTER.scale}em`,
		"--mf-event-like-character-x": `${EVENT_LIKE_CHARACTER.offsetX}em`,
		"--mf-event-like-character-y": `${EVENT_LIKE_CHARACTER.offsetY}em`,
	};

	return (
		<span className={`mf-event-like${className ? ` ${className}` : ""}`} style={style} aria-hidden="true">
			<span className="mf-event-like__ring mf-event-like__ring--outer">
				{RAY_ANGLES.map((angle) => <span key={angle} className="mf-event-like__ray" style={{ rotate: `${angle}deg` }} />)}
			</span>
			<span className="mf-event-like__character" />
			<span className="mf-event-like__ring mf-event-like__ring--inner">
				{RAY_ANGLES.map((angle) => <span key={angle} className="mf-event-like__ray" style={{ rotate: `${angle + 22.5}deg` }} />)}
			</span>
			{heart}
		</span>
	);
}