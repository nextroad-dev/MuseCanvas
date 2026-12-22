//! Research search-request budget ledger and deterministic query hashing.
//! Budget strictly counts HTTP search requests sent (never fabricated monetary billing estimates).

use super::lifecycle::{DEFAULT_RESEARCH_BUDGET, MAX_RESEARCH_BUDGET, MAX_SEARCHES_PER_TURN};
use crate::contract::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetSnapshot {
    pub used: u32,
    pub limit: u32,
    pub remaining: u32,
    pub turn_used: u32,
    pub turn_cap: u32,
    /// Explicitly declares this measures request counts only, not monetary billing.
    pub unit_label: String,
}

impl BudgetSnapshot {
    pub fn new(used: u32, limit: u32, turn_used: u32, turn_cap: u32) -> Self {
        let clamped_cap = turn_cap.clamp(1, MAX_SEARCHES_PER_TURN);
        Self {
            used,
            limit,
            remaining: limit.saturating_sub(used),
            turn_used,
            turn_cap: clamped_cap,
            unit_label: "次检索请求（非账单金额）".to_owned(),
        }
    }
}

pub fn validate_budget_limit(limit: Option<u32>, already_used: u32) -> AppResult<u32> {
    let resolved = limit.unwrap_or(DEFAULT_RESEARCH_BUDGET);
    if resolved == 0 || resolved > MAX_RESEARCH_BUDGET {
        return Err(AppError::invalid(format!(
            "研究检索预算须在 1 到 {MAX_RESEARCH_BUDGET} 次请求之间。"
        )));
    }
    if resolved < already_used {
        return Err(AppError::invalid(
            "新的预算上限不能小于已发出的检索请求次数。",
        ));
    }
    Ok(resolved)
}

pub fn check_can_dispatch(
    budget_used: u32,
    budget_limit: u32,
    turn_used: u32,
    turn_cap: u32,
    reconfirm_required: bool,
) -> AppResult<()> {
    if reconfirm_required {
        return Err(AppError::invalid(
            "任务已中断或恢复，须先重新确认剩余目标与预算后才可继续检索。",
        ));
    }
    let effective_turn_cap = turn_cap.min(MAX_SEARCHES_PER_TURN);
    if turn_used >= effective_turn_cap {
        return Err(AppError::invalid(format!(
            "本轮已达到最多 {effective_turn_cap} 次检索上限，禁止自动续轮。"
        )));
    }
    if budget_used >= budget_limit {
        return Err(AppError::invalid(format!(
            "本次研究已达到总预算上限（{budget_used}/{budget_limit} 次请求），请基于现有资料总结或明确上调预算。"
        )));
    }
    Ok(())
}

/// Computes a deterministic SHA-256 hash for within-run duplicate query reuse.
pub fn compute_query_hash(
    provider_id: &str,
    provider_revision: Option<u32>,
    query: &str,
    language: Option<&str>,
    time_range: Option<&str>,
    max_results: usize,
    strict_language_filter: bool,
) -> String {
    let normalized_query = query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let payload = serde_json::json!({
        "providerId": provider_id,
        "providerRevision": provider_revision,
        "query": normalized_query,
        "language": language.map(|s| s.trim().to_ascii_lowercase()),
        "timeRange": time_range.map(|s| s.trim().to_ascii_lowercase()),
        "maxResults": max_results,
        "strictLanguageFilter": strict_language_filter,
    });
    let digest = Sha256::digest(payload.to_string().as_bytes());
    format!("{digest:x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_default_max_and_per_turn_budget_limits() {
        assert_eq!(validate_budget_limit(None, 0).unwrap(), 2);
        assert_eq!(validate_budget_limit(Some(6), 2).unwrap(), 6);
        assert!(validate_budget_limit(Some(0), 0).is_err());
        assert!(validate_budget_limit(Some(7), 0).is_err());
        assert!(validate_budget_limit(Some(2), 3).is_err());

        assert!(check_can_dispatch(0, 2, 0, 2, false).is_ok());
        assert!(check_can_dispatch(1, 6, 2, 2, false).is_err());
        assert!(check_can_dispatch(2, 2, 0, 2, false).is_err());
        assert!(check_can_dispatch(0, 2, 0, 2, true).is_err());
    }

    #[test]
    fn query_hash_normalizes_whitespace_and_case_but_respects_filters() {
        let a = compute_query_hash("p1", Some(1), "  Rust   2026 ", Some("zh-cn"), Some("month"), 5, false);
        let b = compute_query_hash("p1", Some(1), "rust 2026", Some("zh-cn"), Some("month"), 5, false);
        let c = compute_query_hash("p1", Some(1), "rust 2026", Some("en"), Some("month"), 5, false);
        let d = compute_query_hash("p1", Some(2), "rust 2026", Some("zh-cn"), Some("month"), 5, false);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, d);
    }

    #[test]
    fn budget_snapshot_clamps_turn_cap_and_saturates_remaining() {
        let snap = BudgetSnapshot::new(5, 3, 1, 0);
        assert_eq!(snap.used, 5);
        assert_eq!(snap.limit, 3);
        assert_eq!(snap.remaining, 0);
        assert_eq!(snap.turn_used, 1);
        assert_eq!(snap.turn_cap, 1);
        assert!(snap.unit_label.contains("非账单"));

        let snap = BudgetSnapshot::new(0, 6, 0, 99);
        assert_eq!(snap.remaining, 6);
        assert_eq!(snap.turn_cap, MAX_SEARCHES_PER_TURN);
    }
}
