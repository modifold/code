use super::signals::ProjectSignals;

const LIKE_VOLUME_PRIOR: f64 = 18.0;
const RECENT_LIKES_PRIOR: f64 = 6.0;
const LIKE_RATE_PRIOR_STRENGTH: f64 = 40.0;
const LIKE_RATE_PRIOR_MEAN: f64 = 0.03;
const LIKE_RATE_SATURATION: f64 = 0.06;
const WEEKLY_DOWNLOADS_PRIOR: f64 = 25.0;
const CTR_PRIOR_CLICKS: f64 = 2.0;
const CTR_PRIOR_VIEWS: f64 = 40.0;
const CTR_SATURATION: f64 = 0.08;
const EXPLORATION_VIEWS_PRIOR: f64 = 50.0;

const IN_NETWORK_SUB_BOOST: f64 = 0.14;
const LIKED_AUTHOR_BOOST: f64 = 0.03;
const TAG_AFFINITY_WEIGHT: f64 = 0.14;
const GLOBAL_FATIGUE_MIN_VIEWS: f64 = 25.0;
const GLOBAL_FATIGUE_CTR_FLOOR: f64 = 0.025;
const GLOBAL_FATIGUE_MAX_PENALTY: f64 = 0.07;
const VIEWER_SKIP_STEP_PENALTY: f64 = 0.045;
const VIEWER_SKIP_MAX_PENALTY: f64 = 0.16;

fn saturate(value: f64, prior: f64) -> f64 {
	let clamped = value.max(0.0);
	clamped / (clamped + prior)
}

/*
	single scoring stage in the pipeline, inspired by candidate-pipeline
*/
pub trait Scorer {
	fn score(&self, signals: &ProjectSignals) -> f64;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ScoreBreakdown {
	pub base_quality: f64,
	pub in_network: f64,
	pub personalization: f64,
	pub fatigue: f64,
	pub seen_demotion: f64,
}

impl ScoreBreakdown {
	pub fn total(&self) -> f64 {
		self.base_quality
			+ self.in_network
			+ self.personalization
			+ self.fatigue
			+ self.seen_demotion
	}
}

pub struct BaseQualityScorer;
pub struct InNetworkScorer;
pub struct PersonalizationScorer;
pub struct FatigueScorer;
pub struct SeenDemotionScorer;

impl Scorer for BaseQualityScorer {
	fn score(&self, s: &ProjectSignals) -> f64 {
		let likes = s.likes.max(0) as f64;
		let recent_likes = s.recent_likes_14d.max(0) as f64;
		let total_downloads = s.total_downloads.max(0) as f64;
		let weekly_downloads = s.weekly_downloads.max(0) as f64;
		let views = s.views_14d.max(0) as f64;
		let clicks = s.clicks_14d.max(0).min(s.views_14d.max(0)) as f64;
		let age_days = s.age_days.max(0) as f64;

		let like_volume = saturate(likes, LIKE_VOLUME_PRIOR);
		let exposure = total_downloads.max(views);
		let smoothed_like_rate =
			(likes + LIKE_RATE_PRIOR_STRENGTH * LIKE_RATE_PRIOR_MEAN) / (exposure + LIKE_RATE_PRIOR_STRENGTH);
		let like_rate = saturate(smoothed_like_rate, LIKE_RATE_SATURATION);
		let like_velocity = saturate(recent_likes, RECENT_LIKES_PRIOR);

		let demand = saturate(weekly_downloads, WEEKLY_DOWNLOADS_PRIOR);
		let smoothed_ctr = (clicks + CTR_PRIOR_CLICKS) / (views + CTR_PRIOR_VIEWS);
		let ctr = saturate(smoothed_ctr, CTR_SATURATION);

		let freshness = (-age_days / 10.0).exp();
		let release_momentum = s
			.release_age_days
			.map_or(0.0, |age| (-age.max(0) as f64 / 6.0).exp())
			/ s.releases_30d.max(1) as f64;
		let recency = freshness.max(0.8 * release_momentum);
		let underexposed = 1.0 - saturate(views, EXPLORATION_VIEWS_PRIOR);

		let unloved_penalty = if s.age_days > 30 && s.likes <= 0 && (s.total_downloads >= 20 || s.views_14d >= 30) {
			0.08
		} else {
			0.0
		};

		0.18 * like_volume
			+ 0.16 * like_rate
			+ 0.10 * like_velocity
			+ 0.22 * demand
			+ 0.10 * ctr
			+ 0.18 * recency
			+ 0.08 * underexposed
			+ if s.verified_creator { 0.012 } else { 0.0 }
			- unloved_penalty
	}
}

/*
	in-network boost for subscribed authors and previously liked creators
*/
impl Scorer for InNetworkScorer {
	fn score(&self, s: &ProjectSignals) -> f64 {
		let sub = if s.subscribed_author { IN_NETWORK_SUB_BOOST } else { 0.0 };
		let liked = if s.author_affinity { LIKED_AUTHOR_BOOST } else { 0.0 };
		sub + liked
	}
}

/*
	tag match from viewer likes, clicks, views, and downloads
*/
impl Scorer for PersonalizationScorer {
	fn score(&self, s: &ProjectSignals) -> f64 {
		TAG_AFFINITY_WEIGHT * s.tag_affinity.clamp(0.0, 1.0)
	}
}

/*
	impression fatigue: demotes cards users scroll past without clicking
	combines global low ctr at high impressions and per-viewer skips
*/
impl Scorer for FatigueScorer {
	fn score(&self, s: &ProjectSignals) -> f64 {
		let views = s.views_14d.max(0) as f64;
		let clicks = s.clicks_14d.max(0).min(s.views_14d.max(0)) as f64;
		let global_fatigue = if views >= GLOBAL_FATIGUE_MIN_VIEWS {
			let smoothed_ctr = (clicks + CTR_PRIOR_CLICKS) / (views + CTR_PRIOR_VIEWS);
			let deficit = ((GLOBAL_FATIGUE_CTR_FLOOR - smoothed_ctr) / GLOBAL_FATIGUE_CTR_FLOOR).clamp(0.0, 1.0);
			let volume = saturate(views - GLOBAL_FATIGUE_MIN_VIEWS, 60.0);
			GLOBAL_FATIGUE_MAX_PENALTY * deficit * volume
		} else {
			0.0
		};

		let viewer_fatigue = ((s.viewer_skip_count as f64) * VIEWER_SKIP_STEP_PENALTY)
			.min(VIEWER_SKIP_MAX_PENALTY);

		-(global_fatigue + viewer_fatigue)
	}
}

/*
	already liked and own projects stay in the feed but shift slightly lower
*/
impl Scorer for SeenDemotionScorer {
	fn score(&self, s: &ProjectSignals) -> f64 {
		let liked = if s.already_liked { 0.09 } else { 0.0 };
		let own = if s.is_own_project { 0.12 } else { 0.0 };
		-(liked + own)
	}
}

/*
	runs a candidate through all scoring stages and returns the breakdown
*/
pub fn score_project_breakdown(s: &ProjectSignals) -> ScoreBreakdown {
	ScoreBreakdown {
		base_quality: BaseQualityScorer.score(s),
		in_network: InNetworkScorer.score(s),
		personalization: PersonalizationScorer.score(s),
		fatigue: FatigueScorer.score(s),
		seen_demotion: SeenDemotionScorer.score(s),
	}
}

pub fn score_project(s: &ProjectSignals) -> f64 {
	score_project_breakdown(s).total()
}

/*
	priority for the trending rail
	focuses on 14-day likes, weekly downloads, and like conversion rate
*/
pub fn trending_score(s: &ProjectSignals) -> f64 {
	let likes = s.likes.max(0) as f64;
	let recent_likes = s.recent_likes_14d.max(0) as f64;
	let total_downloads = s.total_downloads.max(0) as f64;
	let weekly_downloads = s.weekly_downloads.max(0) as f64;
	let views = s.views_14d.max(0) as f64;
	let age_days = s.age_days.max(0) as f64;

	let like_velocity = saturate(recent_likes, RECENT_LIKES_PRIOR);
	let like_volume = saturate(likes, LIKE_VOLUME_PRIOR);
	let exposure = total_downloads.max(views);
	let like_rate = saturate(
		(likes + LIKE_RATE_PRIOR_STRENGTH * LIKE_RATE_PRIOR_MEAN) / (exposure + LIKE_RATE_PRIOR_STRENGTH),
		LIKE_RATE_SATURATION,
	);
	let demand = saturate(weekly_downloads, WEEKLY_DOWNLOADS_PRIOR);
	let freshness = (-age_days / 14.0).exp();
	let release_momentum = s
		.release_age_days
		.map_or(0.0, |age| (-age.max(0) as f64 / 7.0).exp())
		/ s.releases_30d.max(1) as f64;

	0.34 * like_velocity
		+ 0.28 * demand
		+ 0.16 * like_rate
		+ 0.10 * like_volume
		+ 0.12 * freshness.max(0.8 * release_momentum)
}

/*
	priority for exploration slots
	lifts fresh, underexposed, and recently liked projects
*/
pub fn explore_priority(s: &ProjectSignals) -> f64 {
	let views = s.views_14d.max(0) as f64;
	let age_days = s.age_days.max(0) as f64;
	let early_likes = saturate(s.recent_likes_14d.max(0) as f64, 3.0);
	let skip_damp = 1.0 / (1.0 + s.viewer_skip_count as f64);

	(1.0 / (1.0 + views) + 1.0 / (1.0 + age_days) + 0.35 * early_likes) * skip_damp
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn liked_projects_outrank_unliked_projects_with_same_traffic() {
		let unliked = ProjectSignals {
			age_days: 60,
			total_downloads: 500,
			weekly_downloads: 40,
			likes: 0,
			..Default::default()
		};
		let liked = ProjectSignals {
			likes: 45,
			recent_likes_14d: 10,
			..unliked.clone()
		};
		assert!(score_project(&liked) > score_project(&unliked) + 0.2);
	}

	#[test]
	fn high_like_rate_beats_unloved_high_download_stale_project() {
		let unloved_giant = ProjectSignals {
			age_days: 120,
			total_downloads: 1000,
			weekly_downloads: 20,
			likes: 0,
			..Default::default()
		};
		let beloved_indie = ProjectSignals {
			age_days: 40,
			total_downloads: 200,
			weekly_downloads: 20,
			likes: 35,
			recent_likes_14d: 8,
			..Default::default()
		};
		assert!(score_project(&beloved_indie) > score_project(&unloved_giant));
	}

	#[test]
	fn release_spam_is_damped_and_verified_is_small_tiebreaker() {
		let base = ProjectSignals {
			age_days: 180,
			..Default::default()
		};
		let single_release = ProjectSignals {
			release_age_days: Some(0),
			releases_30d: 1,
			..base.clone()
		};
		let spammed_releases = ProjectSignals {
			releases_30d: 10,
			..single_release.clone()
		};
		assert!(score_project(&single_release) > score_project(&base));
		assert!(score_project(&spammed_releases) < score_project(&single_release));

		let verified = ProjectSignals {
			verified_creator: true,
			..base.clone()
		};
		assert!(score_project(&verified) - score_project(&base) < 0.02);
	}

	#[test]
	fn in_network_boosts_subscribed_authors() {
		let neutral = ProjectSignals {
			age_days: 45,
			likes: 10,
			..Default::default()
		};
		let subscribed = ProjectSignals {
			subscribed_author: true,
			..neutral.clone()
		};
		let breakdown = score_project_breakdown(&subscribed);
		assert!(breakdown.in_network >= IN_NETWORK_SUB_BOOST);
		assert!(score_project(&subscribed) > score_project(&neutral) + 0.12);
	}

	#[test]
	fn fatigue_penalizes_scrolled_past_and_low_ctr_projects() {
		let fresh = ProjectSignals {
			age_days: 30,
			views_14d: 10,
			clicks_14d: 2,
			likes: 10,
			..Default::default()
		};
		let ignored_globally = ProjectSignals {
			views_14d: 300,
			clicks_14d: 0,
			..fresh.clone()
		};
		let scrolled_by_viewer = ProjectSignals {
			viewer_skip_count: 3,
			..fresh.clone()
		};
		assert!(FatigueScorer.score(&ignored_globally) < -0.03);
		assert!(FatigueScorer.score(&scrolled_by_viewer) < -0.1);
		assert!(score_project(&scrolled_by_viewer) < score_project(&fresh) - 0.1);
	}

	#[test]
	fn personalization_boosts_matching_viewer_interests() {
		let neutral = ProjectSignals {
			age_days: 45,
			likes: 10,
			..Default::default()
		};
		let personalized = ProjectSignals {
			tag_affinity: 1.0,
			author_affinity: true,
			..neutral.clone()
		};
		let already_liked = ProjectSignals {
			already_liked: true,
			..neutral.clone()
		};
		assert!(score_project(&personalized) > score_project(&neutral) + 0.15);
		assert!(score_project(&already_liked) < score_project(&neutral));
	}
}