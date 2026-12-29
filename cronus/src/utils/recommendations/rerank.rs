use super::{
	scoring::{explore_priority, score_project},
	signals::CandidateRow,
};
use std::collections::{HashMap, HashSet, VecDeque};

const LOOKAHEAD_WINDOW: usize = 10;
const AUTHOR_DIVERSITY_FLOOR: f64 = 0.55;
const AUTHOR_DIVERSITY_DECAY: f64 = 0.65;
const SAME_OWNER_ADJACENT_PENALTY: f64 = 0.14;
const SAME_TAG_ADJACENT_PENALTY: f64 = 0.05;

struct ScoredCandidate {
	id: String,
	owner_id: i64,
	primary_tag: String,
	relevance: usize,
	score: f64,
	explore: f64,
}

/*
	exponential decay for repeated projects by the same author across the whole feed
	first project keeps full score, each next one decays by decay^n
*/
fn apply_author_diversity(items: &mut [ScoredCandidate]) {
	let mut seen_by_owner: HashMap<i64, i32> = HashMap::new();
	for item in items.iter_mut() {
		let count = seen_by_owner.entry(item.owner_id).or_insert(0);
		if *count > 0 {
			let factor = AUTHOR_DIVERSITY_FLOOR
				+ (1.0 - AUTHOR_DIVERSITY_FLOOR) * AUTHOR_DIVERSITY_DECAY.powi(*count);
			if item.score > 0.0 {
				item.score *= factor;
			} else {
				item.score -= (1.0 - factor) * 0.15;
			}
		}
		*count += 1;
	}
}

/*
	keep relevance order during search
	for browsing, spread out repeated authors across the list and mix in exploration slots
*/
pub fn order_candidates(rows: Vec<CandidateRow>, is_search: bool) -> Vec<String> {
	let mut items: Vec<ScoredCandidate> = rows
		.into_iter()
		.map(|row| ScoredCandidate {
			score: score_project(&row.signals),
			explore: explore_priority(&row.signals),
			id: row.id,
			owner_id: row.owner_id,
			primary_tag: row.primary_tag,
			relevance: row.relevance,
		})
		.collect();

	items.sort_by(|a, b| {
		a.relevance
			.cmp(&b.relevance)
			.then(b.score.total_cmp(&a.score))
			.then(a.id.cmp(&b.id))
	});

	if is_search {
		return items.into_iter().map(|item| item.id).collect();
	}

	apply_author_diversity(&mut items);
	items.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.id.cmp(&b.id)));

	/*
		reserve every fifth slot for underexposed projects
	*/
	let mut explore_order: Vec<usize> = (0..items.len()).collect();
	explore_order.sort_by(|&a, &b| {
		items[b]
			.explore
			.total_cmp(&items[a].explore)
			.then(items[a].id.cmp(&items[b].id))
	});

	let mut queue = VecDeque::from_iter(0..items.len());
	let mut picked = HashSet::with_capacity(items.len());
	let mut discovery = explore_order.into_iter();
	let mut result = Vec::with_capacity(items.len());
	let mut last_owner: Option<i64> = None;
	let mut last_tag = "";

	while let Some(&first) = queue.front() {
		if picked.contains(&first) {
			queue.pop_front();
			continue;
		}
		let next = if result.len() % 5 == 3 {
			discovery.find(|i| !picked.contains(i)).unwrap_or(first)
		} else {
			let penalty = |p: &ScoredCandidate| {
				let adjacent_owner = if last_owner == Some(p.owner_id) {
					SAME_OWNER_ADJACENT_PENALTY
				} else {
					0.0
				};
				let adjacent_tag = if !p.primary_tag.is_empty() && p.primary_tag == last_tag {
					SAME_TAG_ADJACENT_PENALTY
				} else {
					0.0
				};
				adjacent_owner + adjacent_tag
			};

			queue
				.iter()
				.take(LOOKAHEAD_WINDOW)
				.copied()
				.filter(|i| !picked.contains(i))
				.fold(first, |best, cand| {
					if items[cand].score - penalty(&items[cand]) > items[best].score - penalty(&items[best]) {
						cand
					} else {
						best
					}
				})
		};

		picked.insert(next);
		last_owner = Some(items[next].owner_id);
		last_tag = &items[next].primary_tag;
		result.push(items[next].id.clone());
	}

	result
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::utils::recommendations::signals::ProjectSignals;

	#[test]
	fn search_keeps_exact_match_first() {
		let rows = vec![
			CandidateRow {
				id: "popular".into(),
				owner_id: 1,
				primary_tag: "Magic".into(),
				relevance: 1,
				signals: ProjectSignals {
					likes: 100,
					weekly_downloads: 500,
					..Default::default()
				},
			},
			CandidateRow {
				id: "exact".into(),
				owner_id: 2,
				primary_tag: "Utility".into(),
				relevance: 0,
				signals: ProjectSignals {
					age_days: 90,
					..Default::default()
				},
			},
		];
		assert_eq!(order_candidates(rows, true)[0], "exact");
	}

	#[test]
	fn browse_diversifies_owners_and_reserves_exploration_slot() {
		let strong = ProjectSignals {
			age_days: 50,
			total_downloads: 400,
			weekly_downloads: 60,
			likes: 40,
			views_14d: 200,
			..Default::default()
		};
		let rows = vec![
			CandidateRow { id: "a1".into(), owner_id: 1, primary_tag: "Magic".into(), relevance: 0, signals: strong.clone() },
			CandidateRow { id: "a2".into(), owner_id: 1, primary_tag: "Magic".into(), relevance: 0, signals: strong.clone() },
			CandidateRow { id: "b1".into(), owner_id: 2, primary_tag: "Tech".into(), relevance: 0, signals: strong.clone() },
			CandidateRow { id: "c1".into(), owner_id: 3, primary_tag: "Food".into(), relevance: 0, signals: strong.clone() },
			CandidateRow {
				id: "fresh".into(),
				owner_id: 4,
				primary_tag: "Utility".into(),
				relevance: 0,
				signals: ProjectSignals { age_days: 0, views_14d: 0, ..Default::default() },
			},
		];
		let ordered = order_candidates(rows, false);
		assert_ne!(ordered[0], "a2");
		assert_eq!(ordered[3], "fresh");
	}

	#[test]
	fn author_diversity_spreads_prolific_author_across_feed() {
		let prolific_signals = ProjectSignals {
			age_days: 20,
			total_downloads: 300,
			weekly_downloads: 45,
			likes: 35,
			views_14d: 150,
			..Default::default()
		};
		let other_signals = ProjectSignals {
			age_days: 25,
			total_downloads: 220,
			weekly_downloads: 35,
			likes: 24,
			views_14d: 150,
			..Default::default()
		};
		let mut rows = Vec::new();
		for i in 0..8 {
			rows.push(CandidateRow {
				id: format!("spam-{i}"),
				owner_id: 1,
				primary_tag: "Magic".into(),
				relevance: 0,
				signals: prolific_signals.clone(),
			});
		}
		for i in 0..8 {
			rows.push(CandidateRow {
				id: format!("indie-{i}"),
				owner_id: (i + 2) as i64,
				primary_tag: format!("Tag{i}"),
				relevance: 0,
				signals: other_signals.clone(),
			});
		}
		let ordered = order_candidates(rows, false);
		let spam_in_top_6 = ordered.iter().take(6).filter(|id| id.starts_with("spam-")).count();
		assert!(spam_in_top_6 <= 2, "expected prolific author capped in top 6, got {spam_in_top_6}: {ordered:?}");
	}
}