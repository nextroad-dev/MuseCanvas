//! Tauri commands for staged research runs, manual snapshot search, and citation queries/exports.

use super::conversation::lock_db;
use super::web_search::resolve_pinned_search_provider;
use crate::citations::binding::{list_message_sources, list_messages_sources, list_version_sources};
use crate::provider::{adapter_for, ProviderAdapter};
use crate::research::runner::{
    AdapterGeneratePort, RealSearchPort, ResearchGeneratePort, ResearchSearchPort, execute,
};
use crate::runtime;
use tauri::ipc::Channel;
use crate::citations::export::{to_json_manifest, ExportedSourceManifest};
use crate::citations::{LabelAllocator, LabelGroup};
use crate::contract::{
    AppError, AppResult, ChatEvent, ErrorKind, ResearchRun, ResearchRunDetail, ResearchStage,
    SourceBindingView, ThinkingSetting, WebSearchMode,
};
use crate::repo;
use crate::research::{
    begin_batch_dispatch, compute_query_hash, confirm_resume, create_run, finish_batch, get_run,
    get_run_detail, list_runs_for_conversation, persist_search_result_snapshots, transition_stage,
    update_budget_limit, BatchStatus, CreateRunInput, DispatchBatchInput, DispatchOutcome,
    ResearchMode,
};
use crate::tools::web_search::{
    provider_from_record, PinnedSearchProvider, SearchProvider, SearchQuery,
};
use crate::AppState;
use std::collections::{HashMap, HashSet};
use std::time::Instant;
use tauri::State;
use tokio_util::sync::CancellationToken;

struct ResearchInflightCleanup<'a> {
    state: &'a AppState,
    key: String,
}

impl Drop for ResearchInflightCleanup<'_> {
    fn drop(&mut self) {
        if let Ok(mut map) = self.state.inflight.lock() {
            map.remove(&self.key);
        }
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn research_run_create(
    state: State<'_, AppState>,
    conversation_id: String,
    goal: String,
    subquestions: Option<Vec<String>>,
    expected_output: Option<String>,
    provider_id: Option<String>,
    budget_limit: Option<u32>,
    request_id: Option<String>,
) -> AppResult<ResearchRun> {
    let conn = lock_db(&state)?;
    repo::conversation::get(&conn, &conversation_id)?;
    let pinned = resolve_pinned_search_provider(&conn, provider_id.as_deref()).ok();
    create_run(
        &conn,
        &CreateRunInput {
            conversation_id,
            request_id,
            goal,
            subquestions: subquestions.unwrap_or_default(),
            expected_output,
            mode: ResearchMode::Research,
            allowed_provider_id: pinned.as_ref().map(|p| p.id.clone()),
            allowed_provider_name: pinned.as_ref().map(|p| p.name.clone()),
            allowed_provider_kind: pinned.as_ref().map(|p| p.kind),
            allowed_provider_revision: pinned.as_ref().map(|p| p.revision),
            budget_limit,
            initial_stage: ResearchStage::Draft,
        },
    )
}

#[tauri::command]
pub fn research_run_get(state: State<'_, AppState>, run_id: String) -> AppResult<ResearchRunDetail> {
    let _admission = crate::backup::maintenance::begin_operation(&state.db)?;
    let conn = lock_db(&state)?;
    get_run_detail(&conn, &run_id)
}

#[tauri::command]
pub fn research_run_list(
    state: State<'_, AppState>,
    conversation_id: String,
) -> AppResult<Vec<ResearchRun>> {
    let conn = lock_db(&state)?;
    repo::conversation::get(&conn, &conversation_id)?;
    list_runs_for_conversation(&conn, &conversation_id)
}

#[tauri::command]
pub fn research_run_confirm(
    state: State<'_, AppState>,
    run_id: String,
    budget_limit: Option<u32>,
) -> AppResult<ResearchRun> {
    let conn = lock_db(&state)?;
    let current = get_run(&conn, &run_id)?;
    if let Some(limit) = budget_limit {
        update_budget_limit(&conn, &run_id, limit)?;
    }
    let next = if current.stage == ResearchStage::Draft {
        ResearchStage::AwaitingConfirm
    } else {
        ResearchStage::Searching
    };
    transition_stage(&conn, &run_id, next, None, None)
}

#[tauri::command]
pub fn research_run_advance(
    state: State<'_, AppState>,
    run_id: String,
    stage: ResearchStage,
) -> AppResult<ResearchRun> {
    let conn = lock_db(&state)?;
    let current = get_run(&conn, &run_id)?;
    if current.reconfirm_required && stage == ResearchStage::Searching {
        return Err(AppError::invalid(
            "任务已中断，请先调用恢复确认并核对剩余目标与预算。",
        ));
    }
    transition_stage(&conn, &run_id, stage, None, None)
}

#[tauri::command]
pub fn research_run_update_budget(
    state: State<'_, AppState>,
    run_id: String,
    budget_limit: u32,
) -> AppResult<ResearchRun> {
    let conn = lock_db(&state)?;
    update_budget_limit(&conn, &run_id, budget_limit)
}

#[tauri::command]
pub fn research_run_resume_confirm(
    state: State<'_, AppState>,
    run_id: String,
    goal: Option<String>,
    budget_limit: Option<u32>,
) -> AppResult<ResearchRun> {
    let conn = lock_db(&state)?;
    confirm_resume(&conn, &run_id, goal.as_deref(), budget_limit)
}

#[tauri::command]
pub fn research_run_cancel(state: State<'_, AppState>, run_id: String) -> AppResult<ResearchRun> {
    let run = {
        let conn = lock_db(&state)?;
        transition_stage(&conn, &run_id, ResearchStage::Cancelled, None, None)?
    };
    let inflight_key = format!("research:{run_id}");
    if let Ok(map) = state.inflight.lock() {
        if let Some(token) = map.get(&inflight_key) {
            token.cancel();
        }
    }
    Ok(run)
}

#[tauri::command]
pub fn research_run_reject(state: State<'_, AppState>, run_id: String) -> AppResult<ResearchRun> {
    let conn = lock_db(&state)?;
    transition_stage(&conn, &run_id, ResearchStage::Rejected, None, None)
}

/// Executes a confirmed research run: fixed search service batches, grounded generation,
/// message/source binding, and progress events. Runtime failures are written to the run
/// terminal state and returned as `Ok(detail)` so the UI can render the stored message.
#[tauri::command]
pub async fn research_run_execute(
    state: State<'_, AppState>,
    run_id: String,
    model_id: String,
    thinking: Option<ThinkingSetting>,
    on_event: Channel<ChatEvent>,
) -> AppResult<ResearchRunDetail> {
    let _admission = crate::backup::maintenance::begin_operation(&state.db)?;
    // Resolve the fixed search service recorded at run creation; never fall back to a
    // default provider. A missing service, a revision drift, or a missing credential is a
    // terminal failure: the run cannot resume against a stale service.
    crate::commands::settings::register_outbound_db(&state.db);
    let mut emit = |event: ChatEvent| {
        let _ = on_event.send(event);
    };
    let fail_with = |message: String, kind: ErrorKind| -> AppResult<ResearchRunDetail> {
        let detail = {
            let conn = lock_db(&state)?;
            transition_stage(&conn, &run_id, ResearchStage::Searching, None, None)?;
            transition_stage(
                &conn,
                &run_id,
                ResearchStage::Failed,
                Some(kind),
                Some(&message),
            )?;
            get_run_detail(&conn, &run_id)?
        };
        let _ = on_event.send(ChatEvent::ResearchProgress {
            run_id: run_id.clone(),
            batch_id: None,
            stage: ResearchStage::Failed,
            budget_used: detail.run.budget_used,
            budget_limit: detail.run.budget_limit,
            reconfirm_required: false,
            message: message.clone(),
        });
        Ok(detail)
    };

    let run = {
        let conn = lock_db(&state)?;
        get_run(&conn, &run_id)?
    };
    let pinned = match run.allowed_provider_id.as_deref() {
        Some(id) if !id.is_empty() => {
            // Real DB errors from `find` propagate via `?`; an empty result means the pinned
            // service was deleted, which is a terminal failure. The connection guard is dropped
            // before `fail_with` re-locks the database.
            let rec = {
                let conn = lock_db(&state)?;
                repo::search::find(&conn, id)?
            };
            match rec {
                None => {
                    return fail_with(
                        "搜索服务配置已变更或已被删除，请重新发起研究。".to_owned(),
                        ErrorKind::Provider,
                    )
                }
                Some(rec) => {
                    if run.allowed_provider_revision != Some(rec.revision) {
                        return fail_with(
                            "搜索服务配置已变更或已被删除，请重新发起研究。".to_owned(),
                            ErrorKind::Provider,
                        );
                    }
                    PinnedSearchProvider {
                        id: rec.id,
                        kind: rec.kind,
                        name: rec.name,
                        revision: rec.revision,
                        credential_ref: rec.credential_ref,
                    }
                }
            }
        }
        _ => {
            return fail_with(
                "搜索服务配置已变更或已被删除，请重新发起研究。".to_owned(),
                ErrorKind::Provider,
            )
        }
    };
    // Validate strict offline before launching research search/generation
    let outbound_check = {
        let conn = lock_db(&state)?;
        crate::runtime::ensure_outbound_allowed(
            &conn,
            crate::tools::web_search::endpoint_for(pinned.kind),
            "research",
            Some(&run.conversation_id),
            Some(&run_id),
        )
    };
    if let Err(err) = outbound_check {
        return fail_with(err.message, err.kind);
    }

    let search_provider = match provider_from_record(&pinned, state.creds.clone()) {
        Ok(provider) => provider,
        Err(err) => {
            return fail_with(err.message.clone(), err.kind);
        }
    };
    let search_port: Box<dyn ResearchSearchPort> = Box::new(RealSearchPort::new(search_provider));

    // Validate the model and build a generation adapter from its provider config.
    let adapter: Box<dyn ProviderAdapter> = {
        let conn = lock_db(&state)?;
        let target = runtime::resolve_target(&conn, &*state.creds, &model_id)?;
        adapter_for(target.config, state.http.clone())?
    };
    let generate_port: Box<dyn ResearchGeneratePort> = Box::new(AdapterGeneratePort::new(adapter));

    let inflight_key = format!("research:{run_id}");
    let cancel_token = CancellationToken::new();
    if let Ok(mut map) = state.inflight.lock() {
        map.insert(inflight_key.clone(), cancel_token.clone());
    }
    let _inflight = ResearchInflightCleanup {
        state: &state,
        key: inflight_key,
    };
    execute(
        &state,
        &run_id,
        &model_id,
        thinking,
        search_port.as_ref(),
        generate_port.as_ref(),
        &cancel_token,
        &mut emit,
    )
    .await
}

pub const SOURCES_BATCH_LIMIT: usize = 100;

#[tauri::command]
pub fn sources_for_message(
    state: State<'_, AppState>,
    message_id: String,
) -> AppResult<Vec<SourceBindingView>> {
    let conn = lock_db(&state)?;
    list_message_sources(&conn, &message_id)
}

#[tauri::command]
pub fn sources_for_messages(
    state: State<'_, AppState>,
    conversation_id: String,
    message_ids: Vec<String>,
) -> AppResult<HashMap<String, Vec<SourceBindingView>>> {
    sources_for_messages_inner(&state, &conversation_id, &message_ids)
}

pub(crate) fn sources_for_messages_inner(
    state: &AppState,
    conversation_id: &str,
    message_ids: &[String],
) -> AppResult<HashMap<String, Vec<SourceBindingView>>> {
    let mut seen = HashSet::with_capacity(message_ids.len());
    let unique_ids: Vec<String> = message_ids
        .iter()
        .filter(|id| !id.is_empty() && seen.insert(id.as_str()))
        .cloned()
        .collect();

    // Always verify conversation existence so invalid conversation IDs surface as NotFound.
    if unique_ids.is_empty() {
        let conn = lock_db(state)?;
        repo::conversation::get(&conn, conversation_id)?;
        return Ok(HashMap::new());
    }

    let mut combined: HashMap<String, Vec<SourceBindingView>> = HashMap::new();
    for (idx, chunk) in unique_ids.chunks(SOURCES_BATCH_LIMIT).enumerate() {
        // Acquire and release the DB mutex per chunk to avoid holding the lock across large batches.
        let conn = lock_db(state)?;
        if idx == 0 {
            repo::conversation::get(&conn, conversation_id)?;
        }
        let chunk_map = list_messages_sources(&conn, conversation_id, chunk)?;
        for (mid, views) in chunk_map {
            combined.insert(mid, views);
        }
    }
    Ok(combined)
}

#[tauri::command]
pub fn sources_for_artifact_version(
    state: State<'_, AppState>,
    artifact_id: String,
    version_id: String,
) -> AppResult<Vec<SourceBindingView>> {
    let conn = lock_db(&state)?;
    list_version_sources(&conn, &artifact_id, &version_id)
}

#[tauri::command]
pub fn sources_export_manifest(
    state: State<'_, AppState>,
    entity_kind: String,
    entity_id: String,
    version_id: Option<String>,
    content: String,
) -> AppResult<ExportedSourceManifest> {
    let conn = lock_db(&state)?;
    let sources = match entity_kind.as_str() {
        "message" => list_message_sources(&conn, &entity_id)?,
        "artifact" => {
            let vid = version_id.as_deref().ok_or_else(|| {
                AppError::invalid("artifact source manifest requires versionId")
            })?;
            list_version_sources(&conn, &entity_id, vid)?
        }
        _ => return Err(AppError::invalid("entityKind must be message or artifact")),
    };
    Ok(to_json_manifest(
        &entity_kind,
        &entity_id,
        version_id.as_deref(),
        &content,
        &sources,
    ))
}

/// Runs a manual search strictly bound to the selected provider, recording an immutable batch
/// and deduplicated `source_snapshots` labeled `A1`, `A2`, ...
/// Retries with identical `(run_id, query, filters)` reuse snapshots at zero extra request cost.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn manual_search_with_snapshot(
    state: State<'_, AppState>,
    conversation_id: String,
    run_id: Option<String>,
    call_id: Option<String>,
    provider_id: Option<String>,
    expected_revision: Option<u32>,
    query: String,
    language: Option<String>,
    time_range: Option<String>,
    max_results: Option<u8>,
    strict_language_filter: Option<bool>,
) -> AppResult<Vec<SourceBindingView>> {
    manual_search_with_snapshot_inner(
        &state,
        conversation_id,
        run_id,
        call_id,
        provider_id,
        expected_revision,
        query,
        language,
        time_range,
        max_results,
        strict_language_filter,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn manual_search_with_snapshot_inner(
    state: &AppState,
    conversation_id: String,
    run_id: Option<String>,
    call_id: Option<String>,
    provider_id: Option<String>,
    expected_revision: Option<u32>,
    query: String,
    language: Option<String>,
    time_range: Option<String>,
    max_results: Option<u8>,
    strict_language_filter: Option<bool>,
    provider_override: Option<std::sync::Arc<dyn SearchProvider>>,
) -> AppResult<Vec<SourceBindingView>> {
    let _admission = crate::backup::maintenance::begin_operation(&state.db)?;
    crate::commands::settings::register_outbound_db(&state.db);
    let parsed_query = SearchQuery::with_options(
        &query,
        language.as_deref(),
        time_range.as_deref(),
        max_results.map(usize::from),
        strict_language_filter.unwrap_or(false),
    )?;
    let request_id = run_id.clone().or_else(|| call_id.clone());
    let (pinned, resolved_run_id, dispatch_outcome) = {
        let conn = lock_db(state)?;
        repo::conversation::get(&conn, &conversation_id)?;
        let prefs = repo::settings::get_runtime_preferences(&conn)?;
        if prefs.web_search_mode == WebSearchMode::Off {
            return Err(AppError::invalid(
                "联网检索当前已关闭，请在「工具与连接 → 联网检索」中开启「仅手动」或「允许模型请求」。",
            ));
        }
        let pinned = resolve_pinned_search_provider(&conn, provider_id.as_deref())?;
        crate::runtime::ensure_outbound_allowed(
            &conn,
            crate::tools::web_search::endpoint_for(pinned.kind),
            "search",
            Some(&conversation_id),
            request_id.as_deref(),
        )?;
        if let Some(expected) = expected_revision {
            if pinned.revision != expected {
                return Err(AppError::invalid(
                    "搜索服务配置已变更，请重新核对后再发起检索。",
                ));
            }
        }
        let rid = match run_id {
            Some(existing) => existing,
            None => {
                let created = create_run(
                    &conn,
                    &CreateRunInput {
                        conversation_id: conversation_id.clone(),
                        request_id: None,
                        goal: parsed_query.query.clone(),
                        subquestions: Vec::new(),
                        expected_output: None,
                        mode: ResearchMode::Manual,
                        allowed_provider_id: Some(pinned.id.clone()),
                        allowed_provider_name: Some(pinned.name.clone()),
                        allowed_provider_kind: Some(pinned.kind),
                        allowed_provider_revision: Some(pinned.revision),
                        budget_limit: Some(2),
                        initial_stage: ResearchStage::Draft,
                    },
                )?;
                transition_stage(&conn, &created.id, ResearchStage::AwaitingConfirm, None, None)?;
                transition_stage(&conn, &created.id, ResearchStage::Searching, None, None)?;
                created.id
            }
        };
        let qhash = compute_query_hash(
            &pinned.id,
            Some(pinned.revision),
            &parsed_query.query,
            parsed_query.language.as_deref(),
            parsed_query.time_range.as_deref(),
            parsed_query.max_results,
            parsed_query.strict_language_filter,
        );
        let outcome = begin_batch_dispatch(
            &conn,
            &DispatchBatchInput {
                run_id: rid.clone(),
                call_id,
                turn_index: 1,
                query_hash: qhash,
                query_text: parsed_query.query.clone(),
                filters: serde_json::json!({
                    "language": parsed_query.language,
                    "timeRange": parsed_query.time_range,
                    "maxResults": parsed_query.max_results,
                    "strictLanguageFilter": parsed_query.strict_language_filter,
                }),
                provider_id: pinned.id.clone(),
                provider_name: pinned.name.clone(),
                provider_kind: pinned.kind,
                provider_revision: pinned.revision,
            },
        )?;
        (pinned, rid, outcome)
    };

    let batch = match dispatch_outcome {
        DispatchOutcome::Proceed(b) => b,
        DispatchOutcome::ReuseExisting {
            source_batch_id, ..
        } => {
            let conn = lock_db(state)?;
            let mut stmt = conn.prepare(
                "SELECT id FROM source_snapshots WHERE batch_id = ?1 ORDER BY created_at ASC",
            )?;
            let ids: Vec<String> = stmt
                .query_map([&source_batch_id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let mut alloc = LabelAllocator::new();
            let mut views = Vec::new();
            for (idx, sid) in ids.into_iter().enumerate() {
                let snap = crate::citations::binding::get_source_snapshot(&conn, &sid)?;
                let status = if snap.supports_facts {
                    crate::contract::SourceVerificationStatus::Verified
                } else {
                    crate::contract::SourceVerificationStatus::LinkLeadOnly
                };
                views.push(SourceBindingView {
                    binding_id: repo::new_id(),
                    local_label: alloc.next(LabelGroup::Manual),
                    label_group: crate::contract::CitationLabelGroup::Manual,
                    position: Some(idx as i64),
                    anchor: None,
                    verification_status: status,
                    snapshot: snap,
                });
            }
            return Ok(views);
        }
        DispatchOutcome::IdempotentExisting(existing) => {
            let conn = lock_db(state)?;
            let mut stmt = conn.prepare(
                "SELECT id FROM source_snapshots WHERE batch_id = ?1 ORDER BY created_at ASC",
            )?;
            let ids: Vec<String> = stmt
                .query_map([&existing.id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let mut alloc = LabelAllocator::new();
            let mut views = Vec::new();
            for (idx, sid) in ids.into_iter().enumerate() {
                let snap = crate::citations::binding::get_source_snapshot(&conn, &sid)?;
                let status = if snap.supports_facts {
                    crate::contract::SourceVerificationStatus::Verified
                } else {
                    crate::contract::SourceVerificationStatus::LinkLeadOnly
                };
                views.push(SourceBindingView {
                    binding_id: repo::new_id(),
                    local_label: alloc.next(LabelGroup::Manual),
                    label_group: crate::contract::CitationLabelGroup::Manual,
                    position: Some(idx as i64),
                    anchor: None,
                    verification_status: status,
                    snapshot: snap,
                });
            }
            return Ok(views);
        }
    };

    let destination = crate::tools::web_search::endpoint_for(pinned.kind).to_owned();
    let adapter = match provider_override {
        Some(provider) => provider,
        None => provider_from_record(&pinned, state.creds.clone())?,
    };
    let inflight_key = format!("research-manual:{resolved_run_id}:{}", batch.id);
    let cancel = CancellationToken::new();
    if let Ok(mut map) = state.inflight.lock() {
        map.insert(inflight_key.clone(), cancel.clone());
    }
    let _inflight = ResearchInflightCleanup {
        state,
        key: inflight_key.clone(),
    };
    let started = Instant::now();
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(AppError::new(ErrorKind::Network, "web search cancelled")),
        res = adapter.search(&parsed_query, cancel.clone()) => res,
    };
    let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;

    match result {
        Ok(res) => {
            let bytes = serde_json::to_vec(&res)
                .map(|value| value.len() as u64)
                .unwrap_or(0);
            crate::runtime::record_outbound_audit_db(
                state.db.as_ref(),
                &destination,
                "search",
                bytes,
                "allowed",
                Some(&conversation_id),
                Some(&inflight_key),
            );
            let conn = lock_db(state)?;
            let mut alloc = LabelAllocator::new();
            let bound = persist_search_result_snapshots(
                &conn,
                Some(&resolved_run_id),
                Some(&batch.id),
                &parsed_query.query,
                LabelGroup::Manual,
                &res,
                &mut alloc,
            )?;
            finish_batch(
                &conn,
                &batch.id,
                BatchStatus::Completed,
                duration_ms,
                bound.len() as u32,
                None,
            )?;
            Ok(bound)
        }
        Err(err) => {
            let cancelled = cancel.is_cancelled()
                || err.message.contains("取消")
                || err.message.to_ascii_lowercase().contains("cancel");
            let offline = err.message.contains("严格离线");
            if !offline {
                let outcome = if cancelled { "cancelled" } else { "error" };
                crate::runtime::record_outbound_audit_db(
                    state.db.as_ref(),
                    &destination,
                    "search",
                    0,
                    outcome,
                    Some(&conversation_id),
                    Some(&inflight_key),
                );
            }
            let conn = lock_db(state)?;
            let status = if cancelled {
                BatchStatus::Cancelled
            } else if err.kind == ErrorKind::Network && err.message.contains("timed out") {
                BatchStatus::Timeout
            } else {
                BatchStatus::Failed
            };
            finish_batch(&conn, &batch.id, status, duration_ms, 0, Some(&err))?;
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::citations::binding::{bind_sources_to_message, insert_source_snapshot};
    use crate::citations::{
        CitationLabelGroup, SnippetBasis, SourceBindingDraft, SourceKind, SourceSnapshotInput,
    };
    use crate::contract::{
        CredentialStore, InMemoryCredentialStore, MessageRole, MessageStatus, NewProvider,
        Protocol, WebSearchSource,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn state_arg(state: &AppState) -> State<'_, AppState> {
        assert_eq!(
            std::mem::size_of::<State<'_, AppState>>(),
            std::mem::size_of::<&AppState>()
        );
        // SAFETY: `tauri::State` is a single-reference wrapper around a managed value;
        // tests construct it directly instead of booting a full Tauri runtime.
        unsafe { std::mem::transmute::<&AppState, State<'_, AppState>>(state) }
    }

    #[test]
    fn sources_for_messages_command_enforces_conversation_and_camel_case_json() {
        let state = AppState::new(repo::test_conn(), Arc::new(InMemoryCredentialStore::new()));
        let (conv_a, conv_b, msg_a, msg_b) = {
            let conn = state.db.lock().unwrap();
            let conv_a = repo::conversation::create(&conn, "A").unwrap();
            let conv_b = repo::conversation::create(&conn, "B").unwrap();
            let msg_a = repo::message::insert(&conn, &conv_a.id, MessageRole::Assistant, "[A1]", MessageStatus::Done, None).unwrap();
            let msg_b = repo::message::insert(&conn, &conv_b.id, MessageRole::Assistant, "[A1]", MessageStatus::Done, None).unwrap();
            let snap = insert_source_snapshot(
                &conn,
                &SourceSnapshotInput {
                    kind: SourceKind::Web,
                    origin_key: Some("cmd-test:1".into()),
                    title: "Cmd Ref".into(),
                    safe_url: Some("https://example.invalid/cmd".into()),
                    canonical_url: Some("https://example.invalid/cmd".into()),
                    domain: Some("example.invalid".into()),
                    retrieved_at: 1000,
                    published_at: None,
                    provider_id: None,
                    provider_display_name: None,
                    provider_kind: None,
                    batch_id: None,
                    run_id: None,
                    query_text: None,
                    snippet: "cmd snippet".into(),
                    snippet_basis: SnippetBasis::SearchSnippet,
                    supports_facts: true,
                    asset_id: None,
                    asset_sha256: None,
                    asset_name: None,
                    locator: None,
                    warnings: vec![],
                    duplicate_of_source_id: None,
                    republication_of_source_id: None,
                },
            )
            .unwrap();
            let draft = [SourceBindingDraft {
                source_id: snap.id,
                local_label: "A1".into(),
                label_group: CitationLabelGroup::Manual,
                position: Some(0),
                anchor: None,
            }];
            bind_sources_to_message(&conn, &msg_a.id, &draft).unwrap();
            bind_sources_to_message(&conn, &msg_b.id, &draft).unwrap();
            (conv_a, conv_b, msg_a, msg_b)
        };

        // Missing conversation returns NotFound
        assert_eq!(
            sources_for_messages_inner(&state, "missing-conv", &[msg_a.id.clone()])
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        // Empty list for valid conversation returns empty map
        assert!(sources_for_messages_inner(&state, &conv_a.id, &[]).unwrap().is_empty());

        // Cross-conversation message B is strictly excluded when querying A
        let res = sources_for_messages_inner(
            &state,
            &conv_a.id,
            &[msg_a.id.clone(), msg_b.id.clone(), msg_a.id.clone()],
        )
        .unwrap();
        assert_eq!(res.len(), 1);
        assert!(res.contains_key(&msg_a.id));
        assert!(!res.contains_key(&msg_b.id));

        // Verify camelCase serialization matches TypeScript contract
        let json = serde_json::to_string(&res).unwrap();
        assert!(json.contains("\"bindingId\""));
        assert!(json.contains("\"localLabel\""));
        assert!(json.contains("\"verificationStatus\""));
        assert!(!json.contains("\"binding_id\""));
        let _ = conv_b;
    }

    struct ResetOffline;
    impl Drop for ResetOffline {
        fn drop(&mut self) {
            crate::runtime::set_strict_offline_active(false);
        }
    }

    struct ManualFakeSearch {
        endpoint: &'static str,
        calls: Arc<std::sync::atomic::AtomicUsize>,
        wait_for_cancel: bool,
    }

    #[async_trait::async_trait]
    impl SearchProvider for ManualFakeSearch {
        fn id(&self) -> &'static str {
            "tavily"
        }
        fn display_name(&self) -> &str {
            "Tavily"
        }
        fn endpoint_url(&self) -> &str {
            self.endpoint
        }
        async fn search(
            &self,
            _query: &SearchQuery,
            cancel: CancellationToken,
        ) -> AppResult<crate::contract::WebSearchResult> {
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.wait_for_cancel {
                cancel.cancelled().await;
                return Err(AppError::new(ErrorKind::Network, "web search cancelled"));
            }
            Ok(crate::contract::WebSearchResult {
                provider: "tavily".into(),
                search_depth: "basic".into(),
                retrieved_at: 1_700_000_000_000,
                sources: Vec::new(),
                provider_id: None,
                provider_name: Some("Tavily".into()),
                provider_revision: None,
                query: Some("q".into()),
                unsupported_filters: Vec::new(),
            })
        }
    }

    fn manual_state() -> (AppState, String, Arc<InMemoryCredentialStore>) {
        let conn = repo::test_conn();
        let creds = Arc::new(InMemoryCredentialStore::new());
        let conv = repo::conversation::create(&conn, "Manual").unwrap();
        let sp = repo::search::create(&conn, crate::contract::SearchProviderKind::Tavily, "Tavily").unwrap();
        creds.set(&sp.credential_ref, "tvly-test").unwrap();
        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                web_search_mode: Some(WebSearchMode::Manual),
                default_search_provider_id: Some(sp.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let state = AppState::new(conn, creds.clone());
        (state, conv.id, creds)
    }

    #[tokio::test]
    async fn maintenance_rejects_search_and_fetch_before_network_or_persistence() {
        let (state, conv_id, _creds) = manual_state();
        let maintenance = crate::backup::maintenance::begin_maintenance(&state.db).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let errors = [
            manual_search_with_snapshot_inner(
                &state, conv_id, None, None, None, None, "query".into(),
                None, None, None, None,
                Some(Arc::new(ManualFakeSearch {
                    endpoint: "https://api.tavily.com/search",
                    calls: calls.clone(),
                    wait_for_cancel: false,
                })),
            ).await.unwrap_err(),
            crate::commands::web_search::search_provider_test(state_arg(&state), "missing".into())
                .await.unwrap_err(),
            crate::commands::web_search::web_search_execute(
                state_arg(&state), None, None, "query".into(), None, None, None, None, None,
            ).await.unwrap_err(),
            crate::commands::web_fetch::fetch_provider_test(state_arg(&state), "missing".into())
                .await.unwrap_err(),
            crate::commands::web_fetch::fetch_reused_test_inner(
                &state, crate::contract::FetchStepTarget::LocalHttp,
            ).await.unwrap_err(),
        ];
        for error in errors {
            assert_eq!(error.kind, ErrorKind::Invalid);
            assert!(error.message.contains("维护"));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(state.inflight.lock().unwrap().is_empty());
        let conn = lock_db(&state).unwrap();
        let batches: i64 = conn.query_row("SELECT COUNT(*) FROM search_batches", [], |r| r.get(0)).unwrap();
        assert_eq!(batches, 0);
        assert!(repo::settings::list_outbound_audit(&conn, Some(10)).unwrap().is_empty());
        drop(maintenance);
        assert!(crate::backup::maintenance::begin_operation(&state.db).is_ok());
    }

    #[tokio::test]
    async fn manual_search_blocks_on_db_strict_offline_and_audits_real_endpoint_host() {
        let _serial = crate::commands::settings::outbound_test_lock().lock().unwrap();
        let _guard = ResetOffline;
        crate::runtime::set_strict_offline_active(false);
        let (state, conv_id, _creds) = manual_state();
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set_strict_offline(&conn, true).unwrap();
        }
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let provider: Arc<dyn SearchProvider> = Arc::new(ManualFakeSearch {
            endpoint: "https://api.tavily.com/search",
            calls: calls.clone(),
            wait_for_cancel: false,
        });
        assert_eq!(provider.id(), "tavily");
        assert_eq!(provider.display_name(), "Tavily");
        assert_eq!(provider.endpoint_url(), "https://api.tavily.com/search");
        let err = manual_search_with_snapshot_inner(
            &state,
            conv_id.clone(),
            None,
            Some("call-manual-offline".into()),
            None,
            None,
            "offline query".into(),
            None,
            None,
            None,
            None,
            Some(provider),
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("离线"));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        let conn = lock_db(&state).unwrap();
        let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].destination, "api.tavily.com");
        assert_eq!(logs[0].category, "search");
        assert_eq!(logs[0].outcome, "blocked_offline");
        assert_eq!(logs[0].conversation_id.as_deref(), Some(conv_id.as_str()));
        assert_eq!(logs[0].request_id.as_deref(), Some("call-manual-offline"));
    }

    #[tokio::test]
    async fn manual_search_registers_inflight_cancels_and_audits_cancelled() {
        let _serial = crate::commands::settings::outbound_test_lock().lock().unwrap();
        let _guard = ResetOffline;
        crate::runtime::set_strict_offline_active(false);
        let (state, conv_id, _creds) = manual_state();
        let state = Arc::new(state);
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let provider: Arc<dyn SearchProvider> = Arc::new(ManualFakeSearch {
            endpoint: "https://api.tavily.com/search",
            calls: calls.clone(),
            wait_for_cancel: true,
        });
        let st = state.clone();
        let conv = conv_id.clone();
        let handle = tokio::spawn(async move {
            manual_search_with_snapshot_inner(
                &st,
                conv,
                None,
                Some("call-manual-cancel".into()),
                None,
                None,
                "cancel query".into(),
                None,
                None,
                None,
                None,
                Some(provider),
            )
            .await
        });
        let (key, token) = {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
            loop {
                let found = state
                    .inflight
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(k, _)| k.starts_with("research-manual:"))
                    .map(|(k, t)| (k.clone(), t.clone()));
                if let Some(found) = found {
                    break found;
                }
                if tokio::time::Instant::now() >= deadline {
                    panic!("manual search did not register inflight cancellation token");
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        };
        assert!(crate::backup::maintenance::begin_maintenance(&state.db).is_err(),
            "an awaited search must prevent a concurrent restore");
        token.cancel();
        let result = tokio::time::timeout(std::time::Duration::from_secs(3), handle)
            .await
            .expect("cancelled manual search must abort promptly")
            .unwrap();
        let err = result.unwrap_err();
        assert!(err.message.to_ascii_lowercase().contains("cancel"));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(!state.inflight.lock().unwrap().contains_key(&key));
        assert!(crate::backup::maintenance::begin_maintenance(&state.db).is_ok(),
            "search cancellation must release maintenance admission");
        let conn = lock_db(&state).unwrap();
        let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
        let cancelled = logs
            .iter()
            .find(|l| l.category == "search" && l.outcome == "cancelled")
            .expect("manual search cancel audit");
        assert_eq!(cancelled.destination, "api.tavily.com");
        assert_eq!(cancelled.bytes, 0);
        assert_eq!(cancelled.request_id.as_deref(), Some(key.as_str()));
        assert_eq!(cancelled.conversation_id.as_deref(), Some(conv_id.as_str()));
        let batch_status: String = conn
            .query_row(
                "SELECT status FROM search_batches ORDER BY created_at DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(batch_status, "cancelled");
    }

    fn web_source(id: &str, title: &str, url: &str, snippet: &str) -> WebSearchSource {
        WebSearchSource {
            id: id.into(),
            title: title.into(),
            url: url.into(),
            snippet: snippet.into(),
            published_at: None,
            retrieved_at: 1_700_000_000_000,
            provider_id: None,
            provider_name: None,
            snippet_basis: None,
            supports_facts: None,
            domain: None,
            canonical_url: None,
            warnings: Vec::new(),
            source_id: None,
            local_label: None,
            duplicate_of: None,
            republication_of: None,
        }
    }

    enum ScriptedOutcome {
        Success(Vec<WebSearchSource>),
        Error(AppError),
    }

    struct ScriptedSearch {
        endpoint: &'static str,
        outcome: ScriptedOutcome,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl SearchProvider for ScriptedSearch {
        fn id(&self) -> &'static str {
            "tavily"
        }
        fn display_name(&self) -> &str {
            "Tavily"
        }
        fn endpoint_url(&self) -> &str {
            self.endpoint
        }
        async fn search(
            &self,
            _query: &SearchQuery,
            _cancel: CancellationToken,
        ) -> AppResult<crate::contract::WebSearchResult> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            match &self.outcome {
                ScriptedOutcome::Success(sources) => Ok(crate::contract::WebSearchResult {
                    provider: "tavily".into(),
                    search_depth: "basic".into(),
                    retrieved_at: 1_700_000_000_000,
                    sources: sources.clone(),
                    provider_id: None,
                    provider_name: Some("Tavily".into()),
                    provider_revision: None,
                    query: Some("q".into()),
                    unsupported_filters: Vec::new(),
                }),
                ScriptedOutcome::Error(err) => Err(err.clone()),
            }
        }
    }

    #[test]
    fn research_run_command_wrappers_cover_crud_stage_guards_and_cancel() {
        let state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        let conv = repo::conversation::create(&*state.db.lock().unwrap(), "Research").unwrap();

        // Create with no configured provider captures None allowed provider fields.
        let run = research_run_create(
            state_arg(&state),
            conv.id.clone(),
            "Initial goal".into(),
            Some(vec!["sub one".into()]),
            Some("outline".into()),
            None,
            Some(3),
            Some("req-1".into()),
        )
        .unwrap();
        assert_eq!(run.goal, "Initial goal");
        assert_eq!(run.subquestions, vec!["sub one".to_owned()]);
        assert_eq!(run.expected_output.as_deref(), Some("outline"));
        assert_eq!(run.mode, "research");
        assert_eq!(run.stage, ResearchStage::Draft);
        assert_eq!(run.budget_limit, 3);
        assert_eq!(run.request_id.as_deref(), Some("req-1"));
        assert!(run.allowed_provider_id.is_none());
        assert_eq!(
            research_run_create(
                state_arg(&state),
                "missing-conv".into(),
                "goal".into(),
                None,
                None,
                None,
                None,
                None
            )
            .unwrap_err()
            .kind,
            ErrorKind::NotFound
        );

        // With a provider override, allowed provider fields are captured.
        let sp = {
            let conn = lock_db(&state).unwrap();
            repo::search::create(&conn, crate::contract::SearchProviderKind::Tavily, "Tavily")
                .unwrap()
        };
        let pinned_run = research_run_create(
            state_arg(&state),
            conv.id.clone(),
            "Pinned goal".into(),
            None,
            None,
            Some(sp.id.clone()),
            None,
            None,
        )
        .unwrap();
        assert_eq!(pinned_run.allowed_provider_id.as_deref(), Some(sp.id.as_str()));
        assert_eq!(pinned_run.allowed_provider_name.as_deref(), Some("Tavily"));
        assert_eq!(
            pinned_run.allowed_provider_kind,
            Some(crate::contract::SearchProviderKind::Tavily)
        );
        assert_eq!(pinned_run.allowed_provider_revision, Some(1));

        let detail = research_run_get(state_arg(&state), run.id.clone()).unwrap();
        assert_eq!(detail.run.id, run.id);
        assert!(detail.batches.is_empty());
        assert!(detail.sources.is_empty());
        assert_eq!(
            research_run_get(state_arg(&state), "missing".into())
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        let listed = research_run_list(state_arg(&state), conv.id.clone()).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(
            research_run_list(state_arg(&state), "missing-conv".into())
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        // Confirm draft -> awaitingConfirm (with budget update), then awaitingConfirm -> searching.
        let confirmed = research_run_confirm(
            state_arg(&state),
            run.id.clone(),
            Some(5),
        )
        .unwrap();
        assert_eq!(confirmed.stage, ResearchStage::AwaitingConfirm);
        assert_eq!(confirmed.budget_limit, 5);
        let searching = research_run_confirm(state_arg(&state), run.id.clone(), None).unwrap();
        assert_eq!(searching.stage, ResearchStage::Searching);
        assert!(research_run_confirm(state_arg(&state), "missing".into(), None).is_err());

        // Advance command: valid transition, invalid transition, and reconfirm guard.
        let run2 = research_run_create(
            state_arg(&state),
            conv.id.clone(),
            "Advance goal".into(),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let advanced = research_run_advance(
            state_arg(&state),
            run2.id.clone(),
            ResearchStage::AwaitingConfirm,
        )
        .unwrap();
        assert_eq!(advanced.stage, ResearchStage::AwaitingConfirm);
        assert!(research_run_advance(
            state_arg(&state),
            run2.id.clone(),
            ResearchStage::Completed
        )
        .is_err());
        let run3 = research_run_create(
            state_arg(&state),
            conv.id.clone(),
            "Reconfirm goal".into(),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        {
            let conn = lock_db(&state).unwrap();
            conn.execute(
                "UPDATE research_runs SET reconfirm_required = 1 WHERE id = ?1",
                [&run3.id],
            )
            .unwrap();
        }
        let err = research_run_advance(
            state_arg(&state),
            run3.id.clone(),
            ResearchStage::Searching,
        )
        .unwrap_err();
        assert!(err.message.contains("恢复确认"));

        // Budget update wrapper.
        let budgeted = research_run_update_budget(state_arg(&state), run2.id.clone(), 4).unwrap();
        assert_eq!(budgeted.budget_limit, 4);
        assert!(research_run_update_budget(state_arg(&state), run2.id.clone(), 0).is_err());
        assert!(research_run_update_budget(state_arg(&state), "missing".into(), 2).is_err());

        // Resume confirm wrapper updates non-empty goal and budget, keeps goal on blank.
        let resumed = research_run_resume_confirm(
            state_arg(&state),
            run2.id.clone(),
            Some("  New goal  ".into()),
            Some(5),
        )
        .unwrap();
        assert_eq!(resumed.goal, "New goal");
        assert_eq!(resumed.budget_limit, 5);
        let resumed_blank = research_run_resume_confirm(
            state_arg(&state),
            run2.id.clone(),
            Some("   ".into()),
            None,
        )
        .unwrap();
        assert_eq!(resumed_blank.goal, "New goal");
        assert_eq!(resumed_blank.budget_limit, 5);
        assert!(research_run_resume_confirm(
            state_arg(&state),
            "missing".into(),
            None,
            None
        )
        .is_err());

        // Cancel wrapper cancels registered inflight token and moves to Cancelled.
        let run4 = research_run_create(
            state_arg(&state),
            conv.id.clone(),
            "Cancel goal".into(),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let token = CancellationToken::new();
        state
            .inflight
            .lock()
            .unwrap()
            .insert(format!("research:{}", run4.id), token.clone());
        let cancelled = research_run_cancel(state_arg(&state), run4.id.clone()).unwrap();
        assert_eq!(cancelled.stage, ResearchStage::Cancelled);
        assert!(token.is_cancelled());
        assert!(research_run_cancel(state_arg(&state), "missing".into()).is_err());

        // Reject wrapper.
        let run5 = research_run_create(
            state_arg(&state),
            conv.id.clone(),
            "Reject goal".into(),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let rejected = research_run_reject(state_arg(&state), run5.id.clone()).unwrap();
        assert_eq!(rejected.stage, ResearchStage::Rejected);
        assert!(research_run_reject(state_arg(&state), "missing".into()).is_err());

        // Cancel without an inflight token still transitions cleanly.
        let run6 = research_run_create(
            state_arg(&state),
            conv.id.clone(),
            "Cancel without token".into(),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let cancelled = research_run_cancel(state_arg(&state), run6.id).unwrap();
        assert_eq!(cancelled.stage, ResearchStage::Cancelled);
    }

    #[test]
    fn inflight_cleanup_tolerates_poisoned_lock() {
        let state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = state.inflight.lock().unwrap();
            panic!("poison inflight lock");
        }));
        assert!(state.inflight.is_poisoned());
        drop(ResearchInflightCleanup {
            state: &state,
            key: "research:poisoned".into(),
        });
    }

    fn searching_run(
        state: &AppState,
        conv_id: &str,
        provider_id: Option<&str>,
        goal: &str,
    ) -> ResearchRun {
        let run = research_run_create(
            state_arg(state),
            conv_id.to_owned(),
            goal.to_owned(),
            None,
            None,
            provider_id.map(str::to_owned),
            Some(2),
            None,
        )
        .unwrap();
        research_run_confirm(state_arg(state), run.id.clone(), None).unwrap();
        research_run_confirm(state_arg(state), run.id.clone(), None).unwrap();
        get_run(&*lock_db(state).unwrap(), &run.id).unwrap()
    }

    fn channel_counter() -> (Channel<ChatEvent>, Arc<AtomicUsize>) {
        let count = Arc::new(AtomicUsize::new(0));
        let count_clone = count.clone();
        let channel = Channel::new(move |_body: tauri::ipc::InvokeResponseBody| {
            count_clone.fetch_add(1, Ordering::SeqCst);
            Ok(())
        });
        (channel, count)
    }

    #[tokio::test]
    async fn research_run_execute_covers_provider_failures_and_partial_failure() {
        let _serial = crate::commands::settings::outbound_test_lock().lock().unwrap();
        let _guard = ResetOffline;
        crate::runtime::set_strict_offline_active(false);

        // No pinned provider recorded at creation -> terminal failure with event.
        let state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        let conv = repo::conversation::create(&*state.db.lock().unwrap(), "Exec").unwrap();
        let run = searching_run(&state, &conv.id, None, "No provider goal");
        let (channel, events) = channel_counter();
        let detail = research_run_execute(
            state_arg(&state),
            run.id.clone(),
            "missing-model".into(),
            None,
            channel,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Failed);
        assert_eq!(detail.run.error_kind, Some(ErrorKind::Provider));
        assert!(detail
            .run
            .error_message
            .unwrap_or_default()
            .contains("搜索服务配置已变更"));
        assert!(events.load(Ordering::SeqCst) >= 1);

        // Pinned provider deleted after run creation -> terminal failure.
        let sp = {
            let conn = lock_db(&state).unwrap();
            repo::search::create(&conn, crate::contract::SearchProviderKind::Tavily, "Tavily")
                .unwrap()
        };
        let deleted_run = searching_run(&state, &conv.id, Some(&sp.id), "Deleted provider");
        repo::search::delete(&*lock_db(&state).unwrap(), &sp.id).unwrap();
        let (channel, _events) = channel_counter();
        let detail = research_run_execute(
            state_arg(&state),
            deleted_run.id,
            "missing-model".into(),
            None,
            channel,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Failed);
        assert!(detail
            .run
            .error_message
            .unwrap_or_default()
            .contains("搜索服务配置已变更"));

        // Provider revision drift after run creation -> terminal failure.
        let sp2 = {
            let conn = lock_db(&state).unwrap();
            repo::search::create(&conn, crate::contract::SearchProviderKind::Tavily, "Tavily 2")
                .unwrap()
        };
        let drift_run = searching_run(&state, &conv.id, Some(&sp2.id), "Revision drift");
        repo::search::bump_revision(&*lock_db(&state).unwrap(), &sp2.id).unwrap();
        let (channel, _events) = channel_counter();
        let detail = research_run_execute(
            state_arg(&state),
            drift_run.id,
            "missing-model".into(),
            None,
            channel,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Failed);
        assert!(detail
            .run
            .error_message
            .unwrap_or_default()
            .contains("搜索服务配置已变更"));

        // Missing model target propagates as an error before executing the runner.
        let sp4 = {
            let conn = lock_db(&state).unwrap();
            repo::search::create(&conn, crate::contract::SearchProviderKind::Tavily, "Tavily 4")
                .unwrap()
        };
        let model_missing_run = searching_run(&state, &conv.id, Some(&sp4.id), "Missing model");
        let (channel, _events) = channel_counter();
        let err = research_run_execute(
            state_arg(&state),
            model_missing_run.id,
            "missing-model".into(),
            None,
            channel,
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound);

        // Valid model target + search provider with missing key -> partial run with failed batch.
        let (model_provider_id, model_id) = {
            let conn = lock_db(&state).unwrap();
            let provider = repo::provider::create(
                &conn,
                &NewProvider {
                    name: "Local Model".into(),
                    protocol: Protocol::OpenAiChat,
                    base_url: "http://127.0.0.1:9/v1".into(),
                    preset_id: None,
                    api_key: None,
                    auth_mode: None,
                },
            )
            .unwrap();
            let model = repo::model::add(&conn, &provider.id, "local-model", "Local Model").unwrap();
            (provider.id, model.id)
        };
        state.creds.set(&model_provider_id, "test-key").unwrap();
        let sp5 = {
            let conn = lock_db(&state).unwrap();
            repo::search::create(&conn, crate::contract::SearchProviderKind::Tavily, "No Key Tavily")
                .unwrap()
        };
        let partial_run = searching_run(&state, &conv.id, Some(&sp5.id), "Partial run");
        let (channel, events) = channel_counter();
        let detail = research_run_execute(
            state_arg(&state),
            partial_run.id.clone(),
            model_id,
            None,
            channel,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Partial);
        assert_eq!(detail.run.error_kind, Some(ErrorKind::Provider));
        assert!(detail
            .run
            .error_message
            .unwrap_or_default()
            .contains("未检索到可用来源"));
        assert_eq!(detail.batches.len(), 1);
        assert_eq!(detail.batches[0].status, "failed");
        assert!(detail.batches[0].error_message.is_some());
        assert!(events.load(Ordering::SeqCst) >= 1);
        assert!(state
            .inflight
            .lock()
            .unwrap()
            .keys()
            .all(|k| k != &format!("research:{}", partial_run.id)));
    }

    #[test]
    fn sources_command_wrappers_and_manifest_branches() {
        let state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        let (conv, msg, snap_id) = {
            let conn = lock_db(&state).unwrap();
            let conv = repo::conversation::create(&conn, "Sources").unwrap();
            let msg = repo::message::insert(
                &conn,
                &conv.id,
                MessageRole::Assistant,
                "answer [A1]",
                MessageStatus::Done,
                None,
            )
            .unwrap();
            let snap = insert_source_snapshot(
                &conn,
                &SourceSnapshotInput {
                    kind: SourceKind::Web,
                    origin_key: Some("wrapper-test:1".into()),
                    title: "Wrapper Ref".into(),
                    safe_url: Some("https://example.invalid/wrapper".into()),
                    canonical_url: Some("https://example.invalid/wrapper".into()),
                    domain: Some("example.invalid".into()),
                    retrieved_at: 1000,
                    published_at: None,
                    provider_id: None,
                    provider_display_name: None,
                    provider_kind: None,
                    batch_id: None,
                    run_id: None,
                    query_text: None,
                    snippet: "wrapper snippet".into(),
                    snippet_basis: SnippetBasis::SearchSnippet,
                    supports_facts: true,
                    asset_id: None,
                    asset_sha256: None,
                    asset_name: None,
                    locator: None,
                    warnings: vec![],
                    duplicate_of_source_id: None,
                    republication_of_source_id: None,
                },
            )
            .unwrap();
            let draft = [SourceBindingDraft {
                source_id: snap.id.clone(),
                local_label: "A1".into(),
                label_group: CitationLabelGroup::Manual,
                position: Some(0),
                anchor: None,
            }];
            bind_sources_to_message(&conn, &msg.id, &draft).unwrap();
            (conv, msg, snap.id)
        };

        let views = sources_for_message(state_arg(&state), msg.id.clone()).unwrap();
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].snapshot.id, snap_id);
        assert!(sources_for_message(state_arg(&state), "missing".into())
            .unwrap()
            .is_empty());

        let map = sources_for_messages(
            state_arg(&state),
            conv.id.clone(),
            vec![msg.id.clone()],
        )
        .unwrap();
        assert_eq!(map.get(&msg.id).unwrap().len(), 1);

        // More than SOURCES_BATCH_LIMIT ids exercises multiple DB lock chunks.
        let mut many: Vec<String> = (0..SOURCES_BATCH_LIMIT)
            .map(|i| format!("fake-{i}"))
            .collect();
        many.push(msg.id.clone());
        let map = sources_for_messages_inner(&state, &conv.id, &many).unwrap();
        assert_eq!(map.len(), 1);
        assert!(map.contains_key(&msg.id));

        assert!(sources_for_artifact_version(
            state_arg(&state),
            "missing-artifact".into(),
            "missing-version".into()
        )
        .unwrap()
        .is_empty());

        let manifest = sources_export_manifest(
            state_arg(&state),
            "message".into(),
            msg.id.clone(),
            None,
            "text [A1] [A9]".into(),
        )
        .unwrap();
        assert_eq!(manifest.entity_kind, "message");
        assert_eq!(manifest.entity_id, msg.id);
        assert_eq!(manifest.sources.len(), 1);
        assert_eq!(manifest.sources[0].local_label, "A1");
        assert!(manifest.unverified_labels.contains(&"A9".to_owned()));

        let err = sources_export_manifest(
            state_arg(&state),
            "artifact".into(),
            "artifact-1".into(),
            None,
            "content".into(),
        )
        .unwrap_err();
        assert!(err.message.contains("versionId"));
        let manifest = sources_export_manifest(
            state_arg(&state),
            "artifact".into(),
            "artifact-1".into(),
            Some("version-1".into()),
            "content".into(),
        )
        .unwrap();
        assert_eq!(manifest.entity_kind, "artifact");
        assert_eq!(manifest.version_id.as_deref(), Some("version-1"));
        assert!(manifest.sources.is_empty());
        assert!(sources_export_manifest(
            state_arg(&state),
            "bogus".into(),
            "id".into(),
            None,
            "content".into()
        )
        .is_err());
    }

    #[tokio::test]
    async fn manual_search_success_reuse_and_idempotent_paths() {
        let _serial = crate::commands::settings::outbound_test_lock().lock().unwrap();
        let _guard = ResetOffline;
        crate::runtime::set_strict_offline_active(false);
        let (state, conv_id, _creds) = manual_state();
        let calls = Arc::new(AtomicUsize::new(0));
        let provider: Arc<dyn SearchProvider> = Arc::new(ScriptedSearch {
            endpoint: "https://api.tavily.com/search",
            outcome: ScriptedOutcome::Success(vec![
                web_source("s1", "Source A", "https://example.com/a", "snippet a"),
                web_source("s2", "Source B", "https://example.com/b", ""),
            ]),
            calls: calls.clone(),
        });
        assert_eq!(provider.id(), "tavily");
        assert_eq!(provider.display_name(), "Tavily");
        assert_eq!(provider.endpoint_url(), "https://api.tavily.com/search");

        let first = manual_search_with_snapshot_inner(
            &state,
            conv_id.clone(),
            None,
            Some("call-success".into()),
            None,
            None,
            "Query One".into(),
            None,
            None,
            Some(3),
            None,
            Some(provider.clone()),
        )
        .await
        .unwrap();
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].local_label, "A1");
        assert_eq!(first[1].local_label, "A2");
        assert_eq!(first[0].verification_status, crate::contract::SourceVerificationStatus::Verified);
        assert_eq!(first[1].verification_status, crate::contract::SourceVerificationStatus::LinkLeadOnly);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let (run_id, audit_ok) = {
            let conn = lock_db(&state).unwrap();
            let run_id: String = conn
                .query_row(
                    "SELECT id FROM research_runs ORDER BY rowid DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
            let audit_ok = logs.iter().any(|l| {
                l.category == "search"
                    && l.outcome == "allowed"
                    && l.bytes > 0
                    && l
                        .request_id
                        .as_deref()
                        .is_some_and(|id| id.starts_with("research-manual:"))
                    && l.conversation_id.as_deref() == Some(conv_id.as_str())
            });
            (run_id, audit_ok)
        };
        assert!(audit_ok);

        // Same query hash on the same run reuses completed snapshots at zero extra request cost.
        let reused = manual_search_with_snapshot_inner(
            &state,
            conv_id.clone(),
            Some(run_id.clone()),
            Some("call-reuse".into()),
            None,
            None,
            "  query   one ".into(),
            None,
            None,
            Some(3),
            None,
            Some(provider.clone()),
        )
        .await
        .unwrap();
        assert_eq!(reused.len(), 2);
        assert_eq!(reused[0].local_label, "A1");
        assert_eq!(reused[0].verification_status, crate::contract::SourceVerificationStatus::Verified);
        assert_eq!(reused[1].verification_status, crate::contract::SourceVerificationStatus::LinkLeadOnly);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Same (run_id, call_id) is idempotent and replays the original batch snapshots.
        let idem = manual_search_with_snapshot_inner(
            &state,
            conv_id.clone(),
            Some(run_id.clone()),
            Some("call-success".into()),
            None,
            None,
            "different query".into(),
            None,
            None,
            None,
            None,
            Some(provider),
        )
        .await
        .unwrap();
        assert_eq!(idem.len(), 2);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let conn = lock_db(&state).unwrap();
        let statuses: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT status FROM search_batches ORDER BY rowid ASC")
                .unwrap();
            stmt.query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        assert_eq!(statuses, vec!["completed", "reused"]);
        assert!(!run_id.is_empty());
    }

    #[tokio::test]
    async fn manual_search_validates_inputs_and_records_error_outcomes() {
        let _serial = crate::commands::settings::outbound_test_lock().lock().unwrap();
        let _guard = ResetOffline;
        crate::runtime::set_strict_offline_active(false);
        let (state, conv_id, _creds) = manual_state();
        let (sp_id, sp_revision, cred_ref) = {
            let conn = lock_db(&state).unwrap();
            let prefs = repo::settings::get_runtime_preferences(&conn).unwrap();
            let id = prefs.default_search_provider_id.unwrap();
            let rec = repo::search::get(&conn, &id).unwrap();
            (rec.id, rec.revision, rec.credential_ref)
        };

        // Invalid query validation happens before DB/provider checks.
        let err = manual_search_with_snapshot_inner(
            &state,
            conv_id.clone(),
            None,
            None,
            None,
            None,
            "   ".into(),
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);

        // Missing conversation returns NotFound.
        let err = manual_search_with_snapshot_inner(
            &state,
            "missing-conv".into(),
            None,
            None,
            None,
            None,
            "query".into(),
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound);

        // Web search mode Off rejects.
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::update_runtime_preferences(
                &conn,
                &crate::contract::RuntimePreferencesPatch {
                    web_search_mode: Some(WebSearchMode::Off),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let err = manual_search_with_snapshot_inner(
            &state,
            conv_id.clone(),
            None,
            None,
            None,
            None,
            "query".into(),
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("关闭"));

        // Manual mode without a default provider fails resolution.
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::update_runtime_preferences(
                &conn,
                &crate::contract::RuntimePreferencesPatch {
                    web_search_mode: Some(WebSearchMode::Manual),
                    clear_default_search_provider: true,
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let err = manual_search_with_snapshot_inner(
            &state,
            conv_id.clone(),
            None,
            None,
            None,
            None,
            "query".into(),
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("尚未选择"));
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::update_runtime_preferences(
                &conn,
                &crate::contract::RuntimePreferencesPatch {
                    default_search_provider_id: Some(sp_id.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
        }

        // Expected revision mismatch rejects before dispatch.
        let err = manual_search_with_snapshot_inner(
            &state,
            conv_id.clone(),
            None,
            Some("call-rev".into()),
            Some(sp_id.clone()),
            Some(999),
            "query".into(),
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("配置已变更"));

        // Provider override None + missing key runs real adapter, audits error and fails batch.
        state.creds.delete(&cred_ref).unwrap();
        let err = manual_search_with_snapshot(
            state_arg(&state),
            conv_id.clone(),
            None,
            Some("call-no-key".into()),
            Some(sp_id.clone()),
            Some(sp_revision),
            "query".into(),
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Auth);
        assert!(state.inflight.lock().unwrap().is_empty());
        {
            let conn = lock_db(&state).unwrap();
            let status: String = conn
                .query_row(
                    "SELECT status FROM search_batches ORDER BY rowid DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(status, "failed");
            let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
            assert!(logs
                .iter()
                .any(|l| l.category == "search" && l.outcome == "error"));
        }

        // Timeout -> batch status timeout + error audit.
        let timeout_provider: Arc<dyn SearchProvider> = Arc::new(ScriptedSearch {
            endpoint: "https://api.tavily.com/search",
            outcome: ScriptedOutcome::Error(AppError::new(
                ErrorKind::Network,
                "request timed out",
            )),
            calls: Arc::new(AtomicUsize::new(0)),
        });
        let err = manual_search_with_snapshot_inner(
            &state,
            conv_id.clone(),
            None,
            Some("call-timeout".into()),
            None,
            None,
            "timeout query".into(),
            None,
            None,
            None,
            None,
            Some(timeout_provider),
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Network);
        {
            let conn = lock_db(&state).unwrap();
            let status: String = conn
                .query_row(
                    "SELECT status FROM search_batches ORDER BY rowid DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(status, "timeout");
        }

        // Generic provider error -> failed batch.
        let failed_provider: Arc<dyn SearchProvider> = Arc::new(ScriptedSearch {
            endpoint: "https://api.tavily.com/search",
            outcome: ScriptedOutcome::Error(AppError::new(
                ErrorKind::Provider,
                "provider exploded",
            )),
            calls: Arc::new(AtomicUsize::new(0)),
        });
        let err = manual_search_with_snapshot_inner(
            &state,
            conv_id.clone(),
            None,
            Some("call-failed".into()),
            None,
            None,
            "failed query".into(),
            None,
            None,
            None,
            None,
            Some(failed_provider),
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Provider);
        {
            let conn = lock_db(&state).unwrap();
            let status: String = conn
                .query_row(
                    "SELECT status FROM search_batches ORDER BY rowid DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(status, "failed");
        }

        // Error message containing "cancel" marks the batch cancelled and audits cancelled.
        let cancel_provider: Arc<dyn SearchProvider> = Arc::new(ScriptedSearch {
            endpoint: "https://api.tavily.com/search",
            outcome: ScriptedOutcome::Error(AppError::new(
                ErrorKind::Network,
                "upstream CANCELLED request",
            )),
            calls: Arc::new(AtomicUsize::new(0)),
        });
        let err = manual_search_with_snapshot_inner(
            &state,
            conv_id.clone(),
            None,
            Some("call-cancel-msg".into()),
            None,
            None,
            "cancel query".into(),
            None,
            None,
            None,
            None,
            Some(cancel_provider),
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("CANCELLED"));
        {
            let conn = lock_db(&state).unwrap();
            let status: String = conn
                .query_row(
                    "SELECT status FROM search_batches ORDER BY rowid DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(status, "cancelled");
            let logs = repo::settings::list_outbound_audit(&conn, Some(20)).unwrap();
            assert!(logs
                .iter()
                .any(|l| l.category == "search" && l.outcome == "cancelled"));
        }

        // Offline-style error from provider skips an extra audit entry.
        let offline_provider: Arc<dyn SearchProvider> = Arc::new(ScriptedSearch {
            endpoint: "https://api.tavily.com/search",
            outcome: ScriptedOutcome::Error(AppError::new(
                ErrorKind::Network,
                "严格离线模式已开启，已阻止外部网络连接",
            )),
            calls: Arc::new(AtomicUsize::new(0)),
        });
        let before: i64 = {
            let conn = lock_db(&state).unwrap();
            conn.query_row("SELECT COUNT(*) FROM outbound_audit_logs", [], |r| r.get(0))
                .unwrap()
        };
        let err = manual_search_with_snapshot_inner(
            &state,
            conv_id.clone(),
            None,
            Some("call-offline-msg".into()),
            None,
            None,
            "offline query".into(),
            None,
            None,
            None,
            None,
            Some(offline_provider),
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("严格离线"));
        {
            let conn = lock_db(&state).unwrap();
            let after: i64 = conn
                .query_row("SELECT COUNT(*) FROM outbound_audit_logs", [], |r| r.get(0))
                .unwrap();
            assert_eq!(after, before);
            let status: String = conn
                .query_row(
                    "SELECT status FROM search_batches ORDER BY rowid DESC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(status, "failed");
        }
    }

    #[tokio::test]
    async fn research_run_execute_strict_offline_returns_terminal_failure_without_deadlock() {
        let _serial = crate::commands::settings::outbound_test_lock().lock().unwrap();
        let _guard = ResetOffline;
        crate::runtime::set_strict_offline_active(false);
        let state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        let conv = repo::conversation::create(&*lock_db(&state).unwrap(), "OfflineExec").unwrap();
        let sp = {
            let conn = lock_db(&state).unwrap();
            repo::search::create(&conn, crate::contract::SearchProviderKind::Tavily, "Offline Tavily")
                .unwrap()
        };
        let run = searching_run(&state, &conv.id, Some(&sp.id), "Offline run");
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set_strict_offline(&conn, true).unwrap();
        }
        let (channel, events) = channel_counter();
        let detail = research_run_execute(
            state_arg(&state),
            run.id,
            "missing-model".into(),
            None,
            channel,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Failed);
        assert_eq!(detail.run.error_kind, Some(ErrorKind::Network));
        assert!(detail
            .run
            .error_message
            .unwrap_or_default()
            .contains("严格离线"));
        assert!(events.load(Ordering::SeqCst) >= 1);
    }
}


