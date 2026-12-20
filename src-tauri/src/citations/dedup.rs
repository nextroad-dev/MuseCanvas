//! Deduplication by canonical URL and near-duplicate republication hints.
//! Near-duplicates are kept visible with a `possibleRepublication` warning, and are
//! NOT counted as independent evidence.

use std::collections::{HashMap, HashSet};

/// Jaccard similarity threshold over normalized bigrams/word tokens to flag possible republications.
pub const REPUBLICATION_SIMILARITY_THRESHOLD: f64 = 0.72;
const MIN_TEXT_CHARS_FOR_SIMILARITY: usize = 24;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DedupCandidate {
    pub key: String,
    pub canonical_url: Option<String>,
    pub title: String,
    pub snippet: String,
    pub supports_facts: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DedupDecision {
    pub key: String,
    /// Set when this item matches an earlier canonical URL (caller should drop or link as dup).
    pub duplicate_of: Option<String>,
    /// Set when text similarity suggests a syndicated/republished copy (keep, do not count as independent).
    pub republication_of: Option<String>,
}

/// Evaluates canonical URL duplicates and near-duplicate republication hints in order.
pub fn analyze_duplicates(candidates: &[DedupCandidate]) -> Vec<DedupDecision> {
    let mut seen_urls: HashMap<String, String> = HashMap::new();
    let mut kept_fingerprints: Vec<(String, HashSet<String>)> = Vec::new();
    let mut decisions = Vec::with_capacity(candidates.len());

    for item in candidates {
        let mut duplicate_of = None;
        if let Some(ref canon) = item.canonical_url {
            if let Some(existing) = seen_urls.get(canon) {
                duplicate_of = Some(existing.clone());
            } else {
                seen_urls.insert(canon.clone(), item.key.clone());
            }
        }

        let mut republication_of = None;
        if duplicate_of.is_none() && item.supports_facts {
            let text = normalize_for_similarity(&format!("{} {}", item.title, item.snippet));
            if text.chars().count() >= MIN_TEXT_CHARS_FOR_SIMILARITY {
                let fp = shingle_set(&text);
                if fp.len() >= 4 {
                    for (prev_key, prev_fp) in &kept_fingerprints {
                        if jaccard_similarity(&fp, prev_fp) >= REPUBLICATION_SIMILARITY_THRESHOLD {
                            republication_of = Some(prev_key.clone());
                            break;
                        }
                    }
                    kept_fingerprints.push((item.key.clone(), fp));
                }
            }
        }

        decisions.push(DedupDecision {
            key: item.key.clone(),
            duplicate_of,
            republication_of,
        });
    }
    decisions
}

/// Counts independent factual sources (excluding canonical URL duplicates, republications,
/// and non-factual `linkLeadOnly` items).
pub fn count_independent_evidence(decisions: &[DedupDecision], supports_facts: &[bool]) -> usize {
    decisions
        .iter()
        .zip(supports_facts.iter())
        .filter(|(d, sup)| **sup && d.duplicate_of.is_none() && d.republication_of.is_none())
        .count()
}

fn normalize_for_similarity(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn shingle_set(normalized: &str) -> HashSet<String> {
    let chars: Vec<char> = normalized.chars().collect();
    if chars.len() < 3 {
        return HashSet::new();
    }
    chars
        .windows(3)
        .map(|w| w.iter().collect::<String>())
        .collect()
}

fn jaccard_similarity(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let intersection = a.intersection(b).count();
    let union = a.union(b).count();
    if union == 0 {
        0.0
    } else {
        intersection as f64 / union as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapses_canonical_duplicates_and_flags_republications() {
        let items = vec![
            DedupCandidate {
                key: "k1".into(),
                canonical_url: Some("https://primary.example/report".into()),
                title: "2026年第四季度软件行业毛利率分析".into(),
                snippet: "公开数据显示第四季度软件服务毛利率保持在72%左右，研发费用率有所下降。".into(),
                supports_facts: true,
            },
            DedupCandidate {
                key: "k2".into(),
                canonical_url: Some("https://primary.example/report".into()),
                title: "Duplicate".into(),
                snippet: "Duplicate URL entry".into(),
                supports_facts: true,
            },
            DedupCandidate {
                key: "k3".into(),
                canonical_url: Some("https://repost.example/article".into()),
                title: "2026年第四季度软件行业毛利率分析".into(),
                snippet: "公开数据显示第四季度软件服务毛利率保持在72%左右，研发费用率有所下降！".into(),
                supports_facts: true,
            },
            DedupCandidate {
                key: "k4".into(),
                canonical_url: Some("https://other.example/independent".into()),
                title: "Cloud Infrastructure Pricing Benchmark".into(),
                snippet: "Regional compute pricing declined 9 percent across major providers in Q4.".into(),
                supports_facts: true,
            },
            DedupCandidate {
                key: "k5".into(),
                canonical_url: Some("https://lead.example/only-url".into()),
                title: "Lead Only".into(),
                snippet: String::new(),
                supports_facts: false,
            },
        ];
        let decisions = analyze_duplicates(&items);
        assert_eq!(decisions[0].duplicate_of, None);
        assert_eq!(decisions[0].republication_of, None);
        assert_eq!(decisions[1].duplicate_of.as_deref(), Some("k1"));
        assert_eq!(decisions[2].duplicate_of, None);
        assert_eq!(decisions[2].republication_of.as_deref(), Some("k1"));
        assert_eq!(decisions[3].republication_of, None);
        assert_eq!(
            count_independent_evidence(&decisions, &[true, true, true, true, false]),
            2
        );
    }
}
