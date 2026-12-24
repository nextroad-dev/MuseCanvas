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

/// Validates that a conversation exists and, when supplied, belongs to `project_id`.
fn validate_conversation_scope(
    conn: &Connection,
    conversation_id: &str,
    project_id: Option<&str>,
) -> AppResult<()> {
    if conversation_id.trim().is_empty() {
        return Err(AppError::invalid("会话标识不能为空"));
    }
    validate_evidence_scope(conn, conversation_id, project_id)
}

/// Validates run ownership against a conversation/project scope. Run get/list/
/// cancel/synthesize all funnel through this guard so another conversation or project can
/// never read, cancel, or synthesize a compare run it does not own. A missing or blank
/// conversation scope is always rejected instead of bypassing the ownership check.
fn validate_compare_run_scope(
    conn: &Connection,
    run: &ParallelCompareRun,
    conversation_id: Option<&str>,
    project_id: Option<&str>,
) -> AppResult<()> {
    let Some(expected_conv) = conversation_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err(AppError::invalid("并行比较必须限定当前会话"));
    };
    if expected_conv != run.conversation_id {
        return Err(AppError::not_found("并行比较不属于当前会话或项目"));
    }
    validate_conversation_scope(conn, expected_conv, project_id)
}

fn release_compare_reservation(state: &AppState, compare_id: &str, terminal_status: Option<&str>) {
    if let Ok(conn) = state.db.lock() {
        let now = repo::now_ms();
        let _ = conn.execute(
            "UPDATE parallel_compare_runs
             SET reserved_tokens = 0,
                 status = CASE
                     WHEN status IN ('completed', 'cancelled') THEN status
                     ELSE COALESCE(?1, status)
                 END,
                 updated_at = ?2
             WHERE id = ?3",
            params![terminal_status, now, compare_id],
        );
    }
}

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
    let any_success = merged
        .iter()
        .any(|b| b.status == "done" && b.content.as_deref().is_some_and(|c| !c.trim().is_empty()));
    let cancelled = cancel.is_cancelled();
    // Unified terminal convergence: cancelled -> cancelled; all branches failed -> failed with
    // reservation released; otherwise awaiting synthesis keeps the synthesis reservation.
    let (next_status, release_reserved) = if cancelled {
        ("cancelled", true)
    } else if any_success {
        ("awaiting_synthesis", false)
    } else {
        ("failed", true)
    };
    if let Ok(conn) = state.db.lock() {
        let now = repo::now_ms();
        let _ = conn.execute(
            "UPDATE parallel_compare_runs
             SET branches_json = ?1, used_tokens = ?2, updated_at = ?3,
                 status = CASE WHEN status IN ('completed', 'cancelled') THEN status ELSE ?4 END,
                 reserved_tokens = CASE WHEN status = 'completed' THEN reserved_tokens
                                        WHEN ?5 = 1 THEN 0
                                        ELSE reserved_tokens END
             WHERE id = ?6",
            params![
                serde_json::to_string(&merged).unwrap_or_else(|_| "[]".into()),
                used as i64,
                now,
                next_status,
                if release_reserved { 1i64 } else { 0i64 },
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
    project_id: Option<String>,
) -> AppResult<ParallelCompareRun> {
    if model_ids.len() < 2 {
        return Err(AppError::invalid("并行比较至少需要选择 2 个模型"));
    }
    let conversation_for_task = conversation_id.clone();

    let (id, prompt_text, adapter_targets, initial_branches) = {
        let conn = lock_db(&state)?;
        validate_conversation_scope(&conn, &conversation_id, project_id.as_deref())?;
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

        // If every branch failed target resolution (or there are no runnable targets), the run
        // must still converge to a terminal state and release its reservation immediately.
        let any_runnable = !targets.is_empty();
        let any_success = branches
            .iter()
            .any(|b| b.status == "done" && b.content.as_deref().is_some_and(|c| !c.trim().is_empty()));
        let (initial_status, initial_reserved) = if any_runnable {
            ("running", required as i64)
        } else if any_success {
            ("awaiting_synthesis", required as i64)
        } else {
            ("failed", 0i64)
        };
        conn.execute(
            "INSERT INTO parallel_compare_runs
             (id, conversation_id, run_ids_json, budget_tokens, reserved_tokens, used_tokens, synthesis_id, status, branches_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, NULL, ?6, ?7, ?8, ?8)",
            params![
                id,
                conversation_id,
                serde_json::to_string(&run_ids)?,
                budget_tokens as i64,
                initial_reserved,
                initial_status,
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

pub(crate) fn compare_run_get_scoped(
    conn: &Connection,
    compare_id: &str,
    conversation_id: Option<&str>,
    project_id: Option<&str>,
) -> AppResult<ParallelCompareRun> {
    let run = read_compare_run(conn, compare_id)?;
    validate_compare_run_scope(conn, &run, conversation_id, project_id)?;
    Ok(run)
}

pub(crate) fn compare_run_list_scoped(
    conn: &Connection,
    conversation_id: &str,
    project_id: Option<&str>,
) -> AppResult<Vec<ParallelCompareRun>> {
    validate_conversation_scope(conn, conversation_id, project_id)?;
    let mut stmt = conn.prepare(
        "SELECT id FROM parallel_compare_runs
         WHERE conversation_id = ?1
         ORDER BY created_at DESC, id DESC",
    )?;
    let ids: Vec<String> = stmt
        .query_map([conversation_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    ids.iter()
        .map(|id| read_compare_run(conn, id))
        .collect()
}

/// D02: Query a parallel compare run (including background branches once they settle).
#[tauri::command]
pub fn compare_run_get(
    state: State<'_, AppState>,
    compare_id: String,
    conversation_id: Option<String>,
    project_id: Option<String>,
) -> AppResult<ParallelCompareRun> {
    let conn = lock_db(&state)?;
    compare_run_get_scoped(
        &conn,
        &compare_id,
        conversation_id.as_deref(),
        project_id.as_deref(),
    )
}

/// D02: List compare runs for a conversation so background results remain recoverable.
#[tauri::command]
pub fn compare_run_list(
    state: State<'_, AppState>,
    conversation_id: String,
    project_id: Option<String>,
) -> AppResult<Vec<ParallelCompareRun>> {
    let conn = lock_db(&state)?;
    compare_run_list_scoped(&conn, &conversation_id, project_id.as_deref())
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
    let result =
        synthesize_compare_run_guarded(state, compare_id, synthesis_tokens, &inflight_key, &cancel)
            .await;
    if result.is_err() {
        // Synthesis failure must never leak the reservation or leave the run stuck running.
        release_compare_reservation(state, compare_id, Some("failed"));
    }
    result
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
    // Pre-flight reserve: a zero/missing synthesis token hint still reserves a conservative
    // estimate so `synthesis_tokens=Some(0)` cannot bypass the budget before streaming.
    let requested_synth = synthesis_tokens.unwrap_or(500);
    let reserved_synth_estimate = if requested_synth == 0 {
        500
    } else {
        requested_synth
    };
    if branch_usage.saturating_add(reserved_synth_estimate) > run.budget {
        return Err(AppError::invalid("包含综合阶段的总用量已超出预算上限"));
    }
    let mut synth_usage = reserved_synth_estimate;
    let mut synth_usage_observed = false;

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
                    synth_usage_observed = true;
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

    // Missing Usage falls back to a conservative estimate from output bytes so a zero hint or
    // silent provider cannot bypass the synthesis budget.
    if !synth_usage_observed {
        synth_usage = ((synthesized_text.len() as u64).saturating_add(3) / 4).max(1);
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
    let tx = conn.unchecked_transaction()?;
    let current_status: String = tx.query_row(
        "SELECT status FROM parallel_compare_runs WHERE id = ?1",
        [compare_id],
        |r| r.get(0),
    )?;
    if current_status == "cancelled" {
        drop(tx);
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
        let existing = read_compare_run(&tx, compare_id)?;
        if existing.synthesis_id.is_some() {
            drop(tx);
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
    let synth_msg = repo::message::insert(
        &tx,
        &run.conversation_id,
        crate::contract::MessageRole::Assistant,
        &synthesized_text,
        crate::contract::MessageStatus::Done,
        Some(&first_model_id),
    )?;
    let now = repo::now_ms();
    let updated = tx.execute(
        "UPDATE parallel_compare_runs
         SET branches_json = ?1, used_tokens = ?2, reserved_tokens = 0, synthesis_id = ?3, status = 'completed', updated_at = ?4
         WHERE id = ?5 AND status NOT IN ('completed', 'cancelled')",
        params![
            serde_json::to_string(&run.branches)?,
            total_usage as i64,
            synth_msg.id,
            now,
            compare_id,
        ],
    )?;
    if updated == 0 {
        drop(tx);
        let latest = read_compare_run(&conn, compare_id)?;
        if latest.status == "completed" && latest.synthesis_id.is_some() {
            return Ok(latest);
        }
        return Err(AppError::invalid("并行比较已取消或已完成，未写入重复综合结果"));
    }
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
    conversation_id: Option<String>,
    project_id: Option<String>,
) -> AppResult<ParallelCompareRun> {
    {
        let conn = lock_db(&state)?;
        let _ = compare_run_get_scoped(
            &conn,
            &compare_id,
            conversation_id.as_deref(),
            project_id.as_deref(),
        )?;
    }
    synthesize_compare_run_inner(&state, &compare_id, branch_results, synthesis_tokens).await
}

#[allow(dead_code)]
pub(crate) fn compare_run_cancel_inner(
    state: &AppState,
    compare_id: &str,
) -> AppResult<ParallelCompareRun> {
    // Unscoped cancellation is always rejected by the ownership guard (missing conversation scope).
    compare_run_cancel_scoped_inner(state, compare_id, None, None)
}

pub(crate) fn compare_run_cancel_scoped_inner(
    state: &AppState,
    compare_id: &str,
    conversation_id: Option<&str>,
    project_id: Option<&str>,
) -> AppResult<ParallelCompareRun> {
    {
        let conn = lock_db(state)?;
        let run = compare_run_get_scoped(&conn, compare_id, conversation_id, project_id)?;
        // Cancellation must never overwrite an already completed (or already cancelled) run.
        if run.status == "completed" || run.synthesis_id.is_some() {
            return Ok(run);
        }
        if run.status == "cancelled" {
            return Ok(run);
        }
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
         WHERE id = ?2 AND status NOT IN ('completed', 'cancelled') AND synthesis_id IS NULL",
        params![now, compare_id],
    )?;
    read_compare_run(&conn, compare_id)
}

#[tauri::command]
pub fn compare_run_cancel(
    state: State<'_, AppState>,
    compare_id: String,
    conversation_id: Option<String>,
    project_id: Option<String>,
) -> AppResult<ParallelCompareRun> {
    compare_run_cancel_scoped_inner(
        &state,
        &compare_id,
        conversation_id.as_deref(),
        project_id.as_deref(),
    )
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

/// Validates that every supplied entity scope (message/artifact/binding/version) belongs to
/// the resolved conversation. Prevents cross-conversation quote location even when the caller
/// passes a valid conversation_id alongside an entity from a different conversation.
fn validate_evidence_entities(
    conn: &Connection,
    conversation_id: &str,
    binding_id: Option<&str>,
    message_id: Option<&str>,
    artifact_id: Option<&str>,
    version_id: Option<&str>,
) -> AppResult<()> {
    if let Some(mid) = message_id {
        let conv: Option<String> = conn
            .query_row(
                "SELECT conversation_id FROM messages WHERE id = ?1",
                [mid],
                |r| r.get(0),
            )
            .optional()?;
        match conv {
            Some(cid) if cid == conversation_id => {}
            Some(_) => return Err(AppError::not_found("消息不属于当前会话")),
            None => return Err(AppError::not_found("消息不存在或无权访问")),
        }
    }
    if let Some(aid) = artifact_id {
        let conv: Option<String> = conn
            .query_row(
                "SELECT conversation_id FROM artifacts WHERE id = ?1",
                [aid],
                |r| r.get(0),
            )
            .optional()?;
        match conv {
            Some(cid) if cid == conversation_id => {}
            Some(_) => return Err(AppError::not_found("作品不属于当前会话")),
            None => return Err(AppError::not_found("作品不存在或无权访问")),
        }
        if let Some(vid) = version_id {
            let exists: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM artifact_versions WHERE id = ?1 AND artifact_id = ?2)",
                params![vid, aid],
                |r| r.get(0),
            )?;
            if !exists {
                return Err(AppError::not_found("作品版本不属于当前作品"));
            }
        }
    } else if let Some(vid) = version_id {
        let artifact: Option<String> = conn
            .query_row(
                "SELECT artifact_id FROM artifact_versions WHERE id = ?1",
                [vid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(aid) = artifact else {
            return Err(AppError::not_found("作品版本不存在或无权访问"));
        };
        validate_evidence_entities(conn, conversation_id, None, None, Some(&aid), None)?;
    }
    if let Some(bid) = binding_id {
        // An explicit binding is authoritative: verify the binding exists and belongs to the
        // conversation, without requiring it to match any other supplied entity filter (those
        // entities were already validated above against the same conversation).
        let msg_conv: Option<String> = conn
            .query_row(
                "SELECT m.conversation_id
                 FROM message_sources ms
                 JOIN messages m ON m.id = ms.message_id
                 WHERE ms.id = ?1",
                [bid],
                |r| r.get(0),
            )
            .optional()?;
        let art_conv: Option<String> = conn
            .query_row(
                "SELECT a.conversation_id
                 FROM artifact_version_sources avs
                 JOIN artifacts a ON a.id = avs.artifact_id
                 WHERE avs.id = ?1",
                [bid],
                |r| r.get(0),
            )
            .optional()?;
        let conv = match (msg_conv, art_conv) {
            (Some(c), _) => c,
            (None, Some(c)) => c,
            (None, None) => {
                return Err(AppError::not_found("来源绑定不存在或无权访问"));
            }
        };
        if conv != conversation_id {
            return Err(AppError::not_found("来源绑定不属于当前会话"));
        }
    }
    Ok(())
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
    validate_evidence_entities(
        conn,
        &conversation,
        binding_id,
        message_id,
        artifact_id,
        version_id,
    )?;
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

/// D05: Creates a refreshed snapshot by copying provenance columns from the old snapshot
/// (published_at, provider metadata, query_text, batch/run ids, asset fields, locator, warnings,
/// duplicate/republication links) while updating id/retrieved_at/snippet/created_at and assigning
/// a brand-new origin_key so idempotent snapshot insertion never resolves back to the old row.
pub(crate) fn create_refreshed_snapshot(
    conn: &Connection,
    old_snapshot_id: &str,
    next_text: &str,
    now: i64,
) -> AppResult<String> {
    let new_id = repo::new_id();
    let new_origin_key = format!("refresh:{old_snapshot_id}:{new_id}");
    let inserted = conn.execute(
        "INSERT INTO source_snapshots
         (id, kind, origin_key, title, safe_url, canonical_url, domain, retrieved_at,
          published_at, provider_id, provider_display_name, provider_kind, batch_id, run_id,
          query_text, snippet, snippet_basis, supports_facts, asset_id, asset_sha256,
          asset_name, locator_json, warnings_json, duplicate_of_source_id,
          republication_of_source_id, created_at)
         SELECT ?1, kind, ?5, title, safe_url, canonical_url, domain, ?2,
                published_at, provider_id, provider_display_name, provider_kind, batch_id, run_id,
                query_text, ?3, snippet_basis, supports_facts, asset_id, asset_sha256,
                asset_name, locator_json, warnings_json, duplicate_of_source_id,
                republication_of_source_id, ?2
         FROM source_snapshots WHERE id = ?4",
        params![new_id, now, next_text, old_snapshot_id, new_origin_key],
    )?;
    if inserted == 0 {
        return Err(AppError::not_found("旧来源快照不存在"));
    }
    Ok(new_id)
}

/// Validates that a refresh binding actually exists and is currently bound to the supplied
/// old snapshot (and, when given, belongs to `conversation_id`).
pub(crate) fn validate_refresh_binding_scope(
    conn: &Connection,
    binding_id: &str,
    old_snapshot_id: &str,
    conversation_id: Option<&str>,
) -> AppResult<()> {
    if let Some(cid) = conversation_id.map(str::trim).filter(|s| !s.is_empty()) {
        validate_conversation_scope(conn, cid, None)?;
    }
    let msg_row: Option<(String, String)> = conn
        .query_row(
            "SELECT ms.source_id, m.conversation_id
             FROM message_sources ms
             JOIN messages m ON m.id = ms.message_id
             WHERE ms.id = ?1",
            [binding_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let art_row: Option<(String, String)> = conn
        .query_row(
            "SELECT avs.source_id, a.conversation_id
             FROM artifact_version_sources avs
             JOIN artifacts a ON a.id = avs.artifact_id
             WHERE avs.id = ?1",
            [binding_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (source_id, owner_conv) = match (msg_row, art_row) {
        (Some((sid, cid)), _) => (sid, cid),
        (None, Some((sid, cid))) => (sid, cid),
        (None, None) => {
            return Err(AppError::not_found("来源绑定不存在或无权访问"));
        }
    };
    if source_id != old_snapshot_id {
        return Err(AppError::invalid("来源绑定当前快照与旧快照不一致，无法刷新"));
    }
    if let Some(cid) = conversation_id.map(str::trim).filter(|s| !s.is_empty()) {
        if owner_conv != cid {
            return Err(AppError::not_found("来源绑定不属于当前会话"));
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn source_snapshot_refresh(
    state: State<'_, AppState>,
    binding_id: String,
    old_snapshot_id: String,
    fetched_content: Option<String>,
    conversation_id: Option<String>,
) -> AppResult<SourceRefreshPreview> {
    let (old_snippet, safe_url, offline_blocked) = {
        let conn = lock_db(&state)?;
        validate_refresh_binding_scope(
            &conn,
            &binding_id,
            &old_snapshot_id,
            conversation_id.as_deref(),
        )?;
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
    let tx = conn.unchecked_transaction()?;
    let row: Option<(String, String, Option<String>, String, String, i64, i64, i64)> = tx
        .query_row(
            "SELECT binding_id, old_snapshot_id, new_snapshot_id, new_hash, diff_json, changed, offline_fallback, confirmed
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
                    r.get(7)?,
                ))
            },
        )
        .optional()?;
    let (
        binding_id,
        old_snapshot_id,
        new_snapshot_id,
        new_hash,
        diff_raw,
        changed_i,
        offline_i,
        already_confirmed,
    ) = row.ok_or_else(|| AppError::not_found("刷新记录不存在"))?;

    if confirm {
        if already_confirmed != 0 {
            return Err(AppError::invalid("该刷新记录已确认过，禁止重放换绑"));
        }
        let new_sid = new_snapshot_id
            .as_deref()
            .ok_or_else(|| AppError::invalid("该刷新记录无新版本快照可供换绑"))?;
        // Guarded update: the binding must still point at old_snapshot_id. A replayed or stale
        // confirmation against an already re-bound snapshot must fail atomically.
        let mut updated = tx.execute(
            "UPDATE message_sources SET source_id = ?1 WHERE id = ?2 AND source_id = ?3",
            params![new_sid, binding_id, old_snapshot_id],
        )?;
        if updated == 0 {
            updated += tx.execute(
                "UPDATE artifact_version_sources SET source_id = ?1 WHERE id = ?2 AND source_id = ?3",
                params![new_sid, binding_id, old_snapshot_id],
            )?;
        }
        if updated == 0 {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM message_sources WHERE id = ?1)
                     OR EXISTS(SELECT 1 FROM artifact_version_sources WHERE id = ?1)",
                [&binding_id],
                |r| r.get(0),
            )?;
            if exists {
                return Err(AppError::invalid(
                    "来源绑定已被换绑或指向其他快照，无法应用旧确认",
                ));
            }
            return Err(AppError::not_found(format!(
                "未找到可更新的来源绑定记录：{binding_id}"
            )));
        }
        let marked = tx.execute(
            "UPDATE source_refresh_records SET confirmed = 1 WHERE id = ?1 AND confirmed = 0",
            [refresh_id],
        )?;
        if marked == 0 {
            return Err(AppError::invalid("该刷新记录已确认过，禁止重放换绑"));
        }
    }
    tx.commit()?;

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

#[cfg(test)]
mod q02r5_d0x_tests {
    use super::*;
    use crate::repo::test_conn;
    use std::sync::Arc;

    fn make_state() -> crate::AppState {
        let conn = test_conn();
        let creds = Arc::new(crate::contract::InMemoryCredentialStore::new());
        crate::AppState::new(conn, creds)
    }

    #[test]
    fn q02r5_04_compare_commands_registered_and_scoped_ownership_enforced() {
        let lib_src = include_str!("../lib.rs");
        assert!(lib_src.contains("commands::workspace_d::compare_run_get"));
        assert!(lib_src.contains("commands::workspace_d::compare_run_list"));

        let state = make_state();
        let conn = state.db.lock().unwrap();
        for pid in ["proj-a", "proj-b"] {
            conn.execute(
                "INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at)
                 VALUES (?1, ?1, '', 'folder', 0, 1, 1)",
                [pid],
            )
            .unwrap();
        }
        let conv_a = repo::conversation::create(&conn, "A").unwrap();
        let conv_b = repo::conversation::create(&conn, "B").unwrap();
        conn.execute("UPDATE conversations SET project_id = 'proj-a' WHERE id = ?1", [&conv_a.id]).unwrap();
        conn.execute("UPDATE conversations SET project_id = 'proj-b' WHERE id = ?1", [&conv_b.id]).unwrap();
        let run_a = repo::new_id();
        conn.execute(
            "INSERT INTO parallel_compare_runs (id, conversation_id, run_ids_json, budget_tokens, reserved_tokens, used_tokens, synthesis_id, status, branches_json, created_at, updated_at)
             VALUES (?1, ?2, '[]', 1000, 0, 10, 'synth-done', 'completed', '[]', 1, 1)",
            params![&run_a, &conv_a.id],
        ).unwrap();

        // Cross-conversation / cross-project access must be rejected.
        assert!(compare_run_get_scoped(&conn, &run_a, Some(&conv_b.id), None).is_err());
        assert!(compare_run_get_scoped(&conn, &run_a, Some(&conv_a.id), Some("proj-b")).is_err());
        assert!(compare_run_get_scoped(&conn, &run_a, Some(&conv_a.id), Some("proj-a")).is_ok());
        assert!(compare_run_list_scoped(&conn, &conv_a.id, Some("proj-b")).is_err());
        assert!(compare_run_list_scoped(&conn, &conv_b.id, None).unwrap().is_empty());

        // Cancelling an already completed run must never overwrite completed.
        drop(conn);
        let cancelled = compare_run_cancel_scoped_inner(&state, &run_a, Some(&conv_a.id), None).unwrap();
        assert_eq!(cancelled.status, "completed");
        assert_eq!(cancelled.synthesis_id.as_deref(), Some("synth-done"));
        let conn = state.db.lock().unwrap();
        let status: String = conn
            .query_row("SELECT status FROM parallel_compare_runs WHERE id = ?1", [&run_a], |r| r.get(0))
            .unwrap();
        assert_eq!(status, "completed");
        // Cross-conversation cancel is rejected too.
        drop(conn);
        assert!(compare_run_cancel_scoped_inner(&state, &run_a, Some(&conv_b.id), None).is_err());
    }

    #[tokio::test]
    async fn q02r5_04_empty_branches_and_synthesis_failures_converge_and_release_reservation() {
        let state = make_state();
        let (conv_id, run_id) = {
            let conn = state.db.lock().unwrap();
            let conv = repo::conversation::create(&conn, "D02-empty").unwrap();
            let run_id = repo::new_id();
            conn.execute(
                "INSERT INTO parallel_compare_runs (id, conversation_id, run_ids_json, budget_tokens, reserved_tokens, used_tokens, synthesis_id, status, branches_json, created_at, updated_at)
                 VALUES (?1, ?2, '[\"r1\",\"r2\"]', 1000, 900, 0, NULL, 'running', ?3, 1, 1)",
                params![
                    &run_id,
                    &conv.id,
                    serde_json::to_string(&vec![
                        ParallelCompareBranch { run_id: "r1".into(), model_id: "m1".into(), status: "failed".into(), content: None, usage_tokens: 0, error: Some("no key".into()) },
                        ParallelCompareBranch { run_id: "r2".into(), model_id: "m2".into(), status: "failed".into(), content: None, usage_tokens: 0, error: Some("disabled".into()) },
                    ]).unwrap()
                ],
            ).unwrap();
            (conv.id, run_id)
        };
        let branches = vec![
            ParallelCompareBranch { run_id: "r1".into(), model_id: "m1".into(), status: "failed".into(), content: None, usage_tokens: 0, error: Some("no key".into()) },
            ParallelCompareBranch { run_id: "r2".into(), model_id: "m2".into(), status: "failed".into(), content: None, usage_tokens: 0, error: Some("disabled".into()) },
        ];
        finish_compare_branches(
            &state,
            &run_id,
            &conv_id,
            "prompt",
            vec![],
            branches,
            tokio_util::sync::CancellationToken::new(),
        )
        .await;
        {
            let conn = state.db.lock().unwrap();
            let run = read_compare_run(&conn, &run_id).unwrap();
            assert_eq!(run.status, "failed");
            assert_eq!(run.reserved, 0);
        }

        // Synthesis failure (unknown/missing provider credentials) releases the reservation.
        let run2 = repo::new_id();
        {
            let conn = state.db.lock().unwrap();
            let branches_json = serde_json::to_string(&vec![ParallelCompareBranch {
                run_id: "b".into(),
                model_id: "missing-model".into(),
                status: "done".into(),
                content: Some("ok".into()),
                usage_tokens: 10,
                error: None,
            }])
            .unwrap();
            conn.execute(
                "INSERT INTO parallel_compare_runs (id, conversation_id, run_ids_json, budget_tokens, reserved_tokens, used_tokens, synthesis_id, status, branches_json, created_at, updated_at)
                 VALUES (?1, ?2, '[\"b\"]', 500, 400, 10, NULL, 'awaiting_synthesis', ?3, 1, 1)",
                params![&run2, &conv_id, branches_json],
            ).unwrap();
        }
        assert!(synthesize_compare_run_inner(&state, &run2, vec![], Some(100)).await.is_err());
        {
            let conn = state.db.lock().unwrap();
            let run = read_compare_run(&conn, &run2).unwrap();
            assert_eq!(run.reserved, 0, "synthesis failure must release reserved tokens");
            assert_ne!(run.status, "running");
        }
    }

    #[tokio::test]
    async fn q02r5_04_zero_synthesis_hint_without_usage_uses_estimate_and_enforces_budget() {
        use axum::{http::{header, StatusCode}, response::IntoResponse, routing::post, Router};
        let app = Router::new().route(
            "/v1/chat/completions",
            post(|| async {
                (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/event-stream")],
                    "data: {\"choices\":[{\"delta\":{\"content\":\"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"}}]}\n\ndata: [DONE]\n\n",
                )
                    .into_response()
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let state = make_state();
        let (run_id, conv_id) = {
            let conn = state.db.lock().unwrap();
            let conv = repo::conversation::create(&conn, "budget").unwrap();
            let prov = repo::provider::create(
                &conn,
                &crate::contract::NewProvider {
                    name: "Loopback".into(),
                    protocol: crate::contract::Protocol::OpenAiChat,
                    base_url: format!("http://{addr}/v1"),
                    preset_id: None,
                    api_key: None,
                    auth_mode: None,
                },
            ).unwrap();
            state.creds.set(&prov.id, "sk-test").unwrap();
            let model = repo::model::add(&conn, &prov.id, "m-no-usage", "M").unwrap();
            let run_id = repo::new_id();
            let branches_json = serde_json::to_string(&vec![ParallelCompareBranch {
                run_id: "b".into(),
                model_id: model.id.clone(),
                status: "done".into(),
                content: Some("branch".into()),
                usage_tokens: 100,
                error: None,
            }]).unwrap();
            // Budget only allows 10 more tokens after branch usage; model output is 80 chars
            // (>= 20 tokens conservative estimate) and has no Usage chunk.
            conn.execute(
                "INSERT INTO parallel_compare_runs (id, conversation_id, run_ids_json, budget_tokens, reserved_tokens, used_tokens, synthesis_id, status, branches_json, created_at, updated_at)
                 VALUES (?1, ?2, '[\"b\"]', 110, 200, 100, NULL, 'awaiting_synthesis', ?3, 1, 1)",
                params![&run_id, &conv.id, branches_json],
            ).unwrap();
            (run_id, conv.id)
        };
        let err = synthesize_compare_run_inner(&state, &run_id, vec![], Some(0))
            .await
            .expect_err("zero synthesis hint must not bypass budget when usage is missing");
        assert!(err.message.contains("预算"), "unexpected error: {}", err.message);
        {
            let conn = state.db.lock().unwrap();
            let run = read_compare_run(&conn, &run_id).unwrap();
            assert_eq!(run.reserved, 0);
            assert_eq!(run.status, "failed");
            let _ = conv_id;
        }
        server.abort();
    }

    #[test]
    fn q02r5_06_refresh_scope_replay_and_new_origin_key() {
        let conn = test_conn();
        let conv_a = repo::conversation::create(&conn, "A").unwrap();
        let conv_b = repo::conversation::create(&conn, "B").unwrap();
        let msg_a = repo::message::insert(&conn, &conv_a.id, crate::contract::MessageRole::Assistant, "答案A", crate::contract::MessageStatus::Done, None).unwrap();
        let old_sid = repo::new_id();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, origin_key, title, safe_url, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES (?1, 'web', 'origin-old', '旧', 'https://example.com/a', 100, '旧文本原文', 'searchSnippet', 1, 100)",
            [&old_sid],
        ).unwrap();
        let binding_a = repo::new_id();
        conn.execute(
            "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, position, created_at)
             VALUES (?1, ?2, ?3, 'A1', 'manual', 0, 100)",
            params![&binding_a, &msg_a.id, &old_sid],
        ).unwrap();

        // Binding must belong to the conversation and currently point at old snapshot.
        assert!(validate_refresh_binding_scope(&conn, &binding_a, &old_sid, Some(&conv_a.id)).is_ok());
        assert!(validate_refresh_binding_scope(&conn, &binding_a, &old_sid, Some(&conv_b.id)).is_err());
        assert!(validate_refresh_binding_scope(&conn, &binding_a, "other-snap", Some(&conv_a.id)).is_err());
        assert!(validate_refresh_binding_scope(&conn, &binding_a, &old_sid, None).is_ok());

        // Refreshed snapshot must get a brand-new origin_key (never copy old origin_key).
        let new_sid = create_refreshed_snapshot(&conn, &old_sid, "新文本原文", 200).unwrap();
        let old_origin: String = conn.query_row("SELECT origin_key FROM source_snapshots WHERE id = ?1", [&old_sid], |r| r.get(0)).unwrap();
        let new_origin: Option<String> = conn.query_row("SELECT origin_key FROM source_snapshots WHERE id = ?1", [&new_sid], |r| r.get(0)).unwrap();
        assert_eq!(old_origin, "origin-old");
        assert!(new_origin.is_some());
        assert_ne!(new_origin.as_deref(), Some(old_origin.as_str()));

        let refresh_id = repo::new_id();
        conn.execute(
            "INSERT INTO source_refresh_records (id, binding_id, old_snapshot_id, new_snapshot_id, old_hash, new_hash, diff_json, changed, offline_fallback, confirmed, created_at)
             VALUES (?1, ?2, ?3, ?4, 'h1', 'h2', '[]', 1, 0, 0, 200)",
            params![&refresh_id, &binding_a, &old_sid, &new_sid],
        ).unwrap();
        let confirmed = source_binding_confirm_update_inner(&conn, &refresh_id, true).unwrap();
        assert!(confirmed.confirmed);
        let bound: String = conn.query_row("SELECT source_id FROM message_sources WHERE id = ?1", [&binding_a], |r| r.get(0)).unwrap();
        assert_eq!(bound, new_sid);
        // Replay confirm must fail and must not alter the already confirmed record.
        assert!(source_binding_confirm_update_inner(&conn, &refresh_id, true).is_err());

        // Old/stale confirmation for another refresh record referencing old snapshot must fail
        // because binding no longer points at old_snapshot.
        let refresh2 = repo::new_id();
        conn.execute(
            "INSERT INTO source_refresh_records (id, binding_id, old_snapshot_id, new_snapshot_id, old_hash, new_hash, diff_json, changed, offline_fallback, confirmed, created_at)
             VALUES (?1, ?2, ?3, 'another-snap', 'h1', 'h3', '[]', 1, 0, 0, 300)",
            params![&refresh2, &binding_a, &old_sid],
        ).unwrap();
        assert!(source_binding_confirm_update_inner(&conn, &refresh2, true).is_err());
        let bound_after: String = conn.query_row("SELECT source_id FROM message_sources WHERE id = ?1", [&binding_a], |r| r.get(0)).unwrap();
        assert_eq!(bound_after, new_sid);

        // D04: quote location must reject cross-conversation scope even when a valid conv id is given.
        assert!(evidence_locate_quote_inner(
            &conn,
            &old_sid,
            "旧文本",
            Some(&conv_b.id),
            None,
            Some(&binding_a),
            None,
            None,
            None,
        ).is_err());
        let located = evidence_locate_quote_inner(
            &conn,
            &old_sid,
            "旧文本",
            Some(&conv_a.id),
            None,
            Some(&binding_a),
            None,
            None,
            None,
        );
        // Binding was rebound to new_sid, so locating old snapshot with explicit binding must fail.
        assert!(located.is_err());
    }
}

#[cfg(test)]
mod q02r6_tests {
    use super::*;
    use crate::repo::test_conn;

    fn insert_snapshot(conn: &Connection, id: &str, snippet: &str) {
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES (?1, 'web', ?2, 'https://example.invalid/src', 100, ?3, 'searchSnippet', 1, 100)",
            params![id, format!("Source {id}"), snippet],
        )
        .unwrap();
    }

    fn insert_message(conn: &Connection, conversation_id: &str, content: &str) -> String {
        repo::message::insert(
            conn,
            conversation_id,
            crate::contract::MessageRole::Assistant,
            content,
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap()
        .id
    }

    fn insert_artifact_with_version(
        conn: &Connection,
        conversation_id: &str,
        title: &str,
    ) -> (String, String) {
        let artifact_id = repo::new_id();
        let version_id = repo::new_id();
        let now = repo::now_ms();
        conn.execute(
            "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
             VALUES (?1, ?2, 'markdown', ?3, NULL, ?4, ?4)",
            params![&artifact_id, conversation_id, title, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact_versions (id, artifact_id, source, content, created_at)
             VALUES (?1, ?2, 'agent', 'body', ?3)",
            params![&version_id, &artifact_id, now],
        )
        .unwrap();
        conn.execute(
            "UPDATE artifacts SET current_version_id = ?1 WHERE id = ?2",
            params![&version_id, &artifact_id],
        )
        .unwrap();
        (artifact_id, version_id)
    }

    fn bind_message_source(
        conn: &Connection,
        message_id: &str,
        snapshot_id: &str,
        local_label: &str,
    ) -> String {
        let binding_id = repo::new_id();
        conn.execute(
            "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, position, created_at)
             VALUES (?1, ?2, ?3, ?4, 'manual', 0, 100)",
            params![&binding_id, message_id, snapshot_id, local_label],
        )
        .unwrap();
        binding_id
    }

    fn bind_artifact_source(
        conn: &Connection,
        artifact_id: &str,
        version_id: &str,
        snapshot_id: &str,
        local_label: &str,
    ) -> String {
        let binding_id = repo::new_id();
        conn.execute(
            "INSERT INTO artifact_version_sources (id, artifact_id, version_id, source_id, local_label, label_group, position, verification_status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'manual', 0, 'verified', 100)",
            params![&binding_id, artifact_id, version_id, snapshot_id, local_label],
        )
        .unwrap();
        binding_id
    }

    #[test]
    fn q02r6_01_locate_supports_combined_scope_and_authoritative_binding() {
        let conn = test_conn();
        let conv = repo::conversation::create(&conn, "d04-q02r6").unwrap();
        let older_msg = insert_message(&conn, &conv.id, "older answer [A1]");
        let latest_msg = insert_message(&conn, &conv.id, "latest answer [A1]");
        let (artifact_a, version_a) =
            insert_artifact_with_version(&conn, &conv.id, "Active Artifact");
        let (artifact_b, version_b) =
            insert_artifact_with_version(&conn, &conv.id, "Other Artifact");

        let msg_snap = repo::new_id();
        insert_snapshot(&conn, &msg_snap, "message bound quote");
        let msg_binding = bind_message_source(&conn, &latest_msg, &msg_snap, "M1");

        let art_snap = repo::new_id();
        insert_snapshot(&conn, &art_snap, "artifact bound quote");
        let art_binding =
            bind_artifact_source(&conn, &artifact_a, &version_a, &art_snap, "A1");

        // Combined latest messageId + active artifactId/versionId succeeds for either category.
        let located_msg = evidence_locate_quote_inner(
            &conn,
            &msg_snap,
            "message bound quote",
            Some(&conv.id),
            None,
            None,
            Some(&latest_msg),
            Some(&artifact_a),
            Some(&version_a),
        )
        .unwrap();
        assert_eq!(located_msg.quote, "message bound quote");
        let located_art = evidence_locate_quote_inner(
            &conn,
            &art_snap,
            "artifact bound quote",
            Some(&conv.id),
            None,
            None,
            Some(&latest_msg),
            Some(&artifact_a),
            Some(&version_a),
        )
        .unwrap();
        assert_eq!(located_art.quote, "artifact bound quote");

        // Older message binding with a newer (latest) messageId succeeds once bindingId is supplied.
        let older_snap = repo::new_id();
        insert_snapshot(&conn, &older_snap, "older bound quote");
        let older_binding = bind_message_source(&conn, &older_msg, &older_snap, "O1");
        assert!(evidence_locate_quote_inner(
            &conn,
            &older_snap,
            "older bound quote",
            Some(&conv.id),
            None,
            Some(&older_binding),
            Some(&latest_msg),
            Some(&artifact_a),
            Some(&version_a),
        )
        .is_ok());
        // Without bindingId, latest message + active artifact filter does not match older binding.
        assert!(evidence_locate_quote_inner(
            &conn,
            &older_snap,
            "older bound quote",
            Some(&conv.id),
            None,
            None,
            Some(&latest_msg),
            Some(&artifact_a),
            Some(&version_a),
        )
        .is_err());

        // BindingId is authoritative even with conflicting same-conversation entity filters.
        assert!(evidence_locate_quote_inner(
            &conn,
            &msg_snap,
            "message bound quote",
            Some(&conv.id),
            None,
            Some(&msg_binding),
            Some(&older_msg),
            Some(&artifact_b),
            Some(&version_b),
        )
        .is_ok());
        assert!(evidence_locate_quote_inner(
            &conn,
            &art_snap,
            "artifact bound quote",
            Some(&conv.id),
            None,
            Some(&art_binding),
            Some(&older_msg),
            Some(&artifact_b),
            Some(&version_b),
        )
        .is_ok());

        // BindingId for a different snapshot still fails.
        assert!(evidence_locate_quote_inner(
            &conn,
            &msg_snap,
            "message bound quote",
            Some(&conv.id),
            None,
            Some(&art_binding),
            Some(&latest_msg),
            Some(&artifact_a),
            Some(&version_a),
        )
        .is_err());
    }

    #[test]
    fn q02r6_01_locate_rejects_cross_conversation_and_unbound_with_entity_filter() {
        let conn = test_conn();
        let conv_a = repo::conversation::create(&conn, "conv-a").unwrap();
        let conv_b = repo::conversation::create(&conn, "conv-b").unwrap();
        let msg_a = insert_message(&conn, &conv_a.id, "a");
        let msg_b = insert_message(&conn, &conv_b.id, "b");
        let (art_a, ver_a) = insert_artifact_with_version(&conn, &conv_a.id, "Art A");
        let (art_b, ver_b) = insert_artifact_with_version(&conn, &conv_b.id, "Art B");
        let snap_b = repo::new_id();
        insert_snapshot(&conn, &snap_b, "secret b quote");
        let binding_msg_b = bind_message_source(&conn, &msg_b, &snap_b, "B1");
        let binding_art_b = bind_artifact_source(&conn, &art_b, &ver_b, &snap_b, "B2");
        let unbound = repo::new_id();
        insert_snapshot(&conn, &unbound, "unbound quote");

        // Cross-conversation message/artifact/version and binding are rejected.
        assert!(evidence_locate_quote_inner(
            &conn,
            &snap_b,
            "secret b quote",
            Some(&conv_a.id),
            None,
            None,
            Some(&msg_b),
            None,
            None,
        )
        .is_err());
        assert!(evidence_locate_quote_inner(
            &conn,
            &snap_b,
            "secret b quote",
            Some(&conv_a.id),
            None,
            None,
            Some(&msg_a),
            Some(&art_b),
            Some(&ver_b),
        )
        .is_err());
        assert!(evidence_locate_quote_inner(
            &conn,
            &snap_b,
            "secret b quote",
            Some(&conv_a.id),
            None,
            Some(&binding_msg_b),
            None,
            None,
            None,
        )
        .is_err());
        assert!(evidence_locate_quote_inner(
            &conn,
            &snap_b,
            "secret b quote",
            Some(&conv_a.id),
            None,
            Some(&binding_art_b),
            Some(&msg_a),
            Some(&art_a),
            Some(&ver_a),
        )
        .is_err());
        // Cross-conversation snapshot with in-scope filters is rejected.
        assert!(evidence_locate_quote_inner(
            &conn,
            &snap_b,
            "secret b quote",
            Some(&conv_a.id),
            None,
            None,
            Some(&msg_a),
            None,
            None,
        )
        .is_err());
        // Snapshot bound to conv B remains accessible inside conv B with combined scope.
        assert!(evidence_locate_quote_inner(
            &conn,
            &snap_b,
            "secret b quote",
            Some(&conv_b.id),
            None,
            None,
            Some(&msg_b),
            Some(&art_b),
            Some(&ver_b),
        )
        .is_ok());

        // Unbound snapshot remains accessible without entity filters (legacy/manual), but an
        // explicit entity filter must reject it.
        assert!(evidence_locate_quote_inner(
            &conn,
            &unbound,
            "unbound quote",
            Some(&conv_a.id),
            None,
            None,
            None,
            None,
            None,
        )
        .is_ok());
        assert!(evidence_locate_quote_inner(
            &conn,
            &unbound,
            "unbound quote",
            Some(&conv_a.id),
            None,
            None,
            Some(&msg_a),
            None,
            None,
        )
        .is_err());
        assert!(evidence_locate_quote_inner(
            &conn,
            &unbound,
            "unbound quote",
            Some(&conv_a.id),
            None,
            None,
            None,
            Some(&art_a),
            Some(&ver_a),
        )
        .is_err());

        // Artifact/version scope matches only its own artifact/version.
        let snap_a = repo::new_id();
        insert_snapshot(&conn, &snap_a, "artifact quote");
        bind_artifact_source(&conn, &art_a, &ver_a, &snap_a, "A1");
        assert!(evidence_locate_quote_inner(
            &conn,
            &snap_a,
            "artifact quote",
            Some(&conv_a.id),
            None,
            None,
            Some(&msg_a),
            Some(&art_a),
            Some(&ver_a),
        )
        .is_ok());
    }

    #[test]
    fn q02r6_04_compare_run_scope_rejects_missing_blank_and_cross_scope() {
        use std::sync::Arc;
        let state = crate::AppState::new(
            test_conn(),
            Arc::new(crate::contract::InMemoryCredentialStore::new()),
        );
        let (conv_a, conv_b, run_id) = {
            let conn = state.db.lock().unwrap();
            for pid in ["proj-a", "proj-b"] {
                conn.execute(
                    "INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at)
                     VALUES (?1, ?1, '', 'folder', 0, 1, 1)",
                    [pid],
                )
                .unwrap();
            }
            let conv_a = repo::conversation::create(&conn, "A").unwrap();
            let conv_b = repo::conversation::create(&conn, "B").unwrap();
            conn.execute(
                "UPDATE conversations SET project_id = 'proj-a' WHERE id = ?1",
                [&conv_a.id],
            )
            .unwrap();
            conn.execute(
                "UPDATE conversations SET project_id = 'proj-b' WHERE id = ?1",
                [&conv_b.id],
            )
            .unwrap();
            let run_id = repo::new_id();
            conn.execute(
                "INSERT INTO parallel_compare_runs (id, conversation_id, run_ids_json, budget_tokens, reserved_tokens, used_tokens, synthesis_id, status, branches_json, created_at, updated_at)
                 VALUES (?1, ?2, '[\"r1\"]', 1000, 500, 100, NULL, 'running', '[]', 1, 1)",
                params![&run_id, &conv_a.id],
            )
            .unwrap();
            (conv_a.id, conv_b.id, run_id)
        };

        let is_scope_error = |e: AppError| {
            matches!(e.kind, ErrorKind::Invalid | ErrorKind::NotFound)
        };

        {
            let conn = state.db.lock().unwrap();
            for bad in [None, Some(""), Some("   ")] {
                let err = compare_run_get_scoped(&conn, &run_id, bad, None).unwrap_err();
                assert!(is_scope_error(err));
                let err =
                    compare_run_get_scoped(&conn, &run_id, bad, Some("proj-a")).unwrap_err();
                assert!(is_scope_error(err));
                assert!(compare_run_list_scoped(&conn, bad.unwrap_or(""), None).is_err());
            }
            assert!(compare_run_list_scoped(&conn, "   ", None).is_err());
            assert!(compare_run_list_scoped(&conn, &conv_a, Some("proj-b")).is_err());
            assert!(compare_run_get_scoped(&conn, &run_id, Some(&conv_b), None).is_err());
            assert!(compare_run_get_scoped(&conn, &run_id, Some(&conv_a), Some("proj-b")).is_err());
            assert!(compare_run_get_scoped(&conn, &run_id, Some(&conv_a), Some("proj-a")).is_ok());
            assert_eq!(
                compare_run_list_scoped(&conn, &conv_a, Some("proj-a"))
                    .unwrap()
                    .len(),
                1
            );
        }

        // Cancel rejects missing/blank/cross scope and must not mutate the run.
        for bad in [None, Some(""), Some("   ")] {
            assert!(compare_run_cancel_scoped_inner(&state, &run_id, bad, None).is_err());
            assert!(
                compare_run_cancel_scoped_inner(&state, &run_id, bad, Some("proj-a")).is_err()
            );
        }
        assert!(
            compare_run_cancel_scoped_inner(&state, &run_id, Some(&conv_b), None).is_err()
        );
        {
            let conn = state.db.lock().unwrap();
            let run = read_compare_run(&conn, &run_id).unwrap();
            assert_eq!(run.status, "running");
            assert_eq!(run.reserved, 500);
        }

        // Synthesize funnels through the same get guard before doing any synthesis work.
        {
            let conn = state.db.lock().unwrap();
            for bad in [None, Some(""), Some("   ")] {
                assert!(compare_run_get_scoped(&conn, &run_id, bad, None).is_err());
            }
            assert!(compare_run_get_scoped(&conn, &run_id, Some(&conv_b), None).is_err());
            assert!(compare_run_get_scoped(&conn, &run_id, Some(&conv_a), Some("proj-b")).is_err());
        }

        // Valid scope still works for cancel.
        let cancelled =
            compare_run_cancel_scoped_inner(&state, &run_id, Some(&conv_a), Some("proj-a"))
                .unwrap();
        assert_eq!(cancelled.status, "cancelled");
    }
}

#[cfg(test)]
mod coverage_d_extra_tests {
    use super::*;
    use crate::contract::{
        AuthMode, InMemoryCredentialStore, Model, Protocol, TaskRoutingRule, TaskStepStatus,
    };
    use crate::repo::test_conn;
    use crate::runtime::ChatTarget;
    use axum::{
        body::Body,
        http::{header, HeaderMap, StatusCode},
        response::{IntoResponse, Response},
        routing::post,
        Json, Router,
    };
    use std::sync::Arc;
    use tauri::State;

    fn state_arg<'a>(state: &'a AppState) -> State<'a, AppState> {
        assert_eq!(
            std::mem::size_of::<State<'_, AppState>>(),
            std::mem::size_of::<&AppState>()
        );
        unsafe { std::mem::transmute::<&'a AppState, State<'a, AppState>>(state) }
    }

    fn make_state() -> AppState {
        AppState::new(test_conn(), Arc::new(InMemoryCredentialStore::new()))
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mc-cov-d-{tag}-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sse_response(chunks: Vec<String>) -> Response {
        let body = futures_util::stream::iter(chunks.into_iter().map(|s| {
            Ok::<_, std::io::Error>(axum::body::Bytes::from(s))
        }));
        (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/event-stream")],
            Body::from_stream(body),
        )
            .into_response()
    }

    fn sse_finished(content: &str, usage: Option<(u64, u64)>) -> String {
        let mut out = String::new();
        if !content.is_empty() {
            out.push_str(&format!(
                "data: {}\n\n",
                json!({"choices":[{"delta":{"content": content}}]})
            ));
        }
        out.push_str("data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n");
        if let Some((input, output)) = usage {
            out.push_str(&format!(
                "data: {}\n\n",
                json!({"choices":[],"usage":{"prompt_tokens":input,"completion_tokens":output}})
            ));
        }
        out.push_str("data: [DONE]\n\n");
        out
    }

    fn chat_target(base_url: String, model_id: &str) -> ChatTarget {
        ChatTarget {
            model: Model {
                id: model_id.into(),
                provider_id: "prov-cov".into(),
                remote_id: format!("{model_id}-remote"),
                name: model_id.into(),
            },
            config: crate::provider::ProviderConfig {
                protocol: Protocol::OpenAiChat,
                base_url,
                api_key: "sk-cov".into(),
                auth_mode: AuthMode::ApiKey,
                account_id: None,
            },
        }
    }

    async fn serve(router: Router) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        (addr, handle)
    }

    #[test]
    fn d01_routing_commands_and_fallback_resolution_cover_all_branches() {
        let state = make_state();
        assert!(routing_rules_get(state_arg(&state)).unwrap().is_empty());

        let bad = routing_rules_save(
            state_arg(&state),
            vec![TaskRoutingRule {
                task_kind: "   ".into(),
                primary_id: None,
                allowed_fallbacks: vec![],
                consent: false,
                updated_at: 0,
            }],
        )
        .unwrap_err();
        assert_eq!(bad.kind, ErrorKind::Invalid);

        let saved = routing_rules_save(
            state_arg(&state),
            vec![
                TaskRoutingRule {
                    task_kind: " code ".into(),
                    primary_id: Some("primary-a".into()),
                    allowed_fallbacks: vec!["m-missing".into(), "m-backup".into()],
                    consent: true,
                    updated_at: 0,
                },
                TaskRoutingRule {
                    task_kind: "write".into(),
                    primary_id: None,
                    allowed_fallbacks: vec![],
                    consent: false,
                    updated_at: 0,
                },
            ],
        )
        .unwrap();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].task_kind, "code");
        assert_eq!(saved[0].primary_id.as_deref(), Some("primary-a"));
        assert_eq!(saved[0].allowed_fallbacks, vec!["m-missing", "m-backup"]);
        assert!(saved[0].consent);
        assert_eq!(saved[1].task_kind, "write");
        assert!(!saved[1].consent);

        // Upsert + malformed stored JSON falls back to an empty fallback list.
        let updated = routing_rules_save(
            state_arg(&state),
            vec![TaskRoutingRule {
                task_kind: "code".into(),
                primary_id: Some("primary-b".into()),
                allowed_fallbacks: vec!["m-backup".into()],
                consent: true,
                updated_at: 0,
            }],
        )
        .unwrap();
        assert_eq!(updated.iter().find(|r| r.task_kind == "code").unwrap().primary_id.as_deref(), Some("primary-b"));
        {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "INSERT INTO task_routing_rules (task_kind, primary_id, allowed_fallbacks_json, consent, updated_at)
                 VALUES ('broken', NULL, 'not-json', 1, 1)",
                [],
            )
            .unwrap();
        }
        let rules = routing_rules_get(state_arg(&state)).unwrap();
        let broken = rules.iter().find(|r| r.task_kind == "broken").unwrap();
        assert!(broken.allowed_fallbacks.is_empty());

        let missing = resolve_fallback_inner(
            &*state.db.lock().unwrap(),
            "absent",
            ErrorKind::RateLimit,
            &["m-backup".into()],
        )
        .unwrap();
        assert!(!missing.switched);
        assert!(missing.reason.contains("未配置"));

        let no_consent = resolve_fallback_inner(
            &*state.db.lock().unwrap(),
            "write",
            ErrorKind::RateLimit,
            &["m-backup".into()],
        )
        .unwrap();
        assert!(!no_consent.switched);
        assert!(no_consent.reason.contains("未授权"));

        let non_rate = resolve_fallback_inner(
            &*state.db.lock().unwrap(),
            "code",
            ErrorKind::Invalid,
            &["m-backup".into()],
        )
        .unwrap();
        assert!(!non_rate.switched);
        assert!(non_rate.reason.contains("仅在主模型限流"));

        let no_candidate = resolve_fallback_inner(
            &*state.db.lock().unwrap(),
            "code",
            ErrorKind::RateLimit,
            &["other".into()],
        )
        .unwrap();
        assert!(!no_candidate.switched);
        assert!(no_candidate.reason.contains("没有当前可用"));

        let auth = resolve_fallback_inner(
            &*state.db.lock().unwrap(),
            "code",
            ErrorKind::Auth,
            &["m-backup".into()],
        )
        .unwrap();
        assert!(auth.requires_reauth);
        assert!(!auth.switched);

        let resolved = routing_resolve_fallback(
            state_arg(&state),
            "code".into(),
            ErrorKind::RateLimit,
            vec!["m-backup".into()],
        )
        .unwrap();
        assert!(resolved.switched);
        assert_eq!(resolved.selected_model_id.as_deref(), Some("m-backup"));
    }

    #[test]
    fn d03_task_progress_commands_pause_resume_skip_retry_edit_supplement() {
        let mut state = make_state();
        let dir = temp_dir("task");
        state.data_dir = dir.clone();
        let task = {
            let conn = state.db.lock().unwrap();
            let conv = repo::conversation::create(&conn, "任务命令").unwrap();
            let task = repo::task_progress::create_or_replace_plan(
                &conn,
                &conv.id,
                Some("req-task"),
                None,
                "整理资料",
                &["第一步".to_string(), "第二步".to_string()],
                Some(1),
            )
            .unwrap();
            (conv.id, task)
        };
        let (conv_id, task) = task;
        let cancel = CancellationToken::new();
        state.inflight.lock().unwrap().insert("req-task".into(), cancel.clone());

        let paused = task_progress_pause(
            state_arg(&state),
            conv_id.clone(),
            task.id.clone(),
            Some("阶段检查点".into()),
            None,
        )
        .unwrap();
        assert_eq!(paused.status, TaskStepStatus::Interrupted);
        assert!(cancel.is_cancelled(), "pausing must cancel live in-flight token");
        assert!(!state.inflight.lock().unwrap().contains_key("req-task"));

        let resumed = task_progress_resume(state_arg(&state), conv_id.clone(), task.id.clone()).unwrap();
        assert_eq!(resumed.status, TaskStepStatus::Running);
        assert!(resumed.steps.iter().any(|s| s.status == TaskStepStatus::Running));

        let second_id = resumed.steps[1].id.clone();
        let skipped = task_progress_skip_step(
            state_arg(&state),
            conv_id.clone(),
            task.id.clone(),
            second_id.clone(),
        )
        .unwrap();
        assert_eq!(
            skipped.steps.iter().find(|s| s.id == second_id).unwrap().status,
            TaskStepStatus::Cancelled
        );

        let retried = task_progress_retry_step(
            state_arg(&state),
            conv_id.clone(),
            task.id.clone(),
            second_id.clone(),
        )
        .unwrap();
        assert_eq!(
            retried.steps.iter().find(|s| s.id == second_id).unwrap().status,
            TaskStepStatus::Interrupted
        );

        let first_id = retried.steps[0].id.clone();
        let edited = task_progress_edit_steps(
            state_arg(&state),
            conv_id.clone(),
            task.id.clone(),
            vec![(first_id.clone(), "改写后的第一步".into())],
        )
        .unwrap();
        assert_eq!(
            edited.steps.iter().find(|s| s.id == first_id).unwrap().title,
            "改写后的第一步"
        );

        let supplemented = task_progress_supplement(
            state_arg(&state),
            conv_id,
            task.id,
            "补充说明".into(),
        )
        .unwrap();
        assert!(supplemented
            .steps
            .iter()
            .any(|s| s.detail.as_deref().unwrap_or("").contains("补充说明")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn d02_compare_wrappers_scoping_cancel_tokens_and_malformed_rows() {
        let state = make_state();
        let (conv_id, other_conv, run_running, run_completed, run_bad) = {
            let conn = state.db.lock().unwrap();
            let conv = repo::conversation::create(&conn, "compare").unwrap();
            let other = repo::conversation::create(&conn, "other").unwrap();
            let insert = |id: &str, status: &str, reserved: i64, synth: Option<&str>, run_ids: &str, branches: &str| {
                conn.execute(
                    "INSERT INTO parallel_compare_runs (id, conversation_id, run_ids_json, budget_tokens, reserved_tokens, used_tokens, synthesis_id, status, branches_json, created_at, updated_at)
                     VALUES (?1, ?2, ?3, 1000, ?4, 10, ?5, ?6, ?7, 1, 1)",
                    params![id, &conv.id, run_ids, reserved, synth, status, branches],
                )
                .unwrap();
            };
            let running = repo::new_id();
            let completed = repo::new_id();
            insert(&running, "running", 500, None, "[\"r1\"]", "[]");
            insert(&completed, "completed", 0, Some("synth-existing"), "[\"r2\"]", "[]");
            let bad = repo::new_id();
            conn.execute(
                "INSERT INTO parallel_compare_runs (id, conversation_id, run_ids_json, budget_tokens, reserved_tokens, used_tokens, synthesis_id, status, branches_json, created_at, updated_at)
                 VALUES (?1, ?2, '{bad', -5, -2, -3, NULL, 'running', '{bad', 1, 1)",
                params![&bad, &conv.id],
            )
            .unwrap();
            (conv.id, other.id, running, completed, bad)
        };

        let bad = read_compare_run(&*state.db.lock().unwrap(), &run_bad).unwrap();
        assert!(bad.run_ids.is_empty());
        assert!(bad.branches.is_empty());
        assert_eq!(bad.budget, 0);
        assert_eq!(bad.reserved, 0);
        assert_eq!(bad.usage, 0);
        assert_eq!(
            read_compare_run(&*state.db.lock().unwrap(), "missing-run").unwrap_err().kind,
            ErrorKind::NotFound
        );

        let got = compare_run_get(
            state_arg(&state),
            run_running.clone(),
            Some(conv_id.clone()),
            None,
        )
        .unwrap();
        assert_eq!(got.id, run_running);
        assert!(compare_run_get(state_arg(&state), run_running.clone(), None, None).is_err());
        let listed = compare_run_list(state_arg(&state), conv_id.clone(), None).unwrap();
        assert_eq!(listed.len(), 3);
        assert!(compare_run_list(state_arg(&state), other_conv.clone(), None).unwrap().is_empty());

        assert!(compare_run_cancel_inner(&state, &run_running).is_err());

        let tok_a = CancellationToken::new();
        let tok_b = CancellationToken::new();
        {
            let mut map = state.inflight.lock().unwrap();
            map.insert(format!("compare:{run_running}"), tok_a.clone());
            map.insert(format!("compare-synth:{run_running}"), tok_b.clone());
        }
        let cancelled = compare_run_cancel(
            state_arg(&state),
            run_running.clone(),
            Some(conv_id.clone()),
            None,
        )
        .unwrap();
        assert_eq!(cancelled.status, "cancelled");
        assert_eq!(cancelled.reserved, 0);
        assert!(tok_a.is_cancelled());
        assert!(tok_b.is_cancelled());
        assert!(!state.inflight.lock().unwrap().contains_key(&format!("compare:{run_running}")));
        assert!(!state.inflight.lock().unwrap().contains_key(&format!("compare-synth:{run_running}")));

        let already_cancelled = compare_run_cancel_scoped_inner(
            &state,
            &run_running,
            Some(&conv_id),
            None,
        )
        .unwrap();
        assert_eq!(already_cancelled.status, "cancelled");
        let completed_cancel = compare_run_cancel(
            state_arg(&state),
            run_completed.clone(),
            Some(conv_id.clone()),
            None,
        )
        .unwrap();
        assert_eq!(completed_cancel.status, "completed");
        assert_eq!(completed_cancel.synthesis_id.as_deref(), Some("synth-existing"));

        // Wrapper synthesize validates scope before reaching idempotent synthesis.
        let synthesized = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(compare_run_synthesize(
                state_arg(&state),
                run_completed.clone(),
                vec![],
                None,
                Some(conv_id.clone()),
                None,
            ))
            .unwrap();
        assert_eq!(synthesized.synthesis_id.as_deref(), Some("synth-existing"));
        let scoped_err = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(compare_run_synthesize(
                state_arg(&state),
                run_completed.clone(),
                vec![],
                None,
                None,
                None,
            ))
            .unwrap_err();
        assert_eq!(scoped_err.kind, ErrorKind::Invalid);
        let cancelled_err = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(synthesize_compare_run_inner(&state, &run_running, vec![], None))
            .unwrap_err();
        assert!(cancelled_err.message.contains("已取消"));
    }

    #[tokio::test]
    async fn d02_http_executor_covers_success_errors_auth_and_network_failure() {
        let seen_auth: Arc<std::sync::Mutex<Option<String>>> = Arc::new(std::sync::Mutex::new(None));
        let seen_auth_clone = seen_auth.clone();
        let app = Router::new()
            .route(
                "/ok",
                post(|| async {
                    (
                        StatusCode::OK,
                        Json(json!({
                            "choices": [{"message": {"content": "hello world"}}],
                            "usage": {"total_tokens": 42}
                        })),
                    )
                }),
            )
            .route(
                "/no-usage",
                post(|| async {
                    (
                        StatusCode::OK,
                        Json(json!({"choices": [{"message": {"content": "abcdefgh"}}]})),
                    )
                }),
            )
            .route(
                "/bad-json",
                post(|| async { (StatusCode::OK, "not-json-body") }),
            )
            .route(
                "/auth",
                post(move |headers: HeaderMap| {
                    let seen = seen_auth_clone.clone();
                    async move {
                        if let Some(value) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
                            *seen.lock().unwrap() = Some(value.to_owned());
                        }
                        (
                            StatusCode::OK,
                            Json(json!({"choices": [{"message": {"content": "authed"}}]})),
                        )
                    }
                }),
            )
            .route("/s401", post(|| async { (StatusCode::UNAUTHORIZED, "unauthorized") }))
            .route("/s429", post(|| async { (StatusCode::TOO_MANY_REQUESTS, "slow down") }))
            .route("/s500", post(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "boom") }))
            .route("/s302", post(|| async { (StatusCode::FOUND, "moved") }));
        let (addr, server) = serve(app).await;

        let dead_addr = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap()
        };
        let targets = vec![
            ("ok".into(), "m-ok".into(), format!("http://{addr}/ok"), None),
            ("nousage".into(), "m-nu".into(), format!("http://{addr}/no-usage"), Some("   ".into())),
            ("badjson".into(), "m-bj".into(), format!("http://{addr}/bad-json"), None),
            ("auth".into(), "m-auth".into(), format!("http://{addr}/auth"), Some("  secret-key  ".into())),
            ("s401".into(), "m-401".into(), format!("http://{addr}/s401"), None),
            ("s429".into(), "m-429".into(), format!("http://{addr}/s429"), None),
            ("s500".into(), "m-500".into(), format!("http://{addr}/s500"), None),
            ("s302".into(), "m-302".into(), format!("http://{addr}/s302"), None),
            ("dead".into(), "m-dead".into(), format!("http://{dead_addr}/x"), None),
        ];
        let branches = execute_compare_branches_http("compare prompt", targets).await;
        let by_id = |id: &str| branches.iter().find(|b| b.run_id == id).unwrap();

        let ok = by_id("ok");
        assert_eq!(ok.status, "done");
        assert_eq!(ok.content.as_deref(), Some("hello world"));
        assert_eq!(ok.usage_tokens, 42);
        assert!(ok.error.is_none());

        let no_usage = by_id("nousage");
        assert_eq!(no_usage.status, "done");
        assert_eq!(no_usage.content.as_deref(), Some("abcdefgh"));
        assert_eq!(no_usage.usage_tokens, 2);

        let bad_json = by_id("badjson");
        assert_eq!(bad_json.status, "done");
        assert_eq!(bad_json.content.as_deref(), Some(""));
        assert_eq!(bad_json.usage_tokens, 1);

        let auth = by_id("auth");
        assert_eq!(auth.status, "done");
        assert_eq!(auth.content.as_deref(), Some("authed"));
        assert_eq!(seen_auth.lock().unwrap().as_deref(), Some("Bearer secret-key"));

        assert!(by_id("s401").error.as_deref().unwrap().contains("认证失败 (HTTP 401)"));
        assert!(by_id("s429").error.as_deref().unwrap().contains("限流 (HTTP 429)"));
        assert!(by_id("s500").error.as_deref().unwrap().contains("模型接口返回错误 HTTP 500"));
        assert!(by_id("s302").error.as_deref().unwrap().contains("模型接口返回错误 HTTP 302"));
        assert!(by_id("dead").error.as_deref().unwrap().contains("网络传输失败"));
        assert!(branches.iter().all(|b| b.status == "done" || b.error.is_some()));
        server.abort();
    }

    #[tokio::test]
    async fn d02_adapter_executor_covers_stream_variants_cancel_and_errors() {
        let app = Router::new()
            .route(
                "/ok/chat/completions",
                post(|| async {
                    let body = format!(
                        "data: {}\n\ndata: {}\n\ndata: {}\n\n",
                        json!({"choices":[{"delta":{"reasoning_content":"thinking"}}]}),
                        json!({"choices":[{"delta":{"content":"Hello"}}]}),
                        json!({"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":4}}),
                    );
                    sse_response(vec![body])
                }),
            )
            .route(
                "/no-usage/chat/completions",
                post(|| async { sse_response(vec![sse_finished("abcdefgh", None)]) }),
            )
            .route(
                "/streamerr/chat/completions",
                post(|| async {
                    sse_response(vec![
                        "data: {\"error\":{\"message\":\"boom-stream\"}}\n\ndata: [DONE]\n\n".into(),
                    ])
                }),
            )
            .route(
                "/http500/chat/completions",
                post(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "provider down") }),
            )
            .route(
                "/slow/chat/completions",
                post(|| async {
                    let body = futures_util::stream::unfold(0u8, |step| async move {
                        match step {
                            0 => Some((
                                Ok::<_, std::io::Error>(axum::body::Bytes::from(format!(
                                    "data: {}\n\n",
                                    json!({"choices":[{"delta":{"content":"first-chunk"}}]})
                                ))),
                                1,
                            )),
                            1 => {
                                tokio::time::sleep(Duration::from_millis(500)).await;
                                Some((
                                    Ok(axum::body::Bytes::from(
                                        "data: [DONE]\n\n".to_string(),
                                    )),
                                    2,
                                ))
                            }
                            _ => None,
                        }
                    });
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        Body::from_stream(body),
                    )
                        .into_response()
                }),
            );
        let (addr, server) = serve(app).await;
        let target = |path: &str, mid: &str| chat_target(format!("http://{addr}{path}"), mid);

        let branches = execute_compare_branches_via_adapters(
            "prompt",
            vec![
                ("ok".into(), "m1".into(), target("/ok", "m1")),
                ("nu".into(), "m2".into(), target("/no-usage", "m2")),
                ("se".into(), "m3".into(), target("/streamerr", "m3")),
                ("h5".into(), "m4".into(), target("/http500", "m4")),
            ],
            CancellationToken::new(),
        )
        .await;
        let by_id = |id: &str| branches.iter().find(|b| b.run_id == id).unwrap();
        assert_eq!(by_id("ok").status, "done");
        assert_eq!(by_id("ok").content.as_deref(), Some("Hello"));
        assert_eq!(by_id("ok").usage_tokens, 7);
        assert_eq!(by_id("nu").status, "done");
        assert_eq!(by_id("nu").usage_tokens, 2);
        assert_eq!(by_id("se").status, "failed");
        assert!(by_id("se").error.as_deref().unwrap().contains("boom-stream"));
        assert_eq!(by_id("h5").status, "failed");
        assert!(by_id("h5").error.as_deref().unwrap().contains("500"));

        // Cancel while streaming (either the select cancel arm or post-stream cancel check).
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        let canceller = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            c2.cancel();
        });
        let started = std::time::Instant::now();
        let cancelled = execute_compare_branches_via_adapters(
            "prompt",
            vec![("slow".into(), "m5".into(), target("/slow", "m5"))],
            cancel,
        )
        .await;
        canceller.await.unwrap();
        assert!(started.elapsed() < Duration::from_millis(450));
        assert_eq!(cancelled[0].status, "failed");
        assert!(cancelled[0].error.as_deref().unwrap().contains("取消"));

        // Cancelled during initial request yields an empty stream and then cancelled result.
        let cancel2 = CancellationToken::new();
        let c3 = cancel2.clone();
        let canceller2 = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            c3.cancel();
        });
        let cancelled2 = execute_compare_branches_via_adapters(
            "prompt",
            vec![("slow2".into(), "m6".into(), target("/slow", "m6"))],
            cancel2,
        )
        .await;
        canceller2.await.unwrap();
        assert_eq!(cancelled2[0].status, "failed");
        assert!(cancelled2[0].error.as_deref().unwrap().contains("取消"));
        server.abort();
    }

    #[tokio::test]
    async fn d02_finish_compare_branches_covers_success_failure_cancelled_and_audit() {
        let app = Router::new()
            .route(
                "/ok/chat/completions",
                post(|| async { sse_response(vec![sse_finished("Branch OK", Some((5, 6)))]) }),
            )
            .route(
                "/fail/chat/completions",
                post(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "nope") }),
            );
        let (addr, server) = serve(app).await;
        let state = make_state();
        let (conv_id, run_ok, run_fail, run_cancel) = {
            let conn = state.db.lock().unwrap();
            let conv = repo::conversation::create(&conn, "finish").unwrap();
            let insert = |status: &str, reserved: i64| {
                let id = repo::new_id();
                conn.execute(
                    "INSERT INTO parallel_compare_runs (id, conversation_id, run_ids_json, budget_tokens, reserved_tokens, used_tokens, synthesis_id, status, branches_json, created_at, updated_at)
                     VALUES (?1, ?2, '[\"r1\"]', 5000, ?3, 0, NULL, ?4, '[]', 1, 1)",
                    params![&id, &conv.id, reserved, status],
                )
                .unwrap();
                id
            };
            let ok = insert("running", 500);
            let fail = insert("running", 600);
            let cancel = insert("running", 700);
            (conv.id, ok, fail, cancel)
        };

        let initial = |_run_id: &str| {
            vec![ParallelCompareBranch {
                run_id: "r1".into(),
                model_id: "m".into(),
                status: "running".into(),
                content: None,
                usage_tokens: 0,
                error: None,
            }]
        };
        finish_compare_branches(
            &state,
            &run_ok,
            &conv_id,
            "prompt",
            vec![("r1".into(), "m".into(), chat_target(format!("http://{addr}/ok"), "m"))],
            initial("r1"),
            CancellationToken::new(),
        )
        .await;
        let ok_run = read_compare_run(&*state.db.lock().unwrap(), &run_ok).unwrap();
        assert_eq!(ok_run.status, "awaiting_synthesis");
        assert_eq!(ok_run.reserved, 500);
        assert_eq!(ok_run.usage, 11);
        assert_eq!(ok_run.branches[0].status, "done");
        assert_eq!(ok_run.branches[0].content.as_deref(), Some("Branch OK"));

        finish_compare_branches(
            &state,
            &run_fail,
            &conv_id,
            "prompt",
            vec![("r1".into(), "m".into(), chat_target(format!("http://{addr}/fail"), "m"))],
            initial("r1"),
            CancellationToken::new(),
        )
        .await;
        let failed_run = read_compare_run(&*state.db.lock().unwrap(), &run_fail).unwrap();
        assert_eq!(failed_run.status, "failed");
        assert_eq!(failed_run.reserved, 0);
        assert_eq!(failed_run.branches[0].status, "failed");

        let cancelled_token = CancellationToken::new();
        cancelled_token.cancel();
        finish_compare_branches(
            &state,
            &run_cancel,
            &conv_id,
            "prompt",
            vec![("r1".into(), "m".into(), chat_target(format!("http://{addr}/ok"), "m"))],
            initial("r1"),
            cancelled_token,
        )
        .await;
        let cancelled_run = read_compare_run(&*state.db.lock().unwrap(), &run_cancel).unwrap();
        assert_eq!(cancelled_run.status, "cancelled");
        assert_eq!(cancelled_run.reserved, 0);

        // Initial branch without matching network result is preserved (fallback branch merge).
        let run_keep = {
            let conn = state.db.lock().unwrap();
            let id = repo::new_id();
            conn.execute(
                "INSERT INTO parallel_compare_runs (id, conversation_id, run_ids_json, budget_tokens, reserved_tokens, used_tokens, synthesis_id, status, branches_json, created_at, updated_at)
                 VALUES (?1, ?2, '[]', 5000, 100, 0, NULL, 'running', '[]', 1, 1)",
                params![&id, &conv_id],
            )
            .unwrap();
            id
        };
        finish_compare_branches(
            &state,
            &run_keep,
            &conv_id,
            "prompt",
            vec![],
            vec![ParallelCompareBranch {
                run_id: "kept".into(),
                model_id: "m-kept".into(),
                status: "failed".into(),
                content: None,
                usage_tokens: 0,
                error: Some("not runnable".into()),
            }],
            CancellationToken::new(),
        )
        .await;
        let kept = read_compare_run(&*state.db.lock().unwrap(), &run_keep).unwrap();
        assert_eq!(kept.status, "failed");
        assert_eq!(kept.branches[0].run_id, "kept");

        let audits = {
            let conn = state.db.lock().unwrap();
            repo::settings::list_outbound_audit(&conn, Some(50)).unwrap()
        };
        assert!(audits.iter().any(|a| a.outcome == "allowed" && a.category == "model"));
        assert!(audits.iter().any(|a| a.outcome == "error"));
        assert!(audits.iter().any(|a| a.outcome == "cancelled"));
        server.abort();
    }

    #[tokio::test]
    async fn d02_synthesis_commands_cover_usage_estimate_empty_errors_and_cancel() {
        let state = make_state();
        let text80 = "a".repeat(80);
        let s2_body = format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"delta":{"content": text80}}]})
        );
        let app = Router::new()
            .route(
                "/s1/chat/completions",
                post(|| async {
                    let body = format!(
                        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                        json!({"choices":[{"delta":{"reasoning_content":"why"}}]}),
                        json!({"choices":[{"delta":{"content":"Synthesized Answer"}}],"usage":{"prompt_tokens":20,"completion_tokens":10}}),
                    );
                    sse_response(vec![body])
                }),
            )
            .route(
                "/s2/chat/completions",
                post(move || {
                    let body = s2_body.clone();
                    async move { sse_response(vec![body]) }
                }),
            )
            .route(
                "/s3/chat/completions",
                post(|| async {
                    sse_response(vec![format!(
                        "data: {}\n\ndata: [DONE]\n\n",
                        json!({"choices":[{"delta":{"content":"12345678"}}]})
                    )])
                }),
            )
            .route(
                "/s4/chat/completions",
                post(|| async { sse_response(vec![sse_finished("", None)]) }),
            )
            .route(
                "/s5/chat/completions",
                post(|| async {
                    sse_response(vec![
                        "data: {\"error\":{\"message\":\"boom-synth\"}}\n\ndata: [DONE]\n\n".into(),
                    ])
                }),
            )
            .route(
                "/s6/chat/completions",
                post(|| async { (StatusCode::INTERNAL_SERVER_ERROR, "synth down") }),
            )
            .route(
                "/sdelay/chat/completions",
                post(|| async {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    sse_response(vec![sse_finished("late", Some((1, 1)))])
                }),
            )
            .route(
                "/sstream/chat/completions",
                post(|| async {
                    let body = futures_util::stream::unfold(0u8, |step| async move {
                        match step {
                            0 => Some((
                                Ok::<_, std::io::Error>(axum::body::Bytes::from(format!(
                                    "data: {}\n\n",
                                    json!({"choices":[{"delta":{"content":"part"}}]})
                                ))),
                                1,
                            )),
                            1 => {
                                tokio::time::sleep(Duration::from_millis(400)).await;
                                Some((
                                    Ok(axum::body::Bytes::from("data: [DONE]\n\n".to_string())),
                                    2,
                                ))
                            }
                            _ => None,
                        }
                    });
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        Body::from_stream(body),
                    )
                        .into_response()
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let conv_id = {
            let conn = state.db.lock().unwrap();
            repo::conversation::create(&conn, "synth").unwrap().id
        };
        let make_run = |path: &str, budget: i64, branch_usage: u64, branch_status: &str, content: Option<&str>, status: &str| -> String {
            let conn = state.db.lock().unwrap();
            let prov = repo::provider::create(
                &conn,
                &crate::contract::NewProvider {
                    name: format!("Loopback {path}"),
                    protocol: Protocol::OpenAiChat,
                    base_url: format!("http://{addr}{path}"),
                    preset_id: None,
                    api_key: None,
                    auth_mode: None,
                },
            )
            .unwrap();
            state.creds.set(&prov.id, "sk-synth").unwrap();
            let model = repo::model::add(&conn, &prov.id, "remote", "M").unwrap();
            let run_id = repo::new_id();
            let branches = vec![ParallelCompareBranch {
                run_id: "b".into(),
                model_id: model.id,
                status: branch_status.into(),
                content: content.map(str::to_owned),
                usage_tokens: branch_usage,
                error: None,
            }];
            conn.execute(
                "INSERT INTO parallel_compare_runs (id, conversation_id, run_ids_json, budget_tokens, reserved_tokens, used_tokens, synthesis_id, status, branches_json, created_at, updated_at)
                 VALUES (?1, ?2, '[\"b\"]', ?3, 100, ?4, NULL, ?5, ?6, 1, 1)",
                params![&run_id, &conv_id, budget, branch_usage as i64, status, serde_json::to_string(&branches).unwrap()],
            )
            .unwrap();
            run_id
        };

        let run1 = make_run("/s1", 5000, 10, "done", Some("branch"), "awaiting_synthesis");
        let done = synthesize_compare_run_inner(&state, &run1, vec![], Some(50)).await.unwrap();
        assert_eq!(done.status, "completed");
        assert!(done.synthesis_id.is_some());
        assert_eq!(done.usage, 40);
        assert_eq!(done.reserved, 0);
        let synth_text: String = {
            let conn = state.db.lock().unwrap();
            conn.query_row(
                "SELECT content FROM messages WHERE id = ?1",
                [done.synthesis_id.as_deref().unwrap()],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(synth_text, "Synthesized Answer");

        let run2 = make_run("/s2", 1000, 100, "done", Some("branch"), "awaiting_synthesis");
        let done2 = synthesize_compare_run_inner(&state, &run2, vec![], Some(1)).await.unwrap();
        assert_eq!(done2.status, "completed");
        assert_eq!(done2.usage, 100 + ((text80.len() as u64) + 3) / 4);

        let run3 = make_run("/s3", 105, 104, "done", Some("branch"), "awaiting_synthesis");
        let err3 = synthesize_compare_run_inner(&state, &run3, vec![], Some(1)).await.unwrap_err();
        assert!(err3.message.contains("预算"), "{}", err3.message);
        let run3_after = read_compare_run(&*state.db.lock().unwrap(), &run3).unwrap();
        assert_eq!(run3_after.status, "failed");
        assert_eq!(run3_after.reserved, 0);

        let run4 = make_run("/s4", 5000, 10, "done", Some("branch"), "awaiting_synthesis");
        let err4 = synthesize_compare_run_inner(&state, &run4, vec![], Some(10)).await.unwrap_err();
        assert!(err4.message.contains("为空"), "{}", err4.message);
        assert_eq!(read_compare_run(&*state.db.lock().unwrap(), &run4).unwrap().reserved, 0);

        let run5 = make_run("/s5", 5000, 10, "done", Some("branch"), "awaiting_synthesis");
        let err5 = synthesize_compare_run_inner(&state, &run5, vec![], Some(10)).await.unwrap_err();
        assert!(err5.message.contains("boom-synth"), "{}", err5.message);

        let run6 = make_run("/s6", 5000, 10, "done", Some("branch"), "awaiting_synthesis");
        let err6 = synthesize_compare_run_inner(&state, &run6, vec![], Some(10)).await.unwrap_err();
        assert!(err6.message.contains("500"), "{}", err6.message);

        let run_no_surviving = make_run("/s1", 5000, 10, "failed", None, "awaiting_synthesis");
        let err7 = synthesize_compare_run_inner(&state, &run_no_surviving, vec![], Some(10))
            .await
            .unwrap_err();
        assert!(err7.message.contains("没有可用"), "{}", err7.message);

        // Guarded status checks: cancelled and already completed are idempotent/terminal.
        let run_cancelled = make_run("/s1", 5000, 10, "done", Some("branch"), "cancelled");
        let tok = CancellationToken::new();
        let err8 = synthesize_compare_run_guarded(&state, &run_cancelled, Some(10), "k", &tok)
            .await
            .unwrap_err();
        assert!(err8.message.contains("已取消"));
        let run_completed = make_run("/s1", 5000, 10, "done", Some("branch"), "completed");
        {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "UPDATE parallel_compare_runs SET synthesis_id = 'done-synth' WHERE id = ?1",
                [&run_completed],
            )
            .unwrap();
        }
        let done_idem = synthesize_compare_run_guarded(&state, &run_completed, Some(10), "k", &tok)
            .await
            .unwrap();
        assert_eq!(done_idem.synthesis_id.as_deref(), Some("done-synth"));

        // Pre-cancelled token hits the pre-stream cancel branch with audit logging.
        let run_pre = make_run("/s1", 5000, 10, "done", Some("branch"), "awaiting_synthesis");
        let pre_token = CancellationToken::new();
        pre_token.cancel();
        let err_pre = synthesize_compare_run_guarded(&state, &run_pre, Some(10), "k", &pre_token)
            .await
            .unwrap_err();
        assert!(err_pre.message.contains("取消"));
        {
            let conn = state.db.lock().unwrap();
            let audits = repo::settings::list_outbound_audit(&conn, Some(200)).unwrap();
            assert!(audits.iter().any(|a| a.outcome == "cancelled" && a.category == "model"));
        }

        // Duplicate in-flight synthesis is rejected.
        let run_dup = make_run("/s1", 5000, 10, "done", Some("branch"), "awaiting_synthesis");
        {
            let mut map = state.inflight.lock().unwrap();
            map.insert(format!("compare-synth:{run_dup}"), CancellationToken::new());
        }
        let err_dup = synthesize_compare_run_inner(&state, &run_dup, vec![], Some(10))
            .await
            .unwrap_err();
        assert!(err_dup.message.contains("正在进行"), "{}", err_dup.message);
        state.inflight.lock().unwrap().remove(&format!("compare-synth:{run_dup}"));

        // Cancel during delayed headers.
        let run_delay = make_run("/sdelay", 5000, 10, "done", Some("branch"), "awaiting_synthesis");
        let delay_token = CancellationToken::new();
        let delay_clone = delay_token.clone();
        let canceller = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            delay_clone.cancel();
        });
        let err_delay = synthesize_compare_run_guarded(&state, &run_delay, Some(10), "k", &delay_token)
            .await
            .unwrap_err();
        canceller.await.unwrap();
        assert!(err_delay.message.contains("取消"), "{}", err_delay.message);

        // Cancel during stream loop (repeat to hit both select and post-stream cancel checks).
        for _ in 0..4 {
            let run_stream = make_run("/sstream", 5000, 10, "done", Some("branch"), "awaiting_synthesis");
            let stream_token = CancellationToken::new();
            let stream_clone = stream_token.clone();
            let canceller = tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(120)).await;
                stream_clone.cancel();
            });
            let err_stream =
                synthesize_compare_run_guarded(&state, &run_stream, Some(10), "k", &stream_token)
                    .await
                    .unwrap_err();
            canceller.await.unwrap();
            assert!(err_stream.message.contains("取消"), "{}", err_stream.message);
            assert_eq!(read_compare_run(&*state.db.lock().unwrap(), &run_stream).unwrap().reserved, 100);
        }

        // Poisoned inflight lock is surfaced as an internal error.
        let poisoned_state = make_state();
        let poisoned_conv = {
            let conn = poisoned_state.db.lock().unwrap();
            repo::conversation::create(&conn, "poison").unwrap().id
        };
        let poisoned_run = {
            let conn = poisoned_state.db.lock().unwrap();
            let prov = repo::provider::create(
                &conn,
                &crate::contract::NewProvider {
                    name: "Poison".into(),
                    protocol: Protocol::OpenAiChat,
                    base_url: format!("http://{addr}/s1"),
                    preset_id: None,
                    api_key: None,
                    auth_mode: None,
                },
            )
            .unwrap();
            poisoned_state.creds.set(&prov.id, "sk").unwrap();
            let model = repo::model::add(&conn, &prov.id, "remote", "M").unwrap();
            let id = repo::new_id();
            let branches = serde_json::to_string(&vec![ParallelCompareBranch {
                run_id: "b".into(),
                model_id: model.id,
                status: "done".into(),
                content: Some("branch".into()),
                usage_tokens: 10,
                error: None,
            }])
            .unwrap();
            conn.execute(
                "INSERT INTO parallel_compare_runs (id, conversation_id, run_ids_json, budget_tokens, reserved_tokens, used_tokens, synthesis_id, status, branches_json, created_at, updated_at)
                 VALUES (?1, ?2, '[\"b\"]', 5000, 100, 10, NULL, 'awaiting_synthesis', ?3, 1, 1)",
                params![&id, &poisoned_conv, branches],
            )
            .unwrap();
            id
        };
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = poisoned_state.inflight.lock().unwrap();
            panic!("poison inflight");
        }));
        assert!(panicked.is_err());
        let poison_err = synthesize_compare_run_inner(&poisoned_state, &poisoned_run, vec![], Some(10))
            .await
            .unwrap_err();
        assert_eq!(poison_err.kind, ErrorKind::Internal);

        // Finalization UPDATE failure propagates as an error.
        let run_update_fail = make_run("/s1", 5000, 10, "done", Some("branch"), "awaiting_synthesis");
        {
            let conn = state.db.lock().unwrap();
            conn.execute_batch(
                "CREATE TRIGGER fail_compare_update BEFORE UPDATE ON parallel_compare_runs
                 BEGIN SELECT RAISE(ABORT, 'compare update failed'); END;",
            )
            .unwrap();
        }
        let update_err = synthesize_compare_run_inner(&state, &run_update_fail, vec![], Some(10))
            .await
            .unwrap_err();
        assert!(!update_err.message.is_empty());
        {
            let conn = state.db.lock().unwrap();
            conn.execute_batch("DROP TRIGGER fail_compare_update;").unwrap();
        }

        server.abort();
    }

    #[tokio::test]
    async fn d02_synthesis_finalization_handles_concurrent_terminal_status_updates() {
        let state = make_state();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (conv_id, run_cancel, run_completed_no_synth, run_already_completed) = {
            let conn = state.db.lock().unwrap();
            let conv = repo::conversation::create(&conn, "race").unwrap();
            let new_run = |path: &str| {
                let prov = repo::provider::create(
                    &conn,
                    &crate::contract::NewProvider {
                        name: format!("Race {path}"),
                        protocol: Protocol::OpenAiChat,
                        base_url: format!("http://{addr}{path}"),
                        preset_id: None,
                        api_key: None,
                        auth_mode: None,
                    },
                )
                .unwrap();
                state.creds.set(&prov.id, "sk-race").unwrap();
                let model = repo::model::add(&conn, &prov.id, "remote", "M").unwrap();
                let id = repo::new_id();
                let branches = serde_json::to_string(&vec![ParallelCompareBranch {
                    run_id: "b".into(),
                    model_id: model.id,
                    status: "done".into(),
                    content: Some("branch".into()),
                    usage_tokens: 10,
                    error: None,
                }])
                .unwrap();
                conn.execute(
                    "INSERT INTO parallel_compare_runs (id, conversation_id, run_ids_json, budget_tokens, reserved_tokens, used_tokens, synthesis_id, status, branches_json, created_at, updated_at)
                     VALUES (?1, ?2, '[\"b\"]', 5000, 100, 10, NULL, 'awaiting_synthesis', ?3, 1, 1)",
                    params![&id, &conv.id, branches],
                )
                .unwrap();
                id
            };
            let rc = new_run("/sc");
            let rcn = new_run("/sd");
            let rac = new_run("/se");
            (conv.id, rc, rcn, rac)
        };
        let body = format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"delta":{"content":"Concurrent answer"}}]})
        );
        let router = {
            let db1 = state.db.clone();
            let db2 = state.db.clone();
            let db3 = state.db.clone();
            let b1 = body.clone();
            let b2 = body.clone();
            let b3 = body.clone();
            let rc_id = run_cancel.clone();
            let rcn_id = run_completed_no_synth.clone();
            let rac_id = run_already_completed.clone();
            Router::new()
                .route(
                    "/sc/chat/completions",
                    post(move || {
                        let db = db1.clone();
                        let rid = rc_id.clone();
                        let body = b1.clone();
                        async move {
                            db.lock().unwrap().execute(
                                "UPDATE parallel_compare_runs SET status = 'cancelled', reserved_tokens = 0 WHERE id = ?1",
                                [&rid],
                            ).unwrap();
                            sse_response(vec![body])
                        }
                    }),
                )
                .route(
                    "/sd/chat/completions",
                    post(move || {
                        let db = db2.clone();
                        let rid = rcn_id.clone();
                        let body = b2.clone();
                        async move {
                            db.lock().unwrap().execute(
                                "UPDATE parallel_compare_runs SET status = 'completed', synthesis_id = NULL WHERE id = ?1",
                                [&rid],
                            ).unwrap();
                            sse_response(vec![body])
                        }
                    }),
                )
                .route(
                    "/se/chat/completions",
                    post(move || {
                        let db = db3.clone();
                        let rid = rac_id.clone();
                        let body = b3.clone();
                        async move {
                            db.lock().unwrap().execute(
                                "UPDATE parallel_compare_runs SET status = 'completed', synthesis_id = 'existing-synth' WHERE id = ?1",
                                [&rid],
                            ).unwrap();
                            sse_response(vec![body])
                        }
                    }),
                )
        };
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let err_cancel = synthesize_compare_run_inner(&state, &run_cancel, vec![], Some(10))
            .await
            .unwrap_err();
        assert!(err_cancel.message.contains("已取消"), "{}", err_cancel.message);
        assert_eq!(read_compare_run(&*state.db.lock().unwrap(), &run_cancel).unwrap().status, "cancelled");

        let err_no_synth = synthesize_compare_run_inner(&state, &run_completed_no_synth, vec![], Some(10))
            .await
            .unwrap_err();
        assert!(err_no_synth.message.contains("未写入"), "{}", err_no_synth.message);
        assert_eq!(
            read_compare_run(&*state.db.lock().unwrap(), &run_completed_no_synth).unwrap().status,
            "completed"
        );

        let existing = synthesize_compare_run_inner(&state, &run_already_completed, vec![], Some(10))
            .await
            .unwrap();
        assert_eq!(existing.status, "completed");
        assert_eq!(existing.synthesis_id.as_deref(), Some("existing-synth"));
        assert_eq!(existing.id, run_already_completed);
        let _ = conv_id;
        server.abort();
    }

    #[test]
    fn d04_evidence_command_entrypoints_scopes_entities_quotes_and_claims() {
        let mut state = make_state();
        let dir = temp_dir("evidence");
        state.data_dir = dir.clone();
        let (conv_id, conv2_id, msg_id, msg2_id, doc_id, doc_ver_id, doc2_id, snap_id, snap_art, snap_other, msg_binding, art_binding) = {
            let conn = state.db.lock().unwrap();
            let project = crate::projects::repo::create(&conn, "P", None, None).unwrap();
            let conv = repo::conversation::create(&conn, "evidence").unwrap();
            let conv2 = repo::conversation::create(&conn, "other").unwrap();
            conn.execute(
                "UPDATE conversations SET project_id = ?1 WHERE id = ?2",
                params![&project.id, &conv.id],
            )
            .unwrap();
            let msg = repo::message::insert(
                &conn,
                &conv.id,
                crate::contract::MessageRole::Assistant,
                "answer",
                crate::contract::MessageStatus::Done,
                None,
            )
            .unwrap();
            let msg2 = repo::message::insert(
                &conn,
                &conv2.id,
                crate::contract::MessageRole::Assistant,
                "other answer",
                crate::contract::MessageStatus::Done,
                None,
            )
            .unwrap();
            let doc = repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                crate::contract::ArtifactType::Markdown,
                "Doc",
                "Alpha body",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let doc2 = repo::artifact::create(
                &conn,
                &dir,
                &conv2.id,
                crate::contract::ArtifactType::Markdown,
                "Other Doc",
                "Other body",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let now = repo::now_ms();
            let fresh_rfc = chrono::Utc::now().to_rfc3339();
            let snap = repo::new_id();
            conn.execute(
                "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, published_at, snippet, snippet_basis, supports_facts, created_at)
                 VALUES (?1, 'web', '报告', 'https://example.com/a', ?2, ?3, 'Alpha beta gamma', 'searchSnippet', 1, ?2)",
                params![&snap, now, &fresh_rfc],
            )
            .unwrap();
            let snap_art = repo::new_id();
            conn.execute(
                "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, published_at, snippet, snippet_basis, supports_facts, created_at)
                 VALUES (?1, 'web', '作品来源', 'https://example.com/b', ?2, 'not-a-date', 'Artifact quote text', 'searchSnippet', 1, ?2)",
                params![&snap_art, now],
            )
            .unwrap();
            let snap_other = repo::new_id();
            conn.execute(
                "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, published_at, snippet, snippet_basis, supports_facts, created_at)
                 VALUES (?1, 'web', '外部来源', 'https://example.com/c', 1000, NULL, 'Other secret quote', 'searchSnippet', 1, 1000)",
                [&snap_other],
            )
            .unwrap();
            let msg_bind = repo::new_id();
            conn.execute(
                "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, position, created_at)
                 VALUES (?1, ?2, ?3, 'A1', 'manual', 0, 100)",
                params![&msg_bind, &msg.id, &snap],
            )
            .unwrap();
            let art_bind = repo::new_id();
            conn.execute(
                "INSERT INTO artifact_version_sources (id, artifact_id, version_id, source_id, local_label, label_group, position, verification_status, created_at)
                 VALUES (?1, ?2, ?3, ?4, 'B1', 'manual', 0, 'verified', 100)",
                params![&art_bind, &doc.id, &doc.version_id, &snap_art],
            )
            .unwrap();
            // Bind cross-conversation snapshot to conv2 message.
            conn.execute(
                "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, position, created_at)
                 VALUES (?1, ?2, ?3, 'X1', 'manual', 0, 100)",
                params![repo::new_id(), &msg2.id, &snap_other],
            )
            .unwrap();
            (
                conv.id,
                conv2.id,
                msg.id,
                msg2.id,
                doc.id,
                doc.version_id,
                doc2.id,
                snap,
                snap_art,
                snap_other,
                msg_bind,
                art_bind,
            )
        };
        let conn = state.db.lock().unwrap();

        // Validate entities: missing/cross message, artifact, version, and binding.
        assert_eq!(
            evidence_locate_quote_inner(&conn, &snap_id, "Alpha", Some(&conv_id), None, None, Some("missing-msg"), None, None)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );
        assert!(evidence_locate_quote_inner(&conn, &snap_id, "Alpha", Some(&conv_id), None, None, Some(&msg2_id), None, None).is_err());
        assert!(evidence_locate_quote_inner(&conn, &snap_art, "Artifact", Some(&conv_id), None, None, None, Some("missing-art"), None).is_err());
        assert!(evidence_locate_quote_inner(&conn, &snap_art, "Artifact", Some(&conv_id), None, None, None, Some(&doc2_id), None).is_err());
        assert!(evidence_locate_quote_inner(&conn, &snap_art, "Artifact", Some(&conv_id), None, None, None, Some(&doc_id), Some("bad-version")).is_err());
        assert!(evidence_locate_quote_inner(&conn, &snap_art, "Artifact", Some(&conv_id), None, None, None, None, Some("missing-version")).is_err());
        assert!(evidence_locate_quote_inner(&conn, &snap_art, "Artifact", Some(&conv_id), None, None, None, None, Some(&doc_ver_id)).is_ok());
        assert!(evidence_locate_quote_inner(&conn, &snap_id, "Alpha", Some(&conv_id), None, Some("missing-binding"), None, None, None).is_err());
        assert!(evidence_locate_quote_inner(&conn, &snap_id, "Alpha", Some(&conv2_id), None, Some(&msg_binding), None, None, None).is_err());
        assert!(evidence_locate_quote_inner(&conn, &snap_art, "Artifact", Some(&conv2_id), None, Some(&art_binding), None, None, None).is_err());
        assert!(evidence_locate_quote_inner(&conn, &snap_id, "Alpha", Some("missing-conv"), None, None, None, None, None).is_err());

        // resolve_scope_conversation paths when conversation_id is omitted.
        assert!(evidence_locate_quote_inner(&conn, &snap_id, "Alpha", None, None, None, Some(&msg_id), None, None).is_ok());
        assert!(evidence_locate_quote_inner(&conn, &snap_id, "Alpha", None, None, None, Some("missing-msg"), None, None).is_err());
        assert!(evidence_locate_quote_inner(&conn, &snap_art, "Artifact", None, None, None, None, Some(&doc_id), None).is_ok());
        assert!(evidence_locate_quote_inner(&conn, &snap_art, "Artifact", None, None, None, None, Some("missing-art"), None).is_err());
        assert!(evidence_locate_quote_inner(&conn, &snap_id, "Alpha", None, None, Some(&msg_binding), None, None, None).is_ok());
        assert!(evidence_locate_quote_inner(&conn, &snap_art, "Artifact", None, None, Some(&art_binding), None, None, None).is_ok());
        assert!(evidence_locate_quote_inner(&conn, &snap_id, "Alpha", None, None, Some("missing-binding"), None, None, None).is_err());
        assert!(evidence_locate_quote_inner(&conn, &snap_id, "Alpha", None, None, None, None, None, None).is_err());
        assert!(evidence_locate_quote_inner(
            &conn,
            "missing-snapshot",
            "Alpha",
            Some(&conv_id),
            None,
            None,
            None,
            None,
            None,
        )
        .is_err());

        // Quote validation: blank, not found, case-insensitive match, and command wrappers.
        assert!(evidence_locate_quote_inner(&conn, &snap_id, "   ", Some(&conv_id), None, None, None, None, None).is_err());
        assert!(evidence_locate_quote_inner(&conn, &snap_id, "absent text", Some(&conv_id), None, None, None, None, None).is_err());
        drop(conn);
        let located = evidence_locate_quote(state_arg(&state), snap_id.clone(), " Alpha ".into(), Some(conv_id.clone()), None, None, None, None, None).unwrap();
        assert_eq!(located.quote, "Alpha");
        assert_eq!(&"Alpha beta gamma"[located.start..located.end], "Alpha");

        let claims = evidence_verify_claims(
            state_arg(&state),
            conv_id.clone(),
            vec![
                ClaimVerifyInput {
                    claim_id: "ci-match".into(),
                    claim_text: "alpha".into(),
                    snapshot_ids: vec![snap_id.clone(), snap_id.clone()],
                    max_age_days: Some(180),
                },
                ClaimVerifyInput {
                    claim_id: "blank-claim".into(),
                    claim_text: "   ".into(),
                    snapshot_ids: vec![snap_id.clone()],
                    max_age_days: Some(180),
                },
                ClaimVerifyInput {
                    claim_id: "cross-skip".into(),
                    claim_text: "Other".into(),
                    snapshot_ids: vec![snap_other.clone()],
                    max_age_days: Some(180),
                },
                ClaimVerifyInput {
                    claim_id: "empty-snapshots".into(),
                    claim_text: "anything".into(),
                    snapshot_ids: vec![],
                    max_age_days: Some(180),
                },
                ClaimVerifyInput {
                    claim_id: "bad-date".into(),
                    claim_text: "Artifact".into(),
                    snapshot_ids: vec![snap_art.clone()],
                    max_age_days: Some(180),
                },
                ClaimVerifyInput {
                    claim_id: "missing-snapshot".into(),
                    claim_text: "anything".into(),
                    snapshot_ids: vec!["ghost-snapshot".into()],
                    max_age_days: Some(180),
                },
            ],
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(claims[0].verdict, "verified");
        assert_eq!(claims[0].range.as_ref().unwrap().quote, "Alpha");
        assert_eq!(claims[1].verdict, "unverified");
        assert_eq!(claims[2].verdict, "unverified");
        assert_eq!(claims[3].verdict, "unverified");
        assert_eq!(claims[4].verdict, "verified");
        assert_eq!(claims[5].verdict, "unverified");
        let _ = (msg_binding, msg_id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn d05_refresh_url_validation_and_create_refresh_edges() {
        for ok in [
            "https://8.8.8.8/x",
            "https://[2606:4700:4700::1111]/x",
            "http://localhost.localdomain/x",
            "https://example.com/public",
        ] {
            assert!(validate_refresh_url(ok).is_ok(), "expected public URL ok: {ok}");
        }
        for bad in [
            "https://198.51.100.1/x",
            "https://203.0.113.1/x",
            "https://192.88.99.1/x",
            "http://[2002:c0a8:0101::]/x",
            "http://[64:ff9b::c0a8:101]/x",
            "http://[2001:db8::1]/x",
            "http://[2001::1]/x",
            "http://[100::1]/x",
            "http://[fc00::1]/x",
            "http://[fe80::1]/x",
            "http://[fec0::1]/x",
            "https://1.2.3.4.5/x",
            "https://-bad.example/x",
            "https://bad-.example/x",
            "not a url",
            "ftp://example.com/a",
        ] {
            assert!(validate_refresh_url(bad).is_err(), "expected URL blocked: {bad}");
        }

        // A 64-char DNS label exceeds the RFC limit and is rejected.
        let long_label = format!("https://{}.example/x", "a".repeat(64));
        assert!(validate_refresh_url(&long_label).is_err());
        assert!(validate_refresh_url("https://./x").is_err());
        assert!(is_disallowed_ip("2002:c0a8:0101::".parse().unwrap()));
        assert!(is_disallowed_ip("64:ff9b::c0a8:101".parse().unwrap()));
        assert!(is_disallowed_ip("64:ff9b::0808:0808".parse().unwrap()));
        assert!(!is_disallowed_ip("2002:0808:0808::".parse().unwrap()));

        let conn = test_conn();
        let conv = repo::conversation::create(&conn, "refresh").unwrap();
        let msg = repo::message::insert(
            &conn,
            &conv.id,
            crate::contract::MessageRole::Assistant,
            "answer",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();
        let old_sid = repo::new_id();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES (?1, 'web', '旧', 'https://example.com/src', 100, 'old line\nsame', 'searchSnippet', 1, 100)",
            [&old_sid],
        )
        .unwrap();
        let binding = repo::new_id();
        conn.execute(
            "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, position, created_at)
             VALUES (?1, ?2, ?3, 'A1', 'manual', 0, 100)",
            params![&binding, &msg.id, &old_sid],
        )
        .unwrap();
        let new_sid = create_refreshed_snapshot(&conn, &old_sid, "new text", 200).unwrap();
        let copied_url: String = conn
            .query_row("SELECT safe_url FROM source_snapshots WHERE id = ?1", [&new_sid], |r| r.get(0))
            .unwrap();
        assert_eq!(copied_url, "https://example.com/src");
        assert!(create_refreshed_snapshot(&conn, "missing-old", "x", 200).is_err());
        assert_eq!(sha256_str("abc").len(), 64);
        let diff = diff_lines("old\nkeep\n", "keep\nnew\n");
        assert!(diff.iter().any(|d| d.kind == "removed" && d.text == "old"));
        assert!(diff.iter().any(|d| d.kind == "added" && d.text == "new"));

        // Source refresh command bindings.
        assert!(validate_refresh_binding_scope(&conn, &binding, &old_sid, Some(&conv.id)).is_ok());
        assert!(validate_refresh_binding_scope(&conn, "missing-binding", &old_sid, None).is_err());
        assert!(validate_refresh_binding_scope(&conn, &binding, "wrong-snap", None).is_err());
        assert!(validate_refresh_binding_scope(&conn, "missing-binding", &old_sid, Some("missing-conv")).is_err());
    }

    #[tokio::test]
    async fn d05_source_refresh_command_and_confirm_update_cover_flow_and_fallback() {
        let mut state = make_state();
        let dir = temp_dir("refresh-cmd");
        state.data_dir = dir.clone();
        let (conv_id, msg_id, binding_changed, old_changed, binding_unchanged, old_unchanged, binding_weird_url, old_weird_url, binding_cancel, old_cancel, binding_fail, old_fail) = {
            let conn = state.db.lock().unwrap();
            let conv = repo::conversation::create(&conn, "refresh-cmd").unwrap();
            let msg = repo::message::insert(
                &conn,
                &conv.id,
                crate::contract::MessageRole::Assistant,
                "answer",
                crate::contract::MessageStatus::Done,
                None,
            )
            .unwrap();
            let make = |safe_url: Option<&str>, snippet: &str| -> (String, String) {
                let sid = repo::new_id();
                conn.execute(
                    "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
                     VALUES (?1, 'web', '旧', ?2, 100, ?3, 'searchSnippet', 1, 100)",
                    params![&sid, safe_url, snippet],
                )
                .unwrap();
                let bid = repo::new_id();
                conn.execute(
                    "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, position, created_at)
                     VALUES (?1, ?2, ?3, ?4, 'manual', 0, 100)",
                    params![&bid, &msg.id, &sid, format!("L-{bid}")],
                )
                .unwrap();
                (bid, sid)
            };
            let (bc, oc) = make(Some("https://example.com/src"), "old line\nsame");
            let (bu, ou) = make(Some("ftp://example.com/src"), "same");
            let (bw, ow) = make(Some("ftp://example.com/none"), "same");
            let (bx, ox) = make(Some("https://example.com/cancel"), "cancel old");
            let (bf, of) = make(Some("https://localhost.localdomain/fail"), "fail old");
            (
                conv.id, msg.id, bc, oc, bu, ou, bw, ow, bx, ox, bf, of,
            )
        };

        let changed = source_snapshot_refresh(
            state_arg(&state),
            binding_changed.clone(),
            old_changed.clone(),
            Some("new line\nsame\nadded".into()),
            Some(conv_id.clone()),
        )
        .await
        .unwrap();
        assert!(changed.changed);
        assert!(!changed.offline_fallback);
        assert!(!changed.confirmed);
        assert_eq!(changed.diff.iter().filter(|d| d.kind == "removed").count(), 1);
        assert_eq!(changed.diff.iter().filter(|d| d.kind == "added").count(), 2);
        {
            let conn = state.db.lock().unwrap();
            let new_sid: Option<String> = conn
                .query_row(
                    "SELECT new_snapshot_id FROM source_refresh_records WHERE id = ?1",
                    [&changed.id],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(new_sid.is_some());
        }

        let unchanged = source_snapshot_refresh(
            state_arg(&state),
            binding_unchanged.clone(),
            old_unchanged.clone(),
            Some("same".into()),
            None,
        )
        .await
        .unwrap();
        assert!(!unchanged.changed);
        assert!(!unchanged.offline_fallback);
        assert!(unchanged.diff.is_empty());
        {
            let conn = state.db.lock().unwrap();
            let new_sid: Option<String> = conn
                .query_row(
                    "SELECT new_snapshot_id FROM source_refresh_records WHERE id = ?1",
                    [&unchanged.id],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(new_sid.is_none());
        }

        let weird = source_snapshot_refresh(
            state_arg(&state),
            binding_weird_url.clone(),
            old_weird_url.clone(),
            None,
            None,
        )
        .await
        .unwrap();
        assert!(weird.offline_fallback);
        assert!(!weird.changed);

        // Strict offline blocks even supplied content.
        crate::runtime::set_strict_offline_active(true);
        let offline = source_snapshot_refresh(
            state_arg(&state),
            binding_changed.clone(),
            old_changed.clone(),
            Some("ignored".into()),
            Some(conv_id.clone()),
        )
        .await
        .unwrap();
        crate::runtime::set_strict_offline_active(false);
        assert!(offline.offline_fallback);
        assert!(!offline.changed);

        // Cancel in-flight refresh via the inflight map.
        let fut = source_snapshot_refresh(
            state_arg(&state),
            binding_cancel.clone(),
            old_cancel.clone(),
            None,
            None,
        );
        let canceller = async {
            loop {
                tokio::task::yield_now().await;
                let key = state
                    .inflight
                    .lock()
                    .unwrap()
                    .keys()
                    .find(|k| k.starts_with(&format!("refresh:{binding_cancel}:")))
                    .cloned();
                if let Some(key) = key {
                    let token = state.inflight.lock().unwrap().get(&key).unwrap().clone();
                    token.cancel();
                    break;
                }
            }
        };
        let (cancel_res, _) = tokio::join!(fut, canceller);
        let cancel_err = cancel_res.unwrap_err();
        assert_eq!(cancel_err.kind, ErrorKind::Network);
        assert!(cancel_err.message.contains("取消"));
        assert!(state.inflight.lock().unwrap().keys().all(|k| !k.starts_with("refresh:")));

        // DNS/private resolution failure falls back to offline record and logs error audit.
        let failed = source_snapshot_refresh(
            state_arg(&state),
            binding_fail.clone(),
            old_fail.clone(),
            None,
            None,
        )
        .await
        .unwrap();
        assert!(failed.offline_fallback);
        {
            let conn = state.db.lock().unwrap();
            let audits = repo::settings::list_outbound_audit(&conn, Some(100)).unwrap();
            assert!(audits.iter().any(|a| a.category == "fetch" && a.outcome == "cancelled"));
            assert!(audits.iter().any(|a| a.category == "fetch" && a.outcome == "error"));
        }

        // Confirm update error paths and artifact binding update via command wrapper.
        assert!(source_binding_confirm_update(
            state_arg(&state),
            "missing-refresh".into(),
            true,
        )
        .is_err());
        let no_new_record = repo::new_id();
        {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "INSERT INTO source_refresh_records (id, binding_id, old_snapshot_id, new_snapshot_id, old_hash, new_hash, diff_json, changed, offline_fallback, confirmed, created_at)
                 VALUES (?1, ?2, ?3, NULL, 'h', 'h', 'bad-json', 0, 1, 0, 1)",
                params![&no_new_record, &binding_changed, &old_changed],
            )
            .unwrap();
        }
        assert!(source_binding_confirm_update(state_arg(&state), no_new_record.clone(), true).is_err());
        let no_confirm = source_binding_confirm_update(state_arg(&state), no_new_record.clone(), false).unwrap();
        assert!(!no_confirm.confirmed);
        assert!(!no_confirm.changed);
        assert!(no_confirm.diff.is_empty());

        let missing_binding_record = repo::new_id();
        {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "INSERT INTO source_refresh_records (id, binding_id, old_snapshot_id, new_snapshot_id, old_hash, new_hash, diff_json, changed, offline_fallback, confirmed, created_at)
                 VALUES (?1, 'no-such-binding', ?2, ?3, 'h', 'h2', '[]', 1, 0, 0, 1)",
                params![&missing_binding_record, &old_changed, &changed.id],
            )
            .unwrap();
        }
        let missing_err = source_binding_confirm_update(state_arg(&state), missing_binding_record, true).unwrap_err();
        assert_eq!(missing_err.kind, ErrorKind::NotFound);

        // Artifact-bound confirm uses artifact_version_sources update branch.
        let (artifact_id, version_id, artifact_snapshot_new, artifact_refresh) = {
            let conn = state.db.lock().unwrap();
            let doc = repo::artifact::create(
                &conn,
                &dir,
                &conv_id,
                crate::contract::ArtifactType::Markdown,
                "Doc",
                "body",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let old_sid = repo::new_id();
            let new_sid = repo::new_id();
            for (sid, snippet) in [(&old_sid, "old"), (&new_sid, "new")] {
                conn.execute(
                    "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
                     VALUES (?1, 'web', 'T', 'https://example.com/a', 1, ?2, 'searchSnippet', 1, 1)",
                    params![sid, snippet],
                )
                .unwrap();
            }
            let bind_id = repo::new_id();
            conn.execute(
                "INSERT INTO artifact_version_sources (id, artifact_id, version_id, source_id, local_label, label_group, position, verification_status, created_at)
                 VALUES (?1, ?2, ?3, ?4, 'A1', 'manual', 0, 'verified', 1)",
                params![&bind_id, &doc.id, &doc.version_id, &old_sid],
            )
            .unwrap();
            let rec_id = repo::new_id();
            conn.execute(
                "INSERT INTO source_refresh_records (id, binding_id, old_snapshot_id, new_snapshot_id, old_hash, new_hash, diff_json, changed, offline_fallback, confirmed, created_at)
                 VALUES (?1, ?2, ?3, ?4, 'h1', 'h2', '[]', 1, 0, 0, 1)",
                params![&rec_id, &bind_id, &old_sid, &new_sid],
            )
            .unwrap();
            (doc.id, doc.version_id, new_sid, (rec_id, bind_id))
        };
        {
            let conn = state.db.lock().unwrap();
            assert!(validate_refresh_binding_scope(
                &conn,
                &artifact_refresh.1,
                "wrong-snapshot",
                Some(&conv_id),
            )
            .is_err());
        }
        let confirmed = source_binding_confirm_update(state_arg(&state), artifact_refresh.0, true).unwrap();
        assert!(confirmed.confirmed);
        {
            let conn = state.db.lock().unwrap();
            let bound: String = conn
                .query_row(
                    "SELECT source_id FROM artifact_version_sources WHERE id = ?1",
                    [&artifact_refresh.1],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(bound, artifact_snapshot_new);
        }
        // Missing old snapshot after binding lookup returns not found.
        let (missing_binding, missing_snapshot) = {
            let conn = state.db.lock().unwrap();
            let sid = repo::new_id();
            conn.execute(
                "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
                 VALUES (?1, 'web', 'T', 'https://example.com/a', 1, 'old', 'searchSnippet', 1, 1)",
                [&sid],
            )
            .unwrap();
            let bid = repo::new_id();
            conn.execute(
                "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, position, created_at)
                 VALUES (?1, ?2, ?3, 'MISSING', 'manual', 0, 1)",
                params![&bid, &msg_id, &sid],
            )
            .unwrap();
            conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
            conn.execute("DELETE FROM source_snapshots WHERE id = ?1", [&sid]).unwrap();
            conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
            (bid, sid)
        };
        let missing_snapshot_err = source_snapshot_refresh(
            state_arg(&state),
            missing_binding,
            missing_snapshot,
            Some("new".into()),
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(missing_snapshot_err.kind, ErrorKind::NotFound);
        let _ = (msg_id, artifact_id, version_id);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[tokio::test]
    async fn d05_fetch_outcome_handles_invalid_url_cancel_dns_block_and_wrapper() {
        assert!(fetch_source_text_http("ftp://example.com/file").await.is_none());
        assert!(matches!(
            fetch_source_text_http_outcome("not a url", None).await,
            SourceFetchOutcome::Failed
        ));

        let pre_cancelled = CancellationToken::new();
        pre_cancelled.cancel();
        assert!(matches!(
            fetch_source_text_http_outcome("https://8.8.8.8/x", Some(&pre_cancelled)).await,
            SourceFetchOutcome::Cancelled
        ));
        assert!(matches!(
            fetch_source_text_http_outcome("https://example.com/x", Some(&pre_cancelled)).await,
            SourceFetchOutcome::Cancelled
        ));

        // localhost.localdomain resolves to loopback/unspecified and must be rejected after DNS.
        let local = fetch_source_text_http_outcome("https://localhost.localdomain/x", None).await;
        assert!(matches!(local, SourceFetchOutcome::Failed));
        let no_dns = fetch_source_text_http_outcome("https://nonexistent.invalid/x", None).await;
        assert!(matches!(no_dns, SourceFetchOutcome::Failed));
        assert!(fetch_source_text_http("http://127.0.0.1/x").await.is_none());
    }

}
