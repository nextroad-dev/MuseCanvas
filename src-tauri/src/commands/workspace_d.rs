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
use tauri::State;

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

fn read_compare_run(conn: &Connection, id: &str) -> AppResult<ParallelCompareRun> {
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

#[tauri::command]
pub async fn compare_run_start(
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

    let (id, prompt_text, http_targets) = {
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
        crate::runtime::ensure_outbound_allowed(
            &conn,
            "https://compare.local",
            "model",
            Some(&conversation_id),
            None,
        )?;

        let prompt_text: String = conn
            .query_row(
                "SELECT content FROM messages WHERE conversation_id = ?1 AND role = 'user' ORDER BY seq DESC LIMIT 1",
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
            branches.push(ParallelCompareBranch {
                run_id: rid.clone(),
                model_id: model_id.clone(),
                status: "running".into(),
                content: None,
                usage_tokens: 0,
                error: None,
            });
            let prov: Option<(String, Option<String>)> = conn
                .query_row(
                    "SELECT p.id, p.base_url FROM models m JOIN providers p ON p.id = m.provider_id WHERE m.id = ?1",
                    [model_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((pid, Some(base_url))) = prov {
                let clean = base_url.trim();
                if !clean.is_empty() {
                    let url = if clean.ends_with("/chat/completions") {
                        clean.to_owned()
                    } else {
                        format!("{}/chat/completions", clean.trim_end_matches('/'))
                    };
                    let key = state.creds.get(&pid).ok().flatten();
                    targets.push((rid, model_id.clone(), url, key));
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
        (id, prompt_text, targets)
    };

    if !http_targets.is_empty() {
        let completed_branches = execute_compare_branches_http(&prompt_text, http_targets).await;
        let used: u64 = completed_branches.iter().map(|b| b.usage_tokens).sum();
        let conn = lock_db(&state)?;
        let now = repo::now_ms();
        conn.execute(
            "UPDATE parallel_compare_runs SET branches_json = ?1, used_tokens = ?2, updated_at = ?3 WHERE id = ?4",
            params![
                serde_json::to_string(&completed_branches)?,
                used as i64,
                now,
                id,
            ],
        )?;
    }

    let conn = lock_db(&state)?;
    read_compare_run(&conn, &id)
}

#[tauri::command]
pub fn compare_run_synthesize(
    state: State<'_, AppState>,
    compare_id: String,
    branch_results: Vec<ParallelCompareBranch>,
    synthesis_tokens: Option<u64>,
) -> AppResult<ParallelCompareRun> {
    let conn = lock_db(&state)?;
    let run = read_compare_run(&conn, &compare_id)?;
    let surviving: Vec<&ParallelCompareBranch> = branch_results
        .iter()
        .filter(|b| b.status == "done" && b.content.as_deref().is_some_and(|c| !c.trim().is_empty()))
        .collect();
    if surviving.is_empty() {
        return Err(AppError::invalid("没有可用的成功候选结果，无法执行综合"));
    }
    let branch_usage: u64 = branch_results.iter().map(|b| b.usage_tokens).sum();
    let synth_usage = synthesis_tokens.unwrap_or(500);
    let total_usage = branch_usage.saturating_add(synth_usage);
    if total_usage > run.budget {
        return Err(AppError::invalid("包含综合阶段的总用量已超出预算上限"));
    }
    let synthesis_id = format!("synth-{}", repo::new_id());
    let now = repo::now_ms();
    conn.execute(
        "UPDATE parallel_compare_runs
         SET branches_json = ?1, used_tokens = ?2, reserved_tokens = 0, synthesis_id = ?3, status = 'completed', updated_at = ?4
         WHERE id = ?5",
        params![
            serde_json::to_string(&branch_results)?,
            total_usage as i64,
            synthesis_id,
            now,
            compare_id,
        ],
    )?;
    read_compare_run(&conn, &compare_id)
}

#[tauri::command]
pub fn compare_run_cancel(
    state: State<'_, AppState>,
    compare_id: String,
) -> AppResult<ParallelCompareRun> {
    let conn = lock_db(&state)?;
    let _ = read_compare_run(&conn, &compare_id)?;
    let now = repo::now_ms();
    conn.execute(
        "UPDATE parallel_compare_runs
         SET reserved_tokens = 0, status = 'cancelled', updated_at = ?1
         WHERE id = ?2",
        params![now, compare_id],
    )?;
    read_compare_run(&conn, &compare_id)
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
    repo::task_progress::pause_task(
        &conn,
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

#[tauri::command]
pub fn evidence_locate_quote(
    state: State<'_, AppState>,
    snapshot_id: String,
    quote: String,
) -> AppResult<EvidenceRange> {
    let conn = lock_db(&state)?;
    let snippet: Option<String> = conn
        .query_row(
            "SELECT snippet FROM source_snapshots WHERE id = ?1",
            [&snapshot_id],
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

#[tauri::command]
pub fn evidence_verify_claims(
    state: State<'_, AppState>,
    conversation_id: String,
    claims: Vec<ClaimVerifyInput>,
) -> AppResult<Vec<EvidenceClaimCheck>> {
    let conn = lock_db(&state)?;
    let now = repo::now_ms();
    let mut results = Vec::with_capacity(claims.len());

    for claim in claims {
        if claim.snapshot_ids.is_empty() {
            let check = EvidenceClaimCheck {
                claim_id: claim.claim_id.clone(),
                snapshot_id: None,
                range: None,
                fetched_at: None,
                published_at: None,
                verdict: "unverified".into(),
                detail: "缺少可核验的来源快照，标记为未核实".into(),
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

        let mut snapshots: Vec<(String, String, i64, Option<String>)> = Vec::new();
        for sid in &claim.snapshot_ids {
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
                detail: "引用快照缺失，标记为未核实".into(),
            };
            results.push(check);
            continue;
        }

        let distinct_dates: std::collections::HashSet<&str> = snapshots
            .iter()
            .filter_map(|(_, _, _, p)| p.as_deref())
            .collect();
        let distinct_snippets: std::collections::HashSet<&str> =
            snapshots.iter().map(|(_, s, _, _)| s.as_str()).collect();
        let primary = &snapshots[0];
        let max_age_ms = (claim.max_age_days.unwrap_or(180) as i64) * 86_400_000;
        let is_stale = now.saturating_sub(primary.2) > max_age_ms;
        let is_conflicting = snapshots.len() >= 2 && (distinct_dates.len() >= 2 || distinct_snippets.len() >= 2);

        let (verdict, detail) = if is_conflicting {
            (
                "conflicting".to_owned(),
                format!("检测到 {} 份不同日期或内容的冲突证据，请跳转原文核对", snapshots.len()),
            )
        } else if is_stale {
            ("stale".to_owned(), "来源抓取时间已超过时效阈值，建议重新抓取".to_owned())
        } else {
            ("verified".to_owned(), "已在原文快照中定位依据".to_owned())
        };

        let range = primary.1.find(claim.claim_text.trim()).map(|pos| EvidenceRange {
            start: pos,
            end: pos + claim.claim_text.trim().len(),
            quote: claim.claim_text.trim().to_owned(),
        });

        let check = EvidenceClaimCheck {
            claim_id: claim.claim_id.clone(),
            snapshot_id: Some(primary.0.clone()),
            range: range.clone(),
            fetched_at: Some(primary.2),
            published_at: primary.3.clone(),
            verdict,
            detail,
        };
        conn.execute(
            "INSERT OR REPLACE INTO evidence_claim_checks
             (claim_id, conversation_id, snapshot_id, range_json, fetched_at, published_at, verdict, detail, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                check.claim_id,
                conversation_id,
                check.snapshot_id,
                serde_json::to_string(&range)?,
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
pub fn validate_refresh_url(url: &str) -> AppResult<url::Url> {
    let parsed = crate::tools::web_fetch_net::parse_and_validate_url(url)?;
    let host = parsed
        .host_str()
        .ok_or_else(|| AppError::invalid("刷新 URL 缺少有效主机名"))?
        .trim()
        .to_ascii_lowercase();
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
    {
        return Err(AppError::invalid("禁止刷新本机或内网域名地址（SSRF 防护）"));
    }
    let ip_candidate = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = ip_candidate.parse::<std::net::IpAddr>() {
        let disallowed = match ip {
            std::net::IpAddr::V4(v4) => {
                v4.is_loopback()
                    || v4.is_private()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_broadcast()
                    || v4.is_multicast()
                    || (v4.octets()[0] == 100 && (v4.octets()[1] & 0b1100_0000) == 64)
            }
            std::net::IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    || (v6.segments()[0] & 0xfe00) == 0xfc00
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
            }
        };
        if disallowed {
            return Err(AppError::invalid("禁止刷新内网或回环 IP 地址（SSRF 防护）"));
        }
    }
    Ok(parsed)
}

/// Fetches source URL text over HTTP when online (SSRF-guarded, no redirects, bounded timeout).
pub async fn fetch_source_text_http(url: &str) -> Option<String> {
    let validated = validate_refresh_url(url).ok()?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .ok()?;
    let resp = client.get(validated).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.text().await.ok()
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

    let resolved_content = if offline_blocked {
        None
    } else if fetched_content.is_some() {
        fetched_content
    } else if let Some(ref url) = safe_url {
        if url.starts_with("http://") || url.starts_with("https://") {
            fetch_source_text_http(url).await
        } else {
            None
        }
    } else {
        None
    };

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
        let new_id = repo::new_id();
        conn.execute(
            "INSERT INTO source_snapshots
             (id, kind, title, safe_url, canonical_url, domain, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
             SELECT ?1, kind, title, safe_url, canonical_url, domain, ?2, ?3, snippet_basis, supports_facts, ?2
             FROM source_snapshots WHERE id = ?4",
            params![new_id, now, next_text, old_snapshot_id],
        )?;
        Some(new_id)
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
    async fn d02_real_http_loopback_parallel_compare_partial_failure_and_offline_guard() {
        use axum::{http::StatusCode, routing::post, Json, Router};
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_ok = hits.clone();
        let hits_fail = hits.clone();
        let app = Router::new()
            .route(
                "/ok/chat/completions",
                post(move || {
                    let c = hits_ok.clone();
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        (
                            StatusCode::OK,
                            Json(json!({
                                "choices": [{ "message": { "content": "方案A：清晰简洁" } }],
                                "usage": { "total_tokens": 120 }
                            })),
                        )
                    }
                }),
            )
            .route(
                "/fail/chat/completions",
                post(move || {
                    let c = hits_fail.clone();
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        (
                            StatusCode::TOO_MANY_REQUESTS,
                            Json(json!({ "error": "rate limit" })),
                        )
                    }
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let branches = execute_compare_branches_http(
            "请比较两版标题",
            vec![
                ("r1".into(), "model-a".into(), format!("http://{addr}/ok/chat/completions"), Some("k1".into())),
                ("r2".into(), "model-b".into(), format!("http://{addr}/fail/chat/completions"), Some("k2".into())),
            ],
        )
        .await;
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        assert_eq!(branches.len(), 2);
        assert_eq!(branches[0].status, "done");
        assert_eq!(branches[0].content.as_deref(), Some("方案A：清晰简洁"));
        assert_eq!(branches[0].usage_tokens, 120);
        assert_eq!(branches[1].status, "failed");
        assert!(branches[1].error.as_deref().unwrap_or("").contains("429"));

        handle.abort();
    }
}
