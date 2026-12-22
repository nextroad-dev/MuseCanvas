//! Read-only Agent tools for searching and reading local conversation history
//! (`conversation.search` and `conversation.read`).
//!
//! Privacy & security invariants:
//! - Conversations listed in `private_sessions` are strictly invisible to BOTH tools
//!   (excluded in SQL for search, rejected as NotFound before approval/execution for read).
//! - Only `user` and `assistant` messages with status `done` or `cancelled` and non-empty
//!   content are returned; `messages.error`, credentials, and local filesystem paths are never exposed.
//! - Output size is strictly bounded by message limits, per-message character limits, and
//!   total response byte caps.

use super::{AgentTool, ToolContext, ToolDescriptor, ToolOutput, ToolRegistry};
use crate::contract::{
    AppError, AppResult, LocalSearchQuery, SearchEntityKind, SearchScope,
};
use crate::local_search::probe::{build_snippet, split_terms};
use async_trait::async_trait;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub const CONVERSATION_SEARCH_TOOL_NAME: &str = "conversation.search";
pub const CONVERSATION_READ_TOOL_NAME: &str = "conversation.read";

const SEARCH_DEFAULT_LIMIT: u32 = 8;
const SEARCH_MAX_LIMIT: u32 = 20;
const SEARCH_MAX_MATCHES_PER_CONV: usize = 3;
const SEARCH_SNIPPET_MAX_CHARS: usize = 220;
const SEARCH_MAX_QUERY_CHARS: usize = 200;
const SEARCH_MAX_RESULT_BYTES: usize = 32 * 1024;

const READ_DEFAULT_LIMIT: u32 = 12;
const READ_MAX_LIMIT: u32 = 30;
const READ_MSG_MAX_CHARS: usize = 3_000;
const READ_TOTAL_CHAR_BUDGET: usize = 36_000;
const READ_MAX_RESULT_BYTES: usize = 48 * 1024;

const TOOL_TIMEOUT: Duration = Duration::from_secs(15);

pub struct ConversationSearchTool {
    db: Arc<Mutex<Connection>>,
    data_dir: PathBuf,
}

impl ConversationSearchTool {
    pub fn new(db: Arc<Mutex<Connection>>, data_dir: PathBuf) -> Self {
        Self { db, data_dir }
    }
}

pub struct ConversationReadTool {
    db: Arc<Mutex<Connection>>,
}

impl ConversationReadTool {
    pub fn new(db: Arc<Mutex<Connection>>) -> Self {
        Self { db }
    }
}

pub fn register(
    registry: &ToolRegistry,
    db: Arc<Mutex<Connection>>,
    data_dir: PathBuf,
) -> AppResult<()> {
    registry.register(Arc::new(ConversationSearchTool::new(db.clone(), data_dir)))?;
    registry.register(Arc::new(ConversationReadTool::new(db)))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConversationSearchArgs {
    query: String,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    include_archived: Option<bool>,
    #[serde(default)]
    include_current: Option<bool>,
    #[serde(default)]
    from_ms: Option<i64>,
    #[serde(default)]
    to_ms: Option<i64>,
    #[serde(default)]
    limit: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConversationReadArgs {
    conversation_id: String,
    #[serde(default)]
    around_message_id: Option<String>,
    #[serde(default)]
    before_message_id: Option<String>,
    #[serde(default)]
    after_message_id: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
}

#[derive(Debug, Clone)]
struct ConvMeta {
    id: String,
    title: String,
    archived: bool,
    archived_at: Option<i64>,
    project_id: Option<String>,
    project_name: Option<String>,
    updated_at: i64,
}

#[derive(Debug, Clone)]
struct ReadableMessage {
    id: String,
    role: String,
    content: String,
    created_at: i64,
}

fn is_private_session(conn: &Connection, conversation_id: &str) -> AppResult<bool> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM private_sessions WHERE id = ?1)",
        [conversation_id],
        |r| r.get(0),
    )?;
    Ok(exists)
}

fn load_non_private_meta(conn: &Connection, conversation_id: &str) -> AppResult<Option<ConvMeta>> {
    conn.query_row(
        "SELECT c.id, c.title, c.archived, c.archived_at, c.project_id, p.name, c.updated_at
         FROM conversations c
         LEFT JOIN projects p ON p.id = c.project_id
         WHERE c.id = ?1
           AND NOT EXISTS (SELECT 1 FROM private_sessions ps WHERE ps.id = c.id)",
        [conversation_id],
        |r| {
            let archived_raw: i64 = r.get(2)?;
            Ok(ConvMeta {
                id: r.get(0)?,
                title: r.get(1)?,
                archived: archived_raw != 0,
                archived_at: r.get(3)?,
                project_id: r.get(4)?,
                project_name: r.get(5)?,
                updated_at: r.get(6)?,
            })
        },
    )
    .optional()
    .map_err(Into::into)
}

fn truncate_chars(text: &str, max_chars: usize) -> (String, bool) {
    let mut chars = text.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    let truncated = chars.next().is_some();
    (taken, truncated)
}

fn validate_search_args(
    conn: &Connection,
    context: &ToolContext,
    args: &ConversationSearchArgs,
) -> AppResult<(String, Option<String>, bool, bool, usize)> {
    let query = args.query.trim();
    if query.is_empty() {
        return Err(AppError::invalid("query 不能为空"));
    }
    if query.chars().count() > SEARCH_MAX_QUERY_CHARS {
        return Err(AppError::invalid(format!(
            "query 长度不能超过 {SEARCH_MAX_QUERY_CHARS} 个字符"
        )));
    }
    if let (Some(from), Some(to)) = (args.from_ms, args.to_ms) {
        if from > to {
            return Err(AppError::invalid("fromMs 不能大于 toMs"));
        }
    }
    let scope_str = args
        .scope
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("all");
    let scoped_project_id = match scope_str {
        "all" => None,
        "project" => {
            let pid: Option<String> = conn
                .query_row(
                    "SELECT project_id FROM conversations WHERE id = ?1",
                    [&context.conversation_id],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            match pid {
                Some(p) => Some(p),
                None => {
                    return Err(AppError::invalid(
                        "当前会话未归属任何项目，无法按 project 范围检索，请改用 scope=\"all\"",
                    ));
                }
            }
        }
        other => {
            return Err(AppError::invalid(format!(
                "不支持的 scope 值「{other}」，仅支持 \"all\" 或 \"project\""
            )));
        }
    };
    let include_archived = args.include_archived.unwrap_or(true);
    let include_current = args.include_current.unwrap_or(false);
    let limit = args
        .limit
        .unwrap_or(SEARCH_DEFAULT_LIMIT)
        .clamp(1, SEARCH_MAX_LIMIT) as usize;
    Ok((
        query.to_owned(),
        scoped_project_id,
        include_archived,
        include_current,
        limit,
    ))
}

fn search_schema() -> Value {
    json!({
        "type": "object",
        "description": "按关键词检索本机历史会话（含已归档会话，自动排除无痕会话），返回匹配会话与消息摘要。需要详读上下文时再调用 conversation.read。",
        "properties": {
            "query": {
                "type": "string",
                "minLength": 1,
                "maxLength": 200,
                "description": "检索关键词或短语（支持多词空格分隔）"
            },
            "scope": {
                "type": "string",
                "enum": ["all", "project"],
                "description": "检索范围：all（全部非无痕历史会话，默认）或 project（仅当前会话所属项目）"
            },
            "includeArchived": {
                "type": "boolean",
                "description": "是否包含已归档会话，默认 true"
            },
            "includeCurrent": {
                "type": "boolean",
                "description": "是否包含当前会话，默认 false（避免重复检索已在上下文窗口中的内容）"
            },
            "fromMs": {
                "type": "integer",
                "description": "可选：起始时间（Unix 毫秒时间戳）"
            },
            "toMs": {
                "type": "integer",
                "description": "可选：结束时间（Unix 毫秒时间戳）"
            },
            "limit": {
                "type": "integer",
                "minimum": 1,
                "maximum": 20,
                "description": "最多返回的匹配会话数量（1–20，默认 8）"
            }
        },
        "required": ["query"],
        "additionalProperties": false
    })
}

fn read_schema() -> Value {
    json!({
        "type": "object",
        "description": "只读读取指定非无痕历史会话的局部消息上下文（受条数与字符预算限制，支持围绕命中消息或向前/向后翻页）。",
        "properties": {
            "conversationId": {
                "type": "string",
                "minLength": 1,
                "description": "目标历史会话 ID（通常来自 conversation.search 返回结果）"
            },
            "aroundMessageId": {
                "type": "string",
                "minLength": 1,
                "description": "可选：围绕指定消息 ID 读取前后上下文（与 beforeMessageId/afterMessageId 互斥）"
            },
            "beforeMessageId": {
                "type": "string",
                "minLength": 1,
                "description": "可选：读取早于该消息 ID 的更早历史（向更早翻页）"
            },
            "afterMessageId": {
                "type": "string",
                "minLength": 1,
                "description": "可选：读取晚于该消息 ID 的更新历史（向更新翻页）"
            },
            "limit": {
                "type": "integer",
                "minimum": 1,
                "maximum": 30,
                "description": "读取消息条数上限（1–30，默认 12）"
            }
        },
        "required": ["conversationId"],
        "additionalProperties": false
    })
}

#[async_trait]
impl AgentTool for ConversationSearchTool {
    fn descriptor(&self) -> ToolDescriptor {
        ToolDescriptor {
            name: CONVERSATION_SEARCH_TOOL_NAME.to_owned(),
            description: "检索本机历史会话标题与消息摘要（包含已归档会话，自动排除无痕会话）。需阅读完整上下文时请继续调用 conversation.read。"
                .to_owned(),
            input_schema: search_schema(),
            permission: "检索本机非无痕历史会话摘要".to_owned(),
            target: "local conversation history".to_owned(),
            outbound_fields: vec!["query".to_owned()],
            result_destination: "current model request".to_owned(),
            timeout: TOOL_TIMEOUT,
            max_result_bytes: SEARCH_MAX_RESULT_BYTES,
        }
    }

    fn precheck(&self, context: &ToolContext, arguments: &Value) -> AppResult<()> {
        let args: ConversationSearchArgs = serde_json::from_value(arguments.clone())
            .map_err(|e| AppError::invalid(format!("conversation.search 参数无效：{e}")))?;
        let conn = self
            .db
            .lock()
            .map_err(|_| AppError::internal("database lock poisoned"))?;
        let _ = validate_search_args(&conn, context, &args)?;
        Ok(())
    }

    async fn execute(
        &self,
        context: ToolContext,
        arguments: Value,
        cancel: CancellationToken,
    ) -> AppResult<ToolOutput> {
        if cancel.is_cancelled() {
            return Err(AppError::invalid("conversation search cancelled"));
        }
        let args: ConversationSearchArgs = serde_json::from_value(arguments)
            .map_err(|e| AppError::invalid(format!("conversation.search 参数无效：{e}")))?;

        let (payload, conv_count, match_count) = {
            let conn = self
                .db
                .lock()
                .map_err(|_| AppError::internal("database lock poisoned"))?;
            let (query, scoped_project_id, include_archived, include_current, limit) =
                validate_search_args(&conn, &context, &args)?;

            let terms = split_terms(&query);
            let lower_terms: Vec<String> = terms.iter().map(|t| t.to_lowercase()).collect();

            struct MatchItem {
                message_id: String,
                role: String,
                snippet: String,
                created_at: i64,
            }
            struct GroupedConv {
                meta: ConvMeta,
                matched_in_title: bool,
                matches: Vec<MatchItem>,
                seen_msg_ids: HashSet<String>,
            }

            let mut grouped: HashMap<String, GroupedConv> = HashMap::new();

            // 1. Title search across non-private conversations.
            let mut title_stmt = conn.prepare(
                "SELECT c.id, c.title, c.archived, c.archived_at, c.project_id, p.name, c.updated_at
                 FROM conversations c
                 LEFT JOIN projects p ON p.id = c.project_id
                 WHERE NOT EXISTS (SELECT 1 FROM private_sessions ps WHERE ps.id = c.id)
                   AND (?1 = 1 OR c.archived = 0)
                   AND (?2 = 1 OR c.id != ?3)
                   AND (?4 IS NULL OR c.project_id = ?4)
                   AND (?5 IS NULL OR c.updated_at >= ?5)
                   AND (?6 IS NULL OR c.updated_at <= ?6)
                 ORDER BY c.updated_at DESC, c.id DESC
                 LIMIT 500",
            )?;
            let title_rows = title_stmt.query_map(
                params![
                    if include_archived { 1i64 } else { 0i64 },
                    if include_current { 1i64 } else { 0i64 },
                    &context.conversation_id,
                    scoped_project_id.as_deref(),
                    args.from_ms,
                    args.to_ms,
                ],
                |r| {
                    let archived_raw: i64 = r.get(2)?;
                    Ok(ConvMeta {
                        id: r.get(0)?,
                        title: r.get(1)?,
                        archived: archived_raw != 0,
                        archived_at: r.get(3)?,
                        project_id: r.get(4)?,
                        project_name: r.get(5)?,
                        updated_at: r.get(6)?,
                    })
                },
            )?;
            for row in title_rows {
                if cancel.is_cancelled() {
                    return Err(AppError::invalid("conversation search cancelled"));
                }
                let meta = row?;
                let title_lower = meta.title.to_lowercase();
                if !lower_terms.is_empty() && lower_terms.iter().all(|t| title_lower.contains(t)) {
                    grouped.entry(meta.id.clone()).or_insert_with(|| GroupedConv {
                        meta,
                        matched_in_title: true,
                        matches: Vec::new(),
                        seen_msg_ids: HashSet::new(),
                    });
                }
            }
            drop(title_stmt);

            // 2. Message body search via local_search index (FTS5 / bounded LIKE fallback).
            let search_query = LocalSearchQuery {
                search_id: None,
                query: query.clone(),
                scope: if scoped_project_id.is_some() {
                    SearchScope::Project
                } else {
                    SearchScope::All
                },
                project_id: scoped_project_id.clone(),
                conversation_id: None,
                entity_kind: SearchEntityKind::Message,
                artifact_type: None,
                include_historical_versions: false,
                from_ms: args.from_ms,
                to_ms: args.to_ms,
                limit: Some(100),
                offset: Some(0),
            };
            let local_res =
                crate::local_search::query::search(&conn, &self.data_dir, &search_query, &cancel)?;
            if local_res.cancelled {
                return Err(AppError::invalid("conversation search cancelled"));
            }

            let mut private_cache: HashMap<String, bool> = HashMap::new();
            let mut meta_cache: HashMap<String, Option<ConvMeta>> = HashMap::new();

            for hit in local_res.hits {
                if cancel.is_cancelled() {
                    return Err(AppError::invalid("conversation search cancelled"));
                }
                if !include_current && hit.conversation_id == context.conversation_id {
                    continue;
                }
                let is_priv = match private_cache.get(&hit.conversation_id) {
                    Some(v) => *v,
                    None => {
                        let v = is_private_session(&conn, &hit.conversation_id)?;
                        private_cache.insert(hit.conversation_id.clone(), v);
                        v
                    }
                };
                if is_priv {
                    continue;
                }
                let meta_opt = if let Some(cached) = meta_cache.get(&hit.conversation_id) {
                    cached.clone()
                } else {
                    let loaded = load_non_private_meta(&conn, &hit.conversation_id)?;
                    meta_cache.insert(hit.conversation_id.clone(), loaded.clone());
                    loaded
                };
                let Some(meta) = meta_opt else {
                    continue;
                };
                if !include_archived && meta.archived {
                    continue;
                }
                if let Some(ref pid) = scoped_project_id {
                    if meta.project_id.as_deref() != Some(pid.as_str()) {
                        continue;
                    }
                }
                let msg_row: Option<(String, String, i64)> = conn
                    .query_row(
                        "SELECT role, content, created_at FROM messages
                         WHERE id = ?1
                           AND conversation_id = ?2
                           AND role IN ('user', 'assistant')
                           AND status IN ('done', 'cancelled')
                           AND TRIM(content) != ''",
                        params![&hit.entity_id, &hit.conversation_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((role, body, created_at)) = msg_row else {
                    continue;
                };
                let entry = grouped
                    .entry(meta.id.clone())
                    .or_insert_with(|| GroupedConv {
                        meta,
                        matched_in_title: false,
                        matches: Vec::new(),
                        seen_msg_ids: HashSet::new(),
                    });
                if entry.matches.len() < SEARCH_MAX_MATCHES_PER_CONV
                    && entry.seen_msg_ids.insert(hit.entity_id.clone())
                {
                    let snippet = build_snippet(&body, &terms, SEARCH_SNIPPET_MAX_CHARS);
                    entry.matches.push(MatchItem {
                        message_id: hit.entity_id,
                        role,
                        snippet,
                        created_at,
                    });
                }
            }

            let mut results: Vec<GroupedConv> = grouped.into_values().collect();
            results.sort_by(|a, b| {
                let score_a =
                    (if a.matched_in_title { 2usize } else { 0 }) + a.matches.len();
                let score_b =
                    (if b.matched_in_title { 2usize } else { 0 }) + b.matches.len();
                score_b
                    .cmp(&score_a)
                    .then_with(|| b.meta.updated_at.cmp(&a.meta.updated_at))
                    .then_with(|| b.meta.id.cmp(&a.meta.id))
            });
            let total_matched = results.len();
            results.truncate(limit);

            let mut total_matches = 0usize;
            let items: Vec<Value> = results
                .into_iter()
                .map(|g| {
                    total_matches += g.matches.len();
                    let matches: Vec<Value> = g
                        .matches
                        .into_iter()
                        .map(|m| {
                            json!({
                                "messageId": m.message_id,
                                "role": m.role,
                                "snippet": m.snippet,
                                "createdAt": m.created_at,
                            })
                        })
                        .collect();
                    json!({
                        "conversationId": g.meta.id,
                        "title": g.meta.title,
                        "archived": g.meta.archived,
                        "archivedAt": g.meta.archived_at,
                        "projectName": g.meta.project_name,
                        "updatedAt": g.meta.updated_at,
                        "matchedInTitle": g.matched_in_title,
                        "matches": matches,
                    })
                })
                .collect();

            let payload = json!({
                "query": query,
                "mode": local_res.mode,
                "totalMatchedConversations": total_matched,
                "returnedConversations": items.len(),
                "conversations": items,
            });
            (payload, items.len(), total_matches)
        };

        let content = serde_json::to_string_pretty(&payload)
            .map_err(|e| AppError::internal(format!("serialize conversation search: {e}")))?;
        let summary = if conv_count == 0 {
            "未检索到匹配的历史会话".to_owned()
        } else {
            format!("检索到 {conv_count} 个相关历史会话（{match_count} 条命中摘要）")
        };

        Ok(ToolOutput {
            content,
            summary,
            side_effect_committed: false,
            artifact_id: None,
            artifact_version_id: None,
            artifact_title: None,
            artifact_type: None,
            artifact_operation: None,
            compute_result: None,
        })
    }
}

fn validate_read_args(
    conn: &Connection,
    args: &ConversationReadArgs,
) -> AppResult<(ConvMeta, Option<String>, Option<String>, Option<String>, usize)> {
    let cid = args.conversation_id.trim();
    if cid.is_empty() {
        return Err(AppError::invalid("conversationId 不能为空"));
    }
    let around = args
        .around_message_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let before = args
        .before_message_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let after = args
        .after_message_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let cursor_count = [around.is_some(), before.is_some(), after.is_some()]
        .into_iter()
        .filter(|b| *b)
        .count();
    if cursor_count > 1 {
        return Err(AppError::invalid(
            "aroundMessageId、beforeMessageId、afterMessageId 最多只能同时指定一个",
        ));
    }

    // Private sessions are treated identically to nonexistent conversations (zero leakage).
    let Some(meta) = load_non_private_meta(conn, cid)? else {
        return Err(AppError::not_found("找不到指定的历史会话"));
    };
    let limit = args
        .limit
        .unwrap_or(READ_DEFAULT_LIMIT)
        .clamp(1, READ_MAX_LIMIT) as usize;
    Ok((meta, around, before, after, limit))
}

fn find_message_anchor(
    conn: &Connection,
    conversation_id: &str,
    message_id: &str,
) -> AppResult<(i64, String)> {
    conn.query_row(
        "SELECT created_at, id FROM messages
         WHERE id = ?1
           AND conversation_id = ?2
           AND role IN ('user', 'assistant')
           AND status IN ('done', 'cancelled')
           AND TRIM(content) != ''",
        params![message_id, conversation_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()?
    .ok_or_else(|| AppError::not_found("在指定历史会话中找不到该定位消息"))
}

fn query_older_messages(
    conn: &Connection,
    conversation_id: &str,
    anchor: Option<(i64, &str)>,
    limit_plus_one: usize,
) -> AppResult<(Vec<ReadableMessage>, bool)> {
    let mut rows = match anchor {
        Some((ts, mid)) => {
            let mut stmt = conn.prepare(
                "SELECT id, role, content, created_at FROM messages
                 WHERE conversation_id = ?1
                   AND role IN ('user', 'assistant')
                   AND status IN ('done', 'cancelled')
                   AND TRIM(content) != ''
                   AND (created_at < ?2 OR (created_at = ?2 AND id < ?3))
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?4",
            )?;
            let rows = stmt
                .query_map(
                    params![conversation_id, ts, mid, limit_plus_one as i64],
                    |r| {
                        Ok(ReadableMessage {
                            id: r.get(0)?,
                            role: r.get(1)?,
                            content: r.get(2)?,
                            created_at: r.get(3)?,
                        })
                    },
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        }
        None => {
            let mut stmt = conn.prepare(
                "SELECT id, role, content, created_at FROM messages
                 WHERE conversation_id = ?1
                   AND role IN ('user', 'assistant')
                   AND status IN ('done', 'cancelled')
                   AND TRIM(content) != ''
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?2",
            )?;
            let rows = stmt
                .query_map(params![conversation_id, limit_plus_one as i64], |r| {
                    Ok(ReadableMessage {
                        id: r.get(0)?,
                        role: r.get(1)?,
                        content: r.get(2)?,
                        created_at: r.get(3)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        }
    };
    let limit = limit_plus_one.saturating_sub(1);
    let has_more = rows.len() > limit;
    if has_more {
        rows.truncate(limit);
    }
    rows.reverse();
    Ok((rows, has_more))
}

fn query_newer_messages(
    conn: &Connection,
    conversation_id: &str,
    anchor: (i64, &str),
    limit_plus_one: usize,
) -> AppResult<(Vec<ReadableMessage>, bool)> {
    let mut stmt = conn.prepare(
        "SELECT id, role, content, created_at FROM messages
         WHERE conversation_id = ?1
           AND role IN ('user', 'assistant')
           AND status IN ('done', 'cancelled')
           AND TRIM(content) != ''
           AND (created_at > ?2 OR (created_at = ?2 AND id > ?3))
         ORDER BY created_at ASC, id ASC
         LIMIT ?4",
    )?;
    let mut rows = stmt
        .query_map(
            params![conversation_id, anchor.0, anchor.1, limit_plus_one as i64],
            |r| {
                Ok(ReadableMessage {
                    id: r.get(0)?,
                    role: r.get(1)?,
                    content: r.get(2)?,
                    created_at: r.get(3)?,
                })
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let limit = limit_plus_one.saturating_sub(1);
    let has_more = rows.len() > limit;
    if has_more {
        rows.truncate(limit);
    }
    Ok((rows, has_more))
}

fn exists_older_than(conn: &Connection, conversation_id: &str, ts: i64, id: &str) -> AppResult<bool> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM messages
             WHERE conversation_id = ?1
               AND role IN ('user', 'assistant')
               AND status IN ('done', 'cancelled')
               AND TRIM(content) != ''
               AND (created_at < ?2 OR (created_at = ?2 AND id < ?3))
         )",
        params![conversation_id, ts, id],
        |r| r.get(0),
    )?;
    Ok(exists)
}

fn exists_newer_than(conn: &Connection, conversation_id: &str, ts: i64, id: &str) -> AppResult<bool> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM messages
             WHERE conversation_id = ?1
               AND role IN ('user', 'assistant')
               AND status IN ('done', 'cancelled')
               AND TRIM(content) != ''
               AND (created_at > ?2 OR (created_at = ?2 AND id > ?3))
         )",
        params![conversation_id, ts, id],
        |r| r.get(0),
    )?;
    Ok(exists)
}

#[async_trait]
impl AgentTool for ConversationReadTool {
    fn descriptor(&self) -> ToolDescriptor {
        ToolDescriptor {
            name: CONVERSATION_READ_TOOL_NAME.to_owned(),
            description: "只读读取指定非无痕历史会话的局部消息上下文（含已归档会话），支持围绕命中消息或按游标前后翻页。"
                .to_owned(),
            input_schema: read_schema(),
            permission: "读取本机非无痕历史会话消息片段".to_owned(),
            target: "local conversation history".to_owned(),
            outbound_fields: vec!["conversationId".to_owned()],
            result_destination: "current model request".to_owned(),
            timeout: TOOL_TIMEOUT,
            max_result_bytes: READ_MAX_RESULT_BYTES,
        }
    }

    fn precheck(&self, _context: &ToolContext, arguments: &Value) -> AppResult<()> {
        let args: ConversationReadArgs = serde_json::from_value(arguments.clone())
            .map_err(|e| AppError::invalid(format!("conversation.read 参数无效：{e}")))?;
        let conn = self
            .db
            .lock()
            .map_err(|_| AppError::internal("database lock poisoned"))?;
        let (meta, around, before, after, _limit) = validate_read_args(&conn, &args)?;
        if let Some(ref mid) = around {
            let _ = find_message_anchor(&conn, &meta.id, mid)?;
        } else if let Some(ref mid) = before {
            let _ = find_message_anchor(&conn, &meta.id, mid)?;
        } else if let Some(ref mid) = after {
            let _ = find_message_anchor(&conn, &meta.id, mid)?;
        }
        Ok(())
    }

    async fn execute(
        &self,
        _context: ToolContext,
        arguments: Value,
        cancel: CancellationToken,
    ) -> AppResult<ToolOutput> {
        if cancel.is_cancelled() {
            return Err(AppError::invalid("conversation read cancelled"));
        }
        let args: ConversationReadArgs = serde_json::from_value(arguments)
            .map_err(|e| AppError::invalid(format!("conversation.read 参数无效：{e}")))?;

        let (payload, title, count) = {
            let conn = self
                .db
                .lock()
                .map_err(|_| AppError::internal("database lock poisoned"))?;
            let (meta, around, before, after, limit) = validate_read_args(&conn, &args)?;

            let (raw_messages, has_older, has_newer) = if let Some(mid) = around {
                let anchor = find_message_anchor(&conn, &meta.id, &mid)?;
                let center: ReadableMessage = conn.query_row(
                    "SELECT id, role, content, created_at FROM messages WHERE id = ?1 AND conversation_id = ?2",
                    params![&mid, &meta.id],
                    |r| {
                        Ok(ReadableMessage {
                            id: r.get(0)?,
                            role: r.get(1)?,
                            content: r.get(2)?,
                            created_at: r.get(3)?,
                        })
                    },
                )?;
                let before_quota = limit.saturating_sub(1) / 2;
                let after_quota = limit.saturating_sub(1).saturating_sub(before_quota);
                let (older, mut more_older) = if before_quota > 0 {
                    query_older_messages(&conn, &meta.id, Some((anchor.0, &anchor.1)), before_quota + 1)?
                } else {
                    (Vec::new(), exists_older_than(&conn, &meta.id, anchor.0, &anchor.1)?)
                };
                let (newer, mut more_newer) = if after_quota > 0 {
                    query_newer_messages(&conn, &meta.id, (anchor.0, &anchor.1), after_quota + 1)?
                } else {
                    (Vec::new(), exists_newer_than(&conn, &meta.id, anchor.0, &anchor.1)?)
                };
                let mut combined = Vec::with_capacity(older.len() + 1 + newer.len());
                combined.extend(older);
                combined.push(center);
                combined.extend(newer);
                if let Some(first) = combined.first() {
                    more_older = more_older || exists_older_than(&conn, &meta.id, first.created_at, &first.id)?;
                }
                if let Some(last) = combined.last() {
                    more_newer = more_newer || exists_newer_than(&conn, &meta.id, last.created_at, &last.id)?;
                }
                (combined, more_older, more_newer)
            } else if let Some(mid) = before {
                let anchor = find_message_anchor(&conn, &meta.id, &mid)?;
                let (msgs, more_older) =
                    query_older_messages(&conn, &meta.id, Some((anchor.0, &anchor.1)), limit + 1)?;
                (msgs, more_older, true)
            } else if let Some(mid) = after {
                let anchor = find_message_anchor(&conn, &meta.id, &mid)?;
                let (msgs, more_newer) =
                    query_newer_messages(&conn, &meta.id, (anchor.0, &anchor.1), limit + 1)?;
                (msgs, true, more_newer)
            } else {
                let (msgs, more_older) = query_older_messages(&conn, &meta.id, None, limit + 1)?;
                (msgs, more_older, false)
            };

            let mut remaining_budget = READ_TOTAL_CHAR_BUDGET;
            let mut budget_truncated = false;
            let mut rendered = Vec::with_capacity(raw_messages.len());
            for msg in raw_messages {
                if remaining_budget == 0 {
                    budget_truncated = true;
                    break;
                }
                let allowed = READ_MSG_MAX_CHARS.min(remaining_budget);
                let (clipped, was_truncated) = truncate_chars(&msg.content, allowed);
                remaining_budget = remaining_budget.saturating_sub(clipped.chars().count());
                if was_truncated && allowed < READ_MSG_MAX_CHARS {
                    budget_truncated = true;
                }
                rendered.push(json!({
                    "messageId": msg.id,
                    "role": msg.role,
                    "content": clipped,
                    "truncated": was_truncated,
                    "createdAt": msg.created_at,
                }));
            }

            let count = rendered.len();
            let payload = json!({
                "conversation": {
                    "conversationId": meta.id,
                    "title": meta.title,
                    "archived": meta.archived,
                    "archivedAt": meta.archived_at,
                    "projectName": meta.project_name,
                    "updatedAt": meta.updated_at,
                },
                "messages": rendered,
                "hasOlder": has_older,
                "hasNewer": has_newer,
                "budgetTruncated": budget_truncated,
            });
            (payload, meta.title, count)
        };

        let content = serde_json::to_string_pretty(&payload)
            .map_err(|e| AppError::internal(format!("serialize conversation read: {e}")))?;
        let summary = format!("已读取《{title}》中的 {count} 条消息");
        Ok(ToolOutput {
            content,
            summary,
            side_effect_committed: false,
            artifact_id: None,
            artifact_version_id: None,
            artifact_title: None,
            artifact_type: None,
            artifact_operation: None,
            compute_result: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{ErrorKind, MessageRole, MessageStatus};
    use crate::repo;

    fn ctx(conversation_id: &str) -> ToolContext {
        ToolContext {
            conversation_id: conversation_id.to_owned(),
            assistant_message_id: "asst-1".into(),
            request_id: "req-1".into(),
            call_id: "call-1".into(),
        }
    }

    #[tokio::test]
    async fn search_finds_active_and_archived_and_excludes_private_and_current() {
        let conn = repo::test_conn();
        let current = repo::conversation::create(&conn, "当前对话").unwrap();
        let active = repo::conversation::create(&conn, "季度预算复盘").unwrap();
        let archived = repo::conversation::create(&conn, "老项目归档讨论").unwrap();
        let private = repo::conversation::create(&conn, "绝密无痕方案").unwrap();

        let m_cur = repo::message::insert(
            &conn,
            &current.id,
            MessageRole::User,
            "火星探测器预算表",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let m_act = repo::message::insert(
            &conn,
            &active.id,
            MessageRole::User,
            "火星探测器预算表在第三季度需要增加 20%",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let m_arc = repo::message::insert(
            &conn,
            &archived.id,
            MessageRole::Assistant,
            "归档记录：火星探测器预算表最终定稿",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let m_priv = repo::message::insert(
            &conn,
            &private.id,
            MessageRole::User,
            "无痕内容：火星探测器预算表与绝密无痕方案",
            MessageStatus::Done,
            None,
        )
        .unwrap();

        repo::conversation::set_archived(&conn, &archived.id, true).unwrap();
        conn.execute("INSERT INTO private_sessions(id) VALUES (?1)", [&private.id])
            .unwrap();
        crate::local_search::index::ensure_index(&conn).unwrap();
        for mid in [&m_cur.id, &m_act.id, &m_arc.id, &m_priv.id] {
            crate::local_search::index::upsert_message(&conn, mid).unwrap();
        }

        let db = Arc::new(Mutex::new(conn));
        let tool = ConversationSearchTool::new(db.clone(), PathBuf::new());
        let out = tool
            .execute(
                ctx(&current.id),
                json!({ "query": "火星探测器" }),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let val: Value = serde_json::from_str(&out.content).unwrap();
        let ids: Vec<&str> = val["conversations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["conversationId"].as_str().unwrap())
            .collect();
        assert!(ids.contains(&active.id.as_str()));
        assert!(ids.contains(&archived.id.as_str()));
        assert!(!ids.contains(&current.id.as_str()), "current excluded by default");
        assert!(!ids.contains(&private.id.as_str()), "private session MUST NEVER leak");

        // Excluding archived omits archived conversation.
        let out_no_arch = tool
            .execute(
                ctx(&current.id),
                json!({ "query": "火星探测器", "includeArchived": false }),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let val2: Value = serde_json::from_str(&out_no_arch.content).unwrap();
        let ids2: Vec<&str> = val2["conversations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["conversationId"].as_str().unwrap())
            .collect();
        assert_eq!(ids2, vec![active.id.as_str()]);

        // Searching private session's title returns zero matches.
        let out_priv = tool
            .execute(
                ctx(&current.id),
                json!({ "query": "绝密无痕方案" }),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let val3: Value = serde_json::from_str(&out_priv.content).unwrap();
        assert_eq!(val3["returnedConversations"].as_u64().unwrap(), 0);
    }

    #[tokio::test]
    async fn search_respects_project_scope_and_title_matches() {
        let conn = repo::test_conn();
        let p1 = crate::projects::repo::create(&conn, "项目甲", None, None).unwrap();
        let p2 = crate::projects::repo::create(&conn, "项目乙", None, None).unwrap();
        let current = repo::conversation::create_or_reuse_empty(&conn, "当前", Some(&p1.id)).unwrap();
        let same_proj =
            repo::conversation::create_or_reuse_empty(&conn, "星云架构设计", Some(&p1.id)).unwrap();
        let other_proj =
            repo::conversation::create_or_reuse_empty(&conn, "星云架构设计副本", Some(&p2.id))
                .unwrap();
        let _ = other_proj;

        let db = Arc::new(Mutex::new(conn));
        let tool = ConversationSearchTool::new(db, PathBuf::new());
        let out = tool
            .execute(
                ctx(&current.id),
                json!({ "query": "星云架构", "scope": "project" }),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let val: Value = serde_json::from_str(&out.content).unwrap();
        let convs = val["conversations"].as_array().unwrap();
        assert_eq!(convs.len(), 1);
        assert_eq!(convs[0]["conversationId"].as_str(), Some(same_proj.id.as_str()));
        assert_eq!(convs[0]["matchedInTitle"].as_bool(), Some(true));
        assert_eq!(convs[0]["projectName"].as_str(), Some("项目甲"));
    }

    #[tokio::test]
    async fn read_supports_windows_truncation_and_blocks_private_sessions() {
        let conn = repo::test_conn();
        let target = repo::conversation::create(&conn, "架构讨论").unwrap();
        let private = repo::conversation::create(&conn, "无痕会话").unwrap();
        conn.execute("INSERT INTO private_sessions(id) VALUES (?1)", [&private.id])
            .unwrap();

        let mut msg_ids = Vec::new();
        for i in 1..=5 {
            let m = repo::message::insert(
                &conn,
                &target.id,
                if i % 2 == 1 {
                    MessageRole::User
                } else {
                    MessageRole::Assistant
                },
                &format!("消息 #{i} {}", "甲".repeat(if i == 3 { 3_500 } else { 10 })),
                MessageStatus::Done,
                None,
            )
            .unwrap();
            conn.execute(
                "UPDATE messages SET created_at = ?1 WHERE id = ?2",
                params![i as i64 * 1000, &m.id],
            )
            .unwrap();
            msg_ids.push(m.id);
        }
        // Failed message must never appear in readable history.
        repo::message::insert(
            &conn,
            &target.id,
            MessageRole::Assistant,
            "内部错误草稿",
            MessageStatus::Error,
            None,
        )
        .unwrap();

        let db = Arc::new(Mutex::new(conn));
        let tool = ConversationReadTool::new(db);

        // Private session must fail in BOTH precheck and execute with NotFound.
        let priv_err = tool
            .precheck(&ctx("other"), &json!({ "conversationId": private.id }))
            .unwrap_err();
        assert_eq!(priv_err.kind, ErrorKind::NotFound);
        let priv_exec_err = tool
            .execute(
                ctx("other"),
                json!({ "conversationId": private.id }),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert_eq!(priv_exec_err.kind, ErrorKind::NotFound);

        // Latest window of 2 -> messages 4 and 5, hasOlder = true, hasNewer = false.
        let latest = tool
            .execute(
                ctx("other"),
                json!({ "conversationId": target.id, "limit": 2 }),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let v_latest: Value = serde_json::from_str(&latest.content).unwrap();
        assert_eq!(v_latest["hasOlder"].as_bool(), Some(true));
        assert_eq!(v_latest["hasNewer"].as_bool(), Some(false));
        let latest_ids: Vec<&str> = v_latest["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["messageId"].as_str().unwrap())
            .collect();
        assert_eq!(latest_ids, vec![msg_ids[3].as_str(), msg_ids[4].as_str()]);

        // Around message #3 with limit=3 -> #2, #3 (truncated), #4.
        let around = tool
            .execute(
                ctx("other"),
                json!({ "conversationId": target.id, "aroundMessageId": msg_ids[2], "limit": 3 }),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let v_around: Value = serde_json::from_str(&around.content).unwrap();
        let around_msgs = v_around["messages"].as_array().unwrap();
        assert_eq!(around_msgs.len(), 3);
        assert_eq!(around_msgs[1]["messageId"].as_str(), Some(msg_ids[2].as_str()));
        assert_eq!(around_msgs[1]["truncated"].as_bool(), Some(true));
        assert_eq!(v_around["hasOlder"].as_bool(), Some(true));
        assert_eq!(v_around["hasNewer"].as_bool(), Some(true));

        // Before message #3 -> #1, #2.
        let before = tool
            .execute(
                ctx("other"),
                json!({ "conversationId": target.id, "beforeMessageId": msg_ids[2], "limit": 5 }),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let v_before: Value = serde_json::from_str(&before.content).unwrap();
        let before_ids: Vec<&str> = v_before["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["messageId"].as_str().unwrap())
            .collect();
        assert_eq!(before_ids, vec![msg_ids[0].as_str(), msg_ids[1].as_str()]);
        assert_eq!(v_before["hasOlder"].as_bool(), Some(false));
        assert_eq!(v_before["hasNewer"].as_bool(), Some(true));
    }

    #[tokio::test]
    async fn search_argument_validation_and_database_errors_are_reported() {
        let conn = repo::test_conn();
        let current = repo::conversation::create(&conn, "当前").unwrap();
        let db = Arc::new(Mutex::new(conn));
        let tool = ConversationSearchTool::new(db.clone(), PathBuf::new());

        for (arguments, context) in [
            (json!({}), ctx(&current.id)),
            (json!({"query": "   "}), ctx(&current.id)),
            (json!({"query": "x".repeat(201)}), ctx(&current.id)),
            (
                json!({"query": "ok", "fromMs": 20, "toMs": 10}),
                ctx(&current.id),
            ),
            (
                json!({"query": "ok", "scope": "invalid"}),
                ctx(&current.id),
            ),
            (
                json!({"query": "ok", "scope": "project"}),
                ctx(&current.id),
            ),
            (
                json!({"query": "ok", "scope": "project"}),
                ctx("missing-conversation"),
            ),
            (
                json!({"query": "ok", "unexpected": true}),
                ctx(&current.id),
            ),
        ] {
            assert_eq!(
                tool.precheck(&context, &arguments).unwrap_err().kind,
                ErrorKind::Invalid,
                "{arguments}"
            );
            assert_eq!(
                tool.execute(context, arguments, CancellationToken::new())
                    .await
                    .unwrap_err()
                    .kind,
                ErrorKind::Invalid
            );
        }

        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert_eq!(
            tool.execute(
                ctx(&current.id),
                json!({"query": "ok"}),
                cancelled,
            )
            .await
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );

        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = db.lock().unwrap();
            panic!("poison search db");
        }));
        assert_eq!(
            tool.precheck(&ctx(&current.id), &json!({"query": "ok"}))
                .unwrap_err()
                .kind,
            ErrorKind::Internal
        );
        assert_eq!(
            tool.execute(
                ctx(&current.id),
                json!({"query": "ok"}),
                CancellationToken::new(),
            )
            .await
            .unwrap_err()
            .kind,
            ErrorKind::Internal
        );
    }

    #[test]
    fn private_session_lookup_matches_table_rows() {
        let conn = repo::test_conn();
        let normal = repo::conversation::create(&conn, "普通").unwrap();
        let private = repo::conversation::create(&conn, "无痕").unwrap();
        conn.execute("INSERT INTO private_sessions(id) VALUES (?1)", [&private.id])
            .unwrap();
        assert!(!is_private_session(&conn, &normal.id).unwrap());
        assert!(is_private_session(&conn, &private.id).unwrap());
        assert!(load_non_private_meta(&conn, &private.id).unwrap().is_none());
        assert_eq!(
            load_non_private_meta(&conn, &normal.id)
                .unwrap()
                .unwrap()
                .title,
            "普通"
        );
    }

    #[tokio::test]
    async fn search_tie_breaks_equal_scores_by_updated_at_and_conversation_id() {
        let conn = repo::test_conn();
        let (first, second) = {
            let a = repo::conversation::create(&conn, "同分标题甲").unwrap();
            let b = repo::conversation::create(&conn, "同分标题乙").unwrap();
            conn.execute(
                "UPDATE conversations SET updated_at = 5000 WHERE id IN (?1, ?2)",
                params![&a.id, &b.id],
            )
            .unwrap();
            (a, b)
        };
        let db = Arc::new(Mutex::new(conn));
        let tool = ConversationSearchTool::new(db, PathBuf::new());
        let out = tool
            .execute(
                ctx("other-conversation"),
                json!({"query": "同分标题", "includeCurrent": true}),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let value: Value = serde_json::from_str(&out.content).unwrap();
        let ids: Vec<&str> = value["conversations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["conversationId"].as_str().unwrap())
            .collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&first.id.as_str()));
        assert!(ids.contains(&second.id.as_str()));
        // Same score and updated_at => descending conversation id order.
        let expected_first = if first.id > second.id { &first.id } else { &second.id };
        assert_eq!(ids[0], expected_first.as_str());

        let empty = tool
            .execute(
                ctx("other-conversation"),
                json!({"query": "完全不匹配的词"}),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(empty.summary.contains("未检索到"));
    }

    #[tokio::test]
    async fn read_validation_cursors_and_precheck_anchor_errors() {
        let conn = repo::test_conn();
        let target = repo::conversation::create(&conn, "游标会话").unwrap();
        let mut msg_ids = Vec::new();
        for i in 1..=5 {
            let m = repo::message::insert(
                &conn,
                &target.id,
                MessageRole::User,
                &format!("游标消息 #{i}"),
                MessageStatus::Done,
                None,
            )
            .unwrap();
            conn.execute(
                "UPDATE messages SET created_at = ?1 WHERE id = ?2",
                params![i as i64 * 1000, &m.id],
            )
            .unwrap();
            msg_ids.push(m.id);
        }
        let db = Arc::new(Mutex::new(conn));
        let tool = ConversationReadTool::new(db.clone());

        // Invalid argument shapes and conflicting cursors.
        for arguments in [
            json!({}),
            json!({"conversationId": "  "}),
            json!({"conversationId": target.id, "aroundMessageId": "a", "beforeMessageId": "b"}),
            json!({"conversationId": target.id, "beforeMessageId": "a", "afterMessageId": "b"}),
            json!({"conversationId": target.id, "unexpected": 1}),
        ] {
            assert_eq!(
                tool.precheck(&ctx("other"), &arguments).unwrap_err().kind,
                ErrorKind::Invalid,
                "{arguments}"
            );
        }
        assert_eq!(
            tool.execute(ctx("other"), json!({}), CancellationToken::new())
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );

        // Missing anchors are rejected before approval for every cursor style.
        for key in ["aroundMessageId", "beforeMessageId", "afterMessageId"] {
            let err = tool
                .precheck(
                    &ctx("other"),
                    &json!({"conversationId": target.id, key: "missing-message"}),
                )
                .unwrap_err();
            assert_eq!(err.kind, ErrorKind::NotFound, "{key}");
        }

        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert_eq!(
            tool.execute(
                ctx("other"),
                json!({"conversationId": target.id}),
                cancelled,
            )
            .await
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );

        // After cursor pagination returns newer messages and reports more.
        let after = tool
            .execute(
                ctx("other"),
                json!({
                    "conversationId": target.id,
                    "afterMessageId": msg_ids[1],
                    "limit": 2
                }),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let after_value: Value = serde_json::from_str(&after.content).unwrap();
        let after_ids: Vec<&str> = after_value["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["messageId"].as_str().unwrap())
            .collect();
        assert_eq!(after_ids, vec![msg_ids[2].as_str(), msg_ids[3].as_str()]);
        assert_eq!(after_value["hasOlder"].as_bool(), Some(true));
        assert_eq!(after_value["hasNewer"].as_bool(), Some(true));

        // Around with limit=1 exercises the zero-quota existence checks on both sides.
        let around = tool
            .execute(
                ctx("other"),
                json!({
                    "conversationId": target.id,
                    "aroundMessageId": msg_ids[2],
                    "limit": 1
                }),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let around_value: Value = serde_json::from_str(&around.content).unwrap();
        assert_eq!(around_value["messages"].as_array().unwrap().len(), 1);
        assert_eq!(around_value["hasOlder"].as_bool(), Some(true));
        assert_eq!(around_value["hasNewer"].as_bool(), Some(true));

        let edge = tool
            .execute(
                ctx("other"),
                json!({
                    "conversationId": target.id,
                    "aroundMessageId": msg_ids[0],
                    "limit": 1
                }),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let edge_value: Value = serde_json::from_str(&edge.content).unwrap();
        assert_eq!(edge_value["hasOlder"].as_bool(), Some(false));
        assert_eq!(edge_value["hasNewer"].as_bool(), Some(true));

        // Whitespace cursors are treated as absent, so the default window is used.
        let trimmed = tool
            .execute(
                ctx("other"),
                json!({"conversationId": target.id, "afterMessageId": "   "}),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let trimmed_value: Value = serde_json::from_str(&trimmed.content).unwrap();
        assert!(trimmed_value["messages"].as_array().unwrap().len() >= 2);

        // Poisoned DB lock surfaces Internal in both precheck and execute.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = db.lock().unwrap();
            panic!("poison read db");
        }));
        assert_eq!(
            tool.precheck(&ctx("other"), &json!({"conversationId": target.id}))
                .unwrap_err()
                .kind,
            ErrorKind::Internal
        );
        assert_eq!(
            tool.execute(
                ctx("other"),
                json!({"conversationId": target.id}),
                CancellationToken::new(),
            )
            .await
            .unwrap_err()
            .kind,
            ErrorKind::Internal
        );
    }
}
