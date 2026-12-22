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
use crate::tools::web_search::{provider_from_record, PinnedSearchProvider, SearchQuery};
use crate::AppState;
use std::collections::{HashMap, HashSet};
use std::time::Instant;
use tauri::State;
use tokio_util::sync::CancellationToken;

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
    research_run_create_impl(
        &state,
        conversation_id,
        goal,
        subquestions,
        expected_output,
        provider_id,
        budget_limit,
        request_id,
    )
}

#[allow(clippy::too_many_arguments)]
fn research_run_create_impl(
    state: &AppState,
    conversation_id: String,
    goal: String,
    subquestions: Option<Vec<String>>,
    expected_output: Option<String>,
    provider_id: Option<String>,
    budget_limit: Option<u32>,
    request_id: Option<String>,
) -> AppResult<ResearchRun> {
    let conn = lock_db(state)?;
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
    research_run_get_impl(&state, &run_id)
}

fn research_run_get_impl(state: &AppState, run_id: &str) -> AppResult<ResearchRunDetail> {
    let conn = lock_db(state)?;
    get_run_detail(&conn, run_id)
}

#[tauri::command]
pub fn research_run_list(
    state: State<'_, AppState>,
    conversation_id: String,
) -> AppResult<Vec<ResearchRun>> {
    research_run_list_impl(&state, &conversation_id)
}

fn research_run_list_impl(
    state: &AppState,
    conversation_id: &str,
) -> AppResult<Vec<ResearchRun>> {
    let conn = lock_db(state)?;
    repo::conversation::get(&conn, conversation_id)?;
    list_runs_for_conversation(&conn, conversation_id)
}

#[tauri::command]
pub fn research_run_confirm(
    state: State<'_, AppState>,
    run_id: String,
    budget_limit: Option<u32>,
) -> AppResult<ResearchRun> {
    research_run_confirm_impl(&state, &run_id, budget_limit)
}

fn research_run_confirm_impl(
    state: &AppState,
    run_id: &str,
    budget_limit: Option<u32>,
) -> AppResult<ResearchRun> {
    let conn = lock_db(state)?;
    let current = get_run(&conn, run_id)?;
    if let Some(limit) = budget_limit {
        update_budget_limit(&conn, run_id, limit)?;
    }
    let next = if current.stage == ResearchStage::Draft {
        ResearchStage::AwaitingConfirm
    } else {
        ResearchStage::Searching
    };
    transition_stage(&conn, run_id, next, None, None)
}

#[tauri::command]
pub fn research_run_advance(
    state: State<'_, AppState>,
    run_id: String,
    stage: ResearchStage,
) -> AppResult<ResearchRun> {
    research_run_advance_impl(&state, &run_id, stage)
}

fn research_run_advance_impl(
    state: &AppState,
    run_id: &str,
    stage: ResearchStage,
) -> AppResult<ResearchRun> {
    let conn = lock_db(state)?;
    let current = get_run(&conn, run_id)?;
    if current.reconfirm_required && stage == ResearchStage::Searching {
        return Err(AppError::invalid(
            "任务已中断，请先调用恢复确认并核对剩余目标与预算。",
        ));
    }
    transition_stage(&conn, run_id, stage, None, None)
}

#[tauri::command]
pub fn research_run_update_budget(
    state: State<'_, AppState>,
    run_id: String,
    budget_limit: u32,
) -> AppResult<ResearchRun> {
    research_run_update_budget_impl(&state, &run_id, budget_limit)
}

fn research_run_update_budget_impl(
    state: &AppState,
    run_id: &str,
    budget_limit: u32,
) -> AppResult<ResearchRun> {
    let conn = lock_db(state)?;
    update_budget_limit(&conn, run_id, budget_limit)
}

#[tauri::command]
pub fn research_run_resume_confirm(
    state: State<'_, AppState>,
    run_id: String,
    goal: Option<String>,
    budget_limit: Option<u32>,
) -> AppResult<ResearchRun> {
    research_run_resume_confirm_impl(&state, &run_id, goal.as_deref(), budget_limit)
}

fn research_run_resume_confirm_impl(
    state: &AppState,
    run_id: &str,
    goal: Option<&str>,
    budget_limit: Option<u32>,
) -> AppResult<ResearchRun> {
    let conn = lock_db(state)?;
    confirm_resume(&conn, run_id, goal, budget_limit)
}

#[tauri::command]
pub fn research_run_cancel(state: State<'_, AppState>, run_id: String) -> AppResult<ResearchRun> {
    research_run_cancel_impl(&state, &run_id)
}

fn research_run_cancel_impl(state: &AppState, run_id: &str) -> AppResult<ResearchRun> {
    let conn = lock_db(state)?;
    transition_stage(&conn, run_id, ResearchStage::Cancelled, None, None)
}

#[tauri::command]
pub fn research_run_reject(state: State<'_, AppState>, run_id: String) -> AppResult<ResearchRun> {
    research_run_reject_impl(&state, &run_id)
}

fn research_run_reject_impl(state: &AppState, run_id: &str) -> AppResult<ResearchRun> {
    let conn = lock_db(state)?;
    transition_stage(&conn, run_id, ResearchStage::Rejected, None, None)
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
    // Resolve the fixed search service recorded at run creation; never fall back to a
    // default provider. A missing service, a revision drift, or a missing credential is a
    // terminal failure: the run cannot resume against a stale service.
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

    execute(&state, &run_id, &model_id, thinking, search_port.as_ref(), generate_port.as_ref(), &mut emit).await
}

pub const SOURCES_BATCH_LIMIT: usize = 100;

#[tauri::command]
pub fn sources_for_message(
    state: State<'_, AppState>,
    message_id: String,
) -> AppResult<Vec<SourceBindingView>> {
    sources_for_message_impl(&state, &message_id)
}

fn sources_for_message_impl(
    state: &AppState,
    message_id: &str,
) -> AppResult<Vec<SourceBindingView>> {
    let conn = lock_db(state)?;
    list_message_sources(&conn, message_id)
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
    sources_for_artifact_version_impl(&state, &artifact_id, &version_id)
}

fn sources_for_artifact_version_impl(
    state: &AppState,
    artifact_id: &str,
    version_id: &str,
) -> AppResult<Vec<SourceBindingView>> {
    let conn = lock_db(state)?;
    list_version_sources(&conn, artifact_id, version_id)
}

#[tauri::command]
pub fn sources_export_manifest(
    state: State<'_, AppState>,
    entity_kind: String,
    entity_id: String,
    version_id: Option<String>,
    content: String,
) -> AppResult<ExportedSourceManifest> {
    sources_export_manifest_impl(
        &state,
        &entity_kind,
        &entity_id,
        version_id.as_deref(),
        &content,
    )
}

fn sources_export_manifest_impl(
    state: &AppState,
    entity_kind: &str,
    entity_id: &str,
    version_id: Option<&str>,
    content: &str,
) -> AppResult<ExportedSourceManifest> {
    let conn = lock_db(state)?;
    let sources = match entity_kind {
        "message" => list_message_sources(&conn, entity_id)?,
        "artifact" => {
            let vid = version_id
                .ok_or_else(|| AppError::invalid("artifact source manifest requires versionId"))?;
            list_version_sources(&conn, entity_id, vid)?
        }
        _ => return Err(AppError::invalid("entityKind must be message or artifact")),
    };
    Ok(to_json_manifest(
        entity_kind,
        entity_id,
        version_id,
        content,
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
    manual_search_with_snapshot_impl(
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
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn manual_search_with_snapshot_impl(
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
) -> AppResult<Vec<SourceBindingView>> {
    let parsed_query = SearchQuery::with_options(
        &query,
        language.as_deref(),
        time_range.as_deref(),
        max_results.map(usize::from),
        strict_language_filter.unwrap_or(false),
    )?;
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

    let adapter = provider_from_record(&pinned, state.creds.clone())?;
    let started = Instant::now();
    let result = adapter.search(&parsed_query, CancellationToken::new()).await;
    let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;

    apply_manual_search_result(
        state,
        &resolved_run_id,
        &batch.id,
        &parsed_query.query,
        duration_ms,
        result,
    )
}

fn apply_manual_search_result(
    state: &AppState,
    resolved_run_id: &str,
    batch_id: &str,
    query: &str,
    duration_ms: u64,
    result: AppResult<crate::contract::WebSearchResult>,
) -> AppResult<Vec<SourceBindingView>> {
    match result {
        Ok(res) => {
            let conn = lock_db(state)?;
            let mut alloc = LabelAllocator::new();
            let bound = persist_search_result_snapshots(
                &conn,
                Some(resolved_run_id),
                Some(batch_id),
                query,
                LabelGroup::Manual,
                &res,
                &mut alloc,
            )?;
            finish_batch(
                &conn,
                batch_id,
                BatchStatus::Completed,
                duration_ms,
                bound.len() as u32,
                None,
            )?;
            Ok(bound)
        }
        Err(err) => {
            let conn = lock_db(state)?;
            let status = if err.kind == ErrorKind::Network && err.message.contains("timed out") {
                BatchStatus::Timeout
            } else {
                BatchStatus::Failed
            };
            finish_batch(&conn, batch_id, status, duration_ms, 0, Some(&err))?;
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
    use crate::contract::{InMemoryCredentialStore, MessageRole, MessageStatus};
    use std::sync::Arc;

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

    fn test_state() -> AppState {
        AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        )
    }

    fn snapshot_input(origin_key: &str) -> SourceSnapshotInput {
        SourceSnapshotInput {
            kind: SourceKind::Web,
            origin_key: Some(origin_key.into()),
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
        }
    }

    #[test]
    fn research_run_lifecycle_commands_cover_all_transitions() {
        let state = test_state();
        let conv_id = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "研究会话").unwrap().id
        };

        assert_eq!(
            research_run_create_impl(
                &state,
                "missing-conv".into(),
                "目标".into(),
                None,
                None,
                None,
                None,
                None
            )
            .unwrap_err()
            .kind,
            crate::contract::ErrorKind::NotFound
        );
        assert_eq!(
            research_run_create_impl(
                &state,
                conv_id.clone(),
                "   ".into(),
                None,
                None,
                None,
                None,
                None
            )
            .unwrap_err()
            .kind,
            crate::contract::ErrorKind::Invalid
        );

        let run = research_run_create_impl(
            &state,
            conv_id.clone(),
            "分析市场".into(),
            Some(vec!["子问题".into()]),
            Some("报告".into()),
            Some("missing-provider".into()),
            Some(3),
            Some("req-1".into()),
        )
        .unwrap();
        assert_eq!(run.stage, ResearchStage::Draft);
        assert_eq!(run.goal, "分析市场");
        assert_eq!(run.subquestions, vec!["子问题".to_owned()]);
        assert_eq!(run.expected_output.as_deref(), Some("报告"));
        assert_eq!(run.budget_limit, 3);
        assert_eq!(run.request_id.as_deref(), Some("req-1"));
        assert_eq!(run.allowed_provider_id, None);

        let detail = research_run_get_impl(&state, &run.id).unwrap();
        assert_eq!(detail.run.id, run.id);
        assert!(detail.batches.is_empty());
        assert_eq!(
            research_run_get_impl(&state, "missing-run")
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::NotFound
        );
        assert_eq!(research_run_list_impl(&state, &conv_id).unwrap().len(), 1);
        assert_eq!(
            research_run_list_impl(&state, "missing-conv")
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::NotFound
        );

        let confirmed = research_run_confirm_impl(&state, &run.id, Some(4)).unwrap();
        assert_eq!(confirmed.stage, ResearchStage::AwaitingConfirm);
        assert_eq!(confirmed.budget_limit, 4);
        let searching = research_run_confirm_impl(&state, &run.id, None).unwrap();
        assert_eq!(searching.stage, ResearchStage::Searching);
        assert_eq!(searching.current_turn, 1);

        let budgeted = research_run_update_budget_impl(&state, &run.id, 5).unwrap();
        assert_eq!(budgeted.budget_limit, 5);
        assert_eq!(
            research_run_update_budget_impl(&state, &run.id, 0)
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );

        // Simulate restart pause requiring explicit reconfirmation.
        {
            let conn = state.db.lock().unwrap();
            crate::research::pause_active_runs_for_restart(&conn).unwrap();
        }
        let paused = research_run_get_impl(&state, &run.id).unwrap().run;
        assert!(paused.reconfirm_required);
        assert_eq!(paused.stage, ResearchStage::AwaitingConfirm);
        assert_eq!(
            research_run_advance_impl(&state, &run.id, ResearchStage::Searching)
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );
        let resumed =
            research_run_resume_confirm_impl(&state, &run.id, Some("更新后的目标"), Some(6))
                .unwrap();
        assert!(!resumed.reconfirm_required);
        assert_eq!(resumed.goal, "更新后的目标");
        assert_eq!(resumed.budget_limit, 6);
        let advanced = research_run_advance_impl(&state, &run.id, ResearchStage::Searching)
            .unwrap();
        assert_eq!(advanced.stage, ResearchStage::Searching);
        let synthesized =
            research_run_advance_impl(&state, &run.id, ResearchStage::Synthesizing).unwrap();
        assert_eq!(synthesized.stage, ResearchStage::Synthesizing);

        let cancel_run = research_run_create_impl(
            &state,
            conv_id.clone(),
            "待取消任务".into(),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let cancelled = research_run_cancel_impl(&state, &cancel_run.id).unwrap();
        assert_eq!(cancelled.stage, ResearchStage::Cancelled);
        assert_eq!(
            research_run_cancel_impl(&state, &cancel_run.id)
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );
        assert_eq!(
            research_run_update_budget_impl(&state, &cancel_run.id, 2)
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );
        assert_eq!(
            research_run_resume_confirm_impl(&state, &cancel_run.id, None, None)
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );

        let reject_run = research_run_create_impl(
            &state,
            conv_id,
            "待拒绝任务".into(),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let rejected = research_run_reject_impl(&state, &reject_run.id).unwrap();
        assert_eq!(rejected.stage, ResearchStage::Rejected);

        for result in [
            research_run_confirm_impl(&state, "missing-run", None).map(|_| ()),
            research_run_advance_impl(&state, "missing-run", ResearchStage::Searching).map(|_| ()),
            research_run_update_budget_impl(&state, "missing-run", 2).map(|_| ()),
            research_run_resume_confirm_impl(&state, "missing-run", None, None).map(|_| ()),
            research_run_cancel_impl(&state, "missing-run").map(|_| ()),
            research_run_reject_impl(&state, "missing-run").map(|_| ()),
        ] {
            assert_eq!(
                result.unwrap_err().kind,
                crate::contract::ErrorKind::NotFound
            );
        }
    }

    #[test]
    fn source_query_and_manifest_commands() {
        let dir = std::env::temp_dir().join(format!(
            "musecanvas-commands-research-sources-{}",
            repo::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut state = test_state();
        state.data_dir = dir.clone();

        let (_conv_id, msg_id, artifact_id, version_id, _snapshot_id) = {
            let conn = state.db.lock().unwrap();
            let conv = repo::conversation::create(&conn, "引用会话").unwrap();
            let msg = repo::message::insert(
                &conn,
                &conv.id,
                MessageRole::Assistant,
                "[A1] 完整回答",
                MessageStatus::Done,
                None,
            )
            .unwrap();
            let snap = insert_source_snapshot(&conn, &snapshot_input("cmd-src-1")).unwrap();
            let draft = [SourceBindingDraft {
                source_id: snap.id.clone(),
                local_label: "A1".into(),
                label_group: CitationLabelGroup::Manual,
                position: Some(0),
                anchor: None,
            }];
            bind_sources_to_message(&conn, &msg.id, &draft).unwrap();
            let artifact = repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                crate::contract::ArtifactType::Markdown,
                "带引用报告",
                "# 报告 [A1]",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap();
            crate::citations::binding::bind_sources_to_version(
                &conn,
                &artifact.id,
                &artifact.version_id,
                &draft,
            )
            .unwrap();
            (conv.id, msg.id, artifact.id, artifact.version_id, snap.id)
        };

        let message_sources = sources_for_message_impl(&state, &msg_id).unwrap();
        assert_eq!(message_sources.len(), 1);
        assert_eq!(message_sources[0].local_label, "A1");
        assert!(sources_for_message_impl(&state, "missing-message")
            .unwrap()
            .is_empty());

        let version_sources =
            sources_for_artifact_version_impl(&state, &artifact_id, &version_id).unwrap();
        assert_eq!(version_sources.len(), 1);
        assert_eq!(version_sources[0].local_label, "A1");
        assert!(sources_for_artifact_version_impl(&state, &artifact_id, "missing-version")
            .unwrap()
            .is_empty());

        let message_manifest = sources_export_manifest_impl(
            &state,
            "message",
            &msg_id,
            None,
            "引用 [A1] 与 [A2]",
        )
        .unwrap();
        assert_eq!(message_manifest.entity_kind, "message");
        assert_eq!(message_manifest.entity_id, msg_id);
        assert_eq!(message_manifest.version_id, None);
        assert_eq!(message_manifest.sources.len(), 1);
        assert_eq!(message_manifest.unverified_labels, vec!["A2".to_owned()]);

        let artifact_manifest = sources_export_manifest_impl(
            &state,
            "artifact",
            &artifact_id,
            Some(&version_id),
            "# 报告 [A1]",
        )
        .unwrap();
        assert_eq!(artifact_manifest.entity_kind, "artifact");
        assert_eq!(artifact_manifest.version_id.as_deref(), Some(version_id.as_str()));
        assert_eq!(artifact_manifest.sources.len(), 1);
        assert!(artifact_manifest.unverified_labels.is_empty());

        assert_eq!(
            sources_export_manifest_impl(&state, "artifact", &artifact_id, None, "x")
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );
        assert_eq!(
            sources_export_manifest_impl(&state, "unknown", &msg_id, None, "x")
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn manual_search_command_validates_and_handles_reused_batches() {
        let state = test_state();
        let conv_id = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "手动搜索会话").unwrap().id
        };

        assert_eq!(
            manual_search_with_snapshot_impl(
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
            )
            .await
            .unwrap_err()
            .kind,
            crate::contract::ErrorKind::Invalid
        );
        assert_eq!(
            manual_search_with_snapshot_impl(
                &state,
                "missing-conv".into(),
                None,
                None,
                None,
                None,
                "rust".into(),
                None,
                None,
                None,
                None,
            )
            .await
            .unwrap_err()
            .kind,
            crate::contract::ErrorKind::NotFound
        );
        assert_eq!(
            manual_search_with_snapshot_impl(
                &state,
                conv_id.clone(),
                None,
                None,
                None,
                None,
                "rust".into(),
                None,
                None,
                None,
                None,
            )
            .await
            .unwrap_err()
            .kind,
            crate::contract::ErrorKind::Invalid
        );

        let provider = {
            let conn = state.db.lock().unwrap();
            repo::search::create(
                &conn,
                crate::contract::SearchProviderKind::Tavily,
                "测试搜索",
            )
            .unwrap()
        };
        {
            let conn = state.db.lock().unwrap();
            repo::settings::update_runtime_preferences(
                &conn,
                &crate::contract::RuntimePreferencesPatch {
                    web_search_mode: Some(WebSearchMode::Off),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        assert_eq!(
            manual_search_with_snapshot_impl(
                &state,
                conv_id.clone(),
                None,
                None,
                Some(provider.id.clone()),
                None,
                "rust".into(),
                None,
                None,
                None,
                None,
            )
            .await
            .unwrap_err()
            .kind,
            crate::contract::ErrorKind::Invalid
        );
        {
            let conn = state.db.lock().unwrap();
            repo::settings::update_runtime_preferences(
                &conn,
                &crate::contract::RuntimePreferencesPatch {
                    web_search_mode: Some(WebSearchMode::Manual),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        assert_eq!(
            manual_search_with_snapshot_impl(
                &state,
                conv_id.clone(),
                None,
                None,
                Some(provider.id.clone()),
                Some(provider.revision + 1),
                "rust".into(),
                None,
                None,
                None,
                None,
            )
            .await
            .unwrap_err()
            .kind,
            crate::contract::ErrorKind::Invalid
        );

        // Missing credential fails before any network request and records a failed batch.
        let err = manual_search_with_snapshot_impl(
            &state,
            conv_id.clone(),
            None,
            Some("call-1".into()),
            Some(provider.id.clone()),
            Some(provider.revision),
            "rust".into(),
            None,
            None,
            Some(3),
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, crate::contract::ErrorKind::Auth);

        let runs = research_run_list_impl(&state, &conv_id).unwrap();
        assert_eq!(runs.len(), 1);
        let detail = research_run_get_impl(&state, &runs[0].id).unwrap();
        assert_eq!(detail.batches.len(), 1);
        assert_eq!(detail.batches[0].status, "failed");
        assert_eq!(detail.run.mode, "manual");

        // Repeated call with the same call_id is idempotent and avoids network access.
        let idempotent = manual_search_with_snapshot_impl(
            &state,
            conv_id.clone(),
            Some(detail.run.id.clone()),
            Some("call-1".into()),
            Some(provider.id.clone()),
            Some(provider.revision),
            "rust".into(),
            None,
            None,
            Some(3),
            None,
        )
        .await
        .unwrap();
        assert!(idempotent.is_empty());

        // A completed matching batch is reused and its snapshots are returned fresh.
        let query_hash = crate::research::compute_query_hash(
            &provider.id,
            Some(provider.revision),
            "rust",
            None,
            None,
            3,
            false,
        );
        let reused_snapshot_id = {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "INSERT INTO search_batches (
                    id, run_id, seq, turn_index, call_id, query_hash, query_text, filters_json,
                    provider_id, provider_name, provider_kind, provider_revision,
                    status, counted_toward_budget, duration_ms, result_count, created_at, completed_at
                 ) VALUES (
                    'completed-batch-1', ?1, 2, 1, 'call-completed', ?2, 'rust', '{}',
                    ?3, ?4, 'tavily', ?5,
                    'completed', 1, 5, 1, 1000, 1000
                 )",
                rusqlite::params![
                    detail.run.id,
                    query_hash,
                    provider.id,
                    provider.name,
                    provider.revision
                ],
            )
            .unwrap();
            let mut snap_input = snapshot_input("reuse-src-1");
            snap_input.batch_id = Some("completed-batch-1".into());
            snap_input.supports_facts = true;
            insert_source_snapshot(&conn, &snap_input).unwrap().id
        };
        let reused = manual_search_with_snapshot_impl(
            &state,
            conv_id,
            Some(detail.run.id.clone()),
            Some("call-2".into()),
            Some(provider.id),
            Some(provider.revision),
            "rust".into(),
            None,
            None,
            Some(3),
            None,
        )
        .await
        .unwrap();
        assert_eq!(reused.len(), 1);
        assert_eq!(reused[0].local_label, "A1");
        assert_eq!(reused[0].label_group, crate::contract::CitationLabelGroup::Manual);
        assert_eq!(
            reused[0].verification_status,
            crate::contract::SourceVerificationStatus::Verified
        );
        assert_eq!(reused[0].snapshot.id, reused_snapshot_id);
    }

    #[test]
    fn apply_manual_search_result_records_completed_timeout_and_failed_batches() {
        let state = test_state();
        let (batch_ok, batch_timeout, batch_failed) = {
            let conn = state.db.lock().unwrap();
            let conv = repo::conversation::create(&conn, "结果落库").unwrap();
            let make_batch = |label: &str| {
                let run = create_run(
                    &conn,
                    &CreateRunInput {
                        conversation_id: conv.id.clone(),
                        request_id: None,
                        goal: label.into(),
                        subquestions: vec![],
                        expected_output: None,
                        mode: ResearchMode::Manual,
                        allowed_provider_id: Some("p".into()),
                        allowed_provider_name: Some("P".into()),
                        allowed_provider_kind: Some(crate::contract::SearchProviderKind::Tavily),
                        allowed_provider_revision: Some(1),
                        budget_limit: Some(2),
                        initial_stage: ResearchStage::Searching,
                    },
                )
                .unwrap();
                let outcome = begin_batch_dispatch(
                    &conn,
                    &DispatchBatchInput {
                        run_id: run.id.clone(),
                        call_id: None,
                        turn_index: 1,
                        query_hash: format!("hash-{label}"),
                        query_text: label.into(),
                        filters: serde_json::json!({}),
                        provider_id: "p".into(),
                        provider_name: "P".into(),
                        provider_kind: crate::contract::SearchProviderKind::Tavily,
                        provider_revision: 1,
                    },
                )
                .unwrap();
                let batch = match outcome {
                    DispatchOutcome::Proceed(b) => b,
                    other => panic!("expected proceed: {other:?}"),
                };
                (run.id, batch.id)
            };
            let (r1, b1) = make_batch("ok");
            let (r2, b2) = make_batch("timeout");
            let (r3, b3) = make_batch("failed");
            ((r1, b1), (r2, b2), (r3, b3))
        };

        let result: crate::contract::WebSearchResult = serde_json::from_value(serde_json::json!({
            "provider": "tavily",
            "searchDepth": "basic",
            "retrievedAt": 1,
            "sources": [{
                "id": "1", "title": "T", "url": "https://example.com/a",
                "snippet": "useful", "retrievedAt": 1
            }]
        }))
        .unwrap();
        let views = apply_manual_search_result(
            &state,
            &batch_ok.0,
            &batch_ok.1,
            "ok",
            12,
            Ok(result),
        )
        .unwrap();
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].snapshot.snippet_basis, crate::citations::SnippetBasis::ManualEntry);

        let err = AppError::new(ErrorKind::Network, "request timed out");
        assert!(apply_manual_search_result(
            &state,
            &batch_timeout.0,
            &batch_timeout.1,
            "timeout",
            5,
            Err(err),
        )
        .is_err());
        let err = AppError::new(ErrorKind::Auth, "bad key");
        assert!(apply_manual_search_result(
            &state,
            &batch_failed.0,
            &batch_failed.1,
            "failed",
            5,
            Err(err),
        )
        .is_err());
        let conn = state.db.lock().unwrap();
        let statuses: Vec<(String, String)> = conn
            .prepare("SELECT id, status FROM search_batches ORDER BY created_at ASC, id ASC")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        let find = |id: &str| {
            statuses
                .iter()
                .find(|(bid, _)| bid == id)
                .map(|(_, status)| status.as_str())
                .unwrap()
        };
        assert_eq!(find(&batch_ok.1), "completed");
        assert_eq!(find(&batch_timeout.1), "timeout");
        assert_eq!(find(&batch_failed.1), "failed");
    }

    #[test]
    fn sources_for_messages_inner_handles_empty_and_chunked_ids() {
        let state = test_state();
        let conv_id = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "来源批量").unwrap().id
        };
        assert_eq!(
            sources_for_messages_inner(&state, "missing-conv", &[])
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert!(sources_for_messages_inner(&state, &conv_id, &[])
            .unwrap()
            .is_empty());
        assert!(sources_for_messages_inner(&state, &conv_id, &["".into()])
            .unwrap()
            .is_empty());
        let ids: Vec<String> = (0..(SOURCES_BATCH_LIMIT + 2))
            .map(|i| format!("m-{i}"))
            .collect();
        for id in &ids {
            assert_eq!(
                sources_for_messages_inner(&state, "missing-conv", &[id.clone()])
                    .unwrap_err()
                    .kind,
                ErrorKind::NotFound
            );
        }
        assert!(sources_for_messages_inner(&state, &conv_id, &ids)
            .unwrap()
            .is_empty());
    }
}
