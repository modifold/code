"use client";

const HEART_PATH = "M2 9.5a5.5 5.5 0 0 1 9.591-3.676.56.56 0 0 0 .818 0A5.49 5.49 0 0 1 22 9.5c0 2.29-1.5 4-3 5.5l-5.492 5.313a2 2 0 0 1-3 .019L5 15c-1.5-1.5-3-3.2-3-5.5";
const CORE_PATH = "M12 20.5 C6.2 16.8 5.1 12.2 5.9 8.4 C6.6 5.6 8.9 4.7 12 4.7 C15.1 4.7 17.4 5.6 18.1 8.4 C18.9 12.2 17.8 16.8 12 20.5 Z";

export default function LikeHeartIcon({ liked = false, animState = "idle", animKey = 0, size = 20, className = "" }) {
	const isBursting = animState === "like" && liked;
	const unlikeClass = animState === "unlike" && !liked ? " mf-like-heart--unlike" : "";

	if(isBursting) {
		return (
			<span key={animKey} aria-hidden="true" className={`mf-like-heart-stage${className ? ` ${className}` : ""}`} style={{ width: size, height: size }}>
				<span className="mf-like-heart-3d">
					<svg xmlns="http://www.w3.org/2000/svg" width={size} height={size} viewBox="0 0 24 24" fill="currentColor" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="icon lucide lucide-heart mf-like-heart mf-like-heart--liked mf-like-heart__face">
						<path d={HEART_PATH} />
					</svg>

					<svg xmlns="http://www.w3.org/2000/svg" width={size} height={size} viewBox="0 0 24 24" fill="currentColor" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="icon mf-like-heart mf-like-heart--liked mf-like-heart__core">
						<path d={CORE_PATH} />
					</svg>
				</span>
			</span>
		);
	}

	return (
		<svg key={animKey} xmlns="http://www.w3.org/2000/svg" width={size} height={size} viewBox="0 0 24 24" fill={liked ? "currentColor" : "none"} stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" className={`icon lucide lucide-heart mf-like-heart${liked ? " mf-like-heart--liked" : ""}${unlikeClass}${className ? ` ${className}` : ""}`}>
			<path d={HEART_PATH} />
		</svg>
	);
}