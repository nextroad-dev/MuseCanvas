//! Staged web research lifecycle, request-count budget ledger, idempotency, and snapshot persistence.

pub mod budget;
pub mod lifecycle;
pub mod repo;
pub mod runner;

pub use budget::{check_can_dispatch, compute_query_hash, validate_budget_limit, BudgetSnapshot};
pub use lifecycle::{
    can_transition, ensure_transition, is_terminal_stage, BatchStatus, ResearchMode, ResearchStage,
    DEFAULT_RESEARCH_BUDGET, MAX_RESEARCH_BUDGET, MAX_SEARCHES_PER_TURN,
};
pub use repo::{
    begin_batch_dispatch, confirm_resume, create_run, finish_batch, get_batch, get_run,
    get_run_detail, list_batches, list_runs_for_conversation, pause_active_runs_for_restart,
    persist_search_result_snapshots, record_unbilled_batch, to_binding_drafts, transition_stage,
    update_budget_limit, CreateRunInput, DispatchBatchInput, DispatchOutcome,
};

#[cfg(test)]
mod tests;
