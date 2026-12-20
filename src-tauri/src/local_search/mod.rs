//! Offline local search (FTS5 trigram + bounded CJK/fallback scan) and Artifact library.

pub mod cancel;
pub mod index;
pub mod library;
pub mod probe;
pub mod query;

pub use cancel::SearchCancelRegistry;
pub use index::{
    capability_info, delete_artifact, delete_conversation, delete_message, ensure_index,
    rebuild_all, sync_conversation_project, sync_project_removed, upsert_artifact,
    upsert_message,
};
pub use library::{copy_artifact_to_conversation, list_artifacts};
pub use query::search;

#[cfg(test)]
mod tests;
