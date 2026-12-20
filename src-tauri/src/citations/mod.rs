//! Shared citation engine for chat messages, artifacts, version binding, and offline export.

pub mod binding;
pub mod dedup;
pub mod export;
pub mod ids;
pub mod parser;
pub mod url;

pub use crate::contract::{
    CitationLabelGroup, SnippetBasis, SourceBindingView, SourceKind, SourceSnapshot,
    SourceVerificationStatus,
};
pub use ids::{LabelAllocator, LabelGroup};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceSnapshotInput {
    pub kind: SourceKind,
    pub origin_key: Option<String>,
    pub title: String,
    pub safe_url: Option<String>,
    pub canonical_url: Option<String>,
    pub domain: Option<String>,
    pub retrieved_at: i64,
    pub published_at: Option<String>,
    pub provider_id: Option<String>,
    pub provider_display_name: Option<String>,
    pub provider_kind: Option<crate::contract::SearchProviderKind>,
    pub batch_id: Option<String>,
    pub run_id: Option<String>,
    pub query_text: Option<String>,
    pub snippet: String,
    pub snippet_basis: SnippetBasis,
    pub supports_facts: bool,
    pub asset_id: Option<String>,
    pub asset_sha256: Option<String>,
    pub asset_name: Option<String>,
    pub locator: Option<serde_json::Value>,
    pub warnings: Vec<String>,
    pub duplicate_of_source_id: Option<String>,
    pub republication_of_source_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceBindingDraft {
    pub source_id: String,
    pub local_label: String,
    pub label_group: CitationLabelGroup,
    pub position: Option<i64>,
    pub anchor: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevalidationReport {
    pub verified_labels: Vec<String>,
    pub unresolved_labels: Vec<String>,
    pub missing_asset_labels: Vec<String>,
    pub link_lead_labels: Vec<String>,
    pub unreferenced_bound_labels: Vec<String>,
}
