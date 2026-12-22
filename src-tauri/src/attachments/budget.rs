//! Attachment sendability, explicit-slice budget validation, vision gating,
//! search-leak prevention, and immutable citation helpers.
//!
//! Core invariants:
//! - Visibility != sendability: only explicitly selected slices enter model payloads.
//! - Zero silent truncation: exceeding budget fails loudly with narrowing guidance.
//! - Vision gating: never assumes Codex OAuth or custom/gateway channels accept images
//!   without verified evidence.
//! - Attachments NEVER auto-leak into web search queries.

use crate::attachments::limits::{
    DEFAULT_SEND_CHAR_BUDGET, MAX_CITATION_SNIPPET_CHARS, MAX_IMAGE_SEND_BYTES,
    MAX_IMAGE_SEND_TOTAL_BYTES,
};
use crate::attachments::sniff::AssetKind;
use crate::contract::{AppError, AppResult, AuthMode, CapabilityState, Protocol};
use base64::Engine;
use serde::{Deserialize, Serialize};

/// Maximum number of images allowed in a single user message.
pub const MAX_IMAGES_PER_MESSAGE: usize = 6;
/// Anthropic Messages API raw per-image size cap (5 MiB before base64 encoding).
pub const ANTHROPIC_MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;

/// Explicit user-chosen slice within an attachment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SliceSelection {
    TextLines {
        start_line: usize,
        end_line: usize,
    },
    CsvRange {
        row_start: usize,
        row_end: usize,
        col_start: usize,
        col_end: usize,
    },
    PdfPages {
        page_start: usize,
        page_end: usize,
    },
    XlsxRange {
        sheet_index: usize,
        row_start: usize,
        row_end: usize,
        col_start: usize,
        col_end: usize,
    },
    DocxParagraphs {
        para_start: usize,
        para_end: usize,
    },
    ImageFull {
        #[serde(default)]
        detail: Option<String>,
    },
}

/// Immutable source locator stored alongside `source_snapshots`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentLocator {
    pub kind: String,
    #[serde(default)]
    pub page_start: Option<usize>,
    #[serde(default)]
    pub page_end: Option<usize>,
    #[serde(default)]
    pub sheet_index: Option<usize>,
    #[serde(default)]
    pub sheet_name: Option<String>,
    #[serde(default)]
    pub row_start: Option<usize>,
    #[serde(default)]
    pub row_end: Option<usize>,
    #[serde(default)]
    pub col_start: Option<usize>,
    #[serde(default)]
    pub col_end: Option<usize>,
    #[serde(default)]
    pub line_start: Option<usize>,
    #[serde(default)]
    pub line_end: Option<usize>,
    #[serde(default)]
    pub para_start: Option<usize>,
    #[serde(default)]
    pub para_end: Option<usize>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

/// Immutable citation record exported for S0/S1/S4 to bind to messages and artifact_versions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetCitation {
    pub source_id: String,
    pub asset_id: String,
    pub sha256: String,
    pub original_name: String,
    pub asset_kind: AssetKind,
    /// Maps directly to `source_snapshots.kind`: `attachmentPage` or `tableRow`.
    pub source_kind: String,
    /// Maps directly to `source_snapshots.snippet_basis`: `attachmentExcerpt` or `tableRow`.
    pub snippet_basis: String,
    pub locator: AttachmentLocator,
    pub snippet: String,
    pub local_label: String,
    pub warnings: Vec<String>,
}

/// Creates a bounded snippet without splitting UTF-8 code points (for citation metadata only,
/// NEVER used to silently truncate outbound model payload text!).
pub fn make_citation_snippet(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= MAX_CITATION_SNIPPET_CHARS {
        return trimmed.to_owned();
    }
    let mut out: String = trimmed.chars().take(MAX_CITATION_SNIPPET_CHARS).collect();
    out.push('…');
    out
}

pub fn build_citation(
    asset_id: &str,
    sha256: &str,
    original_name: &str,
    asset_kind: AssetKind,
    locator: AttachmentLocator,
    excerpt: &str,
    local_label: &str,
    warnings: Vec<String>,
) -> AssetCitation {
    let is_table = matches!(asset_kind, AssetKind::Csv | AssetKind::Xlsx);
    AssetCitation {
        source_id: uuid::Uuid::now_v7().to_string(),
        asset_id: asset_id.to_owned(),
        sha256: sha256.to_owned(),
        original_name: original_name.to_owned(),
        asset_kind,
        source_kind: if is_table {
            "tableRow".to_owned()
        } else {
            "attachmentPage".to_owned()
        },
        snippet_basis: if is_table {
            "tableRow".to_owned()
        } else {
            "attachmentExcerpt".to_owned()
        },
        locator,
        snippet: make_citation_snippet(excerpt),
        local_label: local_label.to_owned(),
        warnings,
    }
}

/// Target model/channel descriptor used to validate multimodal sending.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionTarget {
    pub protocol: Protocol,
    pub auth_mode: AuthMode,
    #[serde(default)]
    pub preset_id: Option<String>,
    pub base_url: String,
    pub remote_model_id: String,
    /// Optional explicit vision capability state provided by `provider::capabilities` (S5).
    #[serde(default)]
    pub capability_vision: Option<CapabilityState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionDecision {
    pub state: CapabilityState,
    pub allowed: bool,
    pub reason: String,
}

/// Strictly gates whether images may be sent to the target model/channel.
/// Codex OAuth and custom/gateway endpoints default to `Unknown` (BLOCKED) unless
/// explicitly verified by capability evidence.
pub fn evaluate_vision_support(target: &VisionTarget) -> VisionDecision {
    if let Some(explicit) = target.capability_vision {
        return match explicit {
            CapabilityState::Supported if target.auth_mode != AuthMode::CodexOAuth => VisionDecision {
                state: CapabilityState::Supported,
                allowed: true,
                reason: "当前模型通道已确认支持图像输入".to_owned(),
            },
            CapabilityState::Supported => VisionDecision {
                state: CapabilityState::Supported,
                allowed: true,
                reason: "当前订阅通道已通过显式图像能力验证".to_owned(),
            },
            CapabilityState::Unsupported => VisionDecision {
                state: CapabilityState::Unsupported,
                allowed: false,
                reason: "当前模型明确不支持图像输入，请切换支持视觉能力的模型后再发送图片（未声称已读图）".to_owned(),
            },
            CapabilityState::Unknown => VisionDecision {
                state: CapabilityState::Unknown,
                allowed: false,
                reason: if target.auth_mode == AuthMode::CodexOAuth {
                    "ChatGPT / Codex 订阅通道的图像输入协议尚未经验证，为避免误导已阻止发送图片；请切换到已验证视觉能力的官方 API 模型".to_owned()
                } else {
                    "当前模型或自定义端点未验证图像输入能力，已阻止发送图片；请切换到已验证视觉能力的模型".to_owned()
                },
            },
        };
    }

    // Never assume Codex OAuth supports images merely because OpenAI Responses API does.
    if target.auth_mode == AuthMode::CodexOAuth {
        return VisionDecision {
            state: CapabilityState::Unknown,
            allowed: false,
            reason: "ChatGPT / Codex 订阅通道的图像输入能力未验证，请切换到已验证视觉能力的官方 API 模型后再发送图片（绝不假装已读图）".to_owned(),
        };
    }

    let base = target.base_url.trim().trim_end_matches('/').to_ascii_lowercase();
    let model = target
        .remote_model_id
        .trim()
        .strip_prefix("models/")
        .unwrap_or(target.remote_model_id.trim())
        .to_ascii_lowercase();

    let is_official_vision = match (target.preset_id.as_deref(), target.protocol) {
        (Some("openai"), Protocol::OpenAiChat | Protocol::OpenAiResponses)
            if base == "https://api.openai.com/v1" =>
        {
            matches_prefix_or_exact(
                &model,
                &[
                    "gpt-4o",
                    "gpt-4o-mini",
                    "gpt-4.1",
                    "gpt-4.1-mini",
                    "gpt-4.1-nano",
                    "gpt-5",
                    "gpt-5-mini",
                    "gpt-5-nano",
                    "gpt-5.1",
                    "gpt-5.2",
                    "gpt-5.3",
                    "gpt-5.4",
                    "o1",
                    "o1-pro",
                    "o3",
                    "o3-pro",
                    "o4-mini",
                ],
            )
        }
        (Some("anthropic"), Protocol::Anthropic) if base == "https://api.anthropic.com/v1" => {
            matches_prefix_or_exact(
                &model,
                &[
                    "claude-3-7-sonnet",
                    "claude-3.7-sonnet",
                    "claude-sonnet-4",
                    "claude-opus-4",
                    "claude-sonnet-4-5",
                    "claude-sonnet-4.5",
                    "claude-opus-4-5",
                    "claude-opus-4.5",
                    "claude-haiku-4-5",
                    "claude-haiku-4.5",
                    "claude-sonnet-4-6",
                    "claude-sonnet-4.6",
                    "claude-opus-4-6",
                    "claude-opus-4.6",
                ],
            )
        }
        (Some("gemini"), Protocol::Gemini)
            if base == "https://generativelanguage.googleapis.com/v1beta" =>
        {
            matches_prefix_or_exact(
                &model,
                &[
                    "gemini-2.5-pro",
                    "gemini-2.5-flash",
                    "gemini-2.5-flash-lite",
                    "gemini-3-pro",
                    "gemini-3-flash",
                    "gemini-3.0-pro",
                    "gemini-3.0-flash",
                    "gemini-3.1-pro",
                    "gemini-3.1-flash",
                    "gemini-3.1-flash-lite",
                ],
            )
        }
        _ => false,
    };

    if is_official_vision {
        VisionDecision {
            state: CapabilityState::Supported,
            allowed: true,
            reason: "匹配官方 API 已知视觉模型规则".to_owned(),
        }
    } else {
        VisionDecision {
            state: CapabilityState::Unknown,
            allowed: false,
            reason: "当前模型或端点未命中已验证视觉能力规则，已阻止发送图片；请切换到已验证视觉能力的模型".to_owned(),
        }
    }
}

fn matches_prefix_or_exact(model: &str, canonicals: &[&str]) -> bool {
    canonicals.iter().any(|c| {
        if model == *c {
            return true;
        }
        model
            .strip_prefix(c)
            .and_then(|rest| rest.strip_prefix('-'))
            .is_some_and(|suffix| {
                suffix == "latest"
                    || suffix == "preview"
                    || suffix == "exp"
                    || is_date_snapshot(suffix)
                    || suffix.strip_prefix("preview-").is_some_and(is_date_snapshot)
                    || suffix.strip_prefix("exp-").is_some_and(is_date_snapshot)
            })
    })
}

fn is_date_snapshot(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return true;
    }
    if bytes.len() == 5
        && bytes[2] == b'-'
        && bytes[..2].iter().all(u8::is_ascii_digit)
        && bytes[3..5].iter().all(u8::is_ascii_digit)
    {
        return true;
    }
    (bytes.len() == 8 || bytes.len() == 4) && bytes.iter().all(u8::is_ascii_digit)
}

/// Preview entry for one explicitly selected attachment slice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendPreviewItem {
    pub asset_id: String,
    pub original_name: String,
    pub kind: AssetKind,
    pub sha256: String,
    pub is_image: bool,
    pub locator: AttachmentLocator,
    pub text_content: Option<String>,
    pub char_count: usize,
    pub estimated_tokens: usize,
    pub image_bytes: usize,
    pub warnings: Vec<String>,
}

/// Complete send-budget preview shown to the user before sending.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendBudgetPreview {
    pub target_model_id: String,
    pub target_protocol: Protocol,
    pub target_auth_mode: AuthMode,
    pub vision: VisionDecision,
    pub items: Vec<SendPreviewItem>,
    pub total_chars: usize,
    pub budget_chars: usize,
    pub estimated_tokens: usize,
    pub total_image_bytes: usize,
    pub image_budget_bytes: usize,
    pub over_budget: bool,
    pub blocked_reason: Option<String>,
}

/// Conservative token estimate (safe upper bound for mixed CJK/English text).
pub fn estimate_tokens_conservative(chars: usize) -> usize {
    // Chinese/code often averages ~1 token per 1.5 chars; round up conservatively.
    (chars * 2 + 2) / 3
}

/// Evaluates exact selected items against char budget, image size caps, and vision gate.
/// NEVER silently truncates.
pub fn build_send_preview(
    target: &VisionTarget,
    items: Vec<SendPreviewItem>,
    budget_chars: Option<usize>,
) -> SendBudgetPreview {
    let budget = budget_chars.unwrap_or(DEFAULT_SEND_CHAR_BUDGET).max(1);
    let vision = evaluate_vision_support(target);

    let total_chars: usize = items.iter().map(|i| i.char_count).sum();
    let total_image_bytes: usize = items.iter().map(|i| i.image_bytes).sum();
    let image_count = items.iter().filter(|i| i.is_image).count();
    let has_images = image_count > 0;
    let oversized_image = items.iter().find(|i| i.image_bytes > MAX_IMAGE_SEND_BYTES);
    let anthropic_oversized = if target.protocol == Protocol::Anthropic {
        items
            .iter()
            .find(|i| i.is_image && i.image_bytes > ANTHROPIC_MAX_IMAGE_BYTES)
    } else {
        None
    };

    let mut blocked_reason = None;
    let mut over_budget = false;

    if total_chars > budget {
        over_budget = true;
        blocked_reason = Some(format!(
            "所选附件文本共 {total_chars} 字符，超出发送预算 {budget} 字符。请先缩小页码、工作表或行范围后再发送（不会静默截断）。"
        ));
    } else if image_count > MAX_IMAGES_PER_MESSAGE {
        over_budget = true;
        blocked_reason = Some(format!(
            "单条消息最多附加 {MAX_IMAGES_PER_MESSAGE} 张图片（当前 {image_count} 张），请减少图片数量后重试。"
        ));
    } else if total_image_bytes > MAX_IMAGE_SEND_TOTAL_BYTES {
        over_budget = true;
        blocked_reason = Some(format!(
            "所选图片总大小 {:.1} MiB 超出单次发送上限（{} MiB），请减少图片数量后重试。",
            total_image_bytes as f64 / (1024.0 * 1024.0),
            MAX_IMAGE_SEND_TOTAL_BYTES / (1024 * 1024)
        ));
    } else if let Some(img) = oversized_image {
        over_budget = true;
        blocked_reason = Some(format!(
            "图片「{}」（{:.1} MiB）超出单张发送上限（{} MiB）。",
            img.original_name,
            img.image_bytes as f64 / (1024.0 * 1024.0),
            MAX_IMAGE_SEND_BYTES / (1024 * 1024)
        ));
    } else if let Some(img) = anthropic_oversized {
        over_budget = true;
        blocked_reason = Some(format!(
            "图片「{}」（{:.1} MiB）超出 Anthropic 单张图片上限（5 MiB），请压缩或更换较小图片后重试。",
            img.original_name,
            img.image_bytes as f64 / (1024.0 * 1024.0),
        ));
    } else if has_images && !vision.allowed {
        blocked_reason = Some(vision.reason.clone());
    }

    SendBudgetPreview {
        target_model_id: target.remote_model_id.clone(),
        target_protocol: target.protocol,
        target_auth_mode: target.auth_mode,
        vision,
        items,
        total_chars,
        budget_chars: budget,
        estimated_tokens: estimate_tokens_conservative(total_chars),
        total_image_bytes,
        image_budget_bytes: MAX_IMAGE_SEND_TOTAL_BYTES,
        over_budget,
        blocked_reason,
    }
}

/// Validates a preview before constructing outbound provider payloads.
/// Rejects over-budget selections and unverified vision channels explicitly.
pub fn enforce_send_preview(preview: &SendBudgetPreview) -> AppResult<()> {
    if let Some(ref reason) = preview.blocked_reason {
        return Err(AppError::invalid(reason.clone()));
    }
    Ok(())
}

/// Encodes validated raw image bytes to standard base64 for provider wire payloads.
pub fn encode_image_base64(bytes: &[u8]) -> AppResult<String> {
    if bytes.is_empty() {
        return Err(AppError::invalid("图片字节为空"));
    }
    if bytes.len() > MAX_IMAGE_SEND_BYTES {
        return Err(AppError::invalid(format!(
            "单张图片超过发送上限（{} MiB）",
            MAX_IMAGE_SEND_BYTES / (1024 * 1024)
        )));
    }
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// Guard ensuring outbound web search queries never accidentally carry raw attachment text
/// or long verbatim excerpts. Callers should pass exact search query and selected excerpts.
pub fn check_search_query_isolated(query: &str, attachment_excerpts: &[&str]) -> AppResult<()> {
    let q_norm = query.trim().to_lowercase();
    if q_norm.is_empty() {
        return Ok(());
    }
    for excerpt in attachment_excerpts {
        let ex_norm = excerpt.trim().to_lowercase();
        if ex_norm.chars().count() < 16 {
            continue;
        }
        let sample: String = ex_norm.chars().take(32).collect();
        if !sample.is_empty() && q_norm.contains(&sample) {
            return Err(AppError::invalid(
                "安全拦截：联网检索查询包含本地附件正文片段，已阻止外发",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{AuthMode, CapabilityState, Protocol};

    fn target(
        protocol: Protocol,
        auth_mode: AuthMode,
        preset_id: Option<&str>,
        base_url: &str,
        model: &str,
    ) -> VisionTarget {
        VisionTarget {
            protocol,
            auth_mode,
            preset_id: preset_id.map(str::to_owned),
            base_url: base_url.to_owned(),
            remote_model_id: model.to_owned(),
            capability_vision: None,
        }
    }

    fn official_openai(model: &str) -> VisionTarget {
        target(
            Protocol::OpenAiChat,
            AuthMode::ApiKey,
            Some("openai"),
            "https://api.openai.com/v1",
            model,
        )
    }

    #[test]
    fn explicit_vision_capabilities_cover_all_states_and_channels() {
        let mut t = official_openai("gpt-4o");
        t.capability_vision = Some(CapabilityState::Supported);
        let d = evaluate_vision_support(&t);
        assert!(d.allowed);
        assert_eq!(d.state, CapabilityState::Supported);
        assert!(d.reason.contains("已确认支持"));

        t.auth_mode = AuthMode::CodexOAuth;
        let d = evaluate_vision_support(&t);
        assert!(d.allowed);
        assert_eq!(d.state, CapabilityState::Supported);
        assert!(d.reason.contains("订阅通道"));

        t.capability_vision = Some(CapabilityState::Unsupported);
        let d = evaluate_vision_support(&t);
        assert!(!d.allowed);
        assert_eq!(d.state, CapabilityState::Unsupported);
        assert!(d.reason.contains("明确不支持"));

        t.capability_vision = Some(CapabilityState::Unknown);
        let d = evaluate_vision_support(&t);
        assert!(!d.allowed);
        assert_eq!(d.state, CapabilityState::Unknown);
        assert!(d.reason.contains("订阅通道"));

        t.auth_mode = AuthMode::ApiKey;
        let d = evaluate_vision_support(&t);
        assert!(!d.allowed);
        assert_eq!(d.state, CapabilityState::Unknown);
        assert!(d.reason.contains("自定义端点"));
    }

    #[test]
    fn official_rule_matching_handles_exact_suffixes_dates_and_normalization() {
        let cases = [
            "gpt-4o",
            "gpt-4o-latest",
            "gpt-4o-preview",
            "gpt-4o-exp",
            "gpt-4o-2024-08-06",
            "gpt-4o-preview-2024-08-06",
            "gpt-4o-exp-2024-08-06",
            "gpt-4o-12-34",
            "gpt-4o-20241231",
            "gpt-4o-2024",
            "gpt-5.4",
            "o4-mini",
            "models/GPT-4O-PREVIEW",
        ];
        for model in cases {
            let mut t = official_openai(model);
            t.base_url = "  https://API.OPENAI.COM/v1/  ".to_owned();
            let d = evaluate_vision_support(&t);
            assert!(d.allowed, "model {model} should be supported: {}", d.reason);
            assert_eq!(d.state, CapabilityState::Supported);
        }

        for model in [
            "gpt-4o-unknown",
            "gpt-4o-2024-1-1",
            "gpt-4o-2024-13",
            "gpt-4o-123",
            "gpt-3.5-turbo",
            "claude-sonnet-4",
        ] {
            let t = official_openai(model);
            let d = evaluate_vision_support(&t);
            assert!(!d.allowed, "model {model} must not match openai rule");
            assert_eq!(d.state, CapabilityState::Unknown);
        }

        // Wrong protocol/base/preset combos fall through without matching.
        let wrong_proto = target(
            Protocol::OpenAiResponses,
            AuthMode::ApiKey,
            Some("openai"),
            "https://api.openai.com/v1",
            "gpt-4o",
        );
        assert!(evaluate_vision_support(&wrong_proto).allowed);
        let wrong_base = target(
            Protocol::OpenAiChat,
            AuthMode::ApiKey,
            Some("openai"),
            "https://proxy.example/v1",
            "gpt-4o",
        );
        assert!(!evaluate_vision_support(&wrong_base).allowed);
        let wrong_preset = target(
            Protocol::OpenAiChat,
            AuthMode::ApiKey,
            Some("custom"),
            "https://api.openai.com/v1",
            "gpt-4o",
        );
        assert!(!evaluate_vision_support(&wrong_preset).allowed);
        let no_preset = target(
            Protocol::Anthropic,
            AuthMode::ApiKey,
            None,
            "https://api.anthropic.com/v1",
            "claude-sonnet-4",
        );
        assert!(!evaluate_vision_support(&no_preset).allowed);
    }

    #[test]
    fn official_anthropic_and_gemini_rules_match_and_reject() {
        let anthropic = target(
            Protocol::Anthropic,
            AuthMode::ApiKey,
            Some("anthropic"),
            "https://api.anthropic.com/v1",
            "claude-sonnet-4-5-20250929",
        );
        let d = evaluate_vision_support(&anthropic);
        assert!(d.allowed);
        assert!(d.reason.contains("官方 API"));

        let anthropic_exact = target(
            Protocol::Anthropic,
            AuthMode::ApiKey,
            Some("anthropic"),
            "https://api.anthropic.com/v1/",
            "models/claude-3-7-sonnet",
        );
        assert!(evaluate_vision_support(&anthropic_exact).allowed);

        let anthropic_reject = target(
            Protocol::Anthropic,
            AuthMode::ApiKey,
            Some("anthropic"),
            "https://api.anthropic.com/v1",
            "claude-unknown",
        );
        assert!(!evaluate_vision_support(&anthropic_reject).allowed);

        let gemini = target(
            Protocol::Gemini,
            AuthMode::ApiKey,
            Some("gemini"),
            "https://generativelanguage.googleapis.com/v1beta",
            "gemini-2.5-pro",
        );
        let d = evaluate_vision_support(&gemini);
        assert!(d.allowed);
        assert_eq!(d.state, CapabilityState::Supported);

        let gemini_preview = target(
            Protocol::Gemini,
            AuthMode::ApiKey,
            Some("gemini"),
            "https://generativelanguage.googleapis.com/v1beta/",
            "gemini-3.1-flash-lite-preview",
        );
        assert!(evaluate_vision_support(&gemini_preview).allowed);

        let gemini_reject = target(
            Protocol::Gemini,
            AuthMode::ApiKey,
            Some("gemini"),
            "https://generativelanguage.googleapis.com/v1beta",
            "gemini-1.0-pro",
        );
        assert!(!evaluate_vision_support(&gemini_reject).allowed);
    }

    fn image_item(name: &str, bytes: usize) -> SendPreviewItem {
        SendPreviewItem {
            asset_id: format!("id-{name}"),
            original_name: name.to_owned(),
            kind: AssetKind::Png,
            sha256: "a".repeat(64),
            is_image: true,
            locator: AttachmentLocator {
                kind: "png".to_owned(),
                page_start: None,
                page_end: None,
                sheet_index: None,
                sheet_name: None,
                row_start: None,
                row_end: None,
                col_start: None,
                col_end: None,
                line_start: None,
                line_end: None,
                para_start: None,
                para_end: None,
                width: Some(10),
                height: Some(10),
            },
            text_content: None,
            char_count: 0,
            estimated_tokens: 0,
            image_bytes: bytes,
            warnings: Vec::new(),
        }
    }

    fn text_item(chars: usize) -> SendPreviewItem {
        SendPreviewItem {
            asset_id: "text".to_owned(),
            original_name: "a.txt".to_owned(),
            kind: AssetKind::Text,
            sha256: "b".repeat(64),
            is_image: false,
            locator: AttachmentLocator {
                kind: "text".to_owned(),
                page_start: None,
                page_end: None,
                sheet_index: None,
                sheet_name: None,
                row_start: None,
                row_end: None,
                col_start: None,
                col_end: None,
                line_start: Some(1),
                line_end: Some(1),
                para_start: None,
                para_end: None,
                width: None,
                height: None,
            },
            text_content: Some("x".repeat(chars)),
            char_count: chars,
            estimated_tokens: estimate_tokens_conservative(chars),
            image_bytes: 0,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn send_preview_enforces_image_count_total_single_and_anthropic_caps() {
        let stored = official_openai("gpt-4o");
        // 7 images exceeds MAX_IMAGES_PER_MESSAGE.
        let items = (0..MAX_IMAGES_PER_MESSAGE + 1)
            .map(|i| image_item(&format!("i{i}"), 16))
            .collect();
        let preview = build_send_preview(&stored, items, None);
        assert!(preview.over_budget);
        assert!(preview.blocked_reason.as_deref().unwrap().contains("最多附加"));
        assert!(enforce_send_preview(&preview).is_err());

        // More than 20 MiB total image bytes (3 x 7 MiB).
        let items = (0..3)
            .map(|i| image_item(&format!("t{i}"), 7 * 1024 * 1024))
            .collect();
        let preview = build_send_preview(&stored, items, None);
        assert!(preview.over_budget);
        assert!(preview
            .blocked_reason
            .as_deref()
            .unwrap()
            .contains("总大小"));

        // Single image above 10 MiB.
        let preview = build_send_preview(&stored, vec![image_item("big", MAX_IMAGE_SEND_BYTES + 1)], None);
        assert!(preview.over_budget);
        assert!(preview
            .blocked_reason
            .as_deref()
            .unwrap()
            .contains("单张发送上限"));

        // Anthropic 5 MiB image cap (under the generic 10 MiB cap).
        let anthropic = target(
            Protocol::Anthropic,
            AuthMode::ApiKey,
            Some("anthropic"),
            "https://api.anthropic.com/v1",
            "claude-sonnet-4",
        );
        let preview = build_send_preview(
            &anthropic,
            vec![image_item("a", ANTHROPIC_MAX_IMAGE_BYTES + 1)],
            None,
        );
        assert!(preview.over_budget);
        assert!(preview
            .blocked_reason
            .as_deref()
            .unwrap()
            .contains("Anthropic"));
    }

    #[test]
    fn send_preview_blocks_unverified_vision_only_when_images_selected() {
        let custom = target(
            Protocol::OpenAiChat,
            AuthMode::ApiKey,
            None,
            "https://gateway.example/v1",
            "gpt-4o",
        );
        let preview = build_send_preview(&custom, vec![image_item("x", 100)], None);
        assert!(!preview.over_budget);
        assert!(preview.blocked_reason.is_some());
        assert!(!preview.vision.allowed);
        assert!(enforce_send_preview(&preview).is_err());

        // Text-only selection is allowed even on unverified channels, and enforce passes.
        let preview = build_send_preview(&custom, vec![text_item(10)], None);
        assert!(!preview.over_budget);
        assert!(preview.blocked_reason.is_none());
        assert!(enforce_send_preview(&preview).is_ok());
        assert_eq!(preview.budget_chars, DEFAULT_SEND_CHAR_BUDGET);
        assert_eq!(preview.image_budget_bytes, MAX_IMAGE_SEND_TOTAL_BYTES);
    }

    #[test]
    fn image_encoding_and_search_isolation_guards() {
        assert!(encode_image_base64(b"").is_err());
        let oversized = vec![0u8; MAX_IMAGE_SEND_BYTES + 1];
        assert!(encode_image_base64(&oversized).is_err());
        assert_eq!(encode_image_base64(b"hello").unwrap(), "aGVsbG8=");

        assert!(check_search_query_isolated("   ", &["a sufficiently long excerpt"]).is_ok());
        assert!(check_search_query_isolated("short", &["tiny"]).is_ok());
        assert!(check_search_query_isolated(
            "unrelated query",
            &["this excerpt is definitely long enough"]
        )
        .is_ok());
        assert!(check_search_query_isolated(
            "prefix THIS EXCERPT IS DEFINITELY long enough suffix",
            &["this excerpt is definitely long enough"]
        )
        .is_err());
    }

    #[test]
    fn citations_and_snippets_cover_short_long_and_non_table_kinds() {
        assert_eq!(make_citation_snippet("  short  "), "short");
        let long = "字".repeat(MAX_CITATION_SNIPPET_CHARS + 20);
        let snippet = make_citation_snippet(&long);
        assert_eq!(snippet.chars().count(), MAX_CITATION_SNIPPET_CHARS + 1);
        assert!(snippet.ends_with('…'));

        let locator = AttachmentLocator {
            kind: "pdf".to_owned(),
            page_start: Some(1),
            page_end: Some(2),
            sheet_index: None,
            sheet_name: None,
            row_start: None,
            row_end: None,
            col_start: None,
            col_end: None,
            line_start: None,
            line_end: None,
            para_start: None,
            para_end: None,
            width: None,
            height: None,
        };
        let cit = build_citation(
            "asset-pdf",
            &"c".repeat(64),
            "doc.pdf",
            AssetKind::Pdf,
            locator.clone(),
            "pdf excerpt",
            "F1",
            vec!["w".to_owned()],
        );
        assert_eq!(cit.source_kind, "attachmentPage");
        assert_eq!(cit.snippet_basis, "attachmentExcerpt");
        assert_eq!(cit.locator, locator);
        assert_eq!(cit.warnings, vec!["w".to_owned()]);

        let docx_locator = AttachmentLocator {
            kind: "docx".to_owned(),
            ..locator
        };
        let cit = build_citation(
            "asset-docx",
            &"d".repeat(64),
            "doc.docx",
            AssetKind::Docx,
            docx_locator,
            "docx excerpt",
            "F2",
            vec![],
        );
        assert_eq!(cit.source_kind, "attachmentPage");
    }
}
