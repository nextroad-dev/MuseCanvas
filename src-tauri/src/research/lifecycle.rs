//! Staged research lifecycle definitions and strict transition guards.

pub use crate::contract::ResearchStage;
use crate::contract::{AppError, AppResult};
use serde::{Deserialize, Serialize};

pub const DEFAULT_RESEARCH_BUDGET: u32 = 2;
pub const MAX_RESEARCH_BUDGET: u32 = 6;
pub const MAX_SEARCHES_PER_TURN: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResearchMode {
    Manual,
    Model,
    Research,
}

impl ResearchMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Model => "model",
            Self::Research => "research",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "manual" => Some(Self::Manual),
            "model" => Some(Self::Model),
            "research" => Some(Self::Research),
            _ => None,
        }
    }
}

pub fn is_terminal_stage(stage: ResearchStage) -> bool {
    matches!(
        stage,
        ResearchStage::Completed
            | ResearchStage::Rejected
            | ResearchStage::Cancelled
            | ResearchStage::Partial
            | ResearchStage::Failed
    )
}

pub fn can_transition(from: ResearchStage, to: ResearchStage) -> bool {
    if from == to && !is_terminal_stage(from) {
        return true;
    }
    match from {
        ResearchStage::Draft => matches!(
            to,
            ResearchStage::AwaitingConfirm | ResearchStage::Rejected | ResearchStage::Cancelled
        ),
        ResearchStage::AwaitingConfirm => matches!(
            to,
            ResearchStage::Searching
                | ResearchStage::Synthesizing
                | ResearchStage::Generating
                | ResearchStage::Rejected
                | ResearchStage::Cancelled
        ),
        ResearchStage::Searching => matches!(
            to,
            ResearchStage::AwaitingConfirm
                | ResearchStage::Searching
                | ResearchStage::Synthesizing
                | ResearchStage::Partial
                | ResearchStage::Cancelled
                | ResearchStage::Failed
        ),
        ResearchStage::Synthesizing => matches!(
            to,
            ResearchStage::AwaitingConfirm
                | ResearchStage::Generating
                | ResearchStage::Partial
                | ResearchStage::Cancelled
                | ResearchStage::Failed
        ),
        ResearchStage::Generating => matches!(
            to,
            ResearchStage::Completed
                | ResearchStage::Partial
                | ResearchStage::Cancelled
                | ResearchStage::Failed
        ),
        ResearchStage::Completed
        | ResearchStage::Rejected
        | ResearchStage::Cancelled
        | ResearchStage::Partial
        | ResearchStage::Failed => false,
    }
}

pub fn ensure_transition(from: ResearchStage, to: ResearchStage) -> AppResult<()> {
    if can_transition(from, to) {
        Ok(())
    } else {
        Err(AppError::invalid(format!(
            "research stage cannot transition from {} to {}",
            from.as_str(),
            to.as_str()
        )))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BatchStatus {
    Pending,
    Approved,
    Running,
    Completed,
    Reused,
    Rejected,
    Cancelled,
    Failed,
    Timeout,
}

impl BatchStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Reused => "reused",
            Self::Rejected => "rejected",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
            Self::Timeout => "timeout",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "approved" => Some(Self::Approved),
            "running" => Some(Self::Running),
            "completed" => Some(Self::Completed),
            "reused" => Some(Self::Reused),
            "rejected" => Some(Self::Rejected),
            "cancelled" => Some(Self::Cancelled),
            "failed" => Some(Self::Failed),
            "timeout" => Some(Self::Timeout),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_valid_stage_transitions_and_locks_terminal_states() {
        assert!(can_transition(ResearchStage::Draft, ResearchStage::AwaitingConfirm));
        assert!(!can_transition(ResearchStage::Draft, ResearchStage::Searching));
        assert!(can_transition(ResearchStage::AwaitingConfirm, ResearchStage::Searching));
        assert!(can_transition(ResearchStage::Searching, ResearchStage::Synthesizing));
        assert!(can_transition(ResearchStage::Synthesizing, ResearchStage::Generating));
        assert!(can_transition(ResearchStage::Generating, ResearchStage::Completed));
        assert!(can_transition(ResearchStage::Searching, ResearchStage::Partial));
        assert!(!can_transition(ResearchStage::Completed, ResearchStage::Searching));
        assert!(!can_transition(ResearchStage::Rejected, ResearchStage::Searching));
        assert!(!can_transition(ResearchStage::Cancelled, ResearchStage::AwaitingConfirm));
    }
}
