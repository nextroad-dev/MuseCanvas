//! Tauri commands for staged research runs, manual snapshot search, and citation queries/exports.

use super::conversation::lock_db;
use super::web_search::resolve_pinned_search_provider;
use crate::citations::binding::{list_message_sources, list_version_sources};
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
    let conn = lock_db(&state)?;
    transition_stage(&conn, &run_id, ResearchStage::Cancelled, None, None)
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

#[tauri::command]
pub fn sources_for_message(
    state: State<'_, AppState>,
    message_id: String,
) -> AppResult<Vec<SourceBindingView>> {
    let conn = lock_db(&state)?;
    list_message_sources(&conn, &message_id)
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
    let parsed_query = SearchQuery::with_options(
        &query,
        language.as_deref(),
        time_range.as_deref(),
        max_results.map(usize::from),
        strict_language_filter.unwrap_or(false),
    )?;
    let (pinned, resolved_run_id, dispatch_outcome) = {
        let conn = lock_db(&state)?;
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
            let conn = lock_db(&state)?;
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
            let conn = lock_db(&state)?;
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

    match result {
        Ok(res) => {
            let conn = lock_db(&state)?;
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
            let conn = lock_db(&state)?;
            let status = if err.kind == ErrorKind::Network && err.message.contains("timed out") {
                BatchStatus::Timeout
            } else {
                BatchStatus::Failed
            };
            finish_batch(&conn, &batch.id, status, duration_ms, 0, Some(&err))?;
            Err(err)
        }
    }
}
