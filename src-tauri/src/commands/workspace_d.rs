//! Commands for D01-D05: task-based model routing with consented fallbacks, parallel compare
//! runs with atomic budget reservation, fine-grained task progress control, evidence quote
//! verification (contradiction & staleness), and source refresh diff/rebind with offline fallback.

use super::conversation::lock_db;
use crate::contract::{
    AppError, AppResult, ConversationTask, ErrorKind, EvidenceClaimCheck, EvidenceRange,
    ParallelCompareBranch, ParallelCompareRun, RoutingFallbackDecision, SourceRefreshDiffLine,
    SourceRefreshPreview, TaskRoutingRule,
};
use crate::repo;
use crate::AppState;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::time::Duration;
use tauri::{Manager, State};
use tokio_util::sync::CancellationToken;

/// Removes an in-flight cancellation token from `AppState.inflight` on every exit path
/// (including cancellation, `?` early return, or a dropped future).
struct InflightGuard<'a> {
    state: &'a AppState,
    key: String,
}

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut map) = self.state.inflight.lock() {
            map.remove(&self.key);
        }
    }
}

// ---------------------------------------------------------------- D01: Task Routing & Fallback

pub fn load_routing_rules(conn: &Connection) -> AppResult<Vec<TaskRoutingRule>> {
    let mut stmt = conn.prepare(
        "SELECT task_kind, primary_id, allowed_fallbacks_json, consent, updated_at
         FROM task_routing_rules ORDER BY task_kind ASC",
    )?;
    let rows = stmt
        .query_map([], |r| {
            let fallbacks_raw: String = r.get(2)?;
            let consent_i: i64 = r.get(3)?;
            Ok(TaskRoutingRule {
                task_kind: r.get(0)?,
                primary_id: r.get(1)?,
                allowed_fallbacks: serde_json::from_str(&fallbacks_raw).unwrap_or_default(),
                consent: consent_i != 0,
                updated_at: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

#[tauri::command]
pub fn routing_rules_get(state: State<'_, AppState>) -> AppResult<Vec<TaskRoutingRule>> {
    let conn = lock_db(&state)?;
    load_routing_rules(&conn)
}

#[tauri::command]
pub fn routing_rules_save(
    state: State<'_, AppState>,
    rules: Vec<TaskRoutingRule>,
) -> AppResult<Vec<TaskRoutingRule>> {
    let conn = lock_db(&state)?;
    let now = repo::now_ms();
    let tx = conn.unchecked_transaction()?;
    for rule in &rules {
        let kind = rule.task_kind.trim();
        if kind.is_empty() {
            return Err(AppError::invalid("taskKind 不能为空"));
        }
        tx.execute(
            "INSERT INTO task_routing_rules (task_kind, primary_id, allowed_fallbacks_json, consent, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(task_kind) DO UPDATE SET
               primary_id = excluded.primary_id,
               allowed_fallbacks_json = excluded.allowed_fallbacks_json,
               consent = excluded.consent,
               updated_at = excluded.updated_at",
            params![
                kind,
                rule.primary_id,
                serde_json::to_string(&rule.allowed_fallbacks)?,
                if rule.consent { 1i64 } else { 0i64 },
                now,
            ],
        )?;
    }
    tx.commit()?;
    load_routing_rules(&conn)
}

/// Resolves an error on a routed task WITHOUT ever mutating global `manualModelId`.
/// - Auth errors stop immediately and prompt re-authentication (`requires_reauth = true`).
/// - RateLimit (429) switches ONLY to the first consented, currently enabled compatible fallback.
pub fn resolve_fallback_inner(
    conn: &Connection,
    task_kind: &str,
    error_kind: ErrorKind,
    available_model_ids: &[String],
) -> AppResult<RoutingFallbackDecision> {
    if error_kind == ErrorKind::Auth {
        return Ok(RoutingFallbackDecision {
            selected_model_id: None,
            switched: false,
            reason: "主模型认证失败，请重新配置凭据（不自动切换备用模型）".into(),
            requires_reauth: true,
        });
    }
    let rule = load_routing_rules(conn)?
        .into_iter()
        .find(|r| r.task_kind == task_kind);
    let Some(rule) = rule else {
        return Ok(RoutingFallbackDecision {
            selected_model_id: None,
            switched: false,
            reason: "未配置任务路由规则，停止执行".into(),
            requires_reauth: false,
        });
    };
    if !rule.consent {
        return Ok(RoutingFallbackDecision {
            selected_model_id: None,
            switched: false,
            reason: "未授权自动切换备用模型，已停下等待用户确认".into(),
            requires_reauth: false,
        });
    }
    if error_kind != ErrorKind::RateLimit {
        return Ok(RoutingFallbackDecision {
            selected_model_id: None,
            switched: false,
            reason: "仅在主模型限流 (429) 时切换获准备用模型".into(),
            requires_reauth: false,
        });
    }
    let chosen = rule
        .allowed_fallbacks
        .iter()
        .find(|id| available_model_ids.iter().any(|avail| avail == *id))
        .cloned();
    if let Some(model_id) = chosen {
        Ok(RoutingFallbackDecision {
            selected_model_id: Some(model_id),
            switched: true,
            reason: "主模型触发限流，已按授权切换至适配备用模型（不修改全局手选模型）".into(),
            requires_reauth: false,
        })
    } else {
        Ok(RoutingFallbackDecision {
            selected_model_id: None,
            switched: false,
            reason: "没有当前可用且适配的获准备用模型".into(),
            requires_reauth: false,
        })
    }
}

#[tauri::command]
pub fn routing_resolve_fallback(
    state: State<'_, AppState>,
    task_kind: String,
    error_kind: ErrorKind,
    available_model_ids: Vec<String>,
) -> AppResult<RoutingFallbackDecision> {
    let conn = lock_db(&state)?;
    resolve_fallback_inner(&conn, &task_kind, error_kind, &available_model_ids)
}

// ---------------------------------------------------------------- D02: Parallel Compare & Budget

pub(crate) fn read_compare_run(conn: &Connection, id: &str) -> AppResult<ParallelCompareRun> {
    conn.query_row(
        "SELECT id, conversation_id, run_ids_json, budget_tokens, reserved_tokens, used_tokens,
                synthesis_id, status, branches_json, created_at, updated_at
         FROM parallel_compare_runs WHERE id = ?1",
        [id],
        |r| {
            let run_ids_raw: String = r.get(2)?;
            let branches_raw: String = r.get(8)?;
            Ok(ParallelCompareRun {
                id: r.get(0)?,
                conversation_id: r.get(1)?,
                run_ids: serde_json::from_str(&run_ids_raw).unwrap_or_default(),
                budget: r.get::<_, i64>(3)?.max(0) as u64,
                reserved: r.get::<_, i64>(4)?.max(0) as u64,
                usage: r.get::<_, i64>(5)?.max(0) as u64,
                synthesis_id: r.get(6)?,
                status: r.get(7)?,
                branches: serde_json::from_str(&branches_raw).unwrap_or_default(),
                created_at: r.get(9)?,
                updated_at: r.get(10)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| AppError::not_found(format!("compare run {id} not found")))
}

/// Executes parallel compare branches over real OpenAI-compatible HTTP chat endpoints,
/// isolating per-branch HTTP/network failures so surviving branches remain readable for synthesis.
pub async fn execute_compare_branches_http(
    prompt: &str,
    targets: Vec<(String, String, String, Option<String>)>, // (run_id, model_id, endpoint_url, api_key)
) -> Vec<ParallelCompareBranch> {
    let client = match reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return targets
                .into_iter()
                .map(|(run_id, model_id, _, _)| ParallelCompareBranch {
                    run_id,
                    model_id,
                    status: "failed".into(),
                    content: None,
                    usage_tokens: 0,
                    error: Some(format!("创建 HTTP 客户端失败：{e}")),
                })
                .collect();
        }
    };

    let futs = targets.into_iter().map(|(run_id, model_id, url, api_key)| {
        let client = client.clone();
        let prompt = prompt.to_owned();
        async move {
            let mut req = client.post(&url).json(&json!({
                "model": model_id,
                "messages": [{ "role": "user", "content": prompt }],
                "stream": false,
            }));
            if let Some(key) = api_key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
                req = req.bearer_auth(key);
            }
            match req.send().await {
                Ok(resp) if resp.status().is_success() => {
                    let body: serde_json::Value = resp.json().await.unwrap_or_else(|_| json!({}));
                    let text = body
                        .pointer("/choices/0/message/content")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_owned();
                    let tokens = body
                        .pointer("/usage/total_tokens")
                        .and_then(|v| v.as_u64())
                        .unwrap_or((text.len() as u64 / 4).max(1));
                    ParallelCompareBranch {
                        run_id,
                        model_id,
                        status: "done".into(),
                        content: Some(text),
                        usage_tokens: tokens,
                        error: None,
                    }
                }
                Ok(resp) => {
                    let code = resp.status().as_u16();
                    let msg = if code == 401 || code == 403 {
                        format!("认证失败 (HTTP {code})")
                    } else if code == 429 {
                        format!("限流 (HTTP {code})")
                    } else {
                        format!("模型接口返回错误 HTTP {code}")
                    };
                    ParallelCompareBranch {
                        run_id,
                        model_id,
                        status: "failed".into(),
                        content: None,
                        usage_tokens: 0,
                        error: Some(msg),
                    }
                }
                Err(e) => ParallelCompareBranch {
                    run_id,
                    model_id,
                    status: "failed".into(),
                    content: None,
                    usage_tokens: 0,
                    error: Some(format!("网络传输失败：{e}")),
                },
            }
        }
    });

    futures_util::future::join_all(futs).await
}

/// Executes parallel compare branches through the canonical `ProviderAdapter` layer
/// (all 4 protocols: OpenAI Chat, OpenAI Responses, Anthropic Messages, Gemini) using
/// remote model IDs and a no-redirect HTTP client.
pub(crate) async fn execute_compare_branches_via_adapters(
    prompt: &str,
    targets: Vec<(String, String, crate::runtime::ChatTarget)>,
    cancel: tokio_util::sync::CancellationToken,
) -> Vec<ParallelCompareBranch> {
    let no_redirect_http = match reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(25))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return targets
                .into_iter()
                .map(|(run_id, model_id, _)| ParallelCompareBranch {
                    run_id,
                    model_id,
                    status: "failed".into(),
                    content: None,
                    usage_tokens: 0,
                    error: Some(format!("初始化 HTTP 客户端失败：{e}")),
                })
                .collect();
        }
    };

    let futs = targets.into_iter().map(|(run_id, model_id, target)| {
        let http = no_redirect_http.clone();
        let prompt = prompt.to_owned();
        let cancel = cancel.clone();
        async move {
            let adapter = match crate::provider::adapter_for(target.config, http) {
                Ok(a) => a,
                Err(e) => {
                    return ParallelCompareBranch {
                        run_id,
                        model_id,
                        status: "failed".into(),
                        content: None,
                        usage_tokens: 0,
                        error: Some(e.message),
                    };
                }
            };
            let req = crate::provider::ChatRequest {
                model: target.model.remote_id,
                system: None,
                messages: vec![crate::provider::ChatMessage {
                    role: crate::contract::MessageRole::User,
                    content: prompt,
                    tool_call_id: None,
                    tool_call_name: None,
                    tool_calls: Vec::new(),
                    images: Vec::new(),
                }],
                tools: Vec::new(),
                max_tokens: None,
                temperature: None,
                thinking: None,
                reasoning_summary: crate::contract::ReasoningSummaryMode::default(),
            };
            if cancel.is_cancelled() {
                return ParallelCompareBranch {
                    run_id,
                    model_id,
                    status: "failed".into(),
                    content: None,
                    usage_tokens: 0,
                    error: Some("并行比较已取消".into()),
                };
            }
            let mut stream = match adapter.stream(req, cancel.clone()).await {
                Ok(s) => s,
                Err(e) => {
                    return ParallelCompareBranch {
                        run_id,
                        model_id,
                        status: "failed".into(),
                        content: None,
                        usage_tokens: 0,
                        error: Some(e.message),
                    };
                }
            };
            {
                use futures_util::StreamExt;
                let mut text = String::new();
                let mut tokens = 0u64;
                loop {
                    if cancel.is_cancelled() {
                        return ParallelCompareBranch {
                            run_id,
                            model_id,
                            status: "failed".into(),
                            content: None,
                            usage_tokens: tokens,
                            error: Some("并行比较已取消".into()),
                        };
                    }
                    let next_item = tokio::select! {
                        _ = cancel.cancelled() => {
                            return ParallelCompareBranch {
                                run_id,
                                model_id,
                                status: "failed".into(),
                                content: None,
                                usage_tokens: tokens,
                                error: Some("并行比较已取消".into()),
                            };
                        }
                        next = stream.next() => next,
                    };
                    let Some(item) = next_item else { break };
                    match item {
                        Ok(crate::provider::StreamChunk::Delta(d)) => text.push_str(&d),
                        Ok(crate::provider::StreamChunk::Usage(u)) => {
                            tokens = u.input_tokens.saturating_add(u.output_tokens);
                        }
                        Ok(_) => {}
                        Err(e) => {
                            return ParallelCompareBranch {
                                run_id,
                                model_id,
                                status: "failed".into(),
                                content: None,
                                usage_tokens: tokens,
                                error: Some(e.message),
                            };
                        }
                    }
                }
                if cancel.is_cancelled() {
                    return ParallelCompareBranch {
                        run_id,
                        model_id,
                        status: "failed".into(),
                        content: None,
                        usage_tokens: tokens,
                        error: Some("并行比较已取消".into()),
                    };
                }
                if tokens == 0 && !text.is_empty() {
                    tokens = (text.len() as u64 / 4).max(1);
                }
                ParallelCompareBranch {
                    run_id,
                    model_id,
                    status: "done".into(),
                    content: Some(text),
                    usage_tokens: tokens,
                    error: None,
                }
            }
        }
    });
    futures_util::future::join_all(futs).await
}

/// Runs the adapter branches in background and persists their merged results (D02).
async fn finish_compare_branches(
    state: &AppState,
    compare_id: &str,
    conversation_id: &str,
    prompt: &str,
    targets: Vec<(String, String, crate::runtime::ChatTarget)>,
    initial_branches: Vec<ParallelCompareBranch>,
    cancel: CancellationToken,
) {
    let inflight_key = format!("compare:{compare_id}");
    let _guard = InflightGuard {
        state,
        key: inflight_key.clone(),
    };
    let destinations: std::collections::HashMap<String, String> = targets
        .iter()
        .map(|(rid, _, target)| (rid.clone(), target.config.base_url.clone()))
        .collect();
    let ran = execute_compare_branches_via_adapters(prompt, targets, cancel.clone()).await;
    let mut by_run: std::collections::HashMap<String, ParallelCompareBranch> =
        ran.into_iter().map(|b| (b.run_id.clone(), b)).collect();
    // Record outbound audit for every branch that actually went to the network with the
    // real provider host and a byte estimate derived from the observed content.
    for branch in by_run.values() {
        let destination = destinations
            .get(&branch.run_id)
            .cloned()
            .unwrap_or_else(|| branch.model_id.clone());
        let outcome = if cancel.is_cancelled() {
            "cancelled"
        } else if branch.status == "done" {
            "allowed"
        } else {
            "error"
        };
        let bytes = if branch.status == "done" {
            prompt.len() as u64
                + branch.content.as_deref().map_or(0, str::len) as u64
        } else {
            0
        };
        crate::runtime::record_outbound_audit_db(
            state.db.as_ref(),
            &destination,
            "model",
            bytes,
            outcome,
            Some(conversation_id),
            Some(&format!("{inflight_key}:{}", branch.run_id)),
        );
    }
    let merged: Vec<ParallelCompareBranch> = initial_branches
        .into_iter()
        .map(|orig| by_run.remove(&orig.run_id).unwrap_or(orig))
        .collect();
    let used: u64 = merged.iter().map(|b| b.usage_tokens).sum();
    if let Ok(conn) = state.db.lock() {
        let now = repo::now_ms();
        let cancelled = cancel.is_cancelled();
        let _ = conn.execute(
            "UPDATE parallel_compare_runs
             SET branches_json = ?1, used_tokens = ?2, updated_at = ?3,
                 status = CASE WHEN ?4 = 1 THEN 'cancelled' ELSE status END,
                 reserved_tokens = CASE WHEN ?4 = 1 THEN 0 ELSE reserved_tokens END
             WHERE id = ?5",
            params![
                serde_json::to_string(&merged).unwrap_or_else(|_| "[]".into()),
                used as i64,
                now,
                if cancelled { 1i64 } else { 0i64 },
                compare_id,
            ],
        );
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn compare_run_start(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    model_ids: Vec<String>,
    budget_tokens: u64,
    per_run_estimate: Option<u64>,
    synthesis_reserve: Option<u64>,
) -> AppResult<ParallelCompareRun> {
    if model_ids.len() < 2 {
        return Err(AppError::invalid("并行比较至少需要选择 2 个模型"));
    }
    let conversation_for_task = conversation_id.clone();

    let (id, prompt_text, adapter_targets, initial_branches) = {
        let conn = lock_db(&state)?;
        let per_run = per_run_estimate.unwrap_or(2_000);
        let synth = synthesis_reserve.unwrap_or(1_500);
        let required = per_run
            .saturating_mul(model_ids.len() as u64)
            .saturating_add(synth);
        if required > budget_tokens {
            return Err(AppError::invalid(format!(
                "并行比较与综合预留用量 ({required} tokens) 超出预算上限 ({budget_tokens} tokens)，已阻止发起"
            )));
        }

        let prompt_text: String = conn
            .query_row(
                "SELECT content FROM messages WHERE conversation_id = ?1 AND role = 'user' ORDER BY created_at DESC LIMIT 1",
                [&conversation_id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_else(|| "请比较不同方案并给出建议".into());

        let now = repo::now_ms();
        let id = repo::new_id();
        let mut run_ids = Vec::with_capacity(model_ids.len());
        let mut branches = Vec::with_capacity(model_ids.len());
        let mut targets = Vec::new();

        for model_id in &model_ids {
            let rid = repo::new_id();
            run_ids.push(rid.clone());
            // Resolves provider enabled, real provider.base_url strict offline guard, credentials, and remote_id
            match crate::runtime::resolve_target(&conn, &*state.creds, model_id) {
                Ok(target) => {
                    branches.push(ParallelCompareBranch {
                        run_id: rid.clone(),
                        model_id: model_id.clone(),
                        status: "running".into(),
                        content: None,
                        usage_tokens: 0,
                        error: None,
                    });
                    targets.push((rid, model_id.clone(), target));
                }
                Err(e) => {
                    if e.kind == ErrorKind::Network && e.message.contains("严格离线") {
                        return Err(e);
                    }
                    branches.push(ParallelCompareBranch {
                        run_id: rid,
                        model_id: model_id.clone(),
                        status: "failed".into(),
                        content: None,
                        usage_tokens: 0,
                        error: Some(e.message),
                    });
                }
            }
        }

        conn.execute(
            "INSERT INTO parallel_compare_runs
             (id, conversation_id, run_ids_json, budget_tokens, reserved_tokens, used_tokens, synthesis_id, status, branches_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, NULL, 'running', ?6, ?7, ?7)",
            params![
                id,
                conversation_id,
                serde_json::to_string(&run_ids)?,
                budget_tokens as i64,
                required as i64,
                serde_json::to_string(&branches)?,
                now,
            ],
        )?;
        (id, prompt_text, targets, branches)
    };

    // Return the running run immediately; branches stream in background and can be cancelled.
    if !adapter_targets.is_empty() {
        let cancel = tokio_util::sync::CancellationToken::new();
        if let Ok(mut map) = state.inflight.lock() {
            map.insert(format!("compare:{id}"), cancel.clone());
        }
        let app_for_task = app.clone();
        let id_for_task = id.clone();
        let conversation_for_task = conversation_for_task.clone();
        let prompt_for_task = prompt_text.clone();
        let branches_for_task = initial_branches.clone();
        tauri::async_runtime::spawn(async move {
            let state = app_for_task.state::<AppState>();
            finish_compare_branches(
                state.inner(),
                &id_for_task,
                &conversation_for_task,
                &prompt_for_task,
                adapter_targets,
                branches_for_task,
                cancel,
            )
            .await;
        });
    }

    let conn = lock_db(&state)?;
    read_compare_run(&conn, &id)
}

/// D02: Query a parallel compare run (including background branches once they settle).
#[tauri::command]
pub fn compare_run_get(
    state: State<'_, AppState>,
    compare_id: String,
) -> AppResult<ParallelCompareRun> {
    let conn = lock_db(&state)?;
    read_compare_run(&conn, &compare_id)
}

/// D02: List compare runs for a conversation so background results remain recoverable.
#[tauri::command]
pub fn compare_run_list(
    state: State<'_, AppState>,
    conversation_id: String,
) -> AppResult<Vec<ParallelCompareRun>> {
    let conn = lock_db(&state)?;
    repo::conversation::get(&conn, &conversation_id)?;
    let mut stmt = conn.prepare(
        "SELECT id FROM parallel_compare_runs
         WHERE conversation_id = ?1
         ORDER BY created_at DESC, id DESC",
    )?;
    let ids: Vec<String> = stmt
        .query_map([&conversation_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    ids.iter()
        .map(|id| read_compare_run(&conn, id))
        .collect()
}

pub(crate) async fn synthesize_compare_run_inner(
    state: &AppState,
    compare_id: &str,
    _branch_results: Vec<ParallelCompareBranch>,
    synthesis_tokens: Option<u64>,
) -> AppResult<ParallelCompareRun> {
    // Respect terminal states and make repeated synthesis calls idempotent no-ops.
    {
        let conn = lock_db(state)?;
        let run = read_compare_run(&conn, compare_id)?;
        if run.status == "cancelled" {
            return Err(AppError::invalid("并行比较已取消，无法继续综合"));
        }
        if run.status == "completed" && run.synthesis_id.is_some() {
            return Ok(run);
        }
    }

    let inflight_key = format!("compare-synth:{compare_id}");
    let cancel = CancellationToken::new();
    {
        let mut map = state
            .inflight
            .lock()
            .map_err(|_| AppError::internal("inflight 状态锁已中毒"))?;
        if map.contains_key(&inflight_key) {
            return Err(AppError::invalid("并行比较综合正在进行中，请勿重复提交"));
        }
        map.insert(inflight_key.clone(), cancel.clone());
    }
    let _guard = InflightGuard {
        state,
        key: inflight_key.clone(),
    };
    synthesize_compare_run_guarded(state, compare_id, synthesis_tokens, &inflight_key, &cancel)
        .await
}

async fn synthesize_compare_run_guarded(
    state: &AppState,
    compare_id: &str,
    synthesis_tokens: Option<u64>,
    inflight_key: &str,
    cancel: &CancellationToken,
) -> AppResult<ParallelCompareRun> {
    let (run, surviving_inputs) = {
        let conn = lock_db(state)?;
        let run = read_compare_run(&conn, compare_id)?;
        if run.status == "cancelled" {
            return Err(AppError::invalid("并行比较已取消，无法继续综合"));
        }
        if run.status == "completed" && run.synthesis_id.is_some() {
            return Ok(run);
        }
        // Authoritative branch inputs come ONLY from the persisted run (never trusted from caller).
        let surviving: Vec<(String, String)> = run
            .branches
            .iter()
            .filter(|b| b.status == "done" && b.content.as_deref().is_some_and(|c| !c.trim().is_empty()))
            .map(|b| (b.model_id.clone(), b.content.clone().unwrap_or_default()))
            .collect();
        if surviving.is_empty() {
            return Err(AppError::invalid("没有可用的成功候选结果，无法执行综合"));
        }
        (run, surviving)
    };

    let first_model_id = surviving_inputs[0].0.clone();
    let branch_usage: u64 = run.branches.iter().map(|b| b.usage_tokens).sum();
    let mut synth_usage = synthesis_tokens.unwrap_or(500);
    if branch_usage.saturating_add(synth_usage) > run.budget {
        return Err(AppError::invalid("包含综合阶段的总用量已超出预算上限"));
    }

    let attribution_header = surviving_inputs
        .iter()
        .enumerate()
        .map(|(i, (mid, body))| format!("### 候选 {}（来源模型：{}）\n{}", i + 1, mid, body))
        .collect::<Vec<_>>()
        .join("\n\n");
    const SYNTH_SYSTEM_PROMPT: &str =
        "请综合以下多个候选模型输出，并在结论中显式标明每条观点的来源模型。";

    // Real synthesis via ProviderAdapter. Offline/auth/transport errors propagate (never fake synthesis).
    let target = {
        let conn = lock_db(state)?;
        let target = crate::runtime::resolve_target(&conn, &*state.creds, &first_model_id)?;
        crate::runtime::ensure_outbound_allowed(
            &conn,
            &target.config.base_url,
            "model",
            Some(&run.conversation_id),
            Some(inflight_key),
        )?;
        target
    };
    let destination = target.config.base_url.clone();
    let adapter = crate::provider::adapter_for(target.config, state.http.clone())?;
    let request_bytes = attribution_header.len() as u64
        + SYNTH_SYSTEM_PROMPT.len() as u64
        + target.model.remote_id.len() as u64;
    let req = crate::provider::ChatRequest {
        model: target.model.remote_id.clone(),
        system: Some(SYNTH_SYSTEM_PROMPT.into()),
        messages: vec![crate::provider::ChatMessage {
            role: crate::contract::MessageRole::User,
            content: attribution_header,
            tool_call_id: None,
            tool_call_name: None,
            tool_calls: Vec::new(),
            images: Vec::new(),
        }],
        tools: Vec::new(),
        max_tokens: None,
        temperature: None,
        thinking: None,
        reasoning_summary: crate::contract::ReasoningSummaryMode::default(),
    };
    if cancel.is_cancelled() {
        crate::runtime::record_outbound_audit_db(
            state.db.as_ref(),
            &destination,
            "model",
            0,
            "cancelled",
            Some(&run.conversation_id),
            Some(inflight_key),
        );
        return Err(AppError::invalid("并行比较已取消，无法继续综合"));
    }
    let mut stream = match tokio::select! {
        _ = cancel.cancelled() => {
            crate::runtime::record_outbound_audit_db(
                state.db.as_ref(),
                &destination,
                "model",
                0,
                "cancelled",
                Some(&run.conversation_id),
                Some(inflight_key),
            );
            return Err(AppError::invalid("并行比较已取消，无法继续综合"));
        }
        res = adapter.stream(req, cancel.clone()) => res,
    } {
        Ok(stream) => stream,
        Err(e) => {
            crate::runtime::record_outbound_audit_db(
                state.db.as_ref(),
                &destination,
                "model",
                0,
                "error",
                Some(&run.conversation_id),
                Some(inflight_key),
            );
            return Err(e);
        }
    };
    use futures_util::StreamExt;
    let mut synthesized_text = String::new();
    loop {
        let next = tokio::select! {
            _ = cancel.cancelled() => {
                crate::runtime::record_outbound_audit_db(
                    state.db.as_ref(),
                    &destination,
                    "model",
                    0,
                    "cancelled",
                    Some(&run.conversation_id),
                    Some(inflight_key),
                );
                return Err(AppError::invalid("并行比较已取消，无法继续综合"));
            }
            next = stream.next() => next,
        };
        let Some(item) = next else { break };
        match item {
            Ok(crate::provider::StreamChunk::Delta(d)) => synthesized_text.push_str(&d),
            Ok(crate::provider::StreamChunk::Usage(u)) => {
                let t = u.input_tokens.saturating_add(u.output_tokens);
                if t > 0 {
                    synth_usage = t;
                }
            }
            Ok(_) => {}
            Err(e) => {
                crate::runtime::record_outbound_audit_db(
                    state.db.as_ref(),
                    &destination,
                    "model",
                    0,
                    "error",
                    Some(&run.conversation_id),
                    Some(inflight_key),
                );
                return Err(e);
            }
        }
    }
    if cancel.is_cancelled() {
        crate::runtime::record_outbound_audit_db(
            state.db.as_ref(),
            &destination,
            "model",
            0,
            "cancelled",
            Some(&run.conversation_id),
            Some(inflight_key),
        );
        return Err(AppError::invalid("并行比较已取消，无法继续综合"));
    }
    if synthesized_text.trim().is_empty() {
        crate::runtime::record_outbound_audit_db(
            state.db.as_ref(),
            &destination,
            "model",
            request_bytes,
            "error",
            Some(&run.conversation_id),
            Some(inflight_key),
        );
        return Err(AppError::invalid("模型综合返回为空，已停止且未写入综合消息"));
    }

    let total_usage = branch_usage.saturating_add(synth_usage);
    if total_usage > run.budget {
        crate::runtime::record_outbound_audit_db(
            state.db.as_ref(),
            &destination,
            "model",
            request_bytes + synthesized_text.len() as u64,
            "error",
            Some(&run.conversation_id),
            Some(inflight_key),
        );
        return Err(AppError::invalid("包含综合阶段的总用量已超出预算上限"));
    }

    let conn = lock_db(state)?;
    let current_status: String = conn.query_row(
        "SELECT status FROM parallel_compare_runs WHERE id = ?1",
        [compare_id],
        |r| r.get(0),
    )?;
    if current_status == "cancelled" {
        let _ = repo::settings::record_outbound_audit(
            &conn,
            &destination,
            "model",
            0,
            "cancelled",
            Some(&run.conversation_id),
            Some(inflight_key),
        );
        return Err(AppError::invalid("并行比较已取消"));
    }
    if current_status == "completed" {
        // Already finalized elsewhere: do not insert a duplicate synthesis message.
        let existing = read_compare_run(&conn, compare_id)?;
        if existing.synthesis_id.is_some() {
            let _ = repo::settings::record_outbound_audit(
                &conn,
                &destination,
                "model",
                request_bytes + synthesized_text.len() as u64,
                "allowed",
                Some(&run.conversation_id),
                Some(inflight_key),
            );
            return Ok(existing);
        }
    }
    let tx = conn.unchecked_transaction()?;
    let synth_msg = repo::message::insert(
        &tx,
        &run.conversation_id,
        crate::contract::MessageRole::Assistant,
        &synthesized_text,
        crate::contract::MessageStatus::Done,
        Some(&first_model_id),
    )?;
    let now = repo::now_ms();
    tx.execute(
        "UPDATE parallel_compare_runs
         SET branches_json = ?1, used_tokens = ?2, reserved_tokens = 0, synthesis_id = ?3, status = 'completed', updated_at = ?4
         WHERE id = ?5",
        params![
            serde_json::to_string(&run.branches)?,
            total_usage as i64,
            synth_msg.id,
            now,
            compare_id,
        ],
    )?;
    tx.commit()?;
    let finalized = read_compare_run(&conn, compare_id)?;
    let _ = repo::settings::record_outbound_audit(
        &conn,
        &destination,
        "model",
        request_bytes + synthesized_text.len() as u64,
        "allowed",
        Some(&run.conversation_id),
        Some(inflight_key),
    );
    Ok(finalized)
}

#[tauri::command]
pub async fn compare_run_synthesize(
    state: State<'_, AppState>,
    compare_id: String,
    branch_results: Vec<ParallelCompareBranch>,
    synthesis_tokens: Option<u64>,
) -> AppResult<ParallelCompareRun> {
    synthesize_compare_run_inner(&state, &compare_id, branch_results, synthesis_tokens).await
}

pub(crate) fn compare_run_cancel_inner(
    state: &AppState,
    compare_id: &str,
) -> AppResult<ParallelCompareRun> {
    {
        let conn = lock_db(state)?;
        let _ = read_compare_run(&conn, compare_id)?;
    }
    // Cancel live branch execution and any in-flight synthesis tokens before updating the row.
    let mut tokens = Vec::new();
    if let Ok(mut map) = state.inflight.lock() {
        for key in [
            format!("compare:{compare_id}"),
            format!("compare-synth:{compare_id}"),
        ] {
            if let Some(token) = map.remove(&key) {
                tokens.push(token);
            }
        }
    }
    for token in tokens {
        token.cancel();
    }
    let conn = lock_db(state)?;
    let now = repo::now_ms();
    conn.execute(
        "UPDATE parallel_compare_runs
         SET reserved_tokens = 0, status = 'cancelled', updated_at = ?1
         WHERE id = ?2",
        params![now, compare_id],
    )?;
    read_compare_run(&conn, compare_id)
}

#[tauri::command]
pub fn compare_run_cancel(
    state: State<'_, AppState>,
    compare_id: String,
) -> AppResult<ParallelCompareRun> {
    compare_run_cancel_inner(&state, &compare_id)
}

// ---------------------------------------------------------------- D03: Fine-grained Task Progress Control

#[tauri::command]
pub fn task_progress_pause(
    state: State<'_, AppState>,
    conversation_id: String,
    task_id: String,
    checkpoint: Option<String>,
    output_version_id: Option<String>,
) -> AppResult<ConversationTask> {
    let conn = lock_db(&state)?;
    // Cancel any live in-flight execution linked to this task so pause halts the real runtime loop.
    if let Ok(existing) = repo::task_progress::list_for_conversation(&conn, &conversation_id) {
        if let Some(req_id) = existing
            .into_iter()
            .find(|t| t.id == task_id)
            .and_then(|t| t.request_id)
        {
            if let Ok(mut inflight) = state.inflight.lock() {
                if let Some(tok) = inflight.remove(&req_id) {
                    tok.cancel();
                }
            }
        }
    }
    repo::task_progress::pause_task_with_intermediate_artifact(
        &conn,
        &state.data_dir,
        &conversation_id,
        &task_id,
        checkpoint.as_deref(),
        output_version_id.as_deref(),
    )
}

#[tauri::command]
pub fn task_progress_resume(
    state: State<'_, AppState>,
    conversation_id: String,
    task_id: String,
) -> AppResult<ConversationTask> {
    let conn = lock_db(&state)?;
    repo::task_progress::resume_task(&conn, &conversation_id, &task_id)
}

#[tauri::command]
pub fn task_progress_skip_step(
    state: State<'_, AppState>,
    conversation_id: String,
    task_id: String,
    step_id: String,
) -> AppResult<ConversationTask> {
    let conn = lock_db(&state)?;
    repo::task_progress::skip_step(&conn, &conversation_id, &task_id, &step_id)
}

#[tauri::command]
pub fn task_progress_retry_step(
    state: State<'_, AppState>,
    conversation_id: String,
    task_id: String,
    step_id: String,
) -> AppResult<ConversationTask> {
    let conn = lock_db(&state)?;
    repo::task_progress::retry_step(&conn, &conversation_id, &task_id, &step_id)
}

#[tauri::command]
pub fn task_progress_edit_steps(
    state: State<'_, AppState>,
    conversation_id: String,
    task_id: String,
    edits: Vec<(String, String)>,
) -> AppResult<ConversationTask> {
    let conn = lock_db(&state)?;
    repo::task_progress::edit_steps_titles(&conn, &conversation_id, &task_id, &edits)
}

#[tauri::command]
pub fn task_progress_supplement(
    state: State<'_, AppState>,
    conversation_id: String,
    task_id: String,
    note: String,
) -> AppResult<ConversationTask> {
    let conn = lock_db(&state)?;
    repo::task_progress::supplement_task(&conn, &conversation_id, &task_id, &note)
}

// ---------------------------------------------------------------- D04: Evidence Verification & Quote Location

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimVerifyInput {
    pub claim_id: String,
    pub claim_text: String,
    #[serde(default)]
    pub snapshot_ids: Vec<String>,
    #[serde(default)]
    pub max_age_days: Option<u32>,
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
struct EvidenceScope<'a> {
    conversation_id: &'a str,
    project_id: Option<&'a str>,
    binding_id: Option<&'a str>,
    message_id: Option<&'a str>,
    artifact_id: Option<&'a str>,
    version_id: Option<&'a str>,
}

impl<'a> EvidenceScope<'a> {
    fn binding_scope(&self) -> crate::citations::binding::SourceBindingScope<'a> {
        crate::citations::binding::SourceBindingScope {
            conversation_id: self.conversation_id,
            binding_id: self.binding_id,
            message_id: self.message_id,
            artifact_id: self.artifact_id,
            version_id: self.version_id,
        }
    }
}

fn validate_evidence_scope(
    conn: &Connection,
    conversation_id: &str,
    project_id: Option<&str>,
) -> AppResult<()> {
    let conv_project: Option<Option<String>> = conn
        .query_row(
            "SELECT project_id FROM conversations WHERE id = ?1",
            [conversation_id],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?;
    let Some(conv_project) = conv_project else {
        return Err(AppError::not_found("会话不存在"));
    };
    if let Some(required_project) = project_id {
        if conv_project.as_deref() != Some(required_project) {
            return Err(AppError::not_found("来源不属于当前会话或项目"));
        }
    }
    Ok(())
}

fn resolve_scope_conversation(
    conn: &Connection,
    message_id: Option<&str>,
    artifact_id: Option<&str>,
    binding_id: Option<&str>,
) -> AppResult<Option<String>> {
    if let Some(mid) = message_id {
        let conv = conn
            .query_row(
                "SELECT conversation_id FROM messages WHERE id = ?1",
                [mid],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        return conv
            .map(Some)
            .ok_or_else(|| AppError::not_found("消息不存在或无权访问"));
    }
    if let Some(aid) = artifact_id {
        let conv = conn
            .query_row(
                "SELECT conversation_id FROM artifacts WHERE id = ?1",
                [aid],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        return conv
            .map(Some)
            .ok_or_else(|| AppError::not_found("作品不存在或无权访问"));
    }
    if let Some(bid) = binding_id {
        if let Some(conv) = conn
            .query_row(
                "SELECT m.conversation_id
                 FROM message_sources ms
                 JOIN messages m ON m.id = ms.message_id
                 WHERE ms.id = ?1",
                [bid],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            return Ok(Some(conv));
        }
        if let Some(conv) = conn
            .query_row(
                "SELECT a.conversation_id
                 FROM artifact_version_sources avs
                 JOIN artifacts a ON a.id = avs.artifact_id
                 WHERE avs.id = ?1",
                [bid],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            return Ok(Some(conv));
        }
        return Err(AppError::not_found("来源绑定不存在或无权访问"));
    }
    Ok(None)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn evidence_locate_quote(
    state: State<'_, AppState>,
    snapshot_id: String,
    quote: String,
    conversation_id: Option<String>,
    project_id: Option<String>,
    binding_id: Option<String>,
    message_id: Option<String>,
    artifact_id: Option<String>,
    version_id: Option<String>,
) -> AppResult<EvidenceRange> {
    let conn = lock_db(&state)?;
    evidence_locate_quote_inner(
        &conn,
        &snapshot_id,
        &quote,
        conversation_id.as_deref(),
        project_id.as_deref(),
        binding_id.as_deref(),
        message_id.as_deref(),
        artifact_id.as_deref(),
        version_id.as_deref(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn evidence_locate_quote_inner(
    conn: &Connection,
    snapshot_id: &str,
    quote: &str,
    conversation_id: Option<&str>,
    project_id: Option<&str>,
    binding_id: Option<&str>,
    message_id: Option<&str>,
    artifact_id: Option<&str>,
    version_id: Option<&str>,
) -> AppResult<EvidenceRange> {
    let conversation = match conversation_id {
        Some(conv) if !conv.trim().is_empty() => conv.to_owned(),
        _ => resolve_scope_conversation(conn, message_id, artifact_id, binding_id)?
            .ok_or_else(|| AppError::invalid("证据定位必须限定当前会话或绑定作用域"))?,
    };
    validate_evidence_scope(conn, &conversation, project_id)?;
    let scope = EvidenceScope {
        conversation_id: &conversation,
        project_id,
        binding_id,
        message_id,
        artifact_id,
        version_id,
    };
    if !crate::citations::binding::snapshot_accessible_in_scope(
        conn,
        &scope.binding_scope(),
        snapshot_id,
    )? {
        return Err(AppError::not_found("来源快照不存在或不属于当前会话"));
    }
    let snippet: Option<String> = conn
        .query_row(
            "SELECT snippet FROM source_snapshots WHERE id = ?1",
            [snapshot_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(body) = snippet else {
        return Err(AppError::not_found("来源快照不存在"));
    };
    let needle = quote.trim();
    if needle.is_empty() {
        return Err(AppError::invalid("引文片段不能为空"));
    }
    let start = body
        .find(needle)
        .ok_or_else(|| AppError::not_found("原文快照中未找到匹配的引文片段"))?;
    Ok(EvidenceRange {
        start,
        end: start + needle.len(),
        quote: needle.to_owned(),
    })
}

fn claim_match_range(snippet: &str, claim_text: &str) -> Option<EvidenceRange> {
    let needle = claim_text.trim();
    if needle.is_empty() {
        return None;
    }
    if let Some(pos) = snippet.find(needle) {
        return Some(EvidenceRange {
            start: pos,
            end: pos + needle.len(),
            quote: needle.to_owned(),
        });
    }
    // Check case-insensitive substring match for Latin text
    let lower_snip = snippet.to_ascii_lowercase();
    let lower_needle = needle.to_ascii_lowercase();
    if let Some(pos) = lower_snip.find(&lower_needle) {
        if snippet.is_char_boundary(pos) && snippet.is_char_boundary(pos + needle.len()) {
            return Some(EvidenceRange {
                start: pos,
                end: pos + needle.len(),
                quote: snippet[pos..pos + needle.len()].to_owned(),
            });
        }
    }
    None
}

fn published_at_ms(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.timestamp_millis());
    }
    if let Ok(date) = chrono::NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        return date
            .and_hms_opt(0, 0, 0)
            .map(|dt| dt.and_utc().timestamp_millis());
    }
    None
}

fn binding_id_for_source(
    conn: &Connection,
    snapshot_id: &str,
    scope: &EvidenceScope<'_>,
) -> AppResult<Option<String>> {
    crate::citations::binding::resolve_scoped_binding_id(
        conn,
        &scope.binding_scope(),
        snapshot_id,
    )
}

#[allow(dead_code)]
pub(crate) fn evidence_verify_claims_inner(
    conn: &Connection,
    conversation_id: &str,
    claims: Vec<ClaimVerifyInput>,
) -> AppResult<Vec<EvidenceClaimCheck>> {
    evidence_verify_claims_scoped(conn, conversation_id, None, None, None, None, None, claims)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn evidence_verify_claims_scoped(
    conn: &Connection,
    conversation_id: &str,
    project_id: Option<&str>,
    binding_id: Option<&str>,
    message_id: Option<&str>,
    artifact_id: Option<&str>,
    version_id: Option<&str>,
    claims: Vec<ClaimVerifyInput>,
) -> AppResult<Vec<EvidenceClaimCheck>> {
    validate_evidence_scope(conn, conversation_id, project_id)?;
    let scope = EvidenceScope {
        conversation_id,
        project_id,
        binding_id,
        message_id,
        artifact_id,
        version_id,
    };
    let now = repo::now_ms();
    let mut results = Vec::with_capacity(claims.len());

    for claim in claims {
        let mut snapshots: Vec<(String, String, i64, Option<String>)> = Vec::new();
        let mut seen_snapshot_ids = std::collections::HashSet::new();
        for sid in &claim.snapshot_ids {
            if !seen_snapshot_ids.insert(sid.as_str()) {
                continue;
            }
            // D04: Cross-conversation snapshots must not be readable/verifiable from the
            // current conversation, even if the caller knows the snapshot ID.
            if !crate::citations::binding::snapshot_accessible_in_scope(
                conn,
                &scope.binding_scope(),
                sid,
            )? {
                continue;
            }
            if let Some(row) = conn
                .query_row(
                    "SELECT id, snippet, retrieved_at, published_at FROM source_snapshots WHERE id = ?1",
                    [sid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?
            {
                snapshots.push(row);
            }
        }

        if snapshots.is_empty() {
            let check = EvidenceClaimCheck {
                claim_id: claim.claim_id.clone(),
                snapshot_id: None,
                range: None,
                fetched_at: None,
                published_at: None,
                verdict: "unverified".into(),
                detail: "缺少可核验的来源快照，判定为未核实".into(),
                binding_id: None,
                snapshot_refs: Vec::new(),
            };
            conn.execute(
                "INSERT OR REPLACE INTO evidence_claim_checks
                 (claim_id, conversation_id, snapshot_id, range_json, fetched_at, published_at, verdict, detail, created_at)
                 VALUES (?1, ?2, NULL, NULL, NULL, NULL, ?3, ?4, ?5)",
                params![check.claim_id, conversation_id, check.verdict, check.detail, now],
            )?;
            results.push(check);
            continue;
        }

        let matched: Vec<(&(String, String, i64, Option<String>), EvidenceRange)> = snapshots
            .iter()
            .filter_map(|s| claim_match_range(&s.1, &claim.claim_text).map(|r| (s, r)))
            .collect();

        let snapshot_refs: Vec<crate::contract::EvidenceSnapshotRef> = snapshots
            .iter()
            .map(|(sid, _, fetched, published)| crate::contract::EvidenceSnapshotRef {
                snapshot_id: sid.clone(),
                binding_id: binding_id_for_source(conn, sid, &scope).unwrap_or(None),
                range: matched.iter().find(|(s, _)| &s.0 == sid).map(|(_, r)| r.clone()),
                fetched_at: Some(*fetched),
                published_at: published.clone(),
                supports_claim: matched.iter().any(|(s, _)| &s.0 == sid),
            })
            .collect();

        let primary = matched.first().map(|(s, _)| *s).unwrap_or(&snapshots[0]);
        let primary_range = matched.first().map(|(_, r)| r.clone());
        let primary_binding = binding_id_for_source(conn, &primary.0, &scope)?;

        // Zero textual match is ALWAYS unverified, even when snapshot dates differ.
        let (verdict, detail) = if matched.is_empty() {
            (
                "unverified".to_owned(),
                "所选来源原文中未找到主张的直接依据，判定为未核实".to_owned(),
            )
        } else {
            let distinct_dates: std::collections::HashSet<&str> = snapshots
                .iter()
                .filter_map(|(_, _, _, p)| p.as_deref().map(str::trim).filter(|d| !d.is_empty()))
                .collect();
            let has_date_conflict = snapshots.len() >= 2 && distinct_dates.len() >= 2;
            let has_partial_support_conflict =
                snapshots.len() >= 2 && matched.len() < snapshots.len();
            let is_conflicting = has_date_conflict || has_partial_support_conflict;
            let max_age_ms = (claim.max_age_days.unwrap_or(180) as i64) * 86_400_000;
            let fetched_stale = now.saturating_sub(primary.2) > max_age_ms;
            let published_stale = primary
                .3
                .as_deref()
                .and_then(published_at_ms)
                .is_some_and(|published| now.saturating_sub(published) > max_age_ms);
            let is_stale = fetched_stale || published_stale;
            if is_conflicting {
                (
                    "conflicting".to_owned(),
                    format!(
                        "检测到 {} 份不同日期或相互矛盾或未支持主张的佐证，需逐条核对原文",
                        snapshots.len()
                    ),
                )
            } else if is_stale {
                (
                    "stale".to_owned(),
                    "来源发布时间或抓取时间已超过时效阈值，请重新抓取".to_owned(),
                )
            } else {
                ("verified".to_owned(), "主张原文可在来源中精准定位".to_owned())
            }
        };

        let check = EvidenceClaimCheck {
            claim_id: claim.claim_id.clone(),
            snapshot_id: Some(primary.0.clone()),
            range: primary_range.clone(),
            fetched_at: Some(primary.2),
            published_at: primary.3.clone(),
            verdict,
            detail,
            binding_id: primary_binding,
            snapshot_refs,
        };
        conn.execute(
            "INSERT OR REPLACE INTO evidence_claim_checks
             (claim_id, conversation_id, snapshot_id, range_json, fetched_at, published_at, verdict, detail, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                check.claim_id,
                conversation_id,
                check.snapshot_id,
                primary_range.as_ref().map(serde_json::to_string).transpose()?,
                check.fetched_at,
                check.published_at,
                check.verdict,
                check.detail,
                now,
            ],
        )?;
        results.push(check);
    }

    Ok(results)
}
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn evidence_verify_claims(
    state: State<'_, AppState>,
    conversation_id: String,
    claims: Vec<ClaimVerifyInput>,
    project_id: Option<String>,
    binding_id: Option<String>,
    message_id: Option<String>,
    artifact_id: Option<String>,
    version_id: Option<String>,
) -> AppResult<Vec<EvidenceClaimCheck>> {
    let conn = lock_db(&state)?;
    evidence_verify_claims_scoped(
        &conn,
        &conversation_id,
        project_id.as_deref(),
        binding_id.as_deref(),
        message_id.as_deref(),
        artifact_id.as_deref(),
        version_id.as_deref(),
        claims,
    )
}

// ---------------------------------------------------------------- D05: Source Refresh, Dedup, Diff & Confirmed Rebind

fn sha256_str(text: &str) -> String {
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    format!("{:x}", h.finalize())
}

fn diff_lines(old_text: &str, new_text: &str) -> Vec<SourceRefreshDiffLine> {
    let old_lines: Vec<&str> = old_text.lines().collect();
    let new_lines: Vec<&str> = new_text.lines().collect();
    let mut out = Vec::new();
    for line in &old_lines {
        if !new_lines.contains(line) {
            out.push(SourceRefreshDiffLine {
                kind: "removed".into(),
                text: (*line).to_owned(),
            });
        }
    }
    for line in &new_lines {
        if !old_lines.contains(line) {
            out.push(SourceRefreshDiffLine {
                kind: "added".into(),
                text: (*line).to_owned(),
            });
        }
    }
    out
}

/// Validates that a refresh target URL is public HTTPS/HTTP (blocks loopback/private/link-local SSRF).
fn is_disallowed_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || (o[0] == 100 && (o[1] & 0b1100_0000) == 64)
                || o[0] == 0
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 198 && (o[1] & 0xfe) == 18)
                || o[0] >= 240
                || (o[0] == 192 && o[1] == 0 && o[2] == 2)
                || (o[0] == 198 && o[1] == 51 && o[2] == 100)
                || (o[0] == 203 && o[1] == 0 && o[2] == 113)
                || (o[0] == 192 && o[1] == 88 && o[2] == 99)
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_disallowed_ip(std::net::IpAddr::V4(mapped));
            }
            let seg = v6.segments();
            if seg[0] == 0 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0 && seg[4] == 0 && seg[5] == 0 {
                let v4 = std::net::Ipv4Addr::new(
                    (seg[6] >> 8) as u8,
                    seg[6] as u8,
                    (seg[7] >> 8) as u8,
                    seg[7] as u8,
                );
                return is_disallowed_ip(std::net::IpAddr::V4(v4));
            }
            if seg[0] == 0x2002 {
                let v4 = std::net::Ipv4Addr::new(
                    (seg[1] >> 8) as u8,
                    seg[1] as u8,
                    (seg[2] >> 8) as u8,
                    seg[2] as u8,
                );
                if is_disallowed_ip(std::net::IpAddr::V4(v4)) {
                    return true;
                }
            }
            if seg[0] == 0x0064
                && seg[1] == 0xff9b
                && seg[2] == 0
                && seg[3] == 0
                && seg[4] == 0
                && seg[5] == 0
            {
                let v4 = std::net::Ipv4Addr::new(
                    (seg[6] >> 8) as u8,
                    seg[6] as u8,
                    (seg[7] >> 8) as u8,
                    seg[7] as u8,
                );
                if is_disallowed_ip(std::net::IpAddr::V4(v4)) {
                    return true;
                }
            }
            let is_global_unicast = (seg[0] & 0xe000) == 0x2000;
            !is_global_unicast
                || v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg[0] & 0xfe00) == 0xfc00
                || (seg[0] & 0xffc0) == 0xfe80
                || (seg[0] & 0xffc0) == 0xfec0
                || (seg[0] == 0x2001 && seg[1] == 0x0db8)
                || (seg[0] == 0x2001 && seg[1] == 0x0000)
                || (seg[0] == 0x0100 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0)
        }
    }
}

/// Validates that a refresh target URL is public HTTP(S) and blocks SSRF bypasses:
/// IPv4/IPv6 private/loopback/link-local, IPv4-mapped/compatible/6to4/NAT64 IPv6, trailing-dot,
/// localhost/local/internal single-label hostnames, and numeric-only hostnames.
pub fn validate_refresh_url(url: &str) -> AppResult<url::Url> {
    let parsed = crate::tools::web_fetch_net::parse_and_validate_url(url)?;
    let raw_host = parsed
        .host_str()
        .ok_or_else(|| AppError::invalid("刷新 URL 缺少有效主机名"))?;
    let host = raw_host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return Err(AppError::invalid("刷新 URL 缺少有效主机名"));
    }
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host.ends_with(".home.arpa")
        || host.ends_with(".lan")
        || host.ends_with(".intranet")
        || host.ends_with(".corp")
    {
        return Err(AppError::invalid("禁止刷新到本机、内网或保留主机名地址（SSRF 防护）"));
    }
    let ip_candidate = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = ip_candidate.parse::<std::net::IpAddr>() {
        if is_disallowed_ip(ip) {
            return Err(AppError::invalid("禁止刷新到本机、内网或链路本地 IP 地址（SSRF 防护）"));
        }
    } else {
        if !host.contains('.') {
            return Err(AppError::invalid("禁止刷新到单标签内网主机名（SSRF 防护）"));
        }
        if host.chars().all(|c| c.is_ascii_digit() || c == '.') {
            return Err(AppError::invalid("非法数值主机名（SSRF 防护）"));
        }
        if host
            .split('.')
            .any(|label| label.is_empty() || label.len() > 63 || label.starts_with('-') || label.ends_with('-'))
        {
            return Err(AppError::invalid("刷新 URL 主机名格式无效（SSRF 防护）"));
        }
    }
    Ok(parsed)
}

enum SourceFetchOutcome {
    Fetched {
        text: String,
        bytes: u64,
        destination: String,
    },
    Cancelled,
    Failed,
}

/// Fetches source URL text over HTTP when online (SSRF-guarded, DNS-resolved IP checks, no redirects,
/// bounded timeout and 256 KiB response body cap). The validated public IP is pinned into the
/// reqwest client so a second DNS lookup (DNS rebinding) cannot redirect the connection.
async fn fetch_source_text_http_outcome(
    url: &str,
    cancel: Option<&CancellationToken>,
) -> SourceFetchOutcome {
    let Ok(validated) = validate_refresh_url(url) else {
        return SourceFetchOutcome::Failed;
    };
    let Some(raw_host) = validated.host_str() else {
        return SourceFetchOutcome::Failed;
    };
    let domain_key = raw_host.to_ascii_lowercase();
    let lookup_host_name = raw_host.trim_end_matches('.').to_owned();
    let port = validated
        .port_or_known_default()
        .unwrap_or(if validated.scheme() == "https" { 443 } else { 80 });
    let ip_candidate = lookup_host_name
        .trim_start_matches('[')
        .trim_end_matches(']');
    let mut pinned: Option<(String, std::net::SocketAddr)> = None;
    if let Ok(ip) = ip_candidate.parse::<std::net::IpAddr>() {
        if is_disallowed_ip(ip) {
            return SourceFetchOutcome::Failed;
        }
    } else {
        let lookup_fut = tokio::net::lookup_host((lookup_host_name.as_str(), port));
        let lookup = match cancel {
            Some(token) => tokio::select! {
                _ = token.cancelled() => return SourceFetchOutcome::Cancelled,
                res = tokio::time::timeout(Duration::from_secs(5), lookup_fut) => res,
            },
            None => tokio::time::timeout(Duration::from_secs(5), lookup_fut).await,
        };
        let Ok(Ok(addrs)) = lookup else {
            return SourceFetchOutcome::Failed;
        };
        let mut chosen: Option<std::net::IpAddr> = None;
        for addr in addrs {
            let ip = addr.ip();
            if is_disallowed_ip(ip) {
                return SourceFetchOutcome::Failed;
            }
            if chosen.is_none() {
                chosen = Some(ip);
            }
        }
        let Some(ip) = chosen else {
            return SourceFetchOutcome::Failed;
        };
        pinned = Some((domain_key, std::net::SocketAddr::new(ip, port)));
    }
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .timeout(Duration::from_secs(10));
    if let Some((domain, addr)) = pinned {
        // URL hostname is preserved for Host header and TLS SNI; only DNS is pinned.
        builder = builder.resolve(&domain, addr);
    }
    let Ok(client) = builder.build() else {
        return SourceFetchOutcome::Failed;
    };
    let destination = validated.to_string();
    let send = client.get(validated).send();
    let resp = match cancel {
        Some(token) => tokio::select! {
            _ = token.cancelled() => return SourceFetchOutcome::Cancelled,
            res = send => res,
        },
        None => send.await,
    };
    let resp = match resp {
        Ok(resp) => resp,
        Err(_) => {
            return if cancel.is_some_and(CancellationToken::is_cancelled) {
                SourceFetchOutcome::Cancelled
            } else {
                SourceFetchOutcome::Failed
            };
        }
    };
    if !resp.status().is_success() {
        return SourceFetchOutcome::Failed;
    }
    const MAX_REFRESH_BYTES: usize = 256 * 1024;
    if let Some(len) = resp.content_length() {
        if len > MAX_REFRESH_BYTES as u64 {
            return SourceFetchOutcome::Failed;
        }
    }
    use futures_util::StreamExt;
    let mut stream = resp.bytes_stream();
    let mut out: Vec<u8> = Vec::new();
    loop {
        let next_chunk = match cancel {
            Some(token) => tokio::select! {
                _ = token.cancelled() => return SourceFetchOutcome::Cancelled,
                chunk = stream.next() => chunk,
            },
            None => stream.next().await,
        };
        let Some(chunk) = next_chunk else { break };
        let chunk = match chunk {
            Ok(c) => c,
            Err(_) => {
                return if cancel.is_some_and(CancellationToken::is_cancelled) {
                    SourceFetchOutcome::Cancelled
                } else {
                    SourceFetchOutcome::Failed
                };
            }
        };
        if out.len() + chunk.len() > MAX_REFRESH_BYTES {
            return SourceFetchOutcome::Failed;
        }
        out.extend_from_slice(&chunk);
    }
    let bytes = out.len() as u64;
    match String::from_utf8(out) {
        Ok(text) => SourceFetchOutcome::Fetched {
            text,
            bytes,
            destination,
        },
        Err(_) => SourceFetchOutcome::Failed,
    }
}

/// Fetches source URL text over HTTP when online (SSRF-guarded, DNS-pinned, no redirects,
/// bounded timeout and 256 KiB response body cap).
pub async fn fetch_source_text_http(url: &str) -> Option<String> {
    match fetch_source_text_http_outcome(url, None).await {
        SourceFetchOutcome::Fetched { text, .. } => Some(text),
        SourceFetchOutcome::Cancelled | SourceFetchOutcome::Failed => None,
    }
}

/// D05: Creates a refreshed snapshot by copying ALL provenance columns from the old snapshot
/// (published_at, provider metadata, query_text, batch/run ids, asset fields, locator, warnings,
/// duplicate/republication links, origin_key) while updating id/retrieved_at/snippet/created_at.
pub(crate) fn create_refreshed_snapshot(
    conn: &Connection,
    old_snapshot_id: &str,
    next_text: &str,
    now: i64,
) -> AppResult<String> {
    let new_id = repo::new_id();
    let inserted = conn.execute(
        "INSERT INTO source_snapshots
         (id, kind, origin_key, title, safe_url, canonical_url, domain, retrieved_at,
          published_at, provider_id, provider_display_name, provider_kind, batch_id, run_id,
          query_text, snippet, snippet_basis, supports_facts, asset_id, asset_sha256,
          asset_name, locator_json, warnings_json, duplicate_of_source_id,
          republication_of_source_id, created_at)
         SELECT ?1, kind, origin_key, title, safe_url, canonical_url, domain, ?2,
                published_at, provider_id, provider_display_name, provider_kind, batch_id, run_id,
                query_text, ?3, snippet_basis, supports_facts, asset_id, asset_sha256,
                asset_name, locator_json, warnings_json, duplicate_of_source_id,
                republication_of_source_id, ?2
         FROM source_snapshots WHERE id = ?4",
        params![new_id, now, next_text, old_snapshot_id],
    )?;
    if inserted == 0 {
        return Err(AppError::not_found("旧来源快照不存在"));
    }
    Ok(new_id)
}
#[tauri::command]
pub async fn source_snapshot_refresh(
    state: State<'_, AppState>,
    binding_id: String,
    old_snapshot_id: String,
    fetched_content: Option<String>,
) -> AppResult<SourceRefreshPreview> {
    let (old_snippet, safe_url, offline_blocked) = {
        let conn = lock_db(&state)?;
        let old_row: Option<(String, Option<String>)> = conn
            .query_row(
                "SELECT snippet, safe_url FROM source_snapshots WHERE id = ?1",
                [&old_snapshot_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (old_snippet, safe_url) =
            old_row.ok_or_else(|| AppError::not_found("旧来源快照不存在"))?;
        let target_url = safe_url.as_deref().unwrap_or("https://source.local");
        let blocked =
            crate::runtime::ensure_outbound_allowed(&conn, target_url, "fetch", None, None)
                .is_err();
        (old_snippet, safe_url, blocked)
    };

    let mut cancelled_refresh = false;
    let resolved_content = if offline_blocked {
        None
    } else if fetched_content.is_some() {
        fetched_content
    } else if let Some(ref url) = safe_url {
        if url.starts_with("http://") || url.starts_with("https://") {
            let refresh_key = format!("refresh:{binding_id}:{}", repo::new_id());
            let cancel = CancellationToken::new();
            {
                let mut map = state
                    .inflight
                    .lock()
                    .map_err(|_| AppError::internal("inflight 状态锁已中毒"))?;
                map.insert(refresh_key.clone(), cancel.clone());
            }
            let outcome = {
                let _guard = InflightGuard {
                    state: &state,
                    key: refresh_key.clone(),
                };
                fetch_source_text_http_outcome(url, Some(&cancel)).await
            };
            match outcome {
                SourceFetchOutcome::Fetched {
                    text,
                    bytes,
                    destination,
                } => {
                    crate::runtime::record_outbound_audit_db(
                        state.db.as_ref(),
                        &destination,
                        "fetch",
                        bytes,
                        "allowed",
                        None,
                        Some(&refresh_key),
                    );
                    Some(text)
                }
                SourceFetchOutcome::Cancelled => {
                    crate::runtime::record_outbound_audit_db(
                        state.db.as_ref(),
                        url,
                        "fetch",
                        0,
                        "cancelled",
                        None,
                        Some(&refresh_key),
                    );
                    cancelled_refresh = true;
                    None
                }
                SourceFetchOutcome::Failed => {
                    crate::runtime::record_outbound_audit_db(
                        state.db.as_ref(),
                        url,
                        "fetch",
                        0,
                        "error",
                        None,
                        Some(&refresh_key),
                    );
                    None
                }
            }
        } else {
            None
        }
    } else {
        None
    };
    if cancelled_refresh {
        return Err(AppError::new(ErrorKind::Network, "来源刷新已取消"));
    }

    let conn = lock_db(&state)?;
    let old_hash = sha256_str(&old_snippet);
    let now = repo::now_ms();
    let record_id = repo::new_id();

    if offline_blocked || resolved_content.is_none() {
        conn.execute(
            "INSERT INTO source_refresh_records
             (id, binding_id, old_snapshot_id, new_snapshot_id, old_hash, new_hash, diff_json, changed, confirmed, offline_fallback, created_at)
             VALUES (?1, ?2, ?3, NULL, ?4, ?4, '[]', 0, 0, 1, ?5)",
            params![record_id, binding_id, old_snapshot_id, old_hash, now],
        )?;
        return Ok(SourceRefreshPreview {
            id: record_id,
            old_snapshot_id,
            new_hash: old_hash,
            diff: Vec::new(),
            binding_id,
            changed: false,
            offline_fallback: true,
            confirmed: false,
        });
    }

    let next_text = resolved_content.unwrap_or_default();
    let new_hash = sha256_str(&next_text);
    let changed = new_hash != old_hash;
    let diff = if changed {
        diff_lines(&old_snippet, &next_text)
    } else {
        Vec::new()
    };

    let new_snapshot_id = if changed {
        Some(create_refreshed_snapshot(
            &conn,
            &old_snapshot_id,
            &next_text,
            now,
        )?)
    } else {
        None
    };

    conn.execute(
        "INSERT INTO source_refresh_records
         (id, binding_id, old_snapshot_id, new_snapshot_id, old_hash, new_hash, diff_json, changed, confirmed, offline_fallback, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, 0, ?9)",
        params![
            record_id,
            binding_id,
            old_snapshot_id,
            new_snapshot_id,
            old_hash,
            new_hash,
            serde_json::to_string(&diff)?,
            if changed { 1i64 } else { 0i64 },
            now,
        ],
    )?;

    Ok(SourceRefreshPreview {
        id: record_id,
        old_snapshot_id,
        new_hash,
        diff,
        binding_id,
        changed,
        offline_fallback: false,
        confirmed: false,
    })
}

pub(crate) fn source_binding_confirm_update_inner(
    conn: &rusqlite::Connection,
    refresh_id: &str,
    confirm: bool,
) -> AppResult<SourceRefreshPreview> {
    let row: Option<(String, String, Option<String>, String, String, i64, i64)> = conn
        .query_row(
            "SELECT binding_id, old_snapshot_id, new_snapshot_id, new_hash, diff_json, changed, offline_fallback
             FROM source_refresh_records WHERE id = ?1",
            [refresh_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .optional()?;
    let (binding_id, old_snapshot_id, new_snapshot_id, new_hash, diff_raw, changed_i, offline_i) =
        row.ok_or_else(|| AppError::not_found("刷新记录不存在"))?;

    if confirm {
        let new_sid = new_snapshot_id
            .as_deref()
            .ok_or_else(|| AppError::invalid("该刷新记录无新版本快照可供换绑"))?;
        let updated_msg = conn.execute(
            "UPDATE message_sources SET source_id = ?1 WHERE id = ?2",
            params![new_sid, binding_id],
        )?;
        let updated_art = conn.execute(
            "UPDATE artifact_version_sources SET source_id = ?1 WHERE id = ?2",
            params![new_sid, binding_id],
        )?;
        if updated_msg + updated_art == 0 {
            return Err(AppError::not_found(format!(
                "未找到可更新的来源绑定记录：{binding_id}"
            )));
        }
        conn.execute(
            "UPDATE source_refresh_records SET confirmed = 1 WHERE id = ?1",
            [refresh_id],
        )?;
    }

    Ok(SourceRefreshPreview {
        id: refresh_id.to_owned(),
        old_snapshot_id,
        new_hash,
        diff: serde_json::from_str(&diff_raw).unwrap_or_default(),
        binding_id,
        changed: changed_i != 0,
        offline_fallback: offline_i != 0,
        confirmed: confirm && new_snapshot_id.is_some(),
    })
}

#[tauri::command]
pub fn source_binding_confirm_update(
    state: State<'_, AppState>,
    refresh_id: String,
    confirm: bool,
) -> AppResult<SourceRefreshPreview> {
    let conn = lock_db(&state)?;
    source_binding_confirm_update_inner(&conn, &refresh_id, confirm)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::test_conn;

    #[test]
    fn d05_confirm_rebind_updates_real_message_sources_and_blocks_ssrf() {
        let conn = test_conn();
        let conv = repo::conversation::create(&conn, "d05-conv").unwrap();
        let msg = repo::message::insert(
            &conn,
            &conv.id,
            crate::contract::MessageRole::Assistant,
            "带引用回答",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();
        let old_sid = repo::new_id();
        let new_sid = repo::new_id();
        let binding_id = repo::new_id();
        let refresh_id = repo::new_id();

        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES (?1, 'web', '旧快照', 'https://example.com/a', 100, '旧文本', 'searchSnippet', 1, 100)",
            [&old_sid],
        ).unwrap();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES (?1, 'web', '新快照', 'https://example.com/a', 200, '新文本', 'searchSnippet', 1, 200)",
            [&new_sid],
        ).unwrap();
        conn.execute(
            "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, position, created_at)
             VALUES (?1, ?2, ?3, 'A1', 'manual', 0, 100)",
            params![&binding_id, &msg.id, &old_sid],
        ).unwrap();
        conn.execute(
            "INSERT INTO source_refresh_records (id, binding_id, old_snapshot_id, new_snapshot_id, old_hash, new_hash, diff_json, changed, offline_fallback, confirmed, created_at)
             VALUES (?1, ?2, ?3, ?4, 'oldhash', 'newhash', '[]', 1, 0, 0, 200)",
            params![&refresh_id, &binding_id, &old_sid, &new_sid],
        ).unwrap();

        let confirmed = source_binding_confirm_update_inner(&conn, &refresh_id, true).unwrap();
        assert!(confirmed.confirmed);

        let bound_source: String = conn
            .query_row(
                "SELECT source_id FROM message_sources WHERE id = ?1",
                [&binding_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(bound_source, new_sid, "Q02-06: 确认换绑后 message_sources.source_id 必须更新为新快照 ID");

        // SSRF check blocks private/loopback/metadata addresses
        assert!(validate_refresh_url("http://127.0.0.1/admin").is_err());
        assert!(validate_refresh_url("http://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_refresh_url("http://10.0.0.1/internal").is_err());
        assert!(validate_refresh_url("https://example.com/public").is_ok());
    }

    #[test]
    fn d04_verify_claims_distinguishes_verified_unverified_conflicting_and_stale() {
        let conn = test_conn();
        let conv = repo::conversation::create(&conn, "d04-conv").unwrap();
        let now = repo::now_ms();
        let s1 = repo::new_id();
        let s2 = repo::new_id();
        let s_old = repo::new_id();
        let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, published_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES (?1, 'web', '报告A', 'https://example.com/a', ?2, ?3, '营收达到 50 亿元，同比增长 20%', 'searchSnippet', 1, ?2)",
            params![&s1, now, &today],
        ).unwrap();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, published_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES (?1, 'web', '报告B', 'https://example.com/b', ?2, '2026-06-01', '修订后营收为 42 亿元', 'searchSnippet', 1, ?2)",
            params![&s2, now],
        ).unwrap();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, published_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES (?1, 'web', '过期报告', 'https://example.com/old', 1000, '2020-01-01', '历史基线数据 10 亿元', 'searchSnippet', 1, 1000)",
            [&s_old],
        ).unwrap();

        let checks = evidence_verify_claims_inner(
            &conn,
            &conv.id,
            vec![
                ClaimVerifyInput {
                    claim_id: "c-supported".into(),
                    claim_text: "营收达到 50 亿元".into(),
                    snapshot_ids: vec![s1.clone()],
                    max_age_days: Some(180),
                },
                ClaimVerifyInput {
                    claim_id: "c-unsupported".into(),
                    claim_text: "净利润突破 999 亿元".into(),
                    snapshot_ids: vec![s1.clone()],
                    max_age_days: Some(180),
                },
                ClaimVerifyInput {
                    claim_id: "c-conflict".into(),
                    claim_text: "营收达到 50 亿元".into(),
                    snapshot_ids: vec![s1.clone(), s2.clone()],
                    max_age_days: Some(180),
                },
                ClaimVerifyInput {
                    claim_id: "c-stale".into(),
                    claim_text: "历史基线数据 10 亿元".into(),
                    snapshot_ids: vec![s_old.clone()],
                    max_age_days: Some(30),
                },
            ],
        )
        .unwrap();

        assert_eq!(checks[0].verdict, "verified");
        assert_eq!(checks[0].range.as_ref().unwrap().quote, "营收达到 50 亿元");
        assert_eq!(checks[1].verdict, "unverified", "Q02-09 D04: 原文无依据的主张必须标为 unverified");
        assert_eq!(checks[2].verdict, "conflicting", "Q02-09 D04: 日期与内容冲突的两份证据须标为 conflicting");
        assert_eq!(checks[3].verdict, "stale", "Q02-09 D04: 超时效快照须标为 stale");
    }

    #[test]
    fn d01_fallback_respects_consent_auth_and_preserves_manual_model() {
        let conn = test_conn();
        repo::settings::set(&conn, "model.manual_id", "manual-alpha").unwrap();
        let now = repo::now_ms();
        conn.execute(
            "INSERT INTO task_routing_rules (task_kind, primary_id, allowed_fallbacks_json, consent, updated_at)
             VALUES ('code', 'm-primary', '[\"m-backup\"]', 1, ?1)",
            [now],
        )
        .unwrap();

        let rate_limited =
            resolve_fallback_inner(&conn, "code", ErrorKind::RateLimit, &["m-backup".into()])
                .unwrap();
        assert!(rate_limited.switched);
        assert_eq!(rate_limited.selected_model_id.as_deref(), Some("m-backup"));

        let auth_failed =
            resolve_fallback_inner(&conn, "code", ErrorKind::Auth, &["m-backup".into()]).unwrap();
        assert!(!auth_failed.switched);
        assert!(auth_failed.requires_reauth);

        // Global manual model must remain untouched
        assert_eq!(
            repo::settings::get(&conn, "model.manual_id").unwrap().as_deref(),
            Some("manual-alpha")
        );
    }

    #[tokio::test]
    async fn q02r2_07_d02_via_adapters_partial_failure_synthesis_and_cancel() {
        use crate::contract::CredentialStore;
        use axum::{
            http::{header, StatusCode},
            response::IntoResponse,
            routing::post,
            Router,
        };
        let app = Router::new()
            .route(
                "/ok/chat/completions",
                post(|| async {
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Branch A\"}}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5}}\n\ndata: [DONE]\n\n",
                    )
                        .into_response()
                }),
            )
            .route(
                "/fail/chat/completions",
                post(|| async { (StatusCode::TOO_MANY_REQUESTS, "rate limit") }),
            )
            .route(
                "/synth/chat/completions",
                post(|| async {
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Synthesized Answer\"}}],\"usage\":{\"prompt_tokens\":20,\"completion_tokens\":10}}\n\ndata: [DONE]\n\n",
                    )
                        .into_response()
                }),
            )
            .route(
                "/slow/chat/completions",
                post(|| async {
                    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Slow\"}}]}\n\ndata: [DONE]\n\n",
                    )
                        .into_response()
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let target = |path: &str, mid: &str| crate::runtime::ChatTarget {
            model: crate::contract::Model {
                id: mid.into(),
                provider_id: "prov-test".into(),
                remote_id: format!("{mid}-remote"),
                name: mid.into(),
            },
            config: crate::provider::ProviderConfig {
                protocol: crate::contract::Protocol::OpenAiChat,
                base_url: format!("http://{addr}{path}"),
                api_key: "sk-test".into(),
                auth_mode: crate::contract::AuthMode::ApiKey,
                account_id: None,
            },
        };

        // 1. Real ProviderAdapter path: success + partial failure isolated per branch.
        let branches = execute_compare_branches_via_adapters(
            "compare prompt",
            vec![
                ("r1".into(), "m1".into(), target("/ok", "m1")),
                ("r2".into(), "m2".into(), target("/fail", "m2")),
            ],
            tokio_util::sync::CancellationToken::new(),
        )
        .await;
        assert_eq!(branches.len(), 2);
        let ok = branches.iter().find(|b| b.run_id == "r1").unwrap();
        assert_eq!(ok.status, "done", "{ok:?}");
        assert!(ok.content.as_deref().unwrap_or("").contains("Branch A"));
        assert!(ok.usage_tokens > 0);
        let failed = branches.iter().find(|b| b.run_id == "r2").unwrap();
        assert_eq!(failed.status, "failed");
        assert!(failed.error.is_some());

        // 2. Cancellation aborts slow branch promptly.
        let cancel = tokio_util::sync::CancellationToken::new();
        cancel.cancel();
        let started = std::time::Instant::now();
        let cancelled = execute_compare_branches_via_adapters(
            "compare prompt",
            vec![("r3".into(), "m3".into(), target("/slow", "m3"))],
            cancel,
        )
        .await;
        assert!(started.elapsed() < std::time::Duration::from_millis(600));
        assert_eq!(cancelled[0].status, "failed");

        // 3. Synthesis reads persisted branches (ignores caller branch_results) via ProviderAdapter.
        let conn = crate::repo::test_conn();
        let creds = std::sync::Arc::new(crate::contract::InMemoryCredentialStore::new());
        let state = crate::AppState::new(conn, creds.clone());
        let (run_id, synth_model_id) = {
            let conn = state.db.lock().unwrap();
            let conv = crate::repo::conversation::create(&conn, "D02").unwrap();
            let prov = crate::repo::provider::create(
                &conn,
                &crate::contract::NewProvider {
                    name: "Loopback Synth".into(),
                    protocol: crate::contract::Protocol::OpenAiChat,
                    base_url: format!("http://{addr}/synth"),
                    preset_id: None,
                    api_key: None,
                    auth_mode: None,
                },
            )
            .unwrap();
            creds.set(&prov.id, "sk-synth").unwrap();
            let model = crate::repo::model::add(&conn, &prov.id, "synth-remote", "Synth").unwrap();
            let run_id = crate::repo::new_id();
            let branches_json = serde_json::to_string(&vec![ParallelCompareBranch {
                run_id: "r1".into(),
                model_id: model.id.clone(),
                status: "done".into(),
                content: Some("Persisted Branch A".into()),
                usage_tokens: 100,
                error: None,
            }])
            .unwrap();
            conn.execute(
                "INSERT INTO parallel_compare_runs (id, conversation_id, run_ids_json, budget_tokens, reserved_tokens, used_tokens, synthesis_id, status, branches_json, created_at, updated_at)
                 VALUES (?1, ?2, '[\"r1\"]', 5000, 500, 100, NULL, 'running', ?3, 1, 1)",
                params![&run_id, &conv.id, branches_json],
            )
            .unwrap();
            (run_id, model.id)
        };

        // Strict offline must return an error rather than fake synthesis.
        crate::runtime::set_strict_offline_active(true);
        let offline = synthesize_compare_run_inner(&state, &run_id, vec![], Some(100)).await;
        crate::runtime::set_strict_offline_active(false);
        assert!(offline.is_err(), "offline synthesis must error instead of fabricating");

        // Caller-supplied branch_results (bogus content/usage) must be ignored in favor of DB branches.
        let bogus = vec![ParallelCompareBranch {
            run_id: "fake".into(),
            model_id: "fake-model".into(),
            status: "done".into(),
            content: Some("FAKE CLIENT CONTENT".into()),
            usage_tokens: 999_999,
            error: None,
        }];
        let synthesized = synthesize_compare_run_inner(&state, &run_id, bogus, Some(100))
            .await
            .expect("synthesis should succeed via loopback adapter");
        assert_eq!(synthesized.status, "completed");
        assert!(synthesized.synthesis_id.is_some());
        assert!(synthesized.usage <= synthesized.budget);
        {
            let conn = state.db.lock().unwrap();
            let synth_text: String = conn
                .query_row(
                    "SELECT content FROM messages WHERE id = ?1",
                    [synthesized.synthesis_id.as_deref().unwrap()],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(synth_text.contains("Synthesized Answer"), "{synth_text}");
            assert!(!synth_text.contains("FAKE CLIENT CONTENT"));
            let model_on_msg: String = conn
                .query_row(
                    "SELECT model_id FROM messages WHERE id = ?1",
                    [synthesized.synthesis_id.as_deref().unwrap()],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(model_on_msg, synth_model_id);
        }
        server.abort();
    }
}

#[cfg(test)]
mod q02r2_07_tests {
    use super::*;
    use crate::repo::test_conn;

    #[test]
    fn q02r2_07_d04_zero_hit_not_conflicting_published_at_stale_and_dual_snapshot_refs() {
        let conn = test_conn();
        let conv = repo::conversation::create(&conn, "d04-r2").unwrap();
        let now = repo::now_ms();
        let fresh_date = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let s1 = repo::new_id();
        let s2 = repo::new_id();
        let s3 = repo::new_id();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, published_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES (?1, 'web', 'A', 'https://example.com/a', ?2, ?3, 'Alpha claim text', 'searchSnippet', 1, ?2)",
            params![&s1, now, &fresh_date],
        ).unwrap();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, published_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES (?1, 'web', 'B', 'https://example.com/b', ?2, '2020-01-01', 'Unrelated body', 'searchSnippet', 1, ?2)",
            params![&s2, now],
        ).unwrap();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, published_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES (?1, 'web', 'OldPublished', 'https://example.com/c', ?2, '2020-01-01', 'Beta claim text', 'searchSnippet', 1, ?2)",
            params![&s3, now],
        ).unwrap();
        let msg = repo::message::insert(&conn, &conv.id, crate::contract::MessageRole::Assistant, "answer", crate::contract::MessageStatus::Done, None).unwrap();
        let binding = repo::new_id();
        conn.execute(
            "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, position, created_at)
             VALUES (?1, ?2, ?3, 'A1', 'manual', 0, ?4)",
            params![&binding, &msg.id, &s1, now],
        ).unwrap();

        let checks = evidence_verify_claims_inner(
            &conn,
            &conv.id,
            vec![
                // No textual hit in either snapshot; different dates must NOT be reported as conflicting.
                ClaimVerifyInput { claim_id: "zero-hit".into(), claim_text: "Does not appear anywhere".into(), snapshot_ids: vec![s1.clone(), s2.clone()], max_age_days: Some(180) },
                // Claim text present but published_at is old even though retrieved_at is fresh -> stale.
                ClaimVerifyInput { claim_id: "published-stale".into(), claim_text: "Beta claim".into(), snapshot_ids: vec![s3.clone()], max_age_days: Some(180) },
                // Valid support with binding + dual snapshot refs.
                ClaimVerifyInput { claim_id: "verified".into(), claim_text: "Alpha claim".into(), snapshot_ids: vec![s1.clone()], max_age_days: Some(180) },
            ],
        ).unwrap();
        assert_eq!(checks[0].verdict, "unverified");
        assert_eq!(checks[0].snapshot_refs.len(), 2);
        assert!(checks[0].snapshot_refs.iter().all(|r| !r.supports_claim));
        assert_eq!(checks[1].verdict, "stale", "published_at must participate in staleness");
        assert_eq!(checks[2].verdict, "verified");
        assert_eq!(checks[2].binding_id.as_deref(), Some(binding.as_str()));
        assert_eq!(checks[2].snapshot_refs.len(), 1);
        assert!(checks[2].snapshot_refs[0].supports_claim);
        assert!(checks[2].snapshot_refs[0].binding_id.is_some());
    }

    #[tokio::test]
    async fn q02r2_07_d05_ssrf_bypass_variants_are_blocked() {
        for bad in [
            "http://[::ffff:127.0.0.1]/admin",
            "http://[::ffff:169.254.169.254]/latest/meta-data",
            "http://localhost./x",
            "http://foo.localhost/x",
            "http://intranet/x",
            "http://printer.local/x",
            "http://[::1]/x",
            "http://[2002:7f00:1::]/x",
            "http://100.64.0.1/x",
            "http://2130706433/x",
            "http://0.0.0.0/x",
            "http://192.0.2.10/x",
            "http://[64:ff9b::7f00:1]/x",
        ] {
            assert!(validate_refresh_url(bad).is_err(), "must block SSRF URL: {bad}");
        }
        assert!(validate_refresh_url("https://example.com/public").is_ok());
        assert!(validate_refresh_url("https://example.com./public").is_ok());
        assert!(fetch_source_text_http("http://[::ffff:127.0.0.1]/x").await.is_none());
    }
}
