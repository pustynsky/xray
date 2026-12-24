use std::collections::HashMap;
use std::time::Instant;

use crate::{ContentIndex, Posting};

pub(crate) struct PhraseCandidateScan {
    pub candidates: Vec<(u32, Vec<u32>)>,
    pub per_token: Vec<(String, usize, usize, f64)>,
    pub missing_tokens: Vec<String>,
    pub posting_scan_ms: f64,
    pub intersection_ms: f64,
}

pub(crate) fn collect_phrase_line_candidates(
    index: &ContentIndex,
    phrase_tokens: &[String],
    mut in_scope: impl FnMut(u32) -> bool,
) -> PhraseCandidateScan {
    let posting_scan_start = Instant::now();
    let mut per_token = Vec::with_capacity(phrase_tokens.len());
    let mut per_token_file_lines = Vec::with_capacity(phrase_tokens.len());
    let use_prefix_index = !index.trigram_dirty && index.trigram.live_len() == index.index.len();

    for token in phrase_tokens {
        let token_start = Instant::now();
        let mut posting_count = 0usize;
        let mut matched_index_tokens = 0usize;
        let mut file_lines: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut collect_postings = |postings: &[Posting]| {
            matched_index_tokens += 1;
            posting_count += postings.len();
            for posting in postings {
                if in_scope(posting.file_id) {
                    file_lines
                        .entry(posting.file_id)
                        .or_default()
                        .extend_from_slice(&posting.lines);
                }
            }
        };
        if use_prefix_index {
            for indexed_token in index.trigram.prefix_tokens(token) {
                if let Some(postings) = index.index.get(indexed_token) {
                    collect_postings(postings);
                }
            }
        } else {
            for (indexed_token, postings) in &index.index {
                if indexed_token.starts_with(token) {
                    collect_postings(postings);
                }
            }
        }
        if matched_index_tokens == 0 {
            per_token.push((token.clone(), 0, 0, token_start.elapsed().as_secs_f64() * 1000.0));
            return PhraseCandidateScan {
                candidates: Vec::new(),
                per_token,
                missing_tokens: vec![token.clone()],
                posting_scan_ms: posting_scan_start.elapsed().as_secs_f64() * 1000.0,
                intersection_ms: 0.0,
            };
        }
        for lines in file_lines.values_mut() {
            lines.sort_unstable();
            lines.dedup();
        }
        per_token.push((
            token.clone(),
            posting_count,
            file_lines.len(),
            token_start.elapsed().as_secs_f64() * 1000.0,
        ));
        if file_lines.is_empty() {
            return PhraseCandidateScan {
                candidates: Vec::new(),
                per_token,
                missing_tokens: Vec::new(),
                posting_scan_ms: posting_scan_start.elapsed().as_secs_f64() * 1000.0,
                intersection_ms: 0.0,
            };
        }
        per_token_file_lines.push(file_lines);
    }

    let posting_scan_ms = posting_scan_start.elapsed().as_secs_f64() * 1000.0;
    let intersection_start = Instant::now();
    let candidates = if per_token_file_lines.is_empty() {
        Vec::new()
    } else {
        let smallest_index = per_token_file_lines
            .iter()
            .enumerate()
            .min_by_key(|(_, file_lines)| file_lines.len())
            .map(|(index, _)| index)
            .unwrap_or(0);
        let smallest = per_token_file_lines.swap_remove(smallest_index);
        let mut candidates = Vec::new();
        for (file_id, mut lines) in smallest {
            let mut matched = true;
            for other in &per_token_file_lines {
                let Some(other_lines) = other.get(&file_id) else {
                    matched = false;
                    break;
                };
                lines = intersect_sorted_unique(&lines, other_lines);
                if lines.is_empty() {
                    matched = false;
                    break;
                }
            }
            if matched {
                candidates.push((file_id, lines));
            }
        }
        candidates
    };

    PhraseCandidateScan {
        candidates,
        per_token,
        missing_tokens: Vec::new(),
        posting_scan_ms,
        intersection_ms: intersection_start.elapsed().as_secs_f64() * 1000.0,
    }
}

pub(crate) fn intersect_sorted_unique(left: &[u32], right: &[u32]) -> Vec<u32> {
    let mut intersection = Vec::with_capacity(left.len().min(right.len()));
    let (mut left_index, mut right_index) = (0, 0);
    while left_index < left.len() && right_index < right.len() {
        match left[left_index].cmp(&right[right_index]) {
            std::cmp::Ordering::Equal => {
                intersection.push(left[left_index]);
                left_index += 1;
                right_index += 1;
            }
            std::cmp::Ordering::Less => left_index += 1,
            std::cmp::Ordering::Greater => right_index += 1,
        }
    }
    intersection
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::build_trigram_index;

    #[test]
    fn phrase_prefix_tracks_live_tokens_and_preserves_scoped_counts() {
        let mut index = ContentIndex::default();
        for (token, file_id, lines) in [
            ("café", 0, vec![1, 2]),
            ("cafés", 0, vec![2, 3]),
            ("caféine", 1, vec![3]),
            ("cafè", 0, vec![4]),
            ("décafé", 0, vec![4]),
            ("noir", 0, vec![2, 3, 4]),
        ] {
            index.index.insert(token.into(), vec![Posting { file_id, lines }]);
        }
        index.trigram = build_trigram_index(&index.index);
        let phrase = ["café".into(), "noi".into()];
        let check = |index: &ContentIndex, count, lines| {
            let scan = collect_phrase_line_candidates(index, &phrase, |id| id == 0);
            assert_eq!(scan.candidates, vec![(0, lines)]);
            assert!(scan.missing_tokens.is_empty());
            assert_eq!(scan.per_token.iter().map(|(word, postings, files, _)|
                (word.as_str(), *postings, *files)).collect::<Vec<_>>(),
                [("café", count, 1), ("noi", 1, 1)]);
        };
        check(&index, 3, vec![2, 3]);

        let removed = index.index.remove("cafés").unwrap();
        index.trigram.update_membership("cafés", false);
        index.index.insert("caféterie".into(), vec![Posting { file_id: 0, lines: vec![4] }]);
        index.trigram.update_membership("caféterie", true);
        assert_eq!(index.trigram.prefix_tokens("cafés").next(), None);
        check(&index, 3, vec![2, 4]);

        index.index.insert("cafés".into(), removed);
        index.trigram.update_membership("cafés", true);
        check(&index, 4, vec![2, 3, 4]);
    }

    #[test]
    fn phrase_prefix_falls_back_for_mismatched_or_dirty_vocabulary() {
        let mut index = ContentIndex::default();
        index.index.insert("obsolete".into(), vec![Posting { file_id: 0, lines: vec![1] }]);
        index.trigram = build_trigram_index(&index.index);
        index.index.insert("newer".into(), vec![Posting { file_id: 0, lines: vec![2] }]);
        let check = |index: &ContentIndex| {
            let scan = collect_phrase_line_candidates(index, &["new".into()], |_| true);
            assert_eq!(scan.candidates, vec![(0, vec![2])]);
            let missing = collect_phrase_line_candidates(index, &["new".into(), "absent".into()], |_| true);
            assert_eq!(missing.missing_tokens, ["absent"]);
        };
        check(&index);
        index.index.remove("obsolete");
        index.trigram_dirty = true;
        check(&index);
    }
}
