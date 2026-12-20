//! Offline citation export helpers (Markdown footnotes, JSON source manifest, PNG attribution).
//! Never fetches remote URLs; unknown markers are explicitly exported as "来源待核实".

use super::parser::{unique_referenced_labels, UNVERIFIED_LABEL_TEXT};
use super::{SnippetBasis, SourceBindingView, SourceKind, SourceVerificationStatus};
use serde::Serialize;
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedSourceManifest {
    pub entity_kind: String,
    pub entity_id: String,
    pub version_id: Option<String>,
    pub attribution_note: String,
    pub sources: Vec<ExportedSourceEntry>,
    pub unverified_labels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedSourceEntry {
    pub local_label: String,
    pub source_id: String,
    pub kind: SourceKind,
    pub title: String,
    pub safe_url: Option<String>,
    pub canonical_url: Option<String>,
    pub domain: Option<String>,
    pub published_at: Option<String>,
    pub retrieved_at: i64,
    pub provider_display_name: Option<String>,
    pub snippet_basis: SnippetBasis,
    pub supports_facts: bool,
    pub verification_status: SourceVerificationStatus,
    pub snippet: String,
    pub asset_name: Option<String>,
    pub asset_sha256: Option<String>,
    pub locator: Option<serde_json::Value>,
    pub warnings: Vec<String>,
}

fn find_unverified_labels(content: &str, sources: &[SourceBindingView]) -> Vec<String> {
    let bound: HashSet<&str> = sources.iter().map(|s| s.local_label.as_str()).collect();
    unique_referenced_labels(content)
        .into_iter()
        .filter(|label| !bound.contains(label.as_str()))
        .collect()
}

fn basis_label_zh(basis: SnippetBasis) -> &'static str {
    match basis {
        SnippetBasis::SearchSnippet => "根据搜索摘要",
        SnippetBasis::WebPageBody => "已读取网页正文",
        SnippetBasis::LinkLeadOnly => "仅链接线索（无摘要，不作为事实支撑）",
        SnippetBasis::AttachmentExcerpt => "本地附件摘录",
        SnippetBasis::TableRow => "本地表格数据",
        SnippetBasis::ManualEntry => "手动附加来源",
    }
}

/// Appends a readable Markdown footnotes section matching only bound sources and flagging
/// unknown markers as `来源待核实` without fabricating any URL.
pub fn to_markdown_footnotes(content: &str, sources: &[SourceBindingView]) -> String {
    let unverified = find_unverified_labels(content, sources);
    if sources.is_empty() && unverified.is_empty() {
        return content.to_owned();
    }
    let mut out = String::from(content.trim_end());
    out.push_str("\n\n## 来源\n");
    for s in sources {
        let snap = &s.snapshot;
        let date = snap.published_at.as_deref().unwrap_or("日期未知");
        let basis = basis_label_zh(snap.snippet_basis);
        let provider = snap
            .provider_display_name
            .as_deref()
            .filter(|p| !p.is_empty())
            .unwrap_or("本地");
        let title = snap.title.replace(['\r', '\n'], " ");
        out.push_str(&format!(
            "\n- **[{}]** {}（{} · {} · {}）",
            s.local_label, title, provider, date, basis
        ));
        if let Some(ref url) = snap.safe_url {
            out.push_str(&format!(" — <{url}>"));
        } else if let Some(ref name) = snap.asset_name {
            let loc = snap
                .locator
                .as_ref()
                .map(|v| v.to_string())
                .unwrap_or_default();
            out.push_str(&format!(" — 附件：{name}"));
            if !loc.is_empty() {
                out.push_str(&format!(" `{loc}`"));
            }
        }
        if s.verification_status == SourceVerificationStatus::AssetMissing {
            out.push_str(" [原附件已移除，保留快照哈希]");
        }
        if snap.republication_of_source_id.is_some() {
            out.push_str(" [可能转载]");
        }
        if snap.warnings.iter().any(|w| w == "truncated") {
            out.push_str(" [摘要已截断]");
        }
    }
    for label in unverified {
        out.push_str(&format!(
            "\n- **[{label}]** {UNVERIFIED_LABEL_TEXT}（未找到绑定快照，未生成链接）"
        ));
    }
    out.push('\n');
    out
}

/// Builds a permitted offline JSON source manifest (no secrets, no raw HTTP responses).
pub fn to_json_manifest(
    entity_kind: &str,
    entity_id: &str,
    version_id: Option<&str>,
    content: &str,
    sources: &[SourceBindingView],
) -> ExportedSourceManifest {
    let unverified_labels = find_unverified_labels(content, sources);
    let entries = sources
        .iter()
        .map(|s| ExportedSourceEntry {
            local_label: s.local_label.clone(),
            source_id: s.snapshot.id.clone(),
            kind: s.snapshot.kind,
            title: s.snapshot.title.clone(),
            safe_url: s.snapshot.safe_url.clone(),
            canonical_url: s.snapshot.canonical_url.clone(),
            domain: s.snapshot.domain.clone(),
            published_at: s.snapshot.published_at.clone(),
            retrieved_at: s.snapshot.retrieved_at,
            provider_display_name: s.snapshot.provider_display_name.clone(),
            snippet_basis: s.snapshot.snippet_basis,
            supports_facts: s.snapshot.supports_facts,
            verification_status: s.verification_status,
            snippet: s.snapshot.snippet.clone(),
            asset_name: s.snapshot.asset_name.clone(),
            asset_sha256: s.snapshot.asset_sha256.clone(),
            locator: s.snapshot.locator.clone(),
            warnings: s.snapshot.warnings.clone(),
        })
        .collect();
    let has_web_body = sources
        .iter()
        .any(|s| s.snapshot.snippet_basis == SnippetBasis::WebPageBody);
    let attribution_note = if has_web_body {
        "来源区分搜索摘要与已读取网页正文（网页内容视为不可信数据）；未知编号标注为来源待核实。"
    } else {
        "网页结果均依据搜索摘要记录（未抓取全文）；未知编号标注为来源待核实。"
    };
    ExportedSourceManifest {
        entity_kind: entity_kind.to_owned(),
        entity_id: entity_id.to_owned(),
        version_id: version_id.map(str::to_owned),
        attribution_note: attribution_note.to_owned(),
        sources: entries,
        unverified_labels,
    }
}

/// Standalone attribution summary suitable for PNG sidecar export.
pub fn to_png_attribution_summary(
    title: &str,
    content: &str,
    sources: &[SourceBindingView],
) -> String {
    let unverified = find_unverified_labels(content, sources);
    let has_web_body = sources
        .iter()
        .any(|s| s.snapshot.snippet_basis == SnippetBasis::WebPageBody);
    let note = if has_web_body {
        "说明：来源区分搜索摘要与已读取网页正文。"
    } else {
        "说明：网页证据均根据搜索摘要记录，未抓取全文。"
    };
    let mut lines = vec![format!("来源说明：{title}"), note.to_owned()];
    for s in sources {
        let snap = &s.snapshot;
        let date = snap.published_at.as_deref().unwrap_or("日期未知");
        let basis = basis_label_zh(snap.snippet_basis);
        let origin = snap
            .domain
            .as_deref()
            .or(snap.asset_name.as_deref())
            .unwrap_or("未知来源");
        let mut line = format!(
            "[{}] {} ({}, {}, {})",
            s.local_label, snap.title, origin, date, basis
        );
        if s.verification_status == SourceVerificationStatus::AssetMissing {
            line.push_str(" [原附件已移除]");
        }
        lines.push(line);
    }
    for label in unverified {
        lines.push(format!("[{label}] {UNVERIFIED_LABEL_TEXT}"));
    }
    lines.join("\n")
}
