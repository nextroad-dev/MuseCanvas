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

#[tauri::command]
pub fn chat_tool_availability(
    state: State<'_, AppState>,
    model_id: String,
    search_provider_id: Option<String>,
    conversation_id: Option<String>,
    web_search_enabled: Option<bool>,
    tool_approval_policy: Option<ToolApprovalPolicy>,
) -> AppResult<ToolAvailability> {
    chat_tool_availability_impl(
        &state,
        model_id,
        search_provider_id,
        conversation_id,
        web_search_enabled,
        tool_approval_policy,
    )
}

fn chat_tool_availability_impl(
    state: &AppState,
    model_id: String,
    search_provider_id: Option<String>,
    conversation_id: Option<String>,
    web_search_enabled: Option<bool>,
    tool_approval_policy: Option<ToolApprovalPolicy>,
) -> AppResult<ToolAvailability> {
    let conn = lock_db(state)?;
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
        if provider.auth_mode == AuthMode::CodexOAuth {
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

struct PreparedTurnAttachments {
    excerpt_guards: Vec<String>,
    context_notes: Vec<String>,
    image_parts: Vec<crate::provider::ImagePart>,
}

/// Validates and extracts project-scoped context assets plus explicitly selected
/// per-message attachment slices/images, enforcing vision and token budgets before
/// any message rows are written or truncated. Shared by `chat_send` and `chat_edit_resend`.
fn prepare_turn_attachments(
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
    let project_assets =
        crate::projects::scope::filter_context_project_assets(conn, conversation_id, None)?;
    let mut excerpt_guards: Vec<String> = Vec::new();
    let mut context_notes: Vec<String> = Vec::new();
    let mut image_parts: Vec<crate::provider::ImagePart> = Vec::new();
    for asset_ctx in &project_assets {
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
    })
}

/// Inserts the user message (`done`) and an empty assistant message (`streaming`),
/// then streams the reply. `model_id` is the local `models.id`.
/// `edit_target` is the "让 AI 修改" target chosen by the user in the artifact workspace;
/// it is validated before any message rows are written, so a stale target fails cleanly.
struct PreparedChatCommand {
    prepared: PreparedChat,
    adapter: Box<dyn ProviderAdapter>,
    config: ProviderConfig,
    oauth_provider_id: Option<String>,
    pinned_search: Option<(PinnedSearchProvider, Arc<dyn SearchProvider>)>,
    effective_policy: ToolApprovalPolicy,
    attachment_excerpts: Vec<String>,
    message_images: Vec<crate::provider::MessageImages>,
    edit_target: Option<ArtifactEditTargetRef>,
}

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
    let command = chat_send_impl(
        &state,
        conversation_id,
        model_id,
        content,
        thinking,
        active_artifact,
        sources,
        search_provider_id,
        attachments,
        tool_approval_policy,
        web_search_enabled,
        edit_target,
    )
    .await?;
    Ok(start(
        app,
        &state,
        command.prepared,
        command.adapter,
        command.oauth_provider_id.map(|id| (id, command.config)),
        command.pinned_search,
        command.effective_policy,
        command.attachment_excerpts,
        command.message_images,
        command.edit_target,
        on_event,
    ))
}

#[allow(clippy::too_many_arguments)]
async fn chat_send_impl(
    state: &AppState,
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
) -> AppResult<PreparedChatCommand> {
    let oauth_provider_id = ensure_oauth_if_needed(state, &model_id).await?;
    let selected_attachments = attachments.unwrap_or_default();
    let (prepared, adapter, config, pinned_search, attachment_excerpts, message_images, effective_policy) = {
        let conn = lock_db(state)?;
        let conv = repo::conversation::get(&conn, &conversation_id)?;
        let effective_policy = tool_approval_policy.unwrap_or(conv.tool_approval_policy);
        let effective_web_search = web_search_enabled.unwrap_or(conv.web_search_enabled);
        let target = runtime::resolve_target(&conn, &*state.creds, &model_id)?;
        let PreparedTurnAttachments {
            excerpt_guards,
            mut context_notes,
            image_parts,
        } = prepare_turn_attachments(&conn, state, &conversation_id, &target, &selected_attachments)?;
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
        for (idx, entry) in selected_attachments.iter().enumerate() {
            let _ = crate::repo::asset::attach_to_message(
                &conn,
                &prepared.user_message_id,
                &entry.asset_id,
                Some(&format!("F{}", idx + 1)),
                Some(&entry.slice),
                true,
            );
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
    Ok(PreparedChatCommand {
        prepared,
        adapter,
        config,
        oauth_provider_id,
        pinned_search,
        effective_policy,
        attachment_excerpts,
        message_images,
        edit_target,
    })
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
    let command = chat_retry_impl(
        &state,
        assistant_message_id,
        model_id,
        thinking,
        active_artifact,
        search_provider_id,
        tool_approval_policy,
        web_search_enabled,
    )
    .await?;
    Ok(start(
        app,
        &state,
        command.prepared,
        command.adapter,
        command.oauth_provider_id.map(|id| (id, command.config)),
        command.pinned_search,
        command.effective_policy,
        command.attachment_excerpts,
        command.message_images,
        command.edit_target,
        on_event,
    ))
}

#[allow(clippy::too_many_arguments)]
async fn chat_retry_impl(
    state: &AppState,
    assistant_message_id: String,
    model_id: String,
    thinking: Option<ThinkingSetting>,
    active_artifact: Option<ActiveArtifactContext>,
    search_provider_id: Option<String>,
    tool_approval_policy: Option<ToolApprovalPolicy>,
    web_search_enabled: Option<bool>,
) -> AppResult<PreparedChatCommand> {
    let oauth_provider_id = ensure_oauth_if_needed(state, &model_id).await?;
    let (
        prepared,
        adapter,
        config,
        pinned_search,
        effective_policy,
        retry_edit_target,
    ) = {
        let conn = lock_db(state)?;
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
    Ok(PreparedChatCommand {
        prepared,
        adapter,
        config,
        oauth_provider_id,
        pinned_search,
        effective_policy,
        attachment_excerpts: Vec::new(),
        message_images: Vec::new(),
        edit_target: retry_edit_target,
    })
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
    chat_rollback_impl(&state, conversation_id, user_message_id)
}

fn chat_rollback_impl(
    state: &AppState,
    conversation_id: String,
    user_message_id: String,
) -> AppResult<ChatRollbackResult> {
    let conn = lock_db(state)?;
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
    let command = chat_edit_resend_impl(
        &state,
        conversation_id,
        user_message_id,
        content,
        model_id,
        thinking,
        active_artifact,
        search_provider_id,
        tool_approval_policy,
        web_search_enabled,
    )
    .await?;
    Ok(start(
        app,
        &state,
        command.prepared,
        command.adapter,
        command.oauth_provider_id.map(|id| (id, command.config)),
        command.pinned_search,
        command.effective_policy,
        command.attachment_excerpts,
        command.message_images,
        command.edit_target,
        on_event,
    ))
}

#[allow(clippy::too_many_arguments)]
async fn chat_edit_resend_impl(
    state: &AppState,
    conversation_id: String,
    user_message_id: String,
    content: String,
    model_id: String,
    thinking: Option<ThinkingSetting>,
    active_artifact: Option<ActiveArtifactContext>,
    search_provider_id: Option<String>,
    tool_approval_policy: Option<ToolApprovalPolicy>,
    web_search_enabled: Option<bool>,
) -> AppResult<PreparedChatCommand> {
    let oauth_provider_id = ensure_oauth_if_needed(state, &model_id).await?;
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
        let conn = lock_db(state)?;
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
        } = prepare_turn_attachments(&conn, state, &conversation_id, &target, &stored_slices)?;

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
    Ok(PreparedChatCommand {
        prepared,
        adapter,
        config,
        oauth_provider_id,
        pinned_search,
        effective_policy,
        attachment_excerpts,
        message_images,
        edit_target,
    })
}

/// Cancels an in-flight request; unknown ids are a no-op.
#[tauri::command]
pub async fn chat_cancel(state: State<'_, AppState>, request_id: String) -> AppResult<()> {
    chat_cancel_impl(&state, request_id)
}

fn chat_cancel_impl(state: &AppState, request_id: String) -> AppResult<()> {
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
    chat_approve_tool_impl(&state, request_id, call_id, approval_id, decision)
}

fn chat_approve_tool_impl(
    state: &AppState,
    request_id: String,
    call_id: String,
    approval_id: String,
    decision: ToolApprovalDecision,
) -> AppResult<()> {
    state
        .tool_approvals
        .resolve(&request_id, &call_id, &approval_id, decision)
}

struct StreamLaunch {
    result: ChatSendResult,
    request_id: String,
    assistant_message_id: String,
    active_stream: runtime::ActiveStreamGuard,
    request: ChatRequest,
    message_images: Vec<crate::provider::MessageImages>,
    tool_runtime: Option<runtime::ToolRunContext>,
    adapter: Box<dyn ProviderAdapter>,
    oauth_ctx: Option<(String, ProviderConfig)>,
    cancel: CancellationToken,
    edit_target: Option<ArtifactEditTargetRef>,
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
    let StreamLaunch {
        result,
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
    } = prepare_stream_start(
        state,
        prepared,
        adapter,
        oauth_ctx,
        pinned_search,
        approval_policy,
        attachment_excerpts,
        message_images,
        edit_target,
    );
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

#[allow(clippy::too_many_arguments)]
fn prepare_stream_start(
    state: &AppState,
    prepared: PreparedChat,
    adapter: Box<dyn ProviderAdapter>,
    oauth_ctx: Option<(String, ProviderConfig)>,
    pinned_search: Option<(PinnedSearchProvider, Arc<dyn SearchProvider>)>,
    approval_policy: ToolApprovalPolicy,
    attachment_excerpts: Vec<String>,
    message_images: Vec<crate::provider::MessageImages>,
    edit_target: Option<ArtifactEditTargetRef>,
) -> StreamLaunch {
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
    StreamLaunch {
        result,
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
    }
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
    let model = request.model.clone();
    let (outcome, done) = run_stream_core(
        state.inner(),
        &assistant_message_id,
        request,
        message_images,
        tool_runtime,
        adapter.as_ref(),
        oauth_ctx,
        cancel,
        edit_target,
        |event| {
            // The window may be gone; the reply is persisted either way.
            let _ = on_event.send(event);
        },
    )
    .await;
    drop(_active_stream);
    drop(_inflight_cleanup);
    if done && outcome.status == crate::contract::MessageStatus::Done && outcome.error.is_none() {
        tauri::async_runtime::spawn(crate::commands::memory::learn(
            app, assistant_message_id, model, adapter,
        ));
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_stream_core(
    state: &AppState,
    assistant_message_id: &str,
    request: ChatRequest,
    message_images: Vec<crate::provider::MessageImages>,
    tool_runtime: Option<runtime::ToolRunContext>,
    adapter: &dyn ProviderAdapter,
    oauth_ctx: Option<(String, ProviderConfig)>,
    cancel: CancellationToken,
    edit_target: Option<ArtifactEditTargetRef>,
    mut emit: impl FnMut(ChatEvent) + Send,
) -> (runtime::StreamOutcome, bool) {
    let mut done = false;
    let mut tracked = |event: ChatEvent| {
        done = matches!(event, ChatEvent::Done);
        emit(event);
    };
    let outcome = if let Some((provider_id, mut cfg)) = oauth_ctx {
        runtime::run_stream_with_tools_images_and_target(
            state.db.as_ref(),
            adapter,
            assistant_message_id,
            request,
            message_images,
            cancel,
            Some(|| async move {
                let (token, account_id) = codex::ensure_valid_codex_token(
                    state,
                    &CodexOAuthConfig::default(),
                    &provider_id,
                    true,
                )
                .await?;
                cfg.api_key = token;
                cfg.account_id = account_id;
                adapter_for(cfg, state.http.clone())
            }),
            tool_runtime,
            edit_target,
            &mut tracked,
        )
        .await
    } else {
        runtime::run_stream_with_tools_images_and_target(
            state.db.as_ref(),
            adapter,
            assistant_message_id,
            request,
            message_images,
            cancel,
            None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
            tool_runtime,
            edit_target,
            &mut tracked,
        )
        .await
    };
    (outcome, done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{
        ArtifactEditTarget, ArtifactEditTargetRef, ArtifactTargetKind, ArtifactType,
        AssetParseStatus, AssetSliceSelector, CredentialStore, ErrorKind, InMemoryCredentialStore,
        MessageRole, MessageStatus, NewProvider, Protocol, RemoteModel, RuntimePreferencesPatch,
        SearchProviderKind,
    };
    use crate::tools::{AgentTool, ToolContext, ToolDescriptor, ToolOutput};
    use async_trait::async_trait;
    use futures_util::stream::{self, BoxStream, StreamExt};
    use serde_json::{json, Value};
    use std::path::PathBuf;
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

    // ------------------------------------------------------------ command impl tests

    fn chat_state(label: &str) -> (AppState, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "musecanvas-commands-chat-{label}-{}",
            repo::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        state.data_dir = dir.clone();
        (state, dir)
    }

    fn seed_model(
        state: &AppState,
        protocol: Protocol,
        preset_id: Option<&str>,
        remote_id: &str,
    ) -> (String, String) {
        let conn = state.db.lock().unwrap();
        let provider = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: preset_id.map(str::to_owned),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let model = repo::model::add(&conn, &provider.id, remote_id, "Test Model").unwrap();
        state.creds.set(&provider.id, "sk-test").unwrap();
        drop(conn);
        (provider.id, model.id)
    }

    fn store_asset(
        state: &AppState,
        name: &str,
        kind: AssetKind,
        mime: &str,
        bytes: &[u8],
        confirmed: bool,
    ) -> crate::contract::AssetRecord {
        let sniff = match kind {
            AssetKind::Image => crate::attachments::sniff::AssetKind::Png,
            AssetKind::Markdown => crate::attachments::sniff::AssetKind::Markdown,
            AssetKind::Csv => crate::attachments::sniff::AssetKind::Csv,
            AssetKind::Pdf => crate::attachments::sniff::AssetKind::Pdf,
            AssetKind::Xlsx => crate::attachments::sniff::AssetKind::Xlsx,
            AssetKind::Docx => crate::attachments::sniff::AssetKind::Docx,
            _ => crate::attachments::sniff::AssetKind::Text,
        };
        let stored = crate::attachments::store::store_bytes(&state.data_dir, bytes, sniff).unwrap();
        let conn = state.db.lock().unwrap();
        repo::asset::upsert_by_sha256(
            &conn,
            repo::asset::UpsertAssetInput {
                sha256: &stored.sha256,
                original_name: name,
                kind,
                mime,
                size_bytes: bytes.len() as u64,
                relative_path: &stored.relative_path,
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed,
            },
        )
        .unwrap()
    }

    fn stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for (name, data) in entries {
            let mut hasher = crc32fast::Hasher::new();
            hasher.update(data);
            let crc = hasher.finalize();
            let lfh_offset = out.len() as u32;
            let name_bytes = name.as_bytes();
            let size = data.len() as u32;
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(data);
            cd.extend_from_slice(b"PK\x01\x02");
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&size.to_le_bytes());
            cd.extend_from_slice(&size.to_le_bytes());
            cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&lfh_offset.to_le_bytes());
            cd.extend_from_slice(name_bytes);
        }
        let cd_offset = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn minimal_xlsx() -> Vec<u8> {
        let ct = br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#;
        let wb = br#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
        let wb_rels = br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#;
        let sheet1 = br#"<?xml version="1.0" encoding="UTF-8"?><worksheet><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Name</t></is></c><c r="B1" t="inlineStr"><is><t>Value</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>Alpha</t></is></c><c r="B2"><v>42</v></c></row></sheetData></worksheet>"#;
        stored_zip(&[
            ("[Content_Types].xml", ct),
            ("xl/workbook.xml", wb),
            ("xl/_rels/workbook.xml.rels", wb_rels),
            ("xl/worksheets/sheet1.xml", sheet1),
        ])
    }

    fn minimal_docx() -> Vec<u8> {
        let ct = br#"<?xml version="1.0" encoding="UTF-8"?><Types><Default Extension="xml" ContentType="application/xml"/></Types>"#;
        let doc = br#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>First paragraph</w:t></w:r></w:p><w:p><w:r><w:t>Second paragraph</w:t></w:r></w:p></w:body></w:document>"#;
        stored_zip(&[
            ("[Content_Types].xml", ct),
            ("word/document.xml", doc),
        ])
    }

    fn minimal_pdf() -> Vec<u8> {
        let stream = b"BT /F1 12 Tf (Hello PDF) Tj ET";
        let mut out = Vec::new();
        out.extend_from_slice(b"%PDF-1.4\n");
        out.extend_from_slice(b"1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n");
        out.extend_from_slice(b"2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n");
        out.extend_from_slice(b"3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R >> endobj\n");
        out.extend_from_slice(format!("4 0 obj << /Length {} >> stream\n", stream.len()).as_bytes());
        out.extend_from_slice(stream);
        out.extend_from_slice(b"\nendstream endobj\n");
        out.extend_from_slice(b"trailer << /Root 1 0 R >>\n%%EOF\n");
        out
    }

    fn tiny_png() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        out.extend_from_slice(&13u32.to_be_bytes());
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(b"IHDR");
        ihdr.extend_from_slice(&1u32.to_be_bytes());
        ihdr.extend_from_slice(&1u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut hasher = crc32fast::Hasher::new();
        hasher.update(&ihdr);
        out.extend_from_slice(&ihdr);
        out.extend_from_slice(&hasher.finalize().to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(b"IEND\xAE\x42\x60\x82");
        out
    }

    #[test]
    fn chat_tool_availability_impl_uses_conversation_defaults_and_overrides() {
        let (state, dir) = chat_state("availability");
        let (_provider_id, model_id) = seed_model(&state, Protocol::OpenAiResponses, Some("openai"), "gpt-4o");
        state.tools.register(Arc::new(TestTool)).unwrap();

        let base = chat_tool_availability_impl(
            &state,
            model_id.clone(),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert!(base.available);
        assert!(base.effective_tools.iter().any(|t| t == "artifact.create"));

        let conv = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "Chat").unwrap()
        };
        {
            let conn = state.db.lock().unwrap();
            repo::conversation::set_web_search_enabled(&conn, &conv.id, false).unwrap();
            repo::conversation::set_tool_approval_policy(&conn, &conv.id, ToolApprovalPolicy::Deny)
                .unwrap();
        }
        let denied = chat_tool_availability_impl(
            &state,
            model_id.clone(),
            None,
            Some(conv.id.clone()),
            None,
            None,
        )
        .unwrap();
        assert!(!denied.available);
        assert!(denied.blockers.iter().any(|b| b.code == "policy_denied"));
        assert_eq!(
            denied.web_search_status.as_ref().unwrap().label,
            "已关闭"
        );

        // Explicit overrides win over conversation defaults; unknown conversation ids are ignored.
        let overridden = chat_tool_availability_impl(
            &state,
            model_id.clone(),
            Some("missing-provider".into()),
            Some("missing-conversation".into()),
            Some(true),
            Some(ToolApprovalPolicy::Allow),
        )
        .unwrap();
        assert!(overridden.available);

        assert_eq!(
            chat_tool_availability_impl(
                &state,
                "missing-model".into(),
                None,
                None,
                None,
                None,
            )
            .unwrap_err()
            .kind,
            ErrorKind::NotFound
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn ensure_oauth_if_needed_handles_api_key_and_codex_providers() {
        let (state, dir) = chat_state("oauth");
        let (_provider_id, model_id) = seed_model(&state, Protocol::OpenAiResponses, Some("openai"), "gpt-4o");
        assert_eq!(ensure_oauth_if_needed(&state, &model_id).await.unwrap(), None);

        let codex_provider = {
            let conn = state.db.lock().unwrap();
            repo::provider::create(
                &conn,
                &NewProvider {
                    name: "Codex".into(),
                    protocol: Protocol::OpenAiResponses,
                    base_url: "https://chatgpt.com/backend-api/codex".into(),
                    preset_id: Some("codex".into()),
                    api_key: None,
                    auth_mode: Some(AuthMode::CodexOAuth),
                },
            )
            .unwrap()
        };
        let codex_model = {
            let conn = state.db.lock().unwrap();
            repo::model::add(&conn, &codex_provider.id, "gpt-5-codex", "Codex").unwrap()
        };
        // Missing token -> auth error from the shared OAuth helper.
        let missing = ensure_oauth_if_needed(&state, &codex_model.id)
            .await
            .unwrap_err();
        assert_eq!(missing.kind, ErrorKind::Auth);
        // Valid unexpired access token -> provider id is returned for retry wiring.
        state
            .creds
            .set(&codex::codex_access_key(&codex_provider.id), "access-token")
            .unwrap();
        assert_eq!(
            ensure_oauth_if_needed(&state, &codex_model.id).await.unwrap(),
            Some(codex_provider.id.clone())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prepare_turn_attachments_handles_project_assets_and_all_slice_kinds() {
        let (state, dir) = chat_state("attachments");
        let (_provider_id, model_id) = seed_model(&state, Protocol::OpenAiChat, Some("openai"), "gpt-4o");
        let target = {
            let conn = state.db.lock().unwrap();
            runtime::resolve_target(&conn, &*state.creds, &model_id).unwrap()
        };
        let conv = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "Attachments").unwrap()
        };

        {
            let conn = state.db.lock().unwrap();
            let empty = prepare_turn_attachments(&conn, &state, &conv.id, &target, &[]).unwrap();
            assert!(empty.context_notes.is_empty());
        }

        // Invalid ids and missing / unconfirmed / inaccessible assets fail cleanly.
        {
            let conn = state.db.lock().unwrap();
            for bad_id in ["", "a/b", "a\\b", "../x"] {
                let err = prepare_turn_attachments(
                    &conn,
                    &state,
                    &conv.id,
                    &target,
                    &[SendPreviewSliceInput {
                        asset_id: bad_id.into(),
                        slice: AssetSliceSelector::default(),
                    }],
                )
                .err()
                .unwrap();
                assert_eq!(err.kind, ErrorKind::Invalid);
            }
            let missing = prepare_turn_attachments(
                &conn,
                &state,
                &conv.id,
                &target,
                &[SendPreviewSliceInput {
                    asset_id: "missing-asset".into(),
                    slice: AssetSliceSelector::default(),
                }],
            )
            .err()
            .unwrap();
            assert_eq!(missing.kind, ErrorKind::NotFound);
        }
        let unconfirmed = store_asset(
            &state,
            "draft.txt",
            AssetKind::Text,
            "text/plain",
            b"draft content",
            false,
        );
        {
            let conn = state.db.lock().unwrap();
            let err = prepare_turn_attachments(
                &conn,
                &state,
                &conv.id,
                &target,
                &[SendPreviewSliceInput {
                    asset_id: unconfirmed.id.clone(),
                    slice: AssetSliceSelector::default(),
                }],
            )
            .err()
            .unwrap();
            assert_eq!(err.kind, ErrorKind::Invalid);
        }

        // Project context assets are referenced by display name + sha256.
        let project_asset = store_asset(
            &state,
            "project-notes.txt",
            AssetKind::Text,
            "text/plain",
            b"project context content",
            true,
        );
        {
            let conn = state.db.lock().unwrap();
            let project = crate::projects::repo::create(&conn, "Proj", None, None).unwrap();
            crate::projects::repo::move_conversation(&conn, &conv.id, Some(&project.id)).unwrap();
            crate::projects::repo::attach_asset(
                &conn,
                &project.id,
                &project_asset.id,
                Some("Project Notes"),
                None,
                true,
            )
            .unwrap();
        }
        {
            let conn = state.db.lock().unwrap();
            let prepared =
                prepare_turn_attachments(&conn, &state, &conv.id, &target, &[]).unwrap();
            assert_eq!(prepared.context_notes.len(), 1);
            assert!(prepared.context_notes[0].contains("[项目资料: Project Notes"));
            assert!(prepared.context_notes[0].contains(&project_asset.sha256));
        }

        // Text / Markdown slices.
        let text = store_asset(
            &state,
            "notes.txt",
            AssetKind::Text,
            "text/plain",
            b"alpha line one\nbeta line two\ngamma line three",
            true,
        );
        let markdown = store_asset(
            &state,
            "doc.md",
            AssetKind::Markdown,
            "text/markdown",
            b"# Title\n\nBody text",
            true,
        );
        {
            let conn = state.db.lock().unwrap();
            let prepared = prepare_turn_attachments(
                &conn,
                &state,
                &conv.id,
                &target,
                &[
                    SendPreviewSliceInput {
                        asset_id: text.id.clone(),
                        slice: AssetSliceSelector {
                            line_start: Some(1),
                            line_end: Some(2),
                            ..Default::default()
                        },
                    },
                    SendPreviewSliceInput {
                        asset_id: markdown.id.clone(),
                        slice: AssetSliceSelector::default(),
                    },
                ],
            )
            .unwrap();
            // The project asset note comes first, followed by one note per selected attachment.
            assert_eq!(prepared.context_notes.len(), 3);
            assert!(prepared.context_notes[1].contains("[已选附件: notes.txt"));
            assert!(prepared.context_notes[1].contains("alpha line one"));
            assert!(prepared.excerpt_guards.len() == 2);
            assert!(prepared.image_parts.is_empty());
        }

        // CSV slice with explicit range.
        let csv = store_asset(
            &state,
            "table.csv",
            AssetKind::Csv,
            "text/csv",
            b"name,value\nalpha,1\nbeta,2\n",
            true,
        );
        {
            let conn = state.db.lock().unwrap();
            let prepared = prepare_turn_attachments(
                &conn,
                &state,
                &conv.id,
                &target,
                &[SendPreviewSliceInput {
                    asset_id: csv.id.clone(),
                    slice: AssetSliceSelector {
                        row_start: Some(1),
                        row_end: Some(2),
                        col_start: Some(1),
                        col_end: Some(2),
                        ..Default::default()
                    },
                }],
            )
            .unwrap();
            assert!(prepared
                .context_notes
                .iter()
                .any(|note| note.contains("alpha")));
        }

        // PDF pages and DOCX paragraphs.
        let pdf = store_asset(
            &state,
            "report.pdf",
            AssetKind::Pdf,
            "application/pdf",
            &minimal_pdf(),
            true,
        );
        let docx = store_asset(
            &state,
            "report.docx",
            AssetKind::Docx,
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            &minimal_docx(),
            true,
        );
        {
            let conn = state.db.lock().unwrap();
            let prepared = prepare_turn_attachments(
                &conn,
                &state,
                &conv.id,
                &target,
                &[
                    SendPreviewSliceInput {
                        asset_id: pdf.id.clone(),
                        slice: AssetSliceSelector {
                            page_start: Some(1),
                            page_end: Some(1),
                            ..Default::default()
                        },
                    },
                    SendPreviewSliceInput {
                        asset_id: docx.id.clone(),
                        slice: AssetSliceSelector {
                            line_start: Some(1),
                            line_end: Some(1),
                            ..Default::default()
                        },
                    },
                ],
            )
            .unwrap();
            assert!(prepared
                .context_notes
                .iter()
                .any(|note| note.contains("Hello PDF")));
            assert!(prepared
                .context_notes
                .iter()
                .any(|note| note.contains("First paragraph")));
        }

        // XLSX: default sheet, sheet-by-name, sheet-by-index, and missing sheet error.
        let xlsx = store_asset(
            &state,
            "sheet.xlsx",
            AssetKind::Xlsx,
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            &minimal_xlsx(),
            true,
        );
        {
            let conn = state.db.lock().unwrap();
            for sheet_name in [None, Some("Sheet1".into()), Some("0".into())] {
                let prepared = prepare_turn_attachments(
                    &conn,
                    &state,
                    &conv.id,
                    &target,
                    &[SendPreviewSliceInput {
                        asset_id: xlsx.id.clone(),
                        slice: AssetSliceSelector {
                            sheet_name,
                            row_start: Some(1),
                            row_end: Some(2),
                            col_start: Some(1),
                            col_end: Some(2),
                            ..Default::default()
                        },
                    }],
                )
                .unwrap();
                assert!(prepared
                    .context_notes
                    .iter()
                    .any(|note| note.contains("Alpha")));
            }
            let missing_sheet = prepare_turn_attachments(
                &conn,
                &state,
                &conv.id,
                &target,
                &[SendPreviewSliceInput {
                    asset_id: xlsx.id.clone(),
                    slice: AssetSliceSelector {
                        sheet_name: Some("Nope".into()),
                        ..Default::default()
                    },
                }],
            )
            .err()
            .unwrap();
            assert!(missing_sheet.message.contains("找不到指定的工作表"));
        }

        // Image attachment: image parts are base64-encoded and no textual note is produced.
        let image = store_asset(
            &state,
            "pixel.png",
            AssetKind::Image,
            "image/png",
            &tiny_png(),
            true,
        );
        {
            let conn = state.db.lock().unwrap();
            let prepared = prepare_turn_attachments(
                &conn,
                &state,
                &conv.id,
                &target,
                &[SendPreviewSliceInput {
                    asset_id: image.id.clone(),
                    slice: AssetSliceSelector::default(),
                }],
            )
            .unwrap();
            assert_eq!(prepared.image_parts.len(), 1);
            assert_eq!(prepared.image_parts[0].mime_type, "image/png");
            assert_eq!(prepared.image_parts[0].asset_id.as_deref(), Some(image.id.as_str()));
        }
        // JPEG/WebP MIME mapping branches execute before the mismatched bytes fail parsing.
        for (label, mime, bytes) in [
            ("mismatch-jpeg.jpg", "image/jpeg", b"not-a-jpeg".as_slice()),
            ("mismatch-webp.webp", "image/webp", b"not-a-webp".as_slice()),
        ] {
            let asset = store_asset(&state, label, AssetKind::Image, mime, bytes, true);
            let conn = state.db.lock().unwrap();
            assert!(prepare_turn_attachments(
                &conn,
                &state,
                &conv.id,
                &target,
                &[SendPreviewSliceInput {
                    asset_id: asset.id.clone(),
                    slice: AssetSliceSelector::default(),
                }],
            )
            .is_err());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn attach_target_fixture(
        state: &AppState,
        conv_id: &str,
    ) -> (ArtifactEditTargetRef, String) {
        let conn = state.db.lock().unwrap();
        let doc = repo::artifact::create(
            &conn,
            &state.data_dir,
            conv_id,
            ArtifactType::Markdown,
            "报告",
            "# 标题\n\n第一段内容\n\n第二段内容",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let target = ArtifactEditTarget {
            kind: ArtifactTargetKind::WholeDocument,
            node_id: None,
            start_line: None,
            end_line: None,
            paragraph_index: None,
            occurrence: None,
            heading_path: Vec::new(),
            preview_text: None,
        };
        let located = repo::artifact::locate_target_contract(
            &conn,
            &state.data_dir,
            conv_id,
            &doc.id,
            &doc.version_id,
            &target,
        )
        .unwrap();
        let reference = ArtifactEditTargetRef {
            conversation_id: conv_id.to_owned(),
            artifact_id: doc.id.clone(),
            version_id: doc.version_id.clone(),
            artifact_title: doc.title.clone(),
            artifact_type: doc.r#type,
            target,
            original_hash: located.original_hash,
            original_fragment: located.original_fragment,
        };
        (reference, doc.id)
    }

    #[tokio::test]
    async fn chat_send_impl_covers_tools_attachments_edit_target_and_pinned_search() {
        let (state, dir) = chat_state("send");
        let (_provider_id, model_id) = seed_model(&state, Protocol::OpenAiChat, Some("openai"), "gpt-4o");
        state.tools.register(Arc::new(TestTool)).unwrap();
        let conv = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "Chat").unwrap()
        };

        // Basic send without extra options.
        let basic = chat_send_impl(
            &state,
            conv.id.clone(),
            model_id.clone(),
            "hello".into(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(basic.effective_policy, ToolApprovalPolicy::Ask);
        assert!(basic.pinned_search.is_none());
        assert!(basic.oauth_provider_id.is_none());
        assert!(basic
            .prepared
            .enabled_tools
            .iter()
            .any(|t| t == "artifact.create"));

        // Active artifact + sources + edit target + notes all flow into the prepared request.
        let (reference, artifact_id) = attach_target_fixture(&state, &conv.id);
        let source = AttachedSearchSource {
            id: "S1".into(),
            title: "Reference".into(),
            url: "https://example.com".into(),
            snippet: "Snippet".into(),
            published_at: None,
            retrieved_at: 1,
            provider_id: "sp".into(),
            provider_name: "Tavily".into(),
            query: "q".into(),
        };
        let text_asset = store_asset(
            &state,
            "context.txt",
            AssetKind::Text,
            "text/plain",
            b"line one\nline two",
            true,
        );
        let command = chat_send_impl(
            &state,
            conv.id.clone(),
            model_id.clone(),
            "question".into(),
            None,
            Some(ActiveArtifactContext {
                artifact_id: artifact_id.clone(),
                displayed_version_id: None,
            }),
            Some(vec![source]),
            None,
            Some(vec![SendPreviewSliceInput {
                asset_id: text_asset.id.clone(),
                slice: AssetSliceSelector::default(),
            }]),
            Some(ToolApprovalPolicy::Allow),
            Some(true),
            Some(reference.clone()),
        )
        .await
        .unwrap();
        assert_eq!(command.effective_policy, ToolApprovalPolicy::Allow);
        assert_eq!(command.edit_target.as_ref(), Some(&reference));
        let system = command.prepared.request.system.as_deref().unwrap_or("");
        assert!(system.contains("Targeted edit target selected by the user"));
        assert!(system.contains("Active workspace artifact reference"));
        let user_msg = command
            .prepared
            .request
            .messages
            .iter()
            .rev()
            .find(|m| m.role == MessageRole::User)
            .unwrap();
        assert!(user_msg.content.contains("question"));
        assert!(user_msg.content.contains("[S1] Reference"));
        assert!(user_msg.content.contains("line one"));
        {
            let conn = state.db.lock().unwrap();
            assert!(repo::message::get_edit_target_json(&conn, &command.prepared.user_message_id)
                .unwrap()
                .is_some());
            let attached = repo::asset::list_for_message(&conn, &command.prepared.user_message_id)
                .unwrap();
            assert_eq!(attached.len(), 1);
        }

        // Image-only send with empty prose adds the image placeholder note.
        let image = store_asset(
            &state,
            "pixel.png",
            AssetKind::Image,
            "image/png",
            &tiny_png(),
            true,
        );
        let image_command = chat_send_impl(
            &state,
            conv.id.clone(),
            model_id.clone(),
            "   ".into(),
            None,
            None,
            None,
            None,
            Some(vec![SendPreviewSliceInput {
                asset_id: image.id.clone(),
                slice: AssetSliceSelector::default(),
            }]),
            None,
            None,
            None,
        )
        .await
        .unwrap();
        let image_user_msg = image_command
            .prepared
            .request
            .messages
            .iter()
            .rev()
            .find(|m| m.role == MessageRole::User)
            .unwrap();
        assert!(image_user_msg.content.contains("已附带图片"));
        assert!(!image_user_msg.images.is_empty());

        // Pinned search configuration wires a provider into the command and honours overrides.
        {
            let conn = state.db.lock().unwrap();
            crate::tools::web_search::register_unpinned(&state.tools).unwrap();
            let sp = repo::search::create(&conn, SearchProviderKind::Tavily, "Tavily").unwrap();
            state.creds.set(&sp.credential_ref, "tvly-test").unwrap();
            repo::settings::update_runtime_preferences(
                &conn,
                &RuntimePreferencesPatch {
                    default_search_provider_id: Some(sp.id.clone()),
                    allowed_tools: Some(vec!["web.search".into()]),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let search_command = chat_send_impl(
            &state,
            conv.id.clone(),
            model_id.clone(),
            "search".into(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        let (pinned, _) = search_command.pinned_search.as_ref().unwrap();
        assert_eq!(pinned.name, "Tavily");
        // An unknown search override disables web.search for this turn, so no pinned
        // provider is resolved and the send still succeeds without search tools.
        let no_search = chat_send_impl(
            &state,
            conv.id.clone(),
            model_id.clone(),
            "search".into(),
            None,
            None,
            None,
            Some("missing-search".into()),
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert!(no_search.pinned_search.is_none());

        // Unknown conversation fails cleanly.
        let missing_conv = chat_send_impl(
            &state,
            "missing".into(),
            model_id.clone(),
            "hello".into(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .err()
        .unwrap();
        assert_eq!(missing_conv.kind, ErrorKind::NotFound);

        // prepare_stream_start registers inflight + active stream, builds tool runtime and
        // is cleaned up via InflightCleanup.
        let launch = prepare_stream_start(
            &state,
            command.prepared,
            command.adapter,
            command.oauth_provider_id.map(|id| (id, command.config)),
            command.pinned_search,
            command.effective_policy,
            command.attachment_excerpts,
            command.message_images,
            command.edit_target,
        );
        assert!(launch.tool_runtime.is_some());
        assert_eq!(launch.result.request_id, launch.request_id);
        assert!(state.inflight.lock().unwrap().contains_key(&launch.request_id));
        assert_eq!(launch.request_id.len() > 0, true);
        let request_id = launch.request_id.clone();
        {
            let cleanup = InflightCleanup {
                state: &state,
                request_id: request_id.clone(),
            };
            drop(cleanup);
        }
        assert!(!state.inflight.lock().unwrap().contains_key(&request_id));
        drop(launch.active_stream);

        // A state with no registered tools produces a request without tool definitions,
        // so prepare_stream_start does not create a ToolRunContext.
        let (bare_state, bare_dir) = chat_state("send-bare");
        let (_bare_provider, bare_model) =
            seed_model(&bare_state, Protocol::OpenAiChat, Some("openai"), "gpt-4o");
        let bare_conv = {
            let conn = bare_state.db.lock().unwrap();
            repo::conversation::create(&conn, "Bare").unwrap()
        };
        let bare_command = chat_send_impl(
            &bare_state,
            bare_conv.id,
            bare_model,
            "hello".into(),
            None,
            None,
            None,
            None,
            None,
            Some(ToolApprovalPolicy::Deny),
            None,
            None,
        )
        .await
        .unwrap();
        let empty_launch = prepare_stream_start(
            &bare_state,
            bare_command.prepared,
            bare_command.adapter,
            None,
            None,
            bare_command.effective_policy,
            bare_command.attachment_excerpts,
            bare_command.message_images,
            bare_command.edit_target,
        );
        assert!(empty_launch.tool_runtime.is_none());
        drop(empty_launch);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&bare_dir);
    }

    #[tokio::test]
    async fn chat_retry_impl_replays_edit_target_images_and_pinned_search() {
        let (state, dir) = chat_state("retry");
        let (_provider_id, model_id) = seed_model(&state, Protocol::OpenAiChat, Some("openai"), "gpt-4o");
        state.tools.register(Arc::new(TestTool)).unwrap();
        let conv = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "Retry").unwrap()
        };
        let (reference, artifact_id) = attach_target_fixture(&state, &conv.id);

        // First, a plain failed reply retries without images/edit target.
        let plain_user;
        let plain_failed;
        {
            let conn = state.db.lock().unwrap();
            plain_user = repo::message::insert(
                &conn,
                &conv.id,
                MessageRole::User,
                "plain",
                MessageStatus::Done,
                None,
            )
            .unwrap();
            plain_failed = repo::message::insert(
                &conn,
                &conv.id,
                MessageRole::Assistant,
                "",
                MessageStatus::Error,
                Some(&model_id),
            )
            .unwrap();
        }
        let plain = chat_retry_impl(
            &state,
            plain_failed.id.clone(),
            model_id.clone(),
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(plain.prepared.user_message_id, plain_user.id);
        assert!(plain.edit_target.is_none());
        drop(plain);

        // Second, a targeted-edit failure with a persisted image and pinned search provider.
        {
            let conn = state.db.lock().unwrap();
            crate::tools::web_search::register_unpinned(&state.tools).unwrap();
            let sp = repo::search::create(&conn, SearchProviderKind::Tavily, "Tavily").unwrap();
            state.creds.set(&sp.credential_ref, "tvly-test").unwrap();
            repo::settings::update_runtime_preferences(
                &conn,
                &RuntimePreferencesPatch {
                    default_search_provider_id: Some(sp.id.clone()),
                    allowed_tools: Some(vec!["web.search".into()]),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let image = store_asset(
            &state,
            "pixel.png",
            AssetKind::Image,
            "image/png",
            &tiny_png(),
            true,
        );
        let user;
        let failed;
        {
            let conn = state.db.lock().unwrap();
            user = repo::message::insert(
                &conn,
                &conv.id,
                MessageRole::User,
                "edit target please",
                MessageStatus::Done,
                None,
            )
            .unwrap();
            let stored = serde_json::to_string(&reference).unwrap();
            repo::message::set_edit_target_json(&conn, &user.id, Some(&stored)).unwrap();
            repo::asset::attach_to_message(&conn, &user.id, &image.id, Some("F1"), None, true)
                .unwrap();
            failed = repo::message::insert(
                &conn,
                &conv.id,
                MessageRole::Assistant,
                "",
                MessageStatus::Error,
                Some(&model_id),
            )
            .unwrap();
        }
        let command = chat_retry_impl(
            &state,
            failed.id.clone(),
            model_id.clone(),
            None,
            Some(ActiveArtifactContext {
                artifact_id,
                displayed_version_id: None,
            }),
            None,
            Some(ToolApprovalPolicy::Ask),
            Some(true),
        )
        .await
        .unwrap();
        assert_eq!(command.edit_target.as_ref(), Some(&reference));
        assert!(command.pinned_search.is_some());
        let system = command.prepared.request.system.as_deref().unwrap_or("");
        assert!(system.contains("Targeted edit target selected by the user"));
        assert!(system.contains("Active workspace artifact reference"));
        let user_msg = command
            .prepared
            .request
            .messages
            .iter()
            .rev()
            .find(|m| m.role == MessageRole::User)
            .unwrap();
        assert!(!user_msg.images.is_empty());
        assert_eq!(command.attachment_excerpts.len(), 0);
        assert!(command.message_images.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn chat_edit_resend_impl_reextracts_attachments_and_handles_edit_targets() {
        let (state, dir) = chat_state("edit-resend");
        let (_provider_id, model_id) = seed_model(&state, Protocol::OpenAiChat, Some("openai"), "gpt-4o");
        state.tools.register(Arc::new(TestTool)).unwrap();
        let conv = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "Edit").unwrap()
        };
        let text = store_asset(
            &state,
            "context.txt",
            AssetKind::Text,
            "text/plain",
            b"attachment excerpt content",
            true,
        );
        let later_asset = store_asset(
            &state,
            "later.txt",
            AssetKind::Text,
            "text/plain",
            b"later orphan content",
            true,
        );
        let user;
        let later;
        {
            let conn = state.db.lock().unwrap();
            user = repo::message::insert(
                &conn,
                &conv.id,
                MessageRole::User,
                "initial question",
                MessageStatus::Done,
                None,
            )
            .unwrap();
            repo::asset::attach_to_message(&conn, &user.id, &text.id, Some("F1"), None, true)
                .unwrap();
            later = repo::message::insert(
                &conn,
                &conv.id,
                MessageRole::Assistant,
                "later answer",
                MessageStatus::Done,
                Some(&model_id),
            )
            .unwrap();
            repo::asset::attach_to_message(&conn, &later.id, &later_asset.id, Some("F1"), None, true)
                .unwrap();
        }
        let command = chat_edit_resend_impl(
            &state,
            conv.id.clone(),
            user.id.clone(),
            "edited question".into(),
            model_id.clone(),
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(command.prepared.user_message_id, user.id);
        assert!(command.edit_target.is_none());
        let user_msg = command
            .prepared
            .request
            .messages
            .iter()
            .find(|m| m.role == MessageRole::User)
            .unwrap();
        assert!(user_msg.content.contains("edited question"));
        assert!(user_msg.content.contains("attachment excerpt content"));
        {
            let conn = state.db.lock().unwrap();
            assert!(repo::message::get(&conn, &later.id).is_err());
            assert!(repo::asset::get(&conn, &later_asset.id).is_err());
        }

        // Valid stored edit target replays its note and is preserved on the message.
        let (reference, artifact_id) = attach_target_fixture(&state, &conv.id);
        {
            let conn = state.db.lock().unwrap();
            let stored = serde_json::to_string(&reference).unwrap();
            repo::message::set_edit_target_json(&conn, &user.id, Some(&stored)).unwrap();
        }
        let replay = chat_edit_resend_impl(
            &state,
            conv.id.clone(),
            user.id.clone(),
            "edited with target".into(),
            model_id.clone(),
            None,
            Some(ActiveArtifactContext {
                artifact_id,
                displayed_version_id: None,
            }),
            None,
            Some(ToolApprovalPolicy::Allow),
            Some(true),
        )
        .await
        .unwrap();
        assert_eq!(replay.edit_target.as_ref(), Some(&reference));
        assert!(replay
            .prepared
            .request
            .system
            .as_deref()
            .unwrap_or("")
            .contains("Targeted edit target selected by the user"));

        // Stale/malformed stored edit target is cleared instead of blocking the edit.
        {
            let conn = state.db.lock().unwrap();
            repo::message::set_edit_target_json(&conn, &user.id, Some("{not-json")).unwrap();
        }
        let cleared = chat_edit_resend_impl(
            &state,
            conv.id.clone(),
            user.id.clone(),
            "edited after stale target".into(),
            model_id.clone(),
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert!(cleared.edit_target.is_none());
        {
            let conn = state.db.lock().unwrap();
            assert_eq!(repo::message::get_edit_target_json(&conn, &user.id).unwrap(), None);
        }

        // Empty prose with a persisted image adds the image placeholder note + image part.
        let image = store_asset(
            &state,
            "pixel.png",
            AssetKind::Image,
            "image/png",
            &tiny_png(),
            true,
        );
        {
            let conn = state.db.lock().unwrap();
            repo::asset::attach_to_message(&conn, &user.id, &image.id, Some("F2"), None, true)
                .unwrap();
        }
        let image_command = chat_edit_resend_impl(
            &state,
            conv.id.clone(),
            user.id.clone(),
            "   ".into(),
            model_id.clone(),
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert!(!image_command
            .prepared
            .request
            .messages
            .iter()
            .rev()
            .find(|m| m.role == MessageRole::User)
            .unwrap()
            .images
            .is_empty());

        // Image-only conversation with empty prose adds the placeholder note.
        let image_conv = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "Image only").unwrap()
        };
        let image_user = {
            let conn = state.db.lock().unwrap();
            let msg = repo::message::insert(
                &conn,
                &image_conv.id,
                MessageRole::User,
                "old",
                MessageStatus::Done,
                None,
            )
            .unwrap();
            repo::asset::attach_to_message(&conn, &msg.id, &image.id, Some("F1"), None, true)
                .unwrap();
            repo::message::insert(
                &conn,
                &image_conv.id,
                MessageRole::Assistant,
                "old answer",
                MessageStatus::Done,
                Some(&model_id),
            )
            .unwrap();
            msg
        };
        let image_only_command = chat_edit_resend_impl(
            &state,
            image_conv.id.clone(),
            image_user.id.clone(),
            "   ".into(),
            model_id.clone(),
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        let image_only_user = image_only_command
            .prepared
            .request
            .messages
            .iter()
            .rev()
            .find(|m| m.role == MessageRole::User)
            .unwrap();
        assert!(image_only_user.content.contains("已附带图片"));
        assert!(!image_only_user.images.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chat_rollback_cancel_lock_and_approval_impls() {
        let (state, dir) = chat_state("misc");
        let conv = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "Rollback").unwrap()
        };
        let user;
        let assistant;
        {
            let conn = state.db.lock().unwrap();
            user = repo::message::insert(
                &conn,
                &conv.id,
                MessageRole::User,
                "hi",
                MessageStatus::Done,
                None,
            )
            .unwrap();
            assistant = repo::message::insert(
                &conn,
                &conv.id,
                MessageRole::Assistant,
                "hello",
                MessageStatus::Done,
                None,
            )
            .unwrap();
        }
        let rolled = chat_rollback_impl(&state, conv.id.clone(), user.id.clone()).unwrap();
        assert_eq!(rolled.removed_message_ids, vec![user.id.clone(), assistant.id.clone()]);
        assert_eq!(
            chat_rollback_impl(&state, "missing".into(), user.id.clone())
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        // Cancel marks known tokens and treats unknown ids as no-op.
        let token = CancellationToken::new();
        state
            .inflight
            .lock()
            .unwrap()
            .insert("req-1".into(), token.clone());
        chat_cancel_impl(&state, "req-1".into()).unwrap();
        assert!(token.is_cancelled());
        chat_cancel_impl(&state, "unknown".into()).unwrap();

        // Approval resolution rejects unknown ids and resolves live requests.
        assert_eq!(
            chat_approve_tool_impl(
                &state,
                "req".into(),
                "call".into(),
                "missing-approval".into(),
                ToolApprovalDecision::AllowOnce,
            )
            .unwrap_err()
            .kind,
            ErrorKind::NotFound
        );
        let runtime_handle = tokio::runtime::Runtime::new().unwrap();
        runtime_handle.block_on(async {
            let descriptor = TestTool.descriptor();
            let context = ToolContext {
                conversation_id: "conv".into(),
                assistant_message_id: "assistant".into(),
                request_id: "req-approve".into(),
                call_id: "call-approve".into(),
            };
            let approvals = state.tool_approvals.clone();
            let cancel = CancellationToken::new();
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let pending = tokio::spawn(async move {
                approvals
                    .request(&context, &descriptor, Vec::new(), &cancel, move |event| {
                        let _ = tx.send(event);
                    })
                    .await
            });
            let event = rx.recv().await.unwrap();
            let (request_id, call_id, approval_id) = match event {
                ChatEvent::ToolApprovalRequired {
                    request_id,
                    call_id,
                    approval_id,
                    ..
                } => (request_id, call_id, approval_id),
                other => panic!("unexpected event: {other:?}"),
            };
            chat_approve_tool_impl(
                &state,
                request_id,
                call_id,
                approval_id,
                ToolApprovalDecision::Deny,
            )
            .unwrap();
            assert_eq!(
                pending.await.unwrap().unwrap(),
                ToolApprovalDecision::Deny
            );
        });

        // Poisoning the inflight lock and DB lock maps to internal errors.
        let db = state.db.clone();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = db.lock().unwrap();
            panic!("poison");
        }));
        assert!(lock_db(&state).is_err());
        // A fresh state per poisoned mutex keeps tests isolated.
        let (poison_state, poison_dir) = chat_state("poison");
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = poison_state.inflight.lock().unwrap();
            panic!("poison inflight");
        }));
        assert_eq!(
            chat_cancel_impl(&poison_state, "req".into())
                .unwrap_err()
                .kind,
            ErrorKind::Internal
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&poison_dir);
    }

    struct FakeChatAdapter {
        start_error: Option<AppError>,
        chunks: Vec<crate::provider::StreamChunk>,
    }

    #[async_trait]
    impl ProviderAdapter for FakeChatAdapter {
        async fn stream(
            &self,
            _req: ChatRequest,
            _cancel: CancellationToken,
        ) -> AppResult<BoxStream<'static, AppResult<crate::provider::StreamChunk>>> {
            if let Some(error) = &self.start_error {
                return Err(error.clone());
            }
            let chunks = self.chunks.clone();
            Ok(stream::iter(chunks.into_iter().map(Ok)).boxed())
        }

        async fn list_models(&self) -> AppResult<Vec<RemoteModel>> {
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn run_stream_core_persists_done_and_handles_oauth_branch_and_start_error() {
        let (state, dir) = chat_state("stream-core");
        let (_provider_id, model_id) = seed_model(&state, Protocol::OpenAiChat, Some("openai"), "gpt-4o");
        let conv = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "Stream").unwrap()
        };
        let assistant = {
            let conn = state.db.lock().unwrap();
            repo::message::insert(
                &conn,
                &conv.id,
                MessageRole::Assistant,
                "",
                MessageStatus::Streaming,
                Some(&model_id),
            )
            .unwrap()
        };
        let adapter = FakeChatAdapter {
            start_error: None,
            chunks: vec![
                crate::provider::StreamChunk::Delta("hi".into()),
                crate::provider::StreamChunk::TurnComplete(crate::provider::TurnFinishReason::Stop),
            ],
        };
        let mut events = Vec::new();
        let (outcome, done) = run_stream_core(
            &state,
            &assistant.id,
            runtime::build_request("gpt-4o", &[]),
            Vec::new(),
            None,
            &adapter,
            None,
            CancellationToken::new(),
            None,
            |event| events.push(event),
        )
        .await;
        assert!(done);
        assert_eq!(outcome.status, MessageStatus::Done);
        assert_eq!(events.last(), Some(&ChatEvent::Done));
        let saved = {
            let conn = state.db.lock().unwrap();
            repo::message::get(&conn, &assistant.id).unwrap()
        };
        assert_eq!(saved.content, "hi");
        assert_eq!(saved.status, MessageStatus::Done);

        // OAuth branch wires the refresh closure without invoking it when the stream succeeds.
        let oauth_assistant = {
            let conn = state.db.lock().unwrap();
            repo::message::insert(
                &conn,
                &conv.id,
                MessageRole::Assistant,
                "",
                MessageStatus::Streaming,
                Some(&model_id),
            )
            .unwrap()
        };
        let (outcome, done) = run_stream_core(
            &state,
            &oauth_assistant.id,
            runtime::build_request("gpt-4o", &[]),
            Vec::new(),
            None,
            &adapter,
            Some((
                "oauth-provider".into(),
                ProviderConfig {
                    protocol: Protocol::OpenAiChat,
                    base_url: "https://api.openai.com/v1".into(),
                    api_key: "sk-test".into(),
                    auth_mode: AuthMode::CodexOAuth,
                    account_id: None,
                },
            )),
            CancellationToken::new(),
            None,
            |_| {},
        )
        .await;
        assert!(done);
        assert_eq!(outcome.status, MessageStatus::Done);

        // Start error reports Error and no done event.
        let error_adapter = FakeChatAdapter {
            start_error: Some(AppError::new(ErrorKind::Auth, "bad key")),
            chunks: Vec::new(),
        };
        let (outcome, done) = run_stream_core(
            &state,
            &oauth_assistant.id,
            runtime::build_request("gpt-4o", &[]),
            Vec::new(),
            None,
            &error_adapter,
            None,
            CancellationToken::new(),
            None,
            |_| {},
        )
        .await;
        assert!(!done);
        assert_eq!(outcome.status, MessageStatus::Error);
        assert_eq!(outcome.error.unwrap().kind, ErrorKind::Auth);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
