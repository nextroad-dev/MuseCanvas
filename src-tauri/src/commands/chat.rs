//! Chat commands. Streaming happens on a spawned task; the command returns ids
//! immediately and events flow over `on_event`. See [`crate::runtime`].

use crate::auth::codex::{self, CodexOAuthConfig};
use crate::commands::attachment::SendPreviewSliceInput;
use crate::commands::web_search::resolve_pinned_search_provider;
use crate::contract::{
    ActiveArtifactContext, AppError, AppResult, ArtifactEditTargetRef, AssetKind,
    AttachedSearchSource, AuthMode, ChatEvent, ChatRollbackResult, ChatSendResult,
    ThinkingSetting, ToolApprovalDecision, ToolApprovalPolicy, ToolAvailability,
};
use crate::provider::{adapter_for, ChatRequest, ProviderAdapter, ProviderConfig};
use crate::runtime::{self, PreparedChat};
use crate::tools::web_search::{provider_from_record, PinnedSearchProvider, SearchProvider};
use crate::{repo, AppState};
use rusqlite::Connection;
use std::sync::{Arc, MutexGuard};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};
use tokio_util::sync::CancellationToken;

pub(super) fn lock_db(state: &AppState) -> AppResult<MutexGuard<'_, Connection>> {
    state
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock poisoned"))
}

/// Parses `@[label](kind:id)` inline mentions from user message text (B03).
pub(crate) fn parse_inline_mentions(content: &str) -> Vec<crate::contract::MentionReference> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    while let Some(rel) = content[cursor..].find("@[") {
        let start = cursor + rel;
        let after_bracket = start + 2;
        let Some(close_bracket_rel) = content[after_bracket..].find("](") else {
            break;
        };
        let label = &content[after_bracket..after_bracket + close_bracket_rel];
        let after_paren = after_bracket + close_bracket_rel + 2;
        let Some(close_paren_rel) = content[after_paren..].find(')') else {
            break;
        };
        let spec = &content[after_paren..after_paren + close_paren_rel];
        cursor = after_paren + close_paren_rel + 1;
        if let Some((kind_str, id_part)) = spec.split_once(':') {
            let kind = match kind_str.trim() {
                "artifactVersion" => Some(crate::contract::MentionKind::ArtifactVersion),
                "file" => Some(crate::contract::MentionKind::File),
                "conversation" => Some(crate::contract::MentionKind::Conversation),
                "project" => Some(crate::contract::MentionKind::Project),
                "message" => Some(crate::contract::MentionKind::Message),
                "source" => Some(crate::contract::MentionKind::Source),
                "memory" => Some(crate::contract::MentionKind::Memory),
                _ => None,
            };
            if let Some(kind) = kind {
                let (id, version_id) = match id_part.split_once('@') {
                    Some((i, v)) => (i.trim().to_owned(), Some(v.trim().to_owned())),
                    None => (id_part.trim().to_owned(), None),
                };
                if !id.is_empty() {
                    out.push(crate::contract::MentionReference {
                        kind,
                        id,
                        version_id,
                        scope: kind_str.trim().to_owned(),
                        excerpt_hash: String::new(),
                        label: label.to_owned(),
                        valid: false,
                        error: None,
                    });
                }
            }
        }
    }
    out
}

#[tauri::command]
pub fn chat_tool_availability(
    state: State<'_, AppState>,
    model_id: String,
    search_provider_id: Option<String>,
    conversation_id: Option<String>,
    web_search_enabled: Option<bool>,
    tool_approval_policy: Option<ToolApprovalPolicy>,
) -> AppResult<ToolAvailability> {
    let conn = lock_db(&state)?;
    let conv = conversation_id
        .as_deref()
        .and_then(|cid| repo::conversation::get(&conn, cid).ok());
    let effective_web_search = web_search_enabled.or_else(|| conv.as_ref().map(|c| c.web_search_enabled));
    let effective_policy = tool_approval_policy.or_else(|| conv.as_ref().map(|c| c.tool_approval_policy));
    let mcp_snap = runtime::mcp_status_snapshot(&conn, &state.mcp, &state.tools)?;
    runtime::resolve_effective_tools_with_options(
        &conn,
        &*state.creds,
        Some(&state.model_meta_cache),
        &state.tools,
        Some(&mcp_snap),
        &model_id,
        search_provider_id.as_deref(),
        effective_web_search,
        effective_policy,
    )
}

pub(super) async fn ensure_oauth_if_needed(state: &AppState, model_id: &str) -> AppResult<Option<String>> {
    let oauth_provider_id = {
        let conn = lock_db(state)?;
        let model = repo::model::get(&conn, model_id)?;
        let provider = repo::provider::get(&conn, &model.provider_id)?;
        runtime::ensure_outbound_allowed(&conn, &provider.base_url, "model", None, None)?;
        if provider.auth_mode == AuthMode::CodexOAuth {
            runtime::ensure_outbound_allowed(&conn, "auth.openai.com", "oauth", None, None)?;
            Some(provider.id)
        } else {
            None
        }
    };
    if let Some(ref pid) = oauth_provider_id {
        codex::ensure_valid_codex_token(state, &CodexOAuthConfig::default(), pid, false).await?;
    }
    Ok(oauth_provider_id)
}

/// Starts an asynchronous, cancellable ephemeral (zero-persistence) turn directly through
/// the resolved `ProviderAdapter`, storing messages and audit metadata ONLY in memory.
fn start_ephemeral_turn(
    app: AppHandle,
    state: &AppState,
    conversation_id: &str,
    model_id: &str,
    content: &str,
    thinking: Option<ThinkingSetting>,
    on_event: Channel<ChatEvent>,
) -> AppResult<ChatSendResult> {
    let (target, adapter, history) = prepare_ephemeral_turn(state, conversation_id, model_id)?;

    let request_id = repo::new_id();
    let user_message_id = repo::new_id();
    let assistant_message_id = repo::new_id();
    let (req, cancel) = enqueue_ephemeral_user_turn(
        state,
        conversation_id,
        &request_id,
        &user_message_id,
        content,
        thinking,
        &target,
        history,
    );

    let conv_id = conversation_id.to_owned();
    let mid = model_id.to_owned();
    let req_id = request_id.clone();
    let umid = user_message_id.clone();
    let amid = assistant_message_id.clone();
    let dest = target.config.base_url.clone();
    let req_bytes = content.len() as u64;

    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        run_ephemeral_stream(
            state.inner(),
            &conv_id,
            &mid,
            &dest,
            req_bytes,
            &req_id,
            &umid,
            &amid,
            adapter,
            req,
            cancel,
            |ev| {
                let _ = on_event.send(ev);
            },
        )
        .await;
    });

    Ok(ChatSendResult {
        request_id,
        user_message_id,
        assistant_message_id,
    })
}

fn prepare_ephemeral_turn(
    state: &AppState,
    conversation_id: &str,
    model_id: &str,
) -> AppResult<(runtime::ChatTarget, Box<dyn ProviderAdapter>, Vec<crate::contract::Message>)> {
    let conn = lock_db(state)?;
    if repo::settings::is_strict_offline(&conn) || runtime::is_strict_offline_active() {
        crate::commands::workspace_b::record_ephemeral_audit(
            conversation_id,
            crate::contract::OutboundAuditEntry {
                id: repo::new_id(),
                timestamp: repo::now_ms(),
                destination: "blocked-offline".into(),
                category: "model".into(),
                bytes: 0,
                outcome: "blocked_offline".into(),
                conversation_id: Some(conversation_id.to_owned()),
                request_id: None,
            },
        );
        return Err(AppError::new(
            crate::contract::ErrorKind::Network,
            "严格离线模式已开启，已阻止外部网络连接",
        ));
    }
    // Resolve model/provider/credentials read-only (zero SQLite writes for ephemeral)
    let target = runtime::resolve_target(&conn, &*state.creds, model_id)?;
    let adapter = adapter_for(target.config.clone(), state.http.clone())?;
    let history = crate::commands::workspace_b::get_ephemeral_messages(conversation_id)
        .ok_or_else(|| AppError::not_found("临时会话不存在或已关闭"))?;
    Ok((target, adapter, history))
}

#[allow(clippy::too_many_arguments)]
fn enqueue_ephemeral_user_turn(
    state: &AppState,
    conversation_id: &str,
    request_id: &str,
    user_message_id: &str,
    content: &str,
    thinking: Option<ThinkingSetting>,
    target: &runtime::ChatTarget,
    history: Vec<crate::contract::Message>,
) -> (ChatRequest, CancellationToken) {
    let now = repo::now_ms();
    let user_msg = crate::contract::Message {
        id: user_message_id.to_owned(),
        conversation_id: conversation_id.to_owned(),
        role: crate::contract::MessageRole::User,
        content: content.to_owned(),
        reasoning_content: None,
        status: crate::contract::MessageStatus::Done,
        model_id: None,
        usage: None,
        error: None,
        tool_calls: Vec::new(),
        blocks: Vec::new(),
        sources: Vec::new(),
        attachments: Vec::new(),
        project_instruction_revision_id: None,
        project_instruction_revision: None,
        favorite: false,
        parent_message_id: None,
        variant_id: None,
        created_at: now,
    };
    crate::commands::workspace_b::push_ephemeral_message(conversation_id, user_msg);

    let mut provider_messages: Vec<crate::provider::ChatMessage> = history
        .into_iter()
        .map(|m| crate::provider::ChatMessage {
            role: m.role,
            content: m.content,
            tool_call_id: None,
            tool_call_name: None,
            tool_calls: Vec::new(),
            images: Vec::new(),
        })
        .collect();
    provider_messages.push(crate::provider::ChatMessage {
        role: crate::contract::MessageRole::User,
        content: content.to_owned(),
        tool_call_id: None,
        tool_call_name: None,
        tool_calls: Vec::new(),
        images: Vec::new(),
    });

    let req = ChatRequest {
        model: target.model.remote_id.clone(),
        system: None,
        messages: provider_messages,
        tools: Vec::new(),
        max_tokens: None,
        temperature: None,
        thinking,
        reasoning_summary: crate::contract::ReasoningSummaryMode::default(),
    };

    let cancel = CancellationToken::new();
    if let Ok(mut map) = state.inflight.lock() {
        map.insert(request_id.to_owned(), cancel.clone());
    }
    (req, cancel)
}

#[allow(clippy::too_many_arguments)]
async fn run_ephemeral_stream(
    state: &AppState,
    conversation_id: &str,
    model_id: &str,
    destination: &str,
    req_bytes: u64,
    request_id: &str,
    user_message_id: &str,
    assistant_message_id: &str,
    adapter: Box<dyn ProviderAdapter>,
    req: ChatRequest,
    cancel: CancellationToken,
    mut emit: impl FnMut(ChatEvent),
) {
    let mut full_text = String::new();
    let mut reasoning_text = String::new();
    let mut usage = None;
    let stream_res = adapter.stream(req, cancel.clone()).await;
    let mut final_status = crate::contract::MessageStatus::Done;
    let mut final_error: Option<AppError> = None;

    match stream_res {
        Ok(mut stream) => {
            use futures_util::StreamExt;
            while let Some(item) = stream.next().await {
                if cancel.is_cancelled() {
                    final_status = crate::contract::MessageStatus::Cancelled;
                    break;
                }
                match item {
                    Ok(crate::provider::StreamChunk::Delta(delta)) => {
                        full_text.push_str(&delta);
                        emit(ChatEvent::Delta { text: delta });
                    }
                    Ok(crate::provider::StreamChunk::ReasoningDelta(delta)) => {
                        reasoning_text.push_str(&delta);
                        emit(ChatEvent::ReasoningDelta { text: delta });
                    }
                    Ok(crate::provider::StreamChunk::Usage(u)) => {
                        emit(ChatEvent::Usage(u.clone()));
                        usage = Some(u);
                    }
                    Ok(_) => {}
                    Err(e) => {
                        final_status = crate::contract::MessageStatus::Error;
                        final_error = Some(e.clone());
                        emit(ChatEvent::Error { error: e });
                        break;
                    }
                }
            }
        }
        Err(e) => {
            if cancel.is_cancelled() {
                final_status = crate::contract::MessageStatus::Cancelled;
            } else {
                final_status = crate::contract::MessageStatus::Error;
                final_error = Some(e.clone());
                emit(ChatEvent::Error { error: e });
            }
        }
    }

    if let Ok(mut map) = state.inflight.lock() {
        map.remove(request_id);
    }

    if final_status == crate::contract::MessageStatus::Done
        || final_status == crate::contract::MessageStatus::Cancelled
    {
        emit(ChatEvent::Done);
    }

    // Memory-only audit entry for ephemeral sessions (never writes SQLite)
    crate::commands::workspace_b::record_ephemeral_audit(
        conversation_id,
        crate::contract::OutboundAuditEntry {
            id: repo::new_id(),
            timestamp: repo::now_ms(),
            destination: destination.to_owned(),
            category: "model".into(),
            bytes: req_bytes.saturating_add(full_text.len() as u64),
            outcome: match final_status {
                crate::contract::MessageStatus::Done => "allowed".into(),
                crate::contract::MessageStatus::Cancelled => "cancelled".into(),
                _ => "error".into(),
            },
            conversation_id: Some(conversation_id.to_owned()),
            request_id: Some(request_id.to_owned()),
        },
    );

    let assistant_msg = crate::contract::Message {
        id: assistant_message_id.to_owned(),
        conversation_id: conversation_id.to_owned(),
        role: crate::contract::MessageRole::Assistant,
        content: full_text,
        reasoning_content: if reasoning_text.is_empty() {
            None
        } else {
            Some(reasoning_text)
        },
        status: final_status,
        model_id: Some(model_id.to_owned()),
        usage,
        error: final_error,
        tool_calls: Vec::new(),
        blocks: Vec::new(),
        sources: Vec::new(),
        attachments: Vec::new(),
        project_instruction_revision_id: None,
        project_instruction_revision: None,
        favorite: false,
        parent_message_id: Some(user_message_id.to_owned()),
        variant_id: None,
        created_at: repo::now_ms(),
    };
    crate::commands::workspace_b::push_ephemeral_message(conversation_id, assistant_msg);
}

/// Streams a single ephemeral (zero-persistence) turn directly through the resolved
/// `ProviderAdapter`, storing messages and audit metadata ONLY in memory (awaitable helper for tests).
#[cfg(test)]
pub(crate) async fn execute_ephemeral_turn(
    state: &AppState,
    conversation_id: &str,
    model_id: &str,
    content: &str,
    thinking: Option<ThinkingSetting>,
    emit: impl FnMut(ChatEvent),
) -> AppResult<ChatSendResult> {
    let (target, adapter, history) = prepare_ephemeral_turn(state, conversation_id, model_id)?;
    let request_id = repo::new_id();
    let user_message_id = repo::new_id();
    let assistant_message_id = repo::new_id();
    let (req, cancel) = enqueue_ephemeral_user_turn(
        state,
        conversation_id,
        &request_id,
        &user_message_id,
        content,
        thinking,
        &target,
        history,
    );
    run_ephemeral_stream(
        state,
        conversation_id,
        model_id,
        &target.config.base_url,
        content.len() as u64,
        &request_id,
        &user_message_id,
        &assistant_message_id,
        adapter,
        req,
        cancel,
        emit,
    )
    .await;
    Ok(ChatSendResult {
        request_id,
        user_message_id,
        assistant_message_id,
    })
}

pub(crate) struct PreparedTurnAttachments {
    pub(crate) context_notes: Vec<String>,
    excerpt_guards: Vec<String>,
    image_parts: Vec<crate::provider::ImagePart>,
    kept_attachments: Vec<SendPreviewSliceInput>,
}

/// Validates and extracts project-scoped context assets plus explicitly selected
/// per-message attachment slices/images, enforcing vision and token budgets before
/// any message rows are written or truncated. Shared by `chat_send` and `chat_edit_resend`.
pub(crate) fn prepare_turn_attachments(
    conn: &Connection,
    state: &AppState,
    conversation_id: &str,
    target: &runtime::ChatTarget,
    selected_attachments: &[SendPreviewSliceInput],
) -> AppResult<PreparedTurnAttachments> {
    let model_provider = repo::provider::get(conn, &target.model.provider_id)?;
    let caps = crate::provider::capabilities::for_model_with_caches(
        conn,
        &state.model_meta_cache,
        &target.model.id,
    )?;
    // Strict Project A/B isolation: only confirmed, explicitly selected project assets.
    // Exclude context-plan-excluded attachments/assets from ever entering the request or message.
    let ctx_budget = crate::commands::workspace_b::context_budget_for_model(
        conn,
        conversation_id,
        &target.model.id,
        Some(&state.model_meta_cache),
    )?;
    let ctx_excluded: std::collections::HashSet<String> =
        crate::commands::workspace_b::build_context_plan_with_budget(conn, conversation_id, ctx_budget)?
            .excluded
            .into_iter()
            .collect();
    let project_assets =
        crate::projects::scope::filter_context_project_assets(conn, conversation_id, None)?;
    let mut excerpt_guards: Vec<String> = Vec::new();
    let mut context_notes: Vec<String> = Vec::new();
    let mut image_parts: Vec<crate::provider::ImagePart> = Vec::new();
    let mut kept_attachments: Vec<SendPreviewSliceInput> = Vec::new();
    for asset_ctx in &project_assets {
        if ctx_excluded.contains(&asset_ctx.asset_id)
            || ctx_excluded.contains(&format!("asset:{}", asset_ctx.asset_id))
        {
            continue;
        }
        context_notes.push(format!(
            "[项目资料: {} (sha256={})]",
            asset_ctx.display_name, asset_ctx.sha256
        ));
    }
    if !selected_attachments.is_empty() {
        let vision_target = crate::attachments::budget::VisionTarget {
            protocol: model_provider.protocol,
            auth_mode: model_provider.auth_mode,
            preset_id: model_provider.preset_id.clone(),
            base_url: model_provider.base_url.clone(),
            remote_model_id: target.model.remote_id.clone(),
            capability_vision: Some(caps.vision),
        };
        let mut items = Vec::new();
        for entry in selected_attachments {
            let asset_id = entry.asset_id.trim();
            if ctx_excluded.contains(asset_id)
                || ctx_excluded.contains(&format!("asset:{asset_id}"))
            {
                continue;
            }
            if asset_id.is_empty()
                || asset_id.contains('/')
                || asset_id.contains('\\')
                || asset_id.contains("..")
            {
                return Err(AppError::invalid("无效的附件 ID"));
            }
            let (rec, rel) = crate::repo::asset::get_with_path(conn, asset_id)?;
            crate::repo::asset::validate_conversation_asset_access(
                conn,
                conversation_id,
                asset_id,
            )?;
            if !rec.confirmed {
                return Err(AppError::invalid(format!(
                    "附件「{}」尚未确认，无法发送给模型",
                    rec.original_name
                )));
            }
            let sniff_kind = match rec.kind {
                AssetKind::Image => match rec.mime.as_str() {
                    "image/jpeg" => crate::attachments::sniff::AssetKind::Jpeg,
                    "image/webp" => crate::attachments::sniff::AssetKind::Webp,
                    _ => crate::attachments::sniff::AssetKind::Png,
                },
                AssetKind::Markdown => crate::attachments::sniff::AssetKind::Markdown,
                AssetKind::Csv => crate::attachments::sniff::AssetKind::Csv,
                AssetKind::Pdf => crate::attachments::sniff::AssetKind::Pdf,
                AssetKind::Xlsx => crate::attachments::sniff::AssetKind::Xlsx,
                AssetKind::Docx => crate::attachments::sniff::AssetKind::Docx,
                _ => crate::attachments::sniff::AssetKind::Text,
            };
            let bytes =
                crate::attachments::store::read_object_bytes(&state.data_dir, &rel, &rec.sha256)?;
            let selection = if entry.slice.include_as_image || matches!(rec.kind, AssetKind::Image) {
                crate::attachments::budget::SliceSelection::ImageFull { detail: None }
            } else {
                match sniff_kind {
                    crate::attachments::sniff::AssetKind::Csv => {
                        crate::attachments::budget::SliceSelection::CsvRange {
                            row_start: entry.slice.row_start.unwrap_or(1).max(1) as usize,
                            row_end: entry.slice.row_end.unwrap_or(50).max(1) as usize,
                            col_start: entry.slice.col_start.unwrap_or(1).max(1) as usize,
                            col_end: entry.slice.col_end.unwrap_or(20).max(1) as usize,
                        }
                    }
                    crate::attachments::sniff::AssetKind::Pdf => {
                        crate::attachments::budget::SliceSelection::PdfPages {
                            page_start: entry.slice.page_start.unwrap_or(1).max(1) as usize,
                            page_end: entry.slice.page_end.unwrap_or(5).max(1) as usize,
                        }
                    }
                    crate::attachments::sniff::AssetKind::Xlsx => {
                        let sheet_index = match entry
                            .slice
                            .sheet_name
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            None => 0,
                            Some(target_sheet) => {
                                let prev =
                                    crate::attachments::parse_xlsx::parse_preview(&bytes, 1, None)?;
                                prev.sheets
                                    .iter()
                                    .find(|s| s.name == target_sheet)
                                    .map(|s| s.index)
                                    .or_else(|| {
                                        target_sheet
                                            .parse::<usize>()
                                            .ok()
                                            .filter(|&i| i < prev.sheets.len())
                                    })
                                    .ok_or_else(|| {
                                        AppError::invalid(format!(
                                            "找不到指定的工作表「{target_sheet}」"
                                        ))
                                    })?
                            }
                        };
                        crate::attachments::budget::SliceSelection::XlsxRange {
                            sheet_index,
                            row_start: entry.slice.row_start.unwrap_or(1).max(1) as usize,
                            row_end: entry.slice.row_end.unwrap_or(50).max(1) as usize,
                            col_start: entry.slice.col_start.unwrap_or(1).max(1) as usize,
                            col_end: entry.slice.col_end.unwrap_or(20).max(1) as usize,
                        }
                    }
                    crate::attachments::sniff::AssetKind::Docx => {
                        crate::attachments::budget::SliceSelection::DocxParagraphs {
                            para_start: entry.slice.line_start.unwrap_or(1).max(1) as usize,
                            para_end: entry.slice.line_end.unwrap_or(40).max(1) as usize,
                        }
                    }
                    _ => crate::attachments::budget::SliceSelection::TextLines {
                        start_line: entry.slice.line_start.unwrap_or(1).max(1) as usize,
                        end_line: entry.slice.line_end.unwrap_or(200).max(1) as usize,
                    },
                }
            };
            let extracted = crate::attachments::extract::extract_slice_sync(
                &bytes,
                sniff_kind,
                &rec.original_name,
                &selection,
                None,
            )?;
            let est =
                crate::attachments::budget::estimate_tokens_conservative(extracted.char_count);
            let is_img = matches!(rec.kind, AssetKind::Image) || entry.slice.include_as_image;
            if is_img {
                let b64 = crate::attachments::budget::encode_image_base64(&bytes)?;
                image_parts.push(crate::provider::ImagePart {
                    mime_type: rec.mime.clone(),
                    base64_data: b64,
                    detail: None,
                    asset_id: Some(rec.id.clone()),
                });
            }
            if let Some(ref text) = extracted.text_content {
                excerpt_guards.push(text.clone());
                context_notes.push(format!(
                    "[已选附件: {} (sha256={})]\n{}",
                    rec.original_name, rec.sha256, text
                ));
            }
            kept_attachments.push(SendPreviewSliceInput {
                asset_id: rec.id.clone(),
                slice: entry.slice.clone(),
            });
            items.push(crate::attachments::budget::SendPreviewItem {
                asset_id: rec.id,
                original_name: rec.original_name,
                kind: sniff_kind,
                sha256: rec.sha256,
                is_image: is_img,
                locator: extracted.locator,
                text_content: extracted.text_content,
                char_count: extracted.char_count,
                estimated_tokens: est,
                image_bytes: extracted.image_bytes,
                warnings: extracted.warnings,
            });
        }
        let preview = crate::attachments::budget::build_send_preview(&vision_target, items, None);
        crate::commands::attachment::ensure_send_allowed(&preview)?;
    }
    Ok(PreparedTurnAttachments {
        excerpt_guards,
        context_notes,
        image_parts,
        kept_attachments,
    })
}

/// Returns the exact project-asset + selected-attachment context notes used by real sends,
/// so the redacted preview can be built from the same attachment preparation pipeline.
pub(crate) fn preview_turn_context_notes(
    conn: &Connection,
    state: &AppState,
    conversation_id: &str,
    target: &runtime::ChatTarget,
    selected_attachments: &[SendPreviewSliceInput],
) -> AppResult<Vec<String>> {
    let prepared = prepare_turn_attachments(conn, state, conversation_id, target, selected_attachments)?;
    Ok(prepared.context_notes)
}

/// Inserts the user message (`done`) and an empty assistant message (`streaming`),
/// then streams the reply. `model_id` is the local `models.id`.
/// `edit_target` is the "让 AI 修改" target chosen by the user in the artifact workspace;
/// it is validated before any message rows are written, so a stale target fails cleanly.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn chat_send(
    app: AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    model_id: String,
    content: String,
    thinking: Option<ThinkingSetting>,
    active_artifact: Option<ActiveArtifactContext>,
    sources: Option<Vec<AttachedSearchSource>>,
    search_provider_id: Option<String>,
    attachments: Option<Vec<SendPreviewSliceInput>>,
    tool_approval_policy: Option<ToolApprovalPolicy>,
    web_search_enabled: Option<bool>,
    edit_target: Option<ArtifactEditTargetRef>,
    on_event: Channel<ChatEvent>,
) -> AppResult<ChatSendResult> {
    // Check ephemeral FIRST so ephemeral sessions never write SQLite audit entries or touch DB
    if crate::commands::workspace_b::is_ephemeral_session(&conversation_id) {
        if attachments.as_ref().is_some_and(|a| !a.is_empty())
            || sources.as_ref().is_some_and(|s| !s.is_empty())
            || edit_target.is_some()
        {
            return Err(AppError::invalid(
                "临时会话不支持附件、来源或编辑目标引用，请移除后再发送",
            ));
        }
        return start_ephemeral_turn(
            app,
            &state,
            &conversation_id,
            &model_id,
            &content,
            thinking,
            on_event,
        );
    }
    let oauth_provider_id = ensure_oauth_if_needed(&state, &model_id).await?;
    let selected_attachments = attachments.unwrap_or_default();
    let (prepared, adapter, config, pinned_search, attachment_excerpts, message_images, effective_policy) = {
        let conn = lock_db(&state)?;
        let conv = repo::conversation::get(&conn, &conversation_id)?;
        let effective_policy = tool_approval_policy.unwrap_or(conv.tool_approval_policy);
        let effective_web_search = web_search_enabled.unwrap_or(conv.web_search_enabled);
        let target = runtime::resolve_target(&conn, &*state.creds, &model_id)?;
        let PreparedTurnAttachments {
            excerpt_guards,
            mut context_notes,
            image_parts,
            kept_attachments,
        } = prepare_turn_attachments(&conn, &state, &conversation_id, &target, &selected_attachments)?;
        // B03: Re-verify inline @[label](kind:id[@version]) mentions BEFORE writing message rows or sending
        let inline_mentions = parse_inline_mentions(&content);
        let mut verified_mentions = Vec::new();
        if !inline_mentions.is_empty() {
            let checked = crate::commands::workspace_b::mention_verify_only_inner(
                &conn,
                &state.data_dir,
                &conversation_id,
                inline_mentions,
            )?;
            for m in &checked {
                if !m.valid {
                    return Err(AppError::invalid(format!(
                        "引用「{}」已失权、过期或越界：{}",
                        m.label,
                        m.error.as_deref().unwrap_or("无访问权限")
                    )));
                }
                let excerpt = crate::commands::workspace_b::mention_excerpt_for(
                    &conn,
                    &state.data_dir,
                    &conversation_id,
                    m.kind,
                    &m.id,
                    m.version_id.as_deref(),
                )
                .unwrap_or_else(|_| m.label.clone());
                context_notes.push(format!(
                    "[精确引用 {:?} id={} version={:?} scope={} hash={} 摘录={}]",
                    m.kind, m.id, m.version_id, m.scope, m.excerpt_hash, excerpt
                ));
            }
            verified_mentions = checked;
        }
        let adapter = adapter_for(target.config.clone(), state.http.clone())?;
        let config = target.config.clone();
        let availability = runtime::resolve_effective_tools_with_options(
            &conn,
            &*state.creds,
            Some(&state.model_meta_cache),
            &state.tools,
            None,
            &model_id,
            search_provider_id.as_deref(),
            Some(effective_web_search),
            Some(effective_policy),
        )?;
        let pinned_search = if availability.effective_tools.iter().any(|t| t == "web.search") {
            let pinned = resolve_pinned_search_provider(&conn, search_provider_id.as_deref())?;
            let provider = provider_from_record(&pinned, state.creds.clone())?;
            Some((pinned, provider))
        } else {
            None
        };
        let edit_target_note = match edit_target.as_ref() {
            Some(target) => Some(runtime::resolve_edit_target_note(
                &conn,
                &state.data_dir,
                &conversation_id,
                target,
                &availability.effective_tools,
            )?),
            None => None,
        };
        let attached = sources.unwrap_or_default();
        if content.trim().is_empty() && !image_parts.is_empty() && context_notes.is_empty() {
            context_notes.push("[已附带图片]".to_owned());
        }
        let notes_block = if context_notes.is_empty() {
            None
        } else {
            Some(context_notes.join("\n\n"))
        };
        let mut prepared = runtime::begin_send_with_notes_and_clock(
            &conn,
            &conversation_id,
            &target,
            &content,
            thinking,
            Some(&availability.effective_tools),
            &attached,
            Some(&state.model_meta_cache),
            notes_block.as_deref(),
            state.clock.as_ref(),
        )?;
        // D4: remember the targeted-edit context on the user message so `chat_retry` can
        // re-apply the same note/injection after a failed or cancelled reply. Internal
        // column only (`messages.edit_target_json`); never exposed via the Message contract.
        if let Some(target_ref) = edit_target.as_ref() {
            let serialized = serde_json::to_string(target_ref)
                .map_err(|_| AppError::internal("failed to serialize edit target"))?;
            repo::message::set_edit_target_json(&conn, &prepared.user_message_id, Some(&serialized))?;
        }
        for (idx, entry) in kept_attachments.iter().enumerate() {
            let _ = crate::repo::asset::attach_to_message(
                &conn,
                &prepared.user_message_id,
                &entry.asset_id,
                Some(&format!("F{}", idx + 1)),
                Some(&entry.slice),
                true,
            );
        }
        // Persist verified @-mentions bound to the real user message id (B03).
        if !verified_mentions.is_empty() {
            let mention_now = repo::now_ms();
            for m in &verified_mentions {
                let kind_str = serde_json::to_string(&m.kind)
                    .unwrap_or_else(|_| "\"source\"".into())
                    .trim_matches('"')
                    .to_owned();
                conn.execute(
                    "INSERT INTO message_mentions
                     (id, conversation_id, message_id, kind, target_id, version_id, scope, excerpt_hash, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    rusqlite::params![
                        repo::new_id(),
                        &conversation_id,
                        &prepared.user_message_id,
                        kind_str,
                        &m.id,
                        &m.version_id,
                        &m.scope,
                        &m.excerpt_hash,
                        mention_now,
                    ],
                )?;
            }
        }
        let offered_tools = crate::tools::artifact::with_guide_tool(
            &state.tools,
            prepared.enabled_tools.clone(),
        );
        prepared.request.tools = state.tools.definitions_for(&offered_tools)?;
        prepared.enabled_tools = offered_tools;
        runtime::append_active_artifact_context(
            &conn,
            &mut prepared.request,
            &prepared.conversation_id,
            active_artifact.as_ref(),
            &prepared.enabled_tools,
        );
        if let Some(note) = edit_target_note.as_deref() {
            runtime::append_system_note(&mut prepared.request, note);
        }
        let mut message_images = Vec::new();
        if !image_parts.is_empty() {
            if let Some(user_msg) = prepared
                .request
                .messages
                .iter_mut()
                .rev()
                .find(|m| m.role == crate::contract::MessageRole::User)
            {
                user_msg.images = image_parts;
            } else {
                message_images.push(crate::provider::MessageImages {
                    message_index: prepared.request.messages.len().saturating_sub(1),
                    images: image_parts,
                });
            }
        }
        (
            prepared,
            adapter,
            config,
            pinned_search,
            excerpt_guards,
            message_images,
            effective_policy,
        )
    };
    Ok(start(
        app,
        &state,
        prepared,
        adapter,
        oauth_provider_id.map(|id| (id, config)),
        pinned_search,
        effective_policy,
        attachment_excerpts,
        message_images,
        edit_target,
        on_event,
    ))
}

/// Regenerates a failed/cancelled assistant message in place: deletes it, then streams a
/// new assistant reply to the history up to it. `userMessageId` in the result is the
/// existing preceding user message.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn chat_retry(
    app: AppHandle,
    state: State<'_, AppState>,
    assistant_message_id: String,
    model_id: String,
    thinking: Option<ThinkingSetting>,
    active_artifact: Option<ActiveArtifactContext>,
    search_provider_id: Option<String>,
    tool_approval_policy: Option<ToolApprovalPolicy>,
    web_search_enabled: Option<bool>,
    on_event: Channel<ChatEvent>,
) -> AppResult<ChatSendResult> {
    let oauth_provider_id = ensure_oauth_if_needed(&state, &model_id).await?;
    let (
        prepared,
        adapter,
        config,
        pinned_search,
        effective_policy,
        retry_edit_target,
    ) = {
        let conn = lock_db(&state)?;
        let existing_msg = repo::message::get(&conn, &assistant_message_id)?;
        let conv = repo::conversation::get(&conn, &existing_msg.conversation_id)?;
        let effective_policy = tool_approval_policy.unwrap_or(conv.tool_approval_policy);
        let effective_web_search = web_search_enabled.unwrap_or(conv.web_search_enabled);
        let target = runtime::resolve_target(&conn, &*state.creds, &model_id)?;
        let adapter = adapter_for(target.config.clone(), state.http.clone())?;
        let config = target.config.clone();
        let availability = runtime::resolve_effective_tools_with_options(
            &conn,
            &*state.creds,
            Some(&state.model_meta_cache),
            &state.tools,
            None,
            &model_id,
            search_provider_id.as_deref(),
            Some(effective_web_search),
            Some(effective_policy),
        )?;
        let pinned_search = if availability.effective_tools.iter().any(|t| t == "web.search") {
            let pinned = resolve_pinned_search_provider(&conn, search_provider_id.as_deref())?;
            let provider = provider_from_record(&pinned, state.creds.clone())?;
            Some((pinned, provider))
        } else {
            None
        };
        // D4: when the failed reply answered a targeted-edit request, re-validate the stored
        // target *before* `begin_retry_with_caches` deletes the failed row; a stale target
        // (artifact moved on, fragment changed) must fail cleanly without losing the reply.
        let retry_edit = runtime::resolve_stored_edit_target_note(
            &conn,
            &state.data_dir,
            &assistant_message_id,
            &availability.effective_tools,
        )?;
        let mut prepared = runtime::begin_retry_with_caches_and_clock(
            &conn,
            &assistant_message_id,
            &target,
            thinking,
            Some(&availability.effective_tools),
            Some(&state.model_meta_cache),
            state.clock.as_ref(),
        )?;
        let offered_tools = crate::tools::artifact::with_guide_tool(
            &state.tools,
            prepared.enabled_tools.clone(),
        );
        prepared.request.tools = state.tools.definitions_for(&offered_tools)?;
        prepared.enabled_tools = offered_tools;
        runtime::append_active_artifact_context(
            &conn,
            &mut prepared.request,
            &prepared.conversation_id,
            active_artifact.as_ref(),
            &prepared.enabled_tools,
        );
        let mut retry_edit_target = None;
        if let Some((target_ref, note)) = retry_edit {
            runtime::append_system_note(&mut prepared.request, &note);
            retry_edit_target = Some(target_ref);
        }
        // Reload persisted images attached to the retried user message so multimodal retries
        // keep their visual context on `ChatMessage.images`.
        if let Ok(user_attachments) =
            crate::repo::asset::list_for_message(&conn, &prepared.user_message_id)
        {
            let mut retry_images: Vec<crate::provider::ImagePart> = Vec::new();
            for att in user_attachments {
                if att.selected_for_send && matches!(att.kind, AssetKind::Image) {
                    if let Ok((rec, rel)) = crate::repo::asset::get_with_path(&conn, &att.asset_id) {
                        if let Ok(bytes) = crate::attachments::store::read_object_bytes(
                            &state.data_dir,
                            &rel,
                            &rec.sha256,
                        ) {
                            if let Ok(b64) = crate::attachments::budget::encode_image_base64(&bytes) {
                                retry_images.push(crate::provider::ImagePart {
                                    mime_type: rec.mime,
                                    base64_data: b64,
                                    detail: None,
                                    asset_id: Some(rec.id),
                                });
                            }
                        }
                    }
                }
            }
            if !retry_images.is_empty() {
                if let Some(user_msg) = prepared
                    .request
                    .messages
                    .iter_mut()
                    .rev()
                    .find(|m| m.role == crate::contract::MessageRole::User)
                {
                    user_msg.images = retry_images;
                }
            }
        }
        (
            prepared,
            adapter,
            config,
            pinned_search,
            effective_policy,
            retry_edit_target,
        )
    };
    Ok(start(
        app,
        &state,
        prepared,
        adapter,
        oauth_provider_id.map(|id| (id, config)),
        pinned_search,
        effective_policy,
        Vec::new(),
        Vec::new(),
        retry_edit_target,
        on_event,
    ))
}

/// Rewinds a conversation to right before `user_message_id`, removing that user
/// message and all subsequent messages while returning its content, sources,
/// reusable attachments, and still-valid edit target for composer restoration.
#[tauri::command]
pub fn chat_rollback(
    state: State<'_, AppState>,
    conversation_id: String,
    user_message_id: String,
) -> AppResult<ChatRollbackResult> {
    let conn = lock_db(&state)?;
    runtime::rollback_to_user_message(&conn, &state.data_dir, &conversation_id, &user_message_id)
}

/// Edits `user_message_id` in place, truncates all subsequent messages in the same
/// transaction, preserves its persisted sources/attachments (re-validated against the
/// current model), and streams a fresh assistant reply.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn chat_edit_resend(
    app: AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    user_message_id: String,
    content: String,
    model_id: String,
    thinking: Option<ThinkingSetting>,
    active_artifact: Option<ActiveArtifactContext>,
    search_provider_id: Option<String>,
    tool_approval_policy: Option<ToolApprovalPolicy>,
    web_search_enabled: Option<bool>,
    on_event: Channel<ChatEvent>,
) -> AppResult<ChatSendResult> {
    let oauth_provider_id = ensure_oauth_if_needed(&state, &model_id).await?;
    let (
        prepared,
        adapter,
        config,
        pinned_search,
        attachment_excerpts,
        message_images,
        effective_policy,
        edit_target,
    ) = {
        let conn = lock_db(&state)?;
        let conv = repo::conversation::get(&conn, &conversation_id)?;
        let effective_policy = tool_approval_policy.unwrap_or(conv.tool_approval_policy);
        let effective_web_search = web_search_enabled.unwrap_or(conv.web_search_enabled);
        let target = runtime::resolve_target(&conn, &*state.creds, &model_id)?;

        // Re-extract persisted attachments bound to this user message (both images and text slices).
        let stored_slices: Vec<SendPreviewSliceInput> =
            crate::repo::asset::list_for_message(&conn, &user_message_id)?
                .into_iter()
                .filter(|att| att.selected_for_send)
                .map(|att| SendPreviewSliceInput {
                    asset_id: att.asset_id,
                    slice: att.slice.unwrap_or_default(),
                })
                .collect();
        let PreparedTurnAttachments {
            excerpt_guards,
            mut context_notes,
            image_parts,
            kept_attachments: _,
        } = prepare_turn_attachments(&conn, &state, &conversation_id, &target, &stored_slices)?;

        let adapter = adapter_for(target.config.clone(), state.http.clone())?;
        let config = target.config.clone();
        let availability = runtime::resolve_effective_tools_with_options(
            &conn,
            &*state.creds,
            Some(&state.model_meta_cache),
            &state.tools,
            None,
            &model_id,
            search_provider_id.as_deref(),
            Some(effective_web_search),
            Some(effective_policy),
        )?;
        let pinned_search = if availability.effective_tools.iter().any(|t| t == "web.search") {
            let pinned = resolve_pinned_search_provider(&conn, search_provider_id.as_deref())?;
            let provider = provider_from_record(&pinned, state.creds.clone())?;
            Some((pinned, provider))
        } else {
            None
        };
        let (stored_edit, clear_stale_edit_target) = runtime::resolve_stored_edit_target_note_for_user(
            &conn,
            &state.data_dir,
            &conversation_id,
            &user_message_id,
            &availability.effective_tools,
        )?;
        if content.trim().is_empty() && !image_parts.is_empty() && context_notes.is_empty() {
            context_notes.push("[已附带图片]".to_owned());
        }
        let notes_block = if context_notes.is_empty() {
            None
        } else {
            Some(context_notes.join("\n\n"))
        };
        let mut prepared = runtime::begin_edit_resend_with_notes_and_clock(
            &conn,
            &state.data_dir,
            &conversation_id,
            &user_message_id,
            &target,
            &content,
            thinking,
            Some(&availability.effective_tools),
            Some(&state.model_meta_cache),
            notes_block.as_deref(),
            clear_stale_edit_target,
            state.clock.as_ref(),
        )?;
        let offered_tools = crate::tools::artifact::with_guide_tool(
            &state.tools,
            prepared.enabled_tools.clone(),
        );
        prepared.request.tools = state.tools.definitions_for(&offered_tools)?;
        prepared.enabled_tools = offered_tools;
        runtime::append_active_artifact_context(
            &conn,
            &mut prepared.request,
            &prepared.conversation_id,
            active_artifact.as_ref(),
            &prepared.enabled_tools,
        );
        let mut edit_target = None;
        if let Some((target_ref, note)) = stored_edit {
            runtime::append_system_note(&mut prepared.request, &note);
            edit_target = Some(target_ref);
        }
        let mut message_images = Vec::new();
        if !image_parts.is_empty() {
            if let Some(user_msg) = prepared
                .request
                .messages
                .iter_mut()
                .rev()
                .find(|m| m.role == crate::contract::MessageRole::User)
            {
                user_msg.images = image_parts;
            } else {
                message_images.push(crate::provider::MessageImages {
                    message_index: prepared.request.messages.len().saturating_sub(1),
                    images: image_parts,
                });
            }
        }
        (
            prepared,
            adapter,
            config,
            pinned_search,
            excerpt_guards,
            message_images,
            effective_policy,
            edit_target,
        )
    };
    Ok(start(
        app,
        &state,
        prepared,
        adapter,
        oauth_provider_id.map(|id| (id, config)),
        pinned_search,
        effective_policy,
        attachment_excerpts,
        message_images,
        edit_target,
        on_event,
    ))
}

/// Cancels an in-flight request; unknown ids are a no-op.
#[tauri::command]
pub async fn chat_cancel(state: State<'_, AppState>, request_id: String) -> AppResult<()> {
    let inflight = state
        .inflight
        .lock()
        .map_err(|_| AppError::internal("inflight lock poisoned"))?;
    if let Some(token) = inflight.get(&request_id) {
        token.cancel();
    }
    Ok(())
}

#[tauri::command]
pub async fn chat_approve_tool(
    state: State<'_, AppState>,
    request_id: String,
    call_id: String,
    approval_id: String,
    decision: ToolApprovalDecision,
) -> AppResult<()> {
    state
        .tool_approvals
        .resolve(&request_id, &call_id, &approval_id, decision)
}

/// Registers a cancel token under a new request id and spawns the stream task.
#[allow(clippy::too_many_arguments)]
fn start(
    app: AppHandle,
    state: &AppState,
    prepared: PreparedChat,
    adapter: Box<dyn ProviderAdapter>,
    oauth_ctx: Option<(String, ProviderConfig)>,
    pinned_search: Option<(PinnedSearchProvider, Arc<dyn SearchProvider>)>,
    approval_policy: ToolApprovalPolicy,
    attachment_excerpts: Vec<String>,
    message_images: Vec<crate::provider::MessageImages>,
    edit_target: Option<ArtifactEditTargetRef>,
    on_event: Channel<ChatEvent>,
) -> ChatSendResult {
    let request_id = repo::new_id();
    let cancel = CancellationToken::new();
    let assistant_message_id = prepared.assistant_message_id.clone();
    // Register the message as an active stream *before* exposing the request id in `inflight`:
    // `chat_retry` (via `begin_retry_with_caches` → `is_stream_active`) must never observe a
    // request that is already in flight yet not yet marked active (CR-01, WS-3 cross-review).
    let active_stream = runtime::ActiveStreamGuard::new(&assistant_message_id);
    if let Ok(mut inflight) = state.inflight.lock() {
        inflight.insert(request_id.clone(), cancel.clone());
    }
    let conversation_id = prepared.conversation_id.clone();
    let enabled_tools = prepared.enabled_tools.clone();
    let context_budget_tokens = prepared.context_budget_tokens;
    let (result, request) = prepared.into_result(request_id.clone());
    let fetch_pipeline = state
        .db
        .lock()
        .ok()
        .and_then(|conn| {
            crate::tools::web_fetch_pipeline::ResolvedFetchPipeline::resolve_from_db(
                &conn,
                state.creds.clone(),
            )
            .ok()
        });
    let tool_runtime = (!request.tools.is_empty()).then(|| runtime::ToolRunContext {
        request_id: request_id.clone(),
        conversation_id,
        enabled_tools,
        context_budget_tokens,
        registry: state.tools.clone(),
        approvals: state.tool_approvals.clone(),
        approval_policy,
        pinned_search,
        browser: state.browser.clone(),
        fetch_pipeline,
        db: Some(state.db.clone()),
        attachment_excerpts,
    });
    tauri::async_runtime::spawn(stream_task(
        app,
        request_id,
        assistant_message_id,
        active_stream,
        request,
        message_images,
        tool_runtime,
        adapter,
        oauth_ctx,
        cancel,
        edit_target,
        on_event,
    ));
    result
}

/// Removes the request's cancel token when the stream task ends — including when the
/// task unwinds, so a panic can never leave a stale entry in `inflight`.
struct InflightCleanup<'a> {
    state: &'a AppState,
    request_id: String,
}

impl Drop for InflightCleanup<'_> {
    fn drop(&mut self) {
        if let Ok(mut inflight) = self.state.inflight.lock() {
            inflight.remove(&self.request_id);
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn stream_task(
    app: AppHandle,
    request_id: String,
    assistant_message_id: String,
    _active_stream: runtime::ActiveStreamGuard,
    request: ChatRequest,
    message_images: Vec<crate::provider::MessageImages>,
    tool_runtime: Option<runtime::ToolRunContext>,
    adapter: Box<dyn ProviderAdapter>,
    oauth_ctx: Option<(String, ProviderConfig)>,
    cancel: CancellationToken,
    edit_target: Option<ArtifactEditTargetRef>,
    on_event: Channel<ChatEvent>,
) {
    let state = app.state::<AppState>();
    let _inflight_cleanup = InflightCleanup {
        state: state.inner(),
        request_id: request_id.clone(),
    };
    let mut done = false;
    let model = request.model.clone();
    let req_bytes: u64 = request
        .messages
        .iter()
        .map(|m| m.content.len() as u64)
        .sum::<u64>()
        .saturating_add(request.system.as_deref().map_or(0, |s| s.len() as u64));
    let request_for_fallback = request.clone();
    // Buffer a rate-limit terminal Error until we know whether a consented fallback will run,
    // so the frontend never receives a premature terminal Error before fallback streaming (D01).
    let mut buffered_rate_limit_error: Option<ChatEvent> = None;
    let initial_outcome = {
        let emit_initial = |event: ChatEvent| {
            if let ChatEvent::Error { error } = &event {
                if error.kind == crate::contract::ErrorKind::RateLimit {
                    buffered_rate_limit_error = Some(event);
                    return;
                }
            }
            done = matches!(event, ChatEvent::Done);
            let _ = on_event.send(event);
        };
        if let Some((provider_id, mut cfg)) = oauth_ctx {
            let app_for_refresh = app.clone();
            runtime::run_stream_with_tools_images_and_target(
                state.db.as_ref(),
                adapter.as_ref(),
                &assistant_message_id,
                request,
                message_images.clone(),
                cancel.clone(),
                Some(|| async move {
                    let state = app_for_refresh.state::<AppState>();
                    let (token, account_id) = codex::ensure_valid_codex_token(
                        &state,
                        &CodexOAuthConfig::default(),
                        &provider_id,
                        true,
                    )
                    .await?;
                    cfg.api_key = token;
                    cfg.account_id = account_id;
                    adapter_for(cfg, state.http.clone())
                }),
                tool_runtime.clone(),
                edit_target.clone(),
                emit_initial,
            )
            .await
        } else {
            runtime::run_stream_with_tools_images_and_target(
                state.db.as_ref(),
                adapter.as_ref(),
                &assistant_message_id,
                request,
                message_images.clone(),
                cancel.clone(),
                None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
                tool_runtime.clone(),
                edit_target.clone(),
                emit_initial,
            )
            .await
        }
    };
    let outcome = initial_outcome;
    // Record real online outbound audit (sanitized host + category + real bytes + outcome; never body/secrets)
    if let Ok(conn) = state.db.lock() {
        let meta: Option<(String, String)> = conn
            .query_row(
                "SELECT m.conversation_id, COALESCE(p.base_url, 'model.remote')
                 FROM messages m
                 LEFT JOIN models mo ON mo.id = m.model_id
                 LEFT JOIN providers p ON p.id = mo.provider_id
                 WHERE m.id = ?1",
                [&assistant_message_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok();
        if let Some((conv_id, dest)) = meta {
            let audit_outcome = if outcome.status == crate::contract::MessageStatus::Done && outcome.error.is_none() {
                "allowed"
            } else if outcome.status == crate::contract::MessageStatus::Cancelled || cancel.is_cancelled() {
                "cancelled"
            } else {
                "error"
            };
            let total_bytes = req_bytes.saturating_add(outcome.content.len() as u64);
            let _ = repo::settings::record_outbound_audit(
                &conn,
                &dest,
                "model",
                total_bytes,
                audit_outcome,
                Some(&conv_id),
                Some(&request_id),
            );
        }
    }
    // D01: On HTTP 429 RateLimit with zero committed content, try consented compatible fallback without mutating manualModelId
    let outcome = if outcome
        .error
        .as_ref()
        .is_some_and(|e| e.kind == crate::contract::ErrorKind::RateLimit)
        && outcome.content.is_empty()
        && !cancel.is_cancelled()
        && buffered_rate_limit_error.is_some()
    {
        let fallback_opt = state.db.lock().ok().and_then(|conn| {
            let primary_local_id = repo::message::get(&conn, &assistant_message_id)
                .ok()
                .and_then(|m| m.model_id)
                .unwrap_or_default();
            runtime::resolve_rate_limit_fallback_target(&conn, &*state.creds, &primary_local_id)
                .ok()
                .flatten()
        });
        if let Some(fb_target) = fallback_opt {
            let fb_local_id = fb_target.model.id.clone();
            if let Ok(fb_adapter) = adapter_for(fb_target.config, state.http.clone()) {
                // Fallback accepted: discard the buffered 429 error and stream the fallback reply.
                buffered_rate_limit_error = None;
                let mut fb_req = request_for_fallback;
                fb_req.model = fb_target.model.remote_id;
                let emit_fb = |event: ChatEvent| {
                    done = matches!(event, ChatEvent::Done);
                    let _ = on_event.send(event);
                };
                let fb_outcome = runtime::run_stream_with_tools_images_and_target(
                    state.db.as_ref(),
                    fb_adapter.as_ref(),
                    &assistant_message_id,
                    fb_req,
                    message_images,
                    cancel,
                    None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
                    tool_runtime,
                    edit_target,
                    emit_fb,
                )
                .await;
                if fb_outcome.status == crate::contract::MessageStatus::Done
                    && fb_outcome.error.is_none()
                {
                    if let Ok(conn) = state.db.lock() {
                        let _ = conn.execute(
                            "UPDATE messages SET model_id = ?1 WHERE id = ?2",
                            rusqlite::params![fb_local_id, assistant_message_id],
                        );
                    }
                }
                fb_outcome
            } else {
                outcome
            }
        } else {
            outcome
        }
    } else {
        outcome
    };
    // No fallback ran: deliver the buffered 429 terminal error to the frontend now.
    if let Some(err_event) = buffered_rate_limit_error.take() {
        done = matches!(err_event, ChatEvent::Done);
        let _ = on_event.send(err_event);
    }
    drop(_active_stream);
    drop(_inflight_cleanup);
    if done && outcome.status == crate::contract::MessageStatus::Done && outcome.error.is_none() {
        tauri::async_runtime::spawn(crate::commands::memory::learn(
            app, assistant_message_id, model, adapter,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{CredentialStore, InMemoryCredentialStore, NewProvider, Protocol};
    use crate::tools::{AgentTool, ToolContext, ToolDescriptor, ToolOutput};
    use async_trait::async_trait;
    use serde_json::{json, Value};
    use std::sync::Arc;
    use std::time::Duration;

    struct TestTool;

    #[async_trait]
    impl AgentTool for TestTool {
        fn descriptor(&self) -> ToolDescriptor {
            ToolDescriptor {
                name: "artifact.create".into(),
                description: "Create an artifact".into(),
                input_schema: json!({"type":"object"}),
                permission: "write local artifact".into(),
                target: "local artifact store".into(),
                outbound_fields: Vec::new(),
                result_destination: "current model".into(),
                timeout: Duration::from_secs(2),
                max_result_bytes: 4096,
            }
        }

        async fn execute(
            &self,
            _context: ToolContext,
            _arguments: Value,
            _cancel: CancellationToken,
        ) -> AppResult<ToolOutput> {
            unreachable!("this test only resolves definitions")
        }
    }

    #[test]
    fn tool_definitions_require_model_user_assistant_search_setting_and_credential() {
        let conn = crate::repo::test_conn();
        let official = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiResponses,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let supported_model =
            repo::model::add(&conn, &official.id, "gpt-5.4", "GPT-5.4").unwrap();
        let custom = repo::provider::create(
            &conn,
            &NewProvider {
                name: "Custom OpenAI".into(),
                protocol: Protocol::OpenAiResponses,
                base_url: "https://gateway.example/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let unknown_model =
            repo::model::add(&conn, &custom.id, "gpt-5.4", "GPT-5.4 via gateway").unwrap();
        let deepseek = repo::provider::create(
            &conn,
            &NewProvider {
                name: "DeepSeek".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.deepseek.com/v1".into(),
                preset_id: Some("deepseek".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let unsupported_model = repo::model::add(
            &conn,
            &deepseek.id,
            "deepseek-v3.2-speciale",
            "DeepSeek Speciale",
        )
        .unwrap();
        let non_chat_model = repo::model::add(
            &conn,
            &official.id,
            "text-embedding-3-large",
            "Embedding",
        )
        .unwrap();

        let registry = crate::tools::ToolRegistry::new();
        registry.register(Arc::new(TestTool)).unwrap();
        let credentials = Arc::new(InMemoryCredentialStore::new());
        crate::tools::web_search::register_unpinned(&registry).unwrap();
        let conv = repo::conversation::create(&conn, "Chat").unwrap();

        // Default preferences enable tools, Artifact, and model web search out of the box.
        let res_default = runtime::resolve_effective_tools(&conn, &*credentials, &registry, &supported_model.id).unwrap();
        assert!(res_default.available);

        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                tools_enabled: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        let res = runtime::resolve_effective_tools(&conn, &*credentials, &registry, &supported_model.id).unwrap();
        assert!(!res.available);
        assert!(res.blockers.iter().any(|b| b.code == "global_disabled"));

        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                tools_enabled: Some(true),
                artifact_enabled: Some(false),
                web_search_mode: Some(crate::contract::WebSearchMode::Off),
                ..Default::default()
            },
        )
        .unwrap();
        let res_no_tools = runtime::resolve_effective_tools(&conn, &*credentials, &registry, &supported_model.id).unwrap();
        assert!(!res_no_tools.available);
        assert!(res_no_tools.blockers.iter().any(|b| b.code == "no_allowed_tools"));

        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                artifact_enabled: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        // Unknown custom/gateway chat model may attempt enabled & allowed tools without verification.
        let res_gateway = runtime::resolve_effective_tools(&conn, &*credentials, &registry, &unknown_model.id).unwrap();
        assert!(res_gateway.available);
        assert_eq!(res_gateway.effective_tools, vec!["artifact.create".to_owned()]);
        assert_eq!(res_gateway.artifact_status.as_ref().unwrap().label, "可尝试");

        // Explicitly unsupported chat model and non-chat model stay blocked.
        let res_unsupported = runtime::resolve_effective_tools(&conn, &*credentials, &registry, &unsupported_model.id).unwrap();
        assert!(!res_unsupported.available);
        assert!(res_unsupported.blockers.iter().any(|b| b.code == "model_unsupported"));
        let res_non_chat = runtime::resolve_effective_tools(&conn, &*credentials, &registry, &non_chat_model.id).unwrap();
        assert!(!res_non_chat.available);
        assert!(res_non_chat.blockers.iter().any(|b| b.code == "non_chat_model"));

        let res_ok = runtime::resolve_effective_tools(&conn, &*credentials, &registry, &supported_model.id).unwrap();
        assert!(res_ok.available);
        assert_eq!(res_ok.effective_tools, vec!["artifact.create".to_owned()]);
        assert!(res_ok.artifact_available);

        // Verify skill text matches effective tools: absent when empty, present when artifact tool enabled.
        let target = runtime::ChatTarget {
            model: supported_model.clone(),
            config: ProviderConfig {
                protocol: Protocol::OpenAiResponses,
                base_url: official.base_url.clone(),
                api_key: "sk-test".into(),
                auth_mode: AuthMode::ApiKey,
                account_id: None,
            },
        };
        let without_tools = runtime::begin_send_with_effective_tools(&conn, &conv.id, &target, "hi", None, Some(&[])).unwrap();
        assert!(!without_tools.request.system.as_deref().unwrap_or("").contains("MuseCanvas Artifact skill"));
        let with_tools = runtime::begin_send_with_effective_tools(&conn, &conv.id, &target, "hi again", None, Some(&res_ok.effective_tools)).unwrap();
        assert!(with_tools.request.system.as_deref().unwrap_or("").contains("MuseCanvas Artifact skill"));

        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                artifact_enabled: Some(false),
                allowed_tools: Some(vec!["web.search".into()]),
                web_search_mode: Some(crate::contract::WebSearchMode::Model),
                ..Default::default()
            },
        )
        .unwrap();
        let res_no_key = runtime::resolve_effective_tools(&conn, &*credentials, &registry, &supported_model.id).unwrap();
        assert!(!res_no_key.available);
        assert!(res_no_key.blockers.iter().any(|b| b.code == "web_search_disabled"));

        let sp = repo::search::create(&conn, crate::contract::SearchProviderKind::Tavily, "Tavily").unwrap();
        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                default_search_provider_id: Some(sp.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        credentials.set(&sp.credential_ref, "tvly-test").unwrap();
        let res_search_ok = runtime::resolve_effective_tools(&conn, &*credentials, &registry, &supported_model.id).unwrap();
        assert!(res_search_ok.available);
        assert_eq!(res_search_ok.effective_tools, vec!["web.search".to_owned()]);

        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                web_search_mode: Some(crate::contract::WebSearchMode::Manual),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!runtime::resolve_effective_tools(&conn, &*credentials, &registry, &supported_model.id).unwrap().available);
        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                web_search_mode: Some(crate::contract::WebSearchMode::Off),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!runtime::resolve_effective_tools(&conn, &*credentials, &registry, &supported_model.id).unwrap().available);
        repo::settings::set(&conn, runtime::TOOLS_ENABLED_SETTING, "false").unwrap();
        assert!(!runtime::resolve_effective_tools(&conn, &*credentials, &registry, &supported_model.id).unwrap().available);
    }
}
