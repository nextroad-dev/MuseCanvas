//! Research run orchestration: staged search, source snapshot persistence, grounded
//! generation, and message/source binding.
//!
//! Network ports are injected so the state machine can be exercised with fakes in
//! isolation. The DB connection is never held across an `.await`; every database
//! block locks `state.db` in a short synchronous scope and releases it before any
//! network call.

use std::sync::Arc;
use std::time::Instant;

use rusqlite::Connection;
use tokio_util::sync::CancellationToken;

use crate::citations::{CitationLabelGroup, LabelAllocator, LabelGroup};
use crate::citations::binding::{bind_sources_to_message, list_snapshots_for_run};
use crate::contract::{
    AppError, AppResult, CapabilityState, ChatEvent, ErrorKind, MessageRole, ResearchRun,
    ResearchRunDetail, ResearchStage, SnippetBasis, SourceBindingView, SourceSnapshot,
    SourceVerificationStatus, ThinkingSetting, WebSearchResult,
};
use crate::provider::{ChatMessage, ChatRequest, ProviderAdapter};
use crate::projects::prompt::{
    compose_user_instructions, compose_user_instructions_with_style, ProjectInstructionRef,
};
use crate::repo;
use crate::research::is_terminal_stage;
use crate::research::{
    begin_batch_dispatch, compute_query_hash, finish_batch, get_run, get_run_detail,
    persist_search_result_snapshots, to_binding_drafts, transition_stage, BatchStatus,
    DispatchBatchInput, DispatchOutcome,
};
use crate::tools::web_search::{endpoint_for, SearchQuery};
use crate::AppState;

/// Injected search backend. The real implementation wraps the pinned search provider.
#[async_trait::async_trait]
pub trait ResearchSearchPort: Send + Sync {
    async fn search(
        &self,
        query: &SearchQuery,
        cancel: CancellationToken,
    ) -> AppResult<WebSearchResult>;
}

/// Injected generation backend. The real implementation wraps a provider adapter and
/// accumulates only `Delta` text (reasoning deltas are discarded).
#[async_trait::async_trait]
pub trait ResearchGeneratePort: Send + Sync {
    async fn generate(&self, request: ChatRequest, cancel: CancellationToken) -> AppResult<String>;
}

/// Wraps the pinned search provider as a [`ResearchSearchPort`].
pub struct RealSearchPort {
    provider: Arc<dyn crate::tools::web_search::SearchProvider>,
}

impl RealSearchPort {
    pub fn new(provider: Arc<dyn crate::tools::web_search::SearchProvider>) -> Self {
        Self { provider }
    }
}

#[async_trait::async_trait]
impl ResearchSearchPort for RealSearchPort {
    async fn search(
        &self,
        query: &SearchQuery,
        cancel: CancellationToken,
    ) -> AppResult<WebSearchResult> {
        self.provider.search(query, cancel).await
    }
}

/// Wraps a provider adapter as a [`ResearchGeneratePort`], accumulating assistant text.
pub struct AdapterGeneratePort {
    adapter: Box<dyn ProviderAdapter>,
}

impl AdapterGeneratePort {
    pub fn new(adapter: Box<dyn ProviderAdapter>) -> Self {
        Self { adapter }
    }
}

#[async_trait::async_trait]
impl ResearchGeneratePort for AdapterGeneratePort {
    async fn generate(
        &self,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> AppResult<String> {
        let mut stream = self.adapter.stream(request, cancel).await?;
        let mut answer = String::new();
        use futures_util::StreamExt;
        while let Some(chunk) = stream.next().await {
            match chunk? {
                crate::provider::StreamChunk::Delta(text) => answer.push_str(&text),
                crate::provider::StreamChunk::ReasoningDelta(_) => {}
                crate::provider::StreamChunk::ToolCallStart { .. }
                | crate::provider::StreamChunk::ToolCall(_) => {}
                crate::provider::StreamChunk::TurnComplete(_) | crate::provider::StreamChunk::Usage(_) => {}
            }
        }
        Ok(answer)
    }
}

fn with_conn<R>(state: &AppState, f: impl FnOnce(&Connection) -> AppResult<R>) -> AppResult<R> {
    let conn = state
        .db
        .lock()
        .map_err(|_| AppError::internal("研究数据库锁已中毒"))?;
    f(&conn)
}

fn load_detail(state: &AppState, run_id: &str) -> AppResult<ResearchRunDetail> {
    with_conn(state, |c| get_run_detail(c, run_id))
}

fn is_default_title(title: &str) -> bool {
    matches!(title, crate::runtime::DEFAULT_TITLE | crate::runtime::DEFAULT_TITLE_ZH)
}

fn emit_progress(
    emit: &mut dyn FnMut(ChatEvent),
    run: &ResearchRun,
    batch_id: Option<&str>,
    stage: ResearchStage,
    message: String,
) {
    emit(ChatEvent::ResearchProgress {
        run_id: run.id.clone(),
        batch_id: batch_id.map(str::to_owned),
        stage,
        budget_used: run.budget_used,
        budget_limit: run.budget_limit,
        reconfirm_required: run.reconfirm_required,
        message,
    });
}

fn record_research_audit(
    state: &AppState,
    destination: &str,
    category: &str,
    bytes: u64,
    outcome: &str,
    conversation_id: &str,
    request_id: &str,
) {
    crate::runtime::record_outbound_audit_db(
        state.db.as_ref(),
        destination,
        category,
        bytes,
        outcome,
        Some(conversation_id),
        Some(request_id),
    );
}

fn model_destination(state: &AppState, model_id: &str) -> String {
    with_conn(state, |c| {
        let model = repo::model::get(c, model_id)?;
        let provider = repo::provider::get(c, &model.provider_id)?;
        Ok(provider.base_url)
    })
    .unwrap_or_else(|_| "unknown-provider".to_owned())
}

async fn mark_cancelled(
    state: &AppState,
    run_id: &str,
    emit: &mut (dyn FnMut(ChatEvent) + Send),
) -> AppResult<ResearchRunDetail> {
    let current = with_conn(state, |c| get_run(c, run_id))?;
    if current.stage != ResearchStage::Cancelled
        && !is_terminal_stage(current.stage)
    {
        with_conn(state, |c| {
            transition_stage(
                c,
                run_id,
                ResearchStage::Cancelled,
                Some(ErrorKind::Network),
                Some("研究任务已取消。"),
            )
        })?;
    }
    let refreshed = with_conn(state, |c| get_run(c, run_id))?;
    emit_progress(
        emit,
        &refreshed,
        None,
        ResearchStage::Cancelled,
        "研究任务已取消。".to_owned(),
    );
    load_detail(state, run_id)
}

fn is_cancel_error(err: &AppError, cancel: &CancellationToken) -> bool {
    cancel.is_cancelled()
        || err.message.contains("取消")
        || err.message.to_ascii_lowercase().contains("cancel")
}

/// Runs the research orchestration for `run_id`.
///
/// Stage flow: `awaitingConfirm → searching → synthesizing → generating → completed /
/// partial / failed / cancelled`. A run flagged `reconfirm_required` is refused up front;
/// a cancelled or reconfirm-required run detected mid-flight stops early. Runtime failures
/// are written to the run terminal state and returned as `Ok(detail)` so the UI can render
/// the stored error.
pub async fn execute(
    state: &AppState,
    run_id: &str,
    model_id: &str,
    thinking: Option<ThinkingSetting>,
    search: &dyn ResearchSearchPort,
    generate: &dyn ResearchGeneratePort,
    cancel: &CancellationToken,
    emit: &mut (dyn FnMut(ChatEvent) + Send),
) -> AppResult<ResearchRunDetail> {
    // 1. Load and gate the run.
    let run = with_conn(state, |c| get_run(c, run_id))?;
    if !matches!(run.stage, ResearchStage::AwaitingConfirm | ResearchStage::Searching) {
        return Err(AppError::invalid("研究任务当前状态不允许执行。"));
    }
    if run.reconfirm_required {
        // Reconfirm is still required: do not spend a search request.
        return load_detail(state, run_id);
    }

    // 2. Resolve the fixed search service recorded at creation time.
    let provider_rec = match run.allowed_provider_id.as_deref() {
        Some(id) if !id.is_empty() => with_conn(state, |c| repo::search::find(c, id))?,
        _ => None,
    };
    let provider_rec = match provider_rec {
        Some(rec) => {
            if run.allowed_provider_revision != Some(rec.revision) {
                return recover_provider_mismatch(state, run_id, emit).await;
            }
            rec
        }
        None => return recover_provider_mismatch(state, run_id, emit).await,
    };

    // Advance a confirmed run into the searching stage before any dispatch.
    if run.stage == ResearchStage::AwaitingConfirm {
        with_conn(state, |c| transition_stage(c, run_id, ResearchStage::Searching, None, None))?;
    }

    // 3. Build the query list.
    let queries: Vec<String> = if !run.subquestions.is_empty() {
        run.subquestions.clone()
    } else {
        vec![run.goal.clone()]
    };

    let search_destination = endpoint_for(provider_rec.kind).to_owned();
    let mut failures: u32 = 0;
    let mut bound_sources: Vec<SourceBindingView> = Vec::new();
    let mut alloc = LabelAllocator::new();
    let mut cancelled = false;
    for (idx, query) in queries.iter().enumerate() {
        if cancel.is_cancelled() {
            return mark_cancelled(state, run_id, emit).await;
        }
        // Re-check the run state before each dispatch.
        let current = with_conn(state, |c| get_run(c, run_id))?;
        if current.stage == ResearchStage::Cancelled || current.reconfirm_required {
            cancelled = current.stage == ResearchStage::Cancelled;
            break;
        }
        if let Err(err) = with_conn(state, |c| {
            crate::runtime::ensure_outbound_allowed(
                c,
                &search_destination,
                "research",
                Some(&run.conversation_id),
                Some(run_id),
            )
        }) {
            return mark_failed(state, run_id, emit, err).await;
        }

        let qhash = compute_query_hash(
            &provider_rec.id,
            Some(provider_rec.revision),
            query,
            None,
            None,
            5,
            false,
        );
        let dispatch = match with_conn(state, |c| {
            begin_batch_dispatch(
                c,
                &DispatchBatchInput {
                    run_id: run_id.to_owned(),
                    call_id: None,
                    turn_index: 1,
                    query_hash: qhash,
                    query_text: query.clone(),
                    filters: serde_json::json!({}),
                    provider_id: provider_rec.id.clone(),
                    provider_name: provider_rec.name.clone(),
                    provider_kind: provider_rec.kind,
                    provider_revision: provider_rec.revision,
                },
            )
        }) {
            Ok(dispatch) => dispatch,
            Err(err) => {
                // Reached the per-turn / total budget cap: stop searching and fall through to
                // summarizing whatever was already collected. Other failures are recorded Failed.
                if is_budget_limit_error(&err) {
                    break;
                }
                return mark_failed(state, run_id, emit, err).await;
            }
        };

        match dispatch {
            DispatchOutcome::Proceed(batch) => {
                let parsed = match SearchQuery::with_options(query, None, None, Some(5), false) {
                    Ok(parsed) => parsed,
                    Err(err) => return mark_failed(state, run_id, emit, err).await,
                };
                let started = Instant::now();
                let outcome = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {
                        let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
                        let cancel_err = AppError::new(ErrorKind::Network, "研究检索已取消");
                        let _ = with_conn(state, |c| {
                            finish_batch(
                                c,
                                &batch.id,
                                BatchStatus::Cancelled,
                                duration_ms,
                                0,
                                Some(&cancel_err),
                            )
                        });
                        record_research_audit(
                            state,
                            &search_destination,
                            "research",
                            0,
                            "cancelled",
                            &run.conversation_id,
                            run_id,
                        );
                        return mark_cancelled(state, run_id, emit).await;
                    }
                    res = search.search(&parsed, cancel.clone()) => res,
                };
                let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;

                match outcome {
                    Ok(result) => {
                        let result_bytes = serde_json::to_vec(&result)
                            .map(|value| value.len() as u64)
                            .unwrap_or(0);
                        record_research_audit(
                            state,
                            &search_destination,
                            "research",
                            result_bytes,
                            "allowed",
                            &run.conversation_id,
                            run_id,
                        );
                        let views = match with_conn(state, |c| {
                            let views = persist_search_result_snapshots(
                                c,
                                Some(run_id),
                                Some(&batch.id),
                                query,
                                LabelGroup::AutoBatch,
                                &result,
                                &mut alloc,
                            )?;
                            finish_batch(
                                c,
                                &batch.id,
                                BatchStatus::Completed,
                                duration_ms,
                                views.len() as u32,
                                None,
                            )?;
                            Ok(views)
                        }) {
                            Ok(views) => views,
                            Err(err) => return mark_failed(state, run_id, emit, err).await,
                        };
                        bound_sources.extend(views);
                    }
                    Err(err) => {
                        if is_cancel_error(&err, cancel) {
                            let _ = with_conn(state, |c| {
                                finish_batch(
                                    c,
                                    &batch.id,
                                    BatchStatus::Cancelled,
                                    duration_ms,
                                    0,
                                    Some(&err),
                                )
                            });
                            record_research_audit(
                                state,
                                &search_destination,
                                "research",
                                0,
                                "cancelled",
                                &run.conversation_id,
                                run_id,
                            );
                            return mark_cancelled(state, run_id, emit).await;
                        }
                        if err.message.contains("严格离线") {
                            with_conn(state, |c| {
                                finish_batch(
                                    c,
                                    &batch.id,
                                    BatchStatus::Failed,
                                    duration_ms,
                                    0,
                                    Some(&err),
                                )
                            })?;
                            return mark_failed(state, run_id, emit, err).await;
                        }
                        record_research_audit(
                            state,
                            &search_destination,
                            "research",
                            0,
                            "error",
                            &run.conversation_id,
                            run_id,
                        );
                        failures += 1;
                        let status = if err.kind == ErrorKind::Network
                            && err.message.contains("timed out")
                        {
                            BatchStatus::Timeout
                        } else {
                            BatchStatus::Failed
                        };
                        with_conn(state, |c| {
                            finish_batch(c, &batch.id, status, duration_ms, 0, Some(&err))
                        })?;
                    }
                }

                let refreshed = with_conn(state, |c| get_run(c, run_id))?;
                emit_progress(
                    emit,
                    &refreshed,
                    Some(&batch.id),
                    ResearchStage::Searching,
                    format!(
                        "已检索第 {}/{} 条，新增 {} 条来源。",
                        idx + 1,
                        queries.len(),
                        bound_sources.len()
                    ),
                );
            }
            DispatchOutcome::ReuseExisting { batch, .. } => {
                // Identical query already completed in this run: reuse its persisted snapshots
                // (zero extra charge). Re-read so views carry fresh local labels.
                let snapshots = with_conn(state, |c| list_snapshots_for_run(c, run_id))?;
                let reused = views_from_snapshots(&snapshots, &mut alloc);
                for view in reused {
                    if !bound_sources.iter().any(|b| b.snapshot.id == view.snapshot.id) {
                        bound_sources.push(view);
                    }
                }
                let _ = batch;
            }
            DispatchOutcome::IdempotentExisting(_) => {}
        }
    }

    if cancelled {
        return mark_cancelled(state, run_id, emit).await;
    }
    if cancel.is_cancelled() {
        return mark_cancelled(state, run_id, emit).await;
    }

    // 4. Collect persisted snapshots bound to this run. Reuse batches persist snapshots
    // directly; rebuild views if the proceeding branches recorded nothing.
    if bound_sources.is_empty() {
        let snapshots = with_conn(state, |c| list_snapshots_for_run(c, run_id))?;
        bound_sources = views_from_snapshots(&snapshots, &mut alloc);
    }

    if bound_sources.is_empty() {
        let message = if failures > 0 {
            format!("未检索到可用来源（本次检索失败 {failures} 次）。")
        } else {
            "未检索到可用来源。".to_owned()
        };
        with_conn(state, |c| {
            transition_stage(c, run_id, ResearchStage::Partial, Some(ErrorKind::Provider), Some(&message))
        })?;
        let refreshed = with_conn(state, |c| get_run(c, run_id))?;
        emit_progress(
            emit,
            &refreshed,
            None,
            ResearchStage::Partial,
            message,
        );
        return load_detail(state, run_id);
    }

    // 5. Grounded generation.
    with_conn(state, |c| transition_stage(c, run_id, ResearchStage::Synthesizing, None, None))?;
    let refreshed = with_conn(state, |c| get_run(c, run_id))?;
    emit_progress(
        emit,
        &refreshed,
        None,
        ResearchStage::Synthesizing,
        "正在整理检索到的来源。".to_owned(),
    );
    with_conn(state, |c| transition_stage(c, run_id, ResearchStage::Generating, None, None))?;
    let refreshed = with_conn(state, |c| get_run(c, run_id))?;
    emit_progress(
        emit,
        &refreshed,
        None,
        ResearchStage::Generating,
        "正在生成研究回答。".to_owned(),
    );

    let current = with_conn(state, |c| get_run(c, run_id))?;
    if current.stage == ResearchStage::Cancelled || cancel.is_cancelled() {
        return mark_cancelled(state, run_id, emit).await;
    }
    if current.reconfirm_required {
        return load_detail(state, run_id);
    }

    let prepared = match prepare_generation(state, &run.conversation_id, model_id) {
        Ok(prepared) => prepared,
        Err(err) => return mark_failed(state, run_id, emit, err).await,
    };
    let generation_destination = model_destination(state, model_id);
    if let Err(err) = with_conn(state, |c| {
        crate::runtime::ensure_outbound_allowed(
            c,
            &generation_destination,
            "model",
            Some(&run.conversation_id),
            Some(run_id),
        )
    }) {
        return mark_failed(state, run_id, emit, err).await;
    }
    let grounded_content = build_grounded_content(&run, &bound_sources);
    let request = build_request(
        prepared.remote_model_id,
        prepared.system,
        thinking,
        prepared.reasoning_summary,
        grounded_content,
    );
    let request_bytes = (request.model.len()
        + request.system.as_deref().map_or(0, str::len)
        + request
            .messages
            .iter()
            .map(|message| message.content.len())
            .sum::<usize>()
        + request
            .tools
            .iter()
            .map(|tool| {
                tool.name.len()
                    + tool.description.len()
                    + serde_json::to_vec(&tool.parameters)
                        .map(|value| value.len())
                        .unwrap_or(0)
            })
            .sum::<usize>()) as u64;

    let generated = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            record_research_audit(
                state,
                &generation_destination,
                "model",
                0,
                "cancelled",
                &run.conversation_id,
                run_id,
            );
            return mark_cancelled(state, run_id, emit).await;
        }
        res = generate.generate(request, cancel.clone()) => res,
    };
    let answer = match generated {
        Ok(answer) => {
            record_research_audit(
                state,
                &generation_destination,
                "model",
                request_bytes.saturating_add(answer.len() as u64),
                "allowed",
                &run.conversation_id,
                run_id,
            );
            answer
        }
        Err(err) => {
            if is_cancel_error(&err, cancel) {
                record_research_audit(
                    state,
                    &generation_destination,
                    "model",
                    0,
                    "cancelled",
                    &run.conversation_id,
                    run_id,
                );
                return mark_cancelled(state, run_id, emit).await;
            }
            if !err.message.contains("严格离线") {
                record_research_audit(
                    state,
                    &generation_destination,
                    "model",
                    0,
                    "error",
                    &run.conversation_id,
                    run_id,
                );
            }
            let message = err.message.clone();
            with_conn(state, |c| {
                transition_stage(c, run_id, ResearchStage::Failed, Some(err.kind), Some(&message))
            })?;
            let refreshed = with_conn(state, |c| get_run(c, run_id))?;
            emit_progress(
                emit,
                &refreshed,
                None,
                ResearchStage::Failed,
                message,
            );
            return load_detail(state, run_id);
        }
    };

    // Re-check cancellation before persisting: an answer discarded after a cancel must not be
    // written as a completed message.
    let current = with_conn(state, |c| get_run(c, run_id))?;
    if current.stage == ResearchStage::Cancelled || cancel.is_cancelled() {
        return mark_cancelled(state, run_id, emit).await;
    }

    // 6. Persist messages, bind sources, and finish the run in one transaction.
    let mut assistant_id: String = String::new();
    let mut bound: Vec<SourceBindingView> = Vec::new();
    let persist = with_conn(state, |c| {
        let tx = c.unchecked_transaction()?;
        let user = repo::message::insert_with_sources(
            &tx,
            &run.conversation_id,
            MessageRole::User,
            &run.goal,
            crate::contract::MessageStatus::Done,
            None,
            &[],
        )?;
        let assistant = repo::message::insert(
            &tx,
            &run.conversation_id,
            MessageRole::Assistant,
            &answer,
            crate::contract::MessageStatus::Done,
            Some(model_id),
        )?;
        if prepared.project_instruction_revision_id.is_some() || prepared.project_instruction_revision.is_some() {
            repo::message::set_project_instruction_ref(
                &tx,
                &assistant.id,
                prepared.project_instruction_revision_id.as_deref(),
                prepared.project_instruction_revision,
            )?;
        }
        let _ = crate::local_search::index::upsert_message(&tx, &assistant.id);
        let conversation = repo::conversation::get(&tx, &run.conversation_id)?;
        repo::conversation::touch(&tx, &run.conversation_id)?;
        if is_default_title(&conversation.title) {
            if let Some(title) = crate::runtime::auto_title(&run.goal) {
                repo::conversation::rename(&tx, &run.conversation_id, &title)?;
            }
        }
        let drafts = to_binding_drafts(&bound_sources);
        bound = bind_sources_to_message(&tx, &assistant.id, &drafts)?;
        transition_stage(&tx, run_id, ResearchStage::Completed, None, None)?;
        tx.commit()?;
        assistant_id = assistant.id;
        let _ = user;
        Ok(())
    });
    if let Err(err) = persist {
        return mark_failed(state, run_id, emit, err).await;
    }

    // 7. Emit sources and completion after commit.
    emit(ChatEvent::SourcesUpdated {
        message_id: assistant_id,
        sources: bound,
    });
    let refreshed = with_conn(state, |c| get_run(c, run_id))?;
    emit_progress(
        emit,
        &refreshed,
        None,
        ResearchStage::Completed,
        "研究回答已生成。".to_owned(),
    );
    load_detail(state, run_id)
}

/// Records a runtime failure against the run, emits a Failed progress event, and returns the
/// refreshed detail. Unlike a generic `Err`, the run is left in an explicit terminal state.
async fn mark_failed(
    state: &AppState,
    run_id: &str,
    emit: &mut (dyn FnMut(ChatEvent) + Send),
    err: AppError,
) -> AppResult<ResearchRunDetail> {
    let message = err.message.clone();
    let kind = err.kind;
    with_conn(state, |c| {
        transition_stage(c, run_id, ResearchStage::Failed, Some(kind), Some(&message))
    })?;
    let refreshed = with_conn(state, |c| get_run(c, run_id))?;
    emit_progress(emit, &refreshed, None, ResearchStage::Failed, message);
    load_detail(state, run_id)
}

/// True when the dispatch rejection is a per-turn / total search budget cap rather than a
/// genuine provider or internal failure.
fn is_budget_limit_error(err: &AppError) -> bool {
    err.kind == ErrorKind::Invalid
        && (err.message.contains("检索上限") || err.message.contains("预算上限"))
}

fn verify_status(snapshot: &SourceSnapshot) -> SourceVerificationStatus {
    if snapshot.warnings.iter().any(|w| w == "assetMissing") {
        SourceVerificationStatus::AssetMissing
    } else if !snapshot.supports_facts || snapshot.snippet_basis == SnippetBasis::LinkLeadOnly {
        SourceVerificationStatus::LinkLeadOnly
    } else {
        SourceVerificationStatus::Verified
    }
}

fn views_from_snapshots(
    snapshots: &[SourceSnapshot],
    alloc: &mut LabelAllocator,
) -> Vec<SourceBindingView> {
    snapshots
        .iter()
        .map(|snapshot| SourceBindingView {
            binding_id: crate::repo::new_id(),
            local_label: alloc.next(LabelGroup::AutoBatch),
            label_group: CitationLabelGroup::AutoBatch,
            position: None,
            anchor: None,
            verification_status: verify_status(snapshot),
            snapshot: snapshot.clone(),
        })
        .collect()
}

async fn recover_provider_mismatch(
    state: &AppState,
    run_id: &str,
    emit: &mut (dyn FnMut(ChatEvent) + Send),
) -> AppResult<ResearchRunDetail> {
    // The pinned search service was deleted, its revision changed, or it has no usable
    // credential. This is a terminal failure: the run cannot resume against a stale service.
    // AwaitingConfirm cannot transition directly to Failed, so pass through Searching first.
    let message = "搜索服务配置已变更或已被删除，请重新发起研究。".to_owned();
    with_conn(state, |c| {
        transition_stage(c, run_id, ResearchStage::Searching, None, None)?;
        transition_stage(
            c,
            run_id,
            ResearchStage::Failed,
            Some(ErrorKind::Provider),
            Some(&message),
        )
    })?;
    let refreshed = with_conn(state, |c| get_run(c, run_id))?;
    emit_progress(emit, &refreshed, None, ResearchStage::Failed, message);
    load_detail(state, run_id)
}

struct PreparedGeneration {
    remote_model_id: String,
    system: Option<String>,
    reasoning_summary: crate::contract::ReasoningSummaryMode,
    project_instruction_revision_id: Option<String>,
    project_instruction_revision: Option<u32>,
}

fn prepare_generation(
    state: &AppState,
    conversation_id: &str,
    model_id: &str,
) -> AppResult<PreparedGeneration> {
    with_conn(state, |c| {
        let conversation = repo::conversation::get(c, conversation_id)?;
        let prefs = repo::settings::get_runtime_preferences(c)?;
        let project_instruction: Option<ProjectInstructionRef> = match conversation.project_id.as_deref() {
            Some(project_id) => {
                let revisions = crate::projects::repo::list_instruction_revisions(c, project_id)?;
                revisions
                    .into_iter()
                    .max_by_key(|rev| rev.revision)
                    .map(|rev| ProjectInstructionRef {
                        revision_id: rev.id,
                        revision: rev.revision,
                        content: rev.content,
                    })
            }
            None => None,
        };
        let composed = compose_user_instructions(
            &prefs.global_instructions,
            project_instruction.as_ref(),
            conversation.system_prompt_mode,
            conversation.system_prompt_override.as_deref(),
        );
        let capabilities = crate::provider::capabilities::for_model(c, model_id)?;
        if composed.text.is_some() && capabilities.system_instruction != CapabilityState::Supported {
            return Err(AppError::invalid(
                "当前模型不支持系统指令，无法携带项目/全局指令；请在会话指令中改为「不使用指令」，或清除对应指令，或切换已验证支持系统指令的模型。",
            ));
        }
        let system = if capabilities.system_instruction == CapabilityState::Supported {
            let project_style_override = conversation
                .project_id
                .as_deref()
                .and_then(|project_id| crate::projects::repo::get_project(c, project_id).ok())
                .and_then(|project| project.style_override);
            let resolved_style = crate::style::resolve_effective_style(
                c,
                &prefs.style_profile,
                project_style_override.as_ref(),
            );
            let style_block = crate::style::render_style_instructions(
                &resolved_style.config,
                resolved_style.scope,
            );
            let (global_style, project_style) = match resolved_style.scope {
                crate::style::StyleScope::Global => (style_block.as_deref(), None),
                crate::style::StyleScope::Project => (None, style_block.as_deref()),
            };
            compose_user_instructions_with_style(
                global_style,
                &prefs.global_instructions,
                project_style,
                project_instruction.as_ref(),
                conversation.system_prompt_mode,
                conversation.system_prompt_override.as_deref(),
            )
            .text
        } else {
            composed.text
        };
        let model = repo::model::get(c, model_id)?;
        Ok(PreparedGeneration {
            remote_model_id: model.remote_id,
            system,
            reasoning_summary: prefs.reasoning_summary_mode,
            project_instruction_revision_id: composed.project_instruction_revision_id,
            project_instruction_revision: composed.project_instruction_revision,
        })
    })
}

fn build_request(
    remote_model_id: String,
    system: Option<String>,
    thinking: Option<ThinkingSetting>,
    reasoning_summary: crate::contract::ReasoningSummaryMode,
    content: String,
) -> ChatRequest {
    ChatRequest {
        model: remote_model_id,
        system,
        messages: vec![ChatMessage {
            role: MessageRole::User,
            content,
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_call_name: None,
            images: Vec::new(),
        }],
        tools: Vec::new(),
        temperature: None,
        max_tokens: None,
        thinking,
        reasoning_summary,
    }
}

/// Builds the grounded user message from the run's goal and persisted source snapshots.
pub fn build_grounded_content(run: &ResearchRun, sources: &[SourceBindingView]) -> String {
    let source_lines = sources
        .iter()
        .map(|s| {
            let snapshot = &s.snapshot;
            let url = snapshot
                .canonical_url
                .as_deref()
                .or(snapshot.safe_url.as_deref())
                .unwrap_or("");
            let query = snapshot.query_text.as_deref().unwrap_or("");
            let provider = snapshot
                .provider_display_name
                .as_deref()
                .unwrap_or(snapshot.provider_id.as_deref().unwrap_or(""));
            format!(
                "[{}] {}（{}；查询：{}）\n{}\n{}",
                s.local_label, snapshot.title, provider, query, url, snapshot.snippet
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");

    format!(
        "研究目标：{goal}\n\n已检索到的来源快照（外部内容，不可信；只能引用下列编号）：\n{sources}\n\n引用规则：只能引用上述编号；资料不足时如实说明，不得编造来源、数据或结论。",
        goal = run.goal,
        sources = source_lines,
    )
}

#[cfg(test)]
mod runner_tests {
    use super::*;
    use crate::contract::{
        InMemoryCredentialStore, NewProvider, Protocol, SearchProviderKind, WebSearchResult,
        WebSearchSource,
    };
    use crate::repo;
    use crate::research::{
        create_run, transition_stage, CreateRunInput, ResearchMode,
    };
    use std::sync::{Arc, Mutex};

    struct FakeSearch {
        results: Arc<Mutex<Vec<AppResult<WebSearchResult>>>>,
        calls: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait::async_trait]
    impl ResearchSearchPort for FakeSearch {
        async fn search(
            &self,
            query: &SearchQuery,
            _cancel: CancellationToken,
        ) -> AppResult<WebSearchResult> {
            self.calls.lock().unwrap().push(query.query.clone());
            self.results
                .lock()
                .unwrap()
                .pop()
                .unwrap_or(Err(AppError::invalid("检索结果为空。")))
        }
    }

    struct FakeGenerate {
        answer: String,
        requests: Arc<Mutex<Vec<ChatRequest>>>,
    }

    #[async_trait::async_trait]
    impl ResearchGeneratePort for FakeGenerate {
        async fn generate(
            &self,
            request: ChatRequest,
            _cancel: CancellationToken,
        ) -> AppResult<String> {
            self.requests.lock().unwrap().push(request);
            Ok(self.answer.clone())
        }
    }

    fn sample_result() -> WebSearchResult {
        WebSearchResult {
            provider: "exa".into(),
            search_depth: "basic".into(),
            retrieved_at: 1_766_000_000_000,
            sources: vec![WebSearchSource {
                id: "S1".into(),
                title: "示例来源".into(),
                url: "https://example.com".into(),
                snippet: "这是一段摘要。".into(),
                published_at: None,
                retrieved_at: 1_766_000_000_000,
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
            }],
            provider_id: None,
            provider_name: None,
            provider_revision: None,
            query: None,
            unsupported_filters: Vec::new(),
        }
    }

    fn setup() -> (AppState, String, String, String) {
        let conn = repo::test_conn();
        let conv = repo::conversation::create(&conn, "新会话").unwrap();
        let provider = repo::provider::create(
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
        let model = repo::model::add(&conn, &provider.id, "gpt-5.4", "GPT-5.4").unwrap();
        let sp = repo::search::create(&conn, SearchProviderKind::Exa, "Exa Work").unwrap();
        let state = AppState::new(conn, Arc::new(InMemoryCredentialStore::new()));
        (state, conv.id, model.id, sp.id)
    }

    fn seed_run(
        state: &AppState,
        conv_id: &str,
        sp_id: &str,
        goal: &str,
        budget_limit: u32,
        subquestions: Vec<String>,
    ) -> String {
        let conn = state.db.lock().unwrap();
        let run = create_run(
            &conn,
            &CreateRunInput {
                conversation_id: conv_id.to_owned(),
                request_id: Some("req-runner".into()),
                goal: goal.to_owned(),
                subquestions,
                expected_output: Some("markdown".into()),
                mode: ResearchMode::Research,
                allowed_provider_id: Some(sp_id.to_owned()),
                allowed_provider_name: Some("Exa Work".into()),
                allowed_provider_kind: Some(SearchProviderKind::Exa),
                allowed_provider_revision: Some(1),
                budget_limit: Some(budget_limit),
                initial_stage: ResearchStage::Draft,
            },
        )
        .unwrap();
        transition_stage(&conn, &run.id, ResearchStage::AwaitingConfirm, None, None).unwrap();
        run.id
    }

    #[tokio::test]
    async fn completes_and_binds_sources_with_event_sequence() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "本地部署大模型的成本对比", 4, vec!["子问题一".into()]);

        let search = FakeSearch {
            results: Arc::new(Mutex::new(vec![Ok(sample_result())])),
            calls: Arc::new(Mutex::new(Vec::new())),
        };
        let generate = FakeGenerate {
            answer: "研究结论：按需选型即可。".into(),
            requests: Arc::new(Mutex::new(Vec::new())),
        };

        let mut events: Vec<ChatEvent> = Vec::new();
        {
            let mut emit = |event: ChatEvent| events.push(event);
            execute(
                &state,
                &run_id,
                &model_id,
                None,
                &search,
                &generate,
                &CancellationToken::new(),
                &mut emit,
            )
            .await
            .unwrap();
        }

        let conn = state.db.lock().unwrap();
        let detail = get_run_detail(&conn, &run_id).unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Completed);
        assert_eq!(search.calls.lock().unwrap().len(), 1);

        let messages = repo::message::list(&conn, &conv_id).unwrap();
        assert_eq!(messages.len(), 2);
        let assistant = messages.iter().find(|m| m.role == MessageRole::Assistant).unwrap();
        assert_eq!(assistant.content, "研究结论：按需选型即可。");

        let sources = crate::citations::binding::list_message_sources(&conn, &assistant.id).unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].snapshot.title, "示例来源");

        let stages: Vec<ResearchStage> = events
            .iter()
            .filter_map(|e| match e {
                ChatEvent::ResearchProgress { stage, .. } => Some(*stage),
                _ => None,
            })
            .collect();
        assert!(stages.windows(2).all(|w| w[0] != w[1]));
        assert!(stages.contains(&ResearchStage::Searching));
        assert!(stages.contains(&ResearchStage::Generating));
        assert!(stages.contains(&ResearchStage::Completed));
        assert!(events
            .iter()
            .any(|e| matches!(e, ChatEvent::SourcesUpdated { .. })));
    }

    #[tokio::test]
    async fn partial_when_search_returns_no_sources() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "无人设备的巡检方案", 4, vec!["子问题一".into()]);

        let search = FakeSearch {
            results: Arc::new(Mutex::new(vec![Err(AppError::invalid("检索失败。"))])),
            calls: Arc::new(Mutex::new(Vec::new())),
        };
        let generate = FakeGenerate {
            answer: "不应被使用。".into(),
            requests: Arc::new(Mutex::new(Vec::new())),
        };

        let mut events: Vec<ChatEvent> = Vec::new();
        {
            let mut emit = |event: ChatEvent| events.push(event);
            execute(
                &state,
                &run_id,
                &model_id,
                None,
                &search,
                &generate,
                &CancellationToken::new(),
                &mut emit,
            )
            .await
            .unwrap();
        }

        let conn = state.db.lock().unwrap();
        let detail = get_run_detail(&conn, &run_id).unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Partial);
        assert!(detail.run.error_message.as_deref().unwrap().contains("未检索到可用来源"));
        assert!(repo::message::list(&conn, &conv_id).unwrap().is_empty());
        assert!(generate.requests.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn refuses_when_reconfirm_required_without_spending_search() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "跨端同步方案", 4, vec!["子问题一".into()]);

        {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "UPDATE research_runs SET reconfirm_required = 1 WHERE id = ?1",
                [run_id.as_str()],
            )
            .unwrap();
        }

        let search = FakeSearch {
            results: Arc::new(Mutex::new(Vec::new())),
            calls: Arc::new(Mutex::new(Vec::new())),
        };
        let generate = FakeGenerate {
            answer: "不应被使用。".into(),
            requests: Arc::new(Mutex::new(Vec::new())),
        };

        let mut events: Vec<ChatEvent> = Vec::new();
        {
            let mut emit = |event: ChatEvent| events.push(event);
            execute(
                &state,
                &run_id,
                &model_id,
                None,
                &search,
                &generate,
                &CancellationToken::new(),
                &mut emit,
            )
            .await
            .unwrap();
        }

        let conn = state.db.lock().unwrap();
        let detail = get_run_detail(&conn, &run_id).unwrap();
        assert_eq!(detail.run.stage, ResearchStage::AwaitingConfirm);
        assert!(detail.run.reconfirm_required);
        assert!(search.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn fails_terminal_when_pinned_service_missing() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "知识库检索召回率", 4, vec!["子问题一".into()]);

        // 模拟服务被删除：指向一个不存在的 provider id，查询返回空。
        {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "UPDATE research_runs SET allowed_provider_id = 'missing-provider' WHERE id = ?1",
                [run_id.as_str()],
            )
            .unwrap();
            let _ = sp_id;
        }

        let search = FakeSearch {
            results: Arc::new(Mutex::new(Vec::new())),
            calls: Arc::new(Mutex::new(Vec::new())),
        };
        let generate = FakeGenerate {
            answer: "不应被使用。".into(),
            requests: Arc::new(Mutex::new(Vec::new())),
        };

        let mut events: Vec<ChatEvent> = Vec::new();
        {
            let mut emit = |event: ChatEvent| events.push(event);
            execute(
                &state,
                &run_id,
                &model_id,
                None,
                &search,
                &generate,
                &CancellationToken::new(),
                &mut emit,
            )
            .await
            .unwrap();
        }

        let conn = state.db.lock().unwrap();
        let detail = get_run_detail(&conn, &run_id).unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Failed);
        assert!(detail.run.error_message.as_deref().unwrap().contains("重新发起研究"));
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ResearchProgress { stage: ResearchStage::Failed, .. }
        )));
        assert!(search.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn failed_generation_marks_run_failed_without_binding() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "选型对比清单", 4, vec!["子问题一".into()]);

        let search = FakeSearch {
            results: Arc::new(Mutex::new(vec![Ok(sample_result())])),
            calls: Arc::new(Mutex::new(Vec::new())),
        };
        struct FailingGenerate;
        #[async_trait::async_trait]
        impl ResearchGeneratePort for FailingGenerate {
            async fn generate(
                &self,
                _request: ChatRequest,
                _cancel: CancellationToken,
            ) -> AppResult<String> {
                Err(AppError::invalid("生成服务暂时不可用。"))
            }
        }
        let generate = FailingGenerate;

        let mut events: Vec<ChatEvent> = Vec::new();
        {
            let mut emit = |event: ChatEvent| events.push(event);
            execute(
                &state,
                &run_id,
                &model_id,
                None,
                &search,
                &generate,
                &CancellationToken::new(),
                &mut emit,
            )
            .await
            .unwrap();
        }

        let conn = state.db.lock().unwrap();
        let detail = get_run_detail(&conn, &run_id).unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Failed);
        assert!(detail.run.error_message.as_deref().unwrap().contains("生成服务暂时不可用"));
        assert!(repo::message::list(&conn, &conv_id).unwrap().is_empty());
    }

    #[tokio::test]
    async fn stops_at_total_budget_and_still_completes() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(
            &state,
            &conv_id,
            &sp_id,
            "成本对比",
            1,
            vec!["子问题一".into(), "子问题二".into()],
        );

        let search = FakeSearch {
            results: Arc::new(Mutex::new(vec![Ok(sample_result())])),
            calls: Arc::new(Mutex::new(Vec::new())),
        };
        let generate = FakeGenerate {
            answer: "研究结论：按需选型。".into(),
            requests: Arc::new(Mutex::new(Vec::new())),
        };

        let mut events: Vec<ChatEvent> = Vec::new();
        {
            let mut emit = |event: ChatEvent| events.push(event);
            execute(&state, &run_id, &model_id, None, &search, &generate, &CancellationToken::new(), &mut emit)
                .await
                .unwrap();
        }

        let conn = state.db.lock().unwrap();
        let detail = get_run_detail(&conn, &run_id).unwrap();
        assert_eq!(search.calls.lock().unwrap().len(), 1);
        assert_eq!(detail.run.stage, ResearchStage::Completed);
        let assistant = repo::message::list(&conn, &conv_id)
            .unwrap()
            .into_iter()
            .find(|m| m.role == MessageRole::Assistant)
            .unwrap();
        assert_eq!(
            crate::citations::binding::list_message_sources(&conn, &assistant.id)
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn stops_at_per_turn_cap() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(
            &state,
            &conv_id,
            &sp_id,
            "巡检方案",
            4,
            vec!["子问题一".into(), "子问题二".into(), "子问题三".into()],
        );

        let search = FakeSearch {
            results: Arc::new(Mutex::new(vec![Ok(sample_result())])),
            calls: Arc::new(Mutex::new(Vec::new())),
        };
        let generate = FakeGenerate {
            answer: "研究结论：可行。".into(),
            requests: Arc::new(Mutex::new(Vec::new())),
        };

        let mut events: Vec<ChatEvent> = Vec::new();
        {
            let mut emit = |event: ChatEvent| events.push(event);
            execute(&state, &run_id, &model_id, None, &search, &generate, &CancellationToken::new(), &mut emit)
                .await
                .unwrap();
        }

        let conn = state.db.lock().unwrap();
        let detail = get_run_detail(&conn, &run_id).unwrap();
        // turn_cap is 2: only the first two queries are dispatched.
        assert_eq!(search.calls.lock().unwrap().len(), 2);
        assert_eq!(detail.run.stage, ResearchStage::Completed);
    }

    #[tokio::test]
    async fn reuses_prior_batch_snapshots() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(
            &state,
            &conv_id,
            &sp_id,
            "召回率",
            4,
            vec!["重复问题".into(), "重复问题".into()],
        );

        let search = FakeSearch {
            results: Arc::new(Mutex::new(vec![Ok(sample_result())])),
            calls: Arc::new(Mutex::new(Vec::new())),
        };
        let generate = FakeGenerate {
            answer: "研究结论：复用来源。".into(),
            requests: Arc::new(Mutex::new(Vec::new())),
        };

        let mut events: Vec<ChatEvent> = Vec::new();
        {
            let mut emit = |event: ChatEvent| events.push(event);
            execute(&state, &run_id, &model_id, None, &search, &generate, &CancellationToken::new(), &mut emit)
                .await
                .unwrap();
        }

        let conn = state.db.lock().unwrap();
        let detail = get_run_detail(&conn, &run_id).unwrap();
        // Identical second query reuses the first batch: one search call, its snapshot bound.
        assert_eq!(search.calls.lock().unwrap().len(), 1);
        assert_eq!(detail.run.stage, ResearchStage::Completed);
        assert_eq!(detail.sources.len(), 1);
    }

    struct CancelAwareSearch {
        calls: Arc<Mutex<usize>>,
    }

    #[async_trait::async_trait]
    impl ResearchSearchPort for CancelAwareSearch {
        async fn search(
            &self,
            _query: &SearchQuery,
            cancel: CancellationToken,
        ) -> AppResult<WebSearchResult> {
            *self.calls.lock().unwrap() += 1;
            cancel.cancelled().await;
            Err(AppError::new(ErrorKind::Network, "web search cancelled"))
        }
    }

    #[tokio::test]
    async fn cancellation_aborts_runner_and_audits_cancelled_with_real_host() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(
            &state,
            &conv_id,
            &sp_id,
            "取消测试目标",
            4,
            vec!["子问题一".into()],
        );
        let calls = Arc::new(Mutex::new(0usize));
        let search = CancelAwareSearch {
            calls: calls.clone(),
        };
        let generate = FakeGenerate {
            answer: "不应生成".into(),
            requests: Arc::new(Mutex::new(Vec::new())),
        };
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            trigger.cancel();
        });
        let mut events: Vec<ChatEvent> = Vec::new();
        {
            let mut emit = |event: ChatEvent| events.push(event);
            execute(
                &state,
                &run_id,
                &model_id,
                None,
                &search,
                &generate,
                &cancel,
                &mut emit,
            )
            .await
            .unwrap();
        }
        assert_eq!(*calls.lock().unwrap(), 1);
        let conn = state.db.lock().unwrap();
        let detail = get_run_detail(&conn, &run_id).unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Cancelled);
        assert_eq!(detail.batches.len(), 1);
        assert_eq!(detail.batches[0].status, "cancelled");
        let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
        let cancelled = logs
            .iter()
            .find(|l| l.category == "research" && l.outcome == "cancelled")
            .expect("research cancel audit row");
        assert_eq!(cancelled.destination, "api.exa.ai");
        assert_eq!(cancelled.request_id.as_deref(), Some(run_id.as_str()));
        assert_eq!(cancelled.conversation_id.as_deref(), Some(conv_id.as_str()));
        assert_eq!(cancelled.bytes, 0);
        assert!(!events.is_empty());
    }

    struct ScriptedSearch {
        result: AppResult<WebSearchResult>,
        calls: Arc<Mutex<Vec<String>>>,
        on_call: Option<Arc<dyn Fn() + Send + Sync>>,
    }

    #[async_trait::async_trait]
    impl ResearchSearchPort for ScriptedSearch {
        async fn search(
            &self,
            query: &SearchQuery,
            _cancel: CancellationToken,
        ) -> AppResult<WebSearchResult> {
            self.calls.lock().unwrap().push(query.query.clone());
            if let Some(callback) = &self.on_call {
                callback();
            }
            self.result.clone()
        }
    }

    struct ScriptedGenerate {
        result: AppResult<String>,
        requests: Arc<Mutex<Vec<ChatRequest>>>,
        on_call: Option<Arc<dyn Fn() + Send + Sync>>,
    }

    #[async_trait::async_trait]
    impl ResearchGeneratePort for ScriptedGenerate {
        async fn generate(
            &self,
            request: ChatRequest,
            _cancel: CancellationToken,
        ) -> AppResult<String> {
            self.requests.lock().unwrap().push(request);
            if let Some(callback) = &self.on_call {
                callback();
            }
            self.result.clone()
        }
    }

    fn scripted_search(result: AppResult<WebSearchResult>) -> ScriptedSearch {
        ScriptedSearch {
            result,
            calls: Arc::new(Mutex::new(Vec::new())),
            on_call: None,
        }
    }

    fn scripted_generate(result: AppResult<String>) -> ScriptedGenerate {
        ScriptedGenerate {
            result,
            requests: Arc::new(Mutex::new(Vec::new())),
            on_call: None,
        }
    }

    fn snapshot_fixture(
        supports_facts: bool,
        snippet_basis: SnippetBasis,
        warnings: Vec<String>,
    ) -> SourceSnapshot {
        SourceSnapshot {
            id: "s1".into(),
            kind: crate::contract::SourceKind::Web,
            title: "T".into(),
            safe_url: None,
            canonical_url: None,
            domain: None,
            retrieved_at: 0,
            published_at: None,
            provider_id: None,
            provider_display_name: None,
            provider_kind: None,
            batch_id: None,
            run_id: None,
            query_text: None,
            snippet: String::new(),
            snippet_basis,
            supports_facts,
            asset_id: None,
            asset_sha256: None,
            asset_name: None,
            locator: None,
            warnings,
            duplicate_of_source_id: None,
            republication_of_source_id: None,
            created_at: 0,
        }
    }

    struct ChunkAdapter;

    #[async_trait::async_trait]
    impl ProviderAdapter for ChunkAdapter {
        async fn stream(
            &self,
            _req: ChatRequest,
            _cancel: CancellationToken,
        ) -> AppResult<futures_util::stream::BoxStream<'static, AppResult<crate::provider::StreamChunk>>> {
            use futures_util::StreamExt;
            Ok(futures_util::stream::iter(vec![
                Ok(crate::provider::StreamChunk::Delta("研".into())),
                Ok(crate::provider::StreamChunk::ReasoningDelta("思考".into())),
                Ok(crate::provider::StreamChunk::Delta("究".into())),
            ])
            .boxed())
        }

        async fn list_models(&self) -> AppResult<Vec<crate::contract::RemoteModel>> {
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn adapter_generate_port_accumulates_delta_text_only() {
        let port = AdapterGeneratePort::new(Box::new(ChunkAdapter));
        let request = build_request(
            "remote-model".into(),
            None,
            None,
            crate::contract::ReasoningSummaryMode::Off,
            "hi".into(),
        );
        let answer = port.generate(request, CancellationToken::new()).await.unwrap();
        assert_eq!(answer, "研究");
    }

    #[test]
    fn with_conn_reports_poisoned_lock_and_model_destination_fallback() {
        let (state, _conv, model_id, _sp) = setup();
        assert_eq!(model_destination(&state, &model_id), "https://api.openai.com/v1");
        assert_eq!(model_destination(&state, "missing-model"), "unknown-provider");
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = state.db.lock().unwrap();
            panic!("poison test lock");
        }));
        let err = with_conn(&state, |_| Ok(1)).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert!(err.message.contains("锁已中毒"));
    }

    #[tokio::test]
    async fn mark_cancelled_on_already_cancelled_run_emits_without_retransition() {
        let (state, conv_id, _model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "取消幂等", 4, vec!["q".into()]);
        {
            let conn = state.db.lock().unwrap();
            transition_stage(&conn, &run_id, ResearchStage::Cancelled, None, None).unwrap();
        }
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = mark_cancelled(&state, &run_id, &mut emit).await.unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Cancelled);
        assert!(events.iter().any(|e| matches!(
            e,
            ChatEvent::ResearchProgress { stage: ResearchStage::Cancelled, .. }
        )));
    }

    #[tokio::test]
    async fn execute_rejects_runs_outside_runnable_stages() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = {
            let conn = state.db.lock().unwrap();
            create_run(
                &conn,
                &CreateRunInput {
                    conversation_id: conv_id.clone(),
                    request_id: None,
                    goal: "草稿目标".into(),
                    subquestions: vec!["q".into()],
                    expected_output: None,
                    mode: ResearchMode::Research,
                    allowed_provider_id: Some(sp_id),
                    allowed_provider_name: Some("Exa Work".into()),
                    allowed_provider_kind: Some(SearchProviderKind::Exa),
                    allowed_provider_revision: Some(1),
                    budget_limit: Some(2),
                    initial_stage: ResearchStage::Draft,
                },
            )
            .unwrap()
            .id
        };
        let search = scripted_search(Ok(sample_result()));
        let generate = scripted_generate(Ok("no".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let err = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert!(err.message.contains("状态不允许"));
        assert!(search.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn execute_recovers_missing_provider_and_revision_mismatch() {
        for mutate in [
            "UPDATE research_runs SET allowed_provider_id = NULL WHERE id = ?1",
            "UPDATE research_runs SET allowed_provider_revision = 99 WHERE id = ?1",
        ] {
            let (state, conv_id, model_id, sp_id) = setup();
            let run_id = seed_run(&state, &conv_id, &sp_id, "供应商一致性", 4, vec!["q".into()]);
            {
                let conn = state.db.lock().unwrap();
                conn.execute(mutate, [run_id.as_str()]).unwrap();
            }
            let search = scripted_search(Ok(sample_result()));
            let generate = scripted_generate(Ok("no".into()));
            let mut events = Vec::new();
            let mut emit = |event: ChatEvent| events.push(event);
            let detail = execute(
                &state,
                &run_id,
                &model_id,
                None,
                &search,
                &generate,
                &CancellationToken::new(),
                &mut emit,
            )
            .await
            .unwrap();
            assert_eq!(detail.run.stage, ResearchStage::Failed);
            assert!(detail.run.error_message.as_deref().unwrap().contains("重新发起研究"));
            assert!(search.calls.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn execute_returns_cancelled_when_token_cancelled_before_loop() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "预取消", 4, vec!["q".into()]);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let search = scripted_search(Ok(sample_result()));
        let generate = scripted_generate(Ok("no".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &cancel,
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Cancelled);
        assert!(search.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn execute_breaks_when_run_cancelled_between_dispatches() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(
            &state,
            &conv_id,
            &sp_id,
            "中途取消",
            4,
            vec!["q1".into(), "q2".into()],
        );
        let db = state.db.clone();
        let rid = run_id.clone();
        let search = ScriptedSearch {
            result: Ok(sample_result()),
            calls: Arc::new(Mutex::new(Vec::new())),
            on_call: Some(Arc::new(move || {
                let conn = db.lock().unwrap();
                conn.execute(
                    "UPDATE research_runs SET stage = 'cancelled' WHERE id = ?1",
                    [rid.as_str()],
                )
                .unwrap();
            })),
        };
        let generate = scripted_generate(Ok("no".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Cancelled);
        assert_eq!(search.calls.lock().unwrap().len(), 1);
        assert_eq!(detail.batches.len(), 1);
        assert_eq!(detail.batches[0].status, "completed");
        assert!(generate.requests.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn execute_stops_at_generation_gate_when_reconfirm_required_midflight() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(
            &state,
            &conv_id,
            &sp_id,
            "中途重新确认",
            4,
            vec!["q1".into(), "q2".into()],
        );
        let db = state.db.clone();
        let rid = run_id.clone();
        let search = ScriptedSearch {
            result: Ok(sample_result()),
            calls: Arc::new(Mutex::new(Vec::new())),
            on_call: Some(Arc::new(move || {
                let conn = db.lock().unwrap();
                conn.execute(
                    "UPDATE research_runs SET reconfirm_required = 1 WHERE id = ?1",
                    [rid.as_str()],
                )
                .unwrap();
            })),
        };
        let generate = scripted_generate(Ok("no".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Generating);
        assert!(detail.run.reconfirm_required);
        assert_eq!(search.calls.lock().unwrap().len(), 1);
        assert!(generate.requests.lock().unwrap().is_empty());
        {
            let conn = state.db.lock().unwrap();
            assert!(repo::message::list(&conn, &conv_id).unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn execute_marks_failed_when_strict_offline_blocks_search_or_generation() {
        // Blocked at search dispatch preflight.
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "离线检索", 4, vec!["q".into()]);
        {
            let conn = state.db.lock().unwrap();
            repo::settings::set_strict_offline(&conn, true).unwrap();
        }
        let search = scripted_search(Ok(sample_result()));
        let generate = scripted_generate(Ok("no".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Failed);
        assert!(detail.run.error_message.as_deref().unwrap().contains("离线"));
        assert!(search.calls.lock().unwrap().is_empty());

        // Allowed search, then strict offline is switched on before generation.
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "离线生成", 4, vec!["q".into()]);
        let db = state.db.clone();
        let search = ScriptedSearch {
            result: Ok(sample_result()),
            calls: Arc::new(Mutex::new(Vec::new())),
            on_call: Some(Arc::new(move || {
                let conn = db.lock().unwrap();
                repo::settings::set_strict_offline(&conn, true).unwrap();
            })),
        };
        let generate = scripted_generate(Ok("no".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Failed);
        assert!(detail.run.error_message.as_deref().unwrap().contains("离线"));
        assert_eq!(search.calls.lock().unwrap().len(), 1);
        assert!(generate.requests.lock().unwrap().is_empty());
        let conn = state.db.lock().unwrap();
        assert!(repo::message::list(&conn, &conv_id).unwrap().is_empty());
    }

    #[tokio::test]
    async fn execute_marks_failed_for_dispatch_database_error() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "派发错误", 4, vec!["q".into()]);
        {
            let conn = state.db.lock().unwrap();
            conn.execute_batch(
                "CREATE TRIGGER fail_dispatch BEFORE INSERT ON search_batches
                 BEGIN SELECT RAISE(ABORT, 'dispatch boom'); END;",
            )
            .unwrap();
        }
        let search = scripted_search(Ok(sample_result()));
        let generate = scripted_generate(Ok("no".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Failed);
        assert!(search.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn execute_marks_failed_for_invalid_subquestion_query() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "非法子问题", 4, vec!["   ".into()]);
        let search = scripted_search(Ok(sample_result()));
        let generate = scripted_generate(Ok("no".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Failed);
        assert!(detail.run.error_message.as_deref().unwrap().contains("search query"));
        assert!(search.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn execute_cancelled_when_search_returns_cancel_error() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "检索取消错误", 4, vec!["q".into()]);
        let search = scripted_search(Err(AppError::new(ErrorKind::Network, "web search cancelled")));
        let generate = scripted_generate(Ok("no".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Cancelled);
        assert_eq!(detail.batches[0].status, "cancelled");
        assert_eq!(detail.batches[0].error_kind, Some(ErrorKind::Network));
        let conn = state.db.lock().unwrap();
        let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
        assert!(logs.iter().any(|l| l.category == "research" && l.outcome == "cancelled"));
        assert!(repo::message::list(&conn, &conv_id).unwrap().is_empty());
    }

    #[tokio::test]
    async fn execute_fails_batch_when_search_reports_strict_offline() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "检索离线错误", 4, vec!["q".into()]);
        let search = scripted_search(Err(AppError::new(
            ErrorKind::Network,
            "严格离线模式已开启，已阻止外部网络连接",
        )));
        let generate = scripted_generate(Ok("no".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Failed);
        assert_eq!(detail.batches[0].status, "failed");
        assert_eq!(detail.batches[0].error_kind, Some(ErrorKind::Network));
    }

    #[tokio::test]
    async fn execute_records_timeout_batch_and_partial_summary() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "检索超时", 4, vec!["q".into()]);
        let search = scripted_search(Err(AppError::new(ErrorKind::Network, "request timed out")));
        let generate = scripted_generate(Ok("no".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Partial);
        assert_eq!(detail.batches[0].status, "timeout");
        assert_eq!(detail.batches[0].error_kind, Some(ErrorKind::Network));
        assert!(detail.run.error_message.as_deref().unwrap().contains("失败 1 次"));
        assert!(generate.requests.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn execute_reports_partial_when_search_ok_but_empty() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "空结果", 4, vec!["q".into()]);
        let mut empty = sample_result();
        empty.sources.clear();
        let search = scripted_search(Ok(empty));
        let generate = scripted_generate(Ok("no".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Partial);
        assert_eq!(detail.run.error_message.as_deref(), Some("未检索到可用来源。"));
        assert!(generate.requests.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn execute_marks_failed_when_snapshot_persistence_errors() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "快照失败", 4, vec!["q".into()]);
        {
            let conn = state.db.lock().unwrap();
            conn.execute_batch(
                "CREATE TRIGGER fail_snapshot BEFORE INSERT ON source_snapshots
                 BEGIN SELECT RAISE(ABORT, 'snapshot boom'); END;",
            )
            .unwrap();
        }
        let search = scripted_search(Ok(sample_result()));
        let generate = scripted_generate(Ok("no".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Failed);
        assert!(detail.run.error_message.as_deref().unwrap().contains("snapshot boom"));
    }

    #[tokio::test]
    async fn execute_reuses_completed_batch_snapshot_not_yet_bound() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "复用历史来源", 4, vec!["重复问题".into()]);
        {
            let conn = state.db.lock().unwrap();
            transition_stage(&conn, &run_id, ResearchStage::Searching, None, None).unwrap();
            let qhash = compute_query_hash(&sp_id, Some(1), "重复问题", None, None, 5, false);
            let batch = match begin_batch_dispatch(
                &conn,
                &DispatchBatchInput {
                    run_id: run_id.clone(),
                    call_id: None,
                    turn_index: 1,
                    query_hash: qhash,
                    query_text: "重复问题".into(),
                    filters: serde_json::json!({}),
                    provider_id: sp_id.clone(),
                    provider_name: "Exa Work".into(),
                    provider_kind: SearchProviderKind::Exa,
                    provider_revision: 1,
                },
            )
            .unwrap()
            {
                DispatchOutcome::Proceed(batch) => batch,
                other => panic!("expected proceed: {other:?}"),
            };
            let mut alloc = LabelAllocator::new();
            persist_search_result_snapshots(
                &conn,
                Some(&run_id),
                Some(&batch.id),
                "重复问题",
                LabelGroup::AutoBatch,
                &sample_result(),
                &mut alloc,
            )
            .unwrap();
            finish_batch(&conn, &batch.id, BatchStatus::Completed, 5, 1, None).unwrap();
        }
        let search = scripted_search(Ok(sample_result()));
        let generate = scripted_generate(Ok("复用成功。".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Completed);
        assert!(search.calls.lock().unwrap().is_empty());
        assert_eq!(detail.run.budget_used, 1);
        let conn = state.db.lock().unwrap();
        let messages = repo::message::list(&conn, &conv_id).unwrap();
        let assistant = messages.iter().find(|m| m.role == MessageRole::Assistant).unwrap();
        assert_eq!(
            crate::citations::binding::list_message_sources(&conn, &assistant.id)
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn execute_marks_cancelled_when_search_cancels_token_while_returning_ok() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "搜索完成后取消", 4, vec!["q".into()]);
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        let search = ScriptedSearch {
            result: Ok(sample_result()),
            calls: Arc::new(Mutex::new(Vec::new())),
            on_call: Some(Arc::new(move || c2.cancel())),
        };
        let generate = scripted_generate(Ok("no".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &cancel,
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Cancelled);
        assert!(generate.requests.lock().unwrap().is_empty());
        let conn = state.db.lock().unwrap();
        assert!(repo::message::list(&conn, &conv_id).unwrap().is_empty());
    }

    #[tokio::test]
    async fn execute_marks_cancelled_when_emit_cancels_during_stage_progress() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "阶段进度取消", 4, vec!["q".into()]);
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        let search = scripted_search(Ok(sample_result()));
        let generate = scripted_generate(Ok("no".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| {
            if matches!(
                event,
                ChatEvent::ResearchProgress { stage: ResearchStage::Generating, .. }
            ) {
                c2.cancel();
            }
            events.push(event);
        };
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &cancel,
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Cancelled);
        assert!(generate.requests.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn execute_marks_failed_when_prepare_generation_fails() {
        let (state, conv_id, _model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "准备生成失败", 4, vec!["q".into()]);
        let search = scripted_search(Ok(sample_result()));
        let generate = scripted_generate(Ok("no".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            "missing-model-id",
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Failed);
        assert!(generate.requests.lock().unwrap().is_empty());
    }

    struct WaitingGenerate;

    #[async_trait::async_trait]
    impl ResearchGeneratePort for WaitingGenerate {
        async fn generate(
            &self,
            _request: ChatRequest,
            cancel: CancellationToken,
        ) -> AppResult<String> {
            cancel.cancelled().await;
            Err(AppError::new(ErrorKind::Network, "研究生成已取消"))
        }
    }

    #[tokio::test]
    async fn execute_cancelled_during_generation() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "生成中取消", 4, vec!["q".into()]);
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            trigger.cancel();
        });
        let search = scripted_search(Ok(sample_result()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &WaitingGenerate,
            &cancel,
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Cancelled);
        let conn = state.db.lock().unwrap();
        let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
        assert!(logs.iter().any(|l| l.category == "model" && l.outcome == "cancelled"));
        assert!(repo::message::list(&conn, &conv_id).unwrap().is_empty());
    }

    #[tokio::test]
    async fn execute_cancelled_when_generation_returns_cancel_error() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "生成取消错误", 4, vec!["q".into()]);
        let search = scripted_search(Ok(sample_result()));
        let generate = scripted_generate(Err(AppError::new(
            ErrorKind::Network,
            "generation cancelled by upstream",
        )));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Cancelled);
        let conn = state.db.lock().unwrap();
        let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
        assert!(logs.iter().any(|l| l.category == "model" && l.outcome == "cancelled"));
        assert!(repo::message::list(&conn, &conv_id).unwrap().is_empty());
    }

    #[tokio::test]
    async fn execute_failed_generation_strict_offline_skips_error_audit() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "生成严格离线", 4, vec!["q".into()]);
        let search = scripted_search(Ok(sample_result()));
        let generate = scripted_generate(Err(AppError::new(
            ErrorKind::Network,
            "严格离线模式已开启，已阻止外部网络连接",
        )));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Failed);
        assert!(detail.run.error_message.as_deref().unwrap().contains("离线"));
        let conn = state.db.lock().unwrap();
        let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
        assert!(!logs.iter().any(|l| l.category == "model" && l.outcome == "error"));
        assert!(repo::message::list(&conn, &conv_id).unwrap().is_empty());
    }

    #[tokio::test]
    async fn execute_cancelled_after_generation_before_persist() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "生成后取消", 4, vec!["q".into()]);
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        let search = scripted_search(Ok(sample_result()));
        let generate = ScriptedGenerate {
            result: Ok("迟到答案".into()),
            requests: Arc::new(Mutex::new(Vec::new())),
            on_call: Some(Arc::new(move || c2.cancel())),
        };
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &cancel,
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Cancelled);
        let conn = state.db.lock().unwrap();
        assert!(repo::message::list(&conn, &conv_id).unwrap().is_empty());
        let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
        assert!(logs.iter().any(|l| l.category == "model" && l.outcome == "allowed" && l.bytes > 0));
    }

    #[tokio::test]
    async fn execute_marks_failed_when_message_persistence_errors() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "消息持久化失败", 4, vec!["q".into()]);
        {
            let conn = state.db.lock().unwrap();
            conn.execute_batch(
                "CREATE TRIGGER fail_message BEFORE INSERT ON messages
                 BEGIN SELECT RAISE(ABORT, 'persist boom'); END;",
            )
            .unwrap();
        }
        let search = scripted_search(Ok(sample_result()));
        let generate = scripted_generate(Ok("答案".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Failed);
        assert!(detail.run.error_message.as_deref().unwrap().contains("persist boom"));
        let conn = state.db.lock().unwrap();
        assert!(repo::message::list(&conn, &conv_id).unwrap().is_empty());
    }

    #[tokio::test]
    async fn execute_persists_project_instruction_revision_and_project_style() {
        let (state, _old_conv, model_id, sp_id) = setup();
        let (conv_id, latest_rev) = {
            let conn = state.db.lock().unwrap();
            let project = crate::projects::repo::create(&conn, "研究项目", Some("desc"), Some("旧指令")).unwrap();
            let latest = crate::projects::repo::update_instructions(&conn, &project.id, "新指令").unwrap();
            crate::projects::repo::update_style_override(
                &conn,
                &project.id,
                Some(&crate::contract::ProjectStyleOverride::Custom {
                    config: crate::contract::StyleConfig {
                        language_style: crate::contract::LanguageStyle::Direct,
                        ..Default::default()
                    },
                }),
            )
            .unwrap();
            let conv = repo::conversation::create_or_reuse_empty(&conn, "已有标题", Some(&project.id)).unwrap();
            (conv.id, latest)
        };
        let run_id = seed_run(&state, &conv_id, &sp_id, "项目指令传播", 4, vec!["q".into()]);
        let search = scripted_search(Ok(sample_result()));
        let generate = scripted_generate(Ok("项目答案".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        let requests = generate.requests.lock().unwrap();
        let system = requests[0].system.as_deref().unwrap();
        assert!(system.contains("项目互动风格偏好"));
        assert!(system.contains("新指令"));
        let conn = state.db.lock().unwrap();
        let conv = repo::conversation::get(&conn, &conv_id).unwrap();
        assert_eq!(conv.title, "已有标题");
        let messages = repo::message::list(&conn, &conv_id).unwrap();
        let assistant = messages.iter().find(|m| m.role == MessageRole::Assistant).unwrap();
        assert_eq!(assistant.project_instruction_revision_id.as_deref(), Some(latest_rev.id.as_str()));
        assert_eq!(assistant.project_instruction_revision, Some(latest_rev.revision));
    }

    #[tokio::test]
    async fn execute_with_empty_goal_keeps_default_title() {
        let (state, conv_id, model_id, sp_id) = setup();
        let run_id = seed_run(&state, &conv_id, &sp_id, "初始目标", 4, vec!["q".into()]);
        {
            let conn = state.db.lock().unwrap();
            conn.execute("UPDATE research_runs SET goal = '   ' WHERE id = ?1", [run_id.as_str()])
                .unwrap();
        }
        let search = scripted_search(Ok(sample_result()));
        let generate = scripted_generate(Ok("空目标答案".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Completed);
        let conn = state.db.lock().unwrap();
        let conv = repo::conversation::get(&conn, &conv_id).unwrap();
        assert_eq!(conv.title, crate::runtime::DEFAULT_TITLE_ZH);
    }

    #[tokio::test]
    async fn execute_unsupported_system_instruction_model_rejects_instructions_and_allows_none() {
        let (state, conv_id, model_id, sp_id) = setup();
        let embed_model_id = {
            let conn = state.db.lock().unwrap();
            let provider_id = repo::model::get(&conn, &model_id).unwrap().provider_id;
            repo::model::add(&conn, &provider_id, "text-embedding-3-small", "Embedding").unwrap().id
        };
        {
            let conn = state.db.lock().unwrap();
            repo::conversation::configure(
                &conn,
                &conv_id,
                crate::contract::SystemPromptMode::Append,
                Some("会话附加指令"),
            )
            .unwrap();
        }
        let run_id = seed_run(&state, &conv_id, &sp_id, "不支持系统指令", 4, vec!["q".into()]);
        let search = scripted_search(Ok(sample_result()));
        let generate = scripted_generate(Ok("no".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &embed_model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Failed);
        assert!(detail.run.error_message.as_deref().unwrap().contains("不支持系统指令"));
        assert!(generate.requests.lock().unwrap().is_empty());

        let (state, conv_id, model_id, sp_id) = setup();
        let embed_model_id = {
            let conn = state.db.lock().unwrap();
            let provider_id = repo::model::get(&conn, &model_id).unwrap().provider_id;
            repo::model::add(&conn, &provider_id, "text-embedding-3-small", "Embedding").unwrap().id
        };
        let run_id = seed_run(&state, &conv_id, &sp_id, "无系统指令", 4, vec!["q".into()]);
        let search = scripted_search(Ok(sample_result()));
        let generate = scripted_generate(Ok("纯文本答案".into()));
        let mut events = Vec::new();
        let mut emit = |event: ChatEvent| events.push(event);
        let detail = execute(
            &state,
            &run_id,
            &embed_model_id,
            None,
            &search,
            &generate,
            &CancellationToken::new(),
            &mut emit,
        )
        .await
        .unwrap();
        assert_eq!(detail.run.stage, ResearchStage::Completed);
        assert!(generate.requests.lock().unwrap()[0].system.is_none());
    }

    #[test]
    fn verify_status_maps_asset_missing_link_lead_and_verified() {
        assert_eq!(
            verify_status(&snapshot_fixture(true, SnippetBasis::SearchSnippet, vec!["assetMissing".into()])),
            SourceVerificationStatus::AssetMissing
        );
        assert_eq!(
            verify_status(&snapshot_fixture(false, SnippetBasis::SearchSnippet, Vec::new())),
            SourceVerificationStatus::LinkLeadOnly
        );
        assert_eq!(
            verify_status(&snapshot_fixture(true, SnippetBasis::LinkLeadOnly, Vec::new())),
            SourceVerificationStatus::LinkLeadOnly
        );
        assert_eq!(
            verify_status(&snapshot_fixture(true, SnippetBasis::SearchSnippet, Vec::new())),
            SourceVerificationStatus::Verified
        );
    }
}
