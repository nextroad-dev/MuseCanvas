//! Commands for B01-B07: artifact tab layouts, message branching, @-mentions, project brands,
//! local templates, context plan control, and zero-persistence ephemeral sessions with redacted previews.

use super::conversation::lock_db;
use crate::contract::{
    AppError, AppResult, ArtifactTabLayout, ContextItemPolicy, ContextPlan, Conversation,
    LocalTemplate, MentionKind, MentionReference, Message, MessageRole, MessageStatus,
    ProjectBrandDiffPreview, ProjectBrandProfile, RedactedRequestPreview, SystemPromptMode,
    TemplateParamDef, TemplateRenderResult, ToolApprovalPolicy,
};
use crate::repo;
use crate::AppState;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::{LazyLock, Mutex};
use tauri::State;

// ---------------------------------------------------------------- B01: Artifact Tab Layouts

#[tauri::command]
pub fn artifact_tabs_get(
    state: State<'_, AppState>,
    conversation_id: String,
) -> AppResult<ArtifactTabLayout> {
    let conn = lock_db(&state)?;
    let row = conn
        .query_row(
            "SELECT tab_ids_json, pinned_json, split, active_id, expanded
             FROM artifact_tab_layouts WHERE conversation_id = ?1",
            [&conversation_id],
            |r| {
                let tab_ids: Vec<String> = serde_json::from_str(&r.get::<_, String>(0)?).unwrap_or_default();
                let pinned: Vec<String> = serde_json::from_str(&r.get::<_, String>(1)?).unwrap_or_default();
                let split: i64 = r.get(2)?;
                let active_id: Option<String> = r.get(3)?;
                let expanded: i64 = r.get(4)?;
                Ok(ArtifactTabLayout {
                    conversation_id: conversation_id.clone(),
                    tab_ids,
                    pinned,
                    split: split != 0,
                    active_id,
                    expanded: expanded != 0,
                })
            },
        )
        .optional()?;
    Ok(row.unwrap_or(ArtifactTabLayout {
        conversation_id,
        tab_ids: Vec::new(),
        pinned: Vec::new(),
        split: false,
        active_id: None,
        expanded: false, // Default collapsed per spec B01!
    }))
}

#[tauri::command]
pub fn artifact_tabs_save(
    state: State<'_, AppState>,
    layout: ArtifactTabLayout,
) -> AppResult<ArtifactTabLayout> {
    let conn = lock_db(&state)?;
    repo::conversation::get(&conn, &layout.conversation_id)?;
    let tab_ids_json = serde_json::to_string(&layout.tab_ids)?;
    let pinned_json = serde_json::to_string(&layout.pinned)?;
    conn.execute(
        "INSERT INTO artifact_tab_layouts
         (conversation_id, tab_ids_json, pinned_json, split, active_id, expanded, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(conversation_id) DO UPDATE SET
            tab_ids_json = excluded.tab_ids_json,
            pinned_json = excluded.pinned_json,
            split = excluded.split,
            active_id = excluded.active_id,
            expanded = excluded.expanded,
            updated_at = excluded.updated_at",
        params![
            layout.conversation_id,
            tab_ids_json,
            pinned_json,
            if layout.split { 1i64 } else { 0i64 },
            layout.active_id,
            if layout.expanded { 1i64 } else { 0i64 },
            repo::now_ms(),
        ],
    )?;
    Ok(layout)
}

// ---------------------------------------------------------------- B02: Message Branching

fn branch_selection_key(conversation_id: &str, parent_message_id: &str) -> String {
    format!("branch.active.{conversation_id}.{parent_message_id}")
}

/// Filters conversation history to include only the currently active variant along
/// each branched `parent_message_id` path (B02).
pub(crate) fn filter_active_branch_history(
    conn: &Connection,
    conversation_id: &str,
    messages: Vec<Message>,
) -> Vec<Message> {
    use std::collections::HashMap;
    // Collect all sibling variant ids grouped by parent_message_id
    let mut latest_variant_by_parent: HashMap<String, String> = HashMap::new();
    for m in &messages {
        if let (Some(ref parent), Some(ref vid)) = (&m.parent_message_id, &m.variant_id) {
            latest_variant_by_parent.insert(parent.clone(), vid.clone());
        }
    }
    if latest_variant_by_parent.is_empty() {
        return messages;
    }
    // Override with explicitly selected variant persisted via message_select_variant
    let mut active_variant_by_parent: HashMap<String, String> = HashMap::new();
    for (parent, latest) in latest_variant_by_parent {
        let key = branch_selection_key(conversation_id, &parent);
        let chosen = repo::settings::get(conn, &key)
            .ok()
            .flatten()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or(latest);
        active_variant_by_parent.insert(parent, chosen);
    }

    messages
        .into_iter()
        .filter(|m| match (&m.parent_message_id, &m.variant_id) {
            (Some(parent), Some(vid)) => active_variant_by_parent
                .get(parent)
                .map(|active| active == vid)
                .unwrap_or(true),
            _ => true,
        })
        .collect()
}

/// Generates a real sibling assistant reply under `parent_message_id` using the
/// resolved `ProviderAdapter` for `model_id` (when `content` is None), without ever
/// mutating global `model.manual_id`.
#[tauri::command]
pub async fn chat_branch_retry(
    state: State<'_, AppState>,
    conversation_id: String,
    parent_message_id: String,
    model_id: String,
    content: Option<String>,
) -> AppResult<Message> {
    let reply_text = if let Some(explicit) = content.filter(|c| !c.trim().is_empty()) {
        // Explicit content path (used by deterministic replay/tests); still validate parent ownership
        let conn = lock_db(&state)?;
        let parent = repo::message::get(&conn, &parent_message_id)?;
        if parent.conversation_id != conversation_id {
            return Err(AppError::invalid("父消息不属于当前会话"));
        }
        explicit
    } else {
        // Real ProviderAdapter invocation along the branch history up to parent_message_id
        let (adapter, req) = {
            let conn = lock_db(&state)?;
            let parent = repo::message::get(&conn, &parent_message_id)?;
            if parent.conversation_id != conversation_id {
                return Err(AppError::invalid("父消息不属于当前会话"));
            }
            let target = crate::runtime::resolve_target(&conn, &*state.creds, &model_id)?;
            let all_msgs = repo::message::list(&conn, &conversation_id)?;
            let filtered = filter_active_branch_history(&conn, &conversation_id, all_msgs);
            let mut prefix = Vec::new();
            for m in filtered {
                let is_parent = m.id == parent_message_id;
                prefix.push(m);
                if is_parent {
                    break;
                }
            }
            let req = crate::runtime::build_request(&target.model.remote_id, &prefix);
            let adapter = crate::provider::adapter_for(target.config, state.http.clone())?;
            (adapter, req)
        };
        let cancel = tokio_util::sync::CancellationToken::new();
        let req_key = format!("branch:{parent_message_id}:{}", repo::new_id());
        if let Ok(mut map) = state.inflight.lock() {
            map.insert(req_key.clone(), cancel.clone());
        }
        let stream_res = adapter.stream(req, cancel.clone()).await;
        let mut collected = String::new();
        match stream_res {
            Ok(mut stream) => {
                use futures_util::StreamExt;
                while let Some(item) = stream.next().await {
                    match item {
                        Ok(crate::provider::StreamChunk::Delta(d)) => collected.push_str(&d),
                        Ok(_) => {}
                        Err(e) => {
                            if let Ok(mut map) = state.inflight.lock() {
                                map.remove(&req_key);
                            }
                            return Err(e);
                        }
                    }
                }
            }
            Err(e) => {
                if let Ok(mut map) = state.inflight.lock() {
                    map.remove(&req_key);
                }
                return Err(e);
            }
        }
        if let Ok(mut map) = state.inflight.lock() {
            map.remove(&req_key);
        }
        collected
    };

    let conn = lock_db(&state)?;
    // Never modifies global manual_model_id!
    let variant_id = repo::new_id();
    let msg_id = repo::new_id();
    let now = repo::now_ms();
    conn.execute(
        "INSERT INTO messages
         (id, conversation_id, role, content, status, model_id, parent_message_id, variant_id, created_at)
         VALUES (?1, ?2, 'assistant', ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            msg_id,
            conversation_id,
            reply_text,
            if reply_text.is_empty() {
                MessageStatus::Error.as_str()
            } else {
                MessageStatus::Done.as_str()
            },
            model_id,
            parent_message_id,
            variant_id,
            now,
        ],
    )?;
    let _ = repo::settings::set(
        &conn,
        &branch_selection_key(&conversation_id, &parent_message_id),
        &variant_id,
    );
    repo::message::get(&conn, &msg_id)
}

#[tauri::command]
pub fn message_select_variant(
    state: State<'_, AppState>,
    conversation_id: String,
    parent_message_id: String,
    variant_id: String,
) -> AppResult<Message> {
    let conn = lock_db(&state)?;
    let id: String = conn
        .query_row(
            "SELECT id FROM messages
             WHERE conversation_id = ?1 AND parent_message_id = ?2 AND variant_id = ?3
             LIMIT 1",
            params![conversation_id, parent_message_id, variant_id],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| AppError::not_found("未找到指定的分支回复变体"))?;
    repo::settings::set(
        &conn,
        &branch_selection_key(&conversation_id, &parent_message_id),
        &variant_id,
    )?;
    repo::message::get(&conn, &id)
}

// ---------------------------------------------------------------- B03: @-Mentions (7 Kinds)

fn hash_excerpt(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

#[tauri::command]
pub fn mention_search_candidates(
    state: State<'_, AppState>,
    conversation_id: String,
    query: String,
    kind: Option<MentionKind>,
) -> AppResult<Vec<MentionReference>> {
    let conn = lock_db(&state)?;
    let conv = repo::conversation::get(&conn, &conversation_id)?;
    let q = query.trim().to_ascii_lowercase();
    let mut out: Vec<MentionReference> = Vec::new();
    let allow = |k: MentionKind| kind.is_none() || kind == Some(k);

    if allow(MentionKind::ArtifactVersion) {
        for art in repo::artifact::list(&conn, &conversation_id)? {
            if q.is_empty() || art.title.to_ascii_lowercase().contains(&q) {
                out.push(MentionReference {
                    kind: MentionKind::ArtifactVersion,
                    id: art.id.clone(),
                    version_id: Some(art.current_version_id.clone()),
                    scope: format!("conversation:{}", conversation_id),
                    excerpt_hash: hash_excerpt(&format!("{}:{}", art.id, art.current_version_id)),
                    label: format!("{} ({})", art.title, &art.id[..art.id.len().min(8)]),
                    valid: true,
                    error: None,
                });
            }
        }
    }
    if allow(MentionKind::Project) {
        for p in crate::projects::repo::list(&conn, false)? {
            if q.is_empty() || p.project.name.to_ascii_lowercase().contains(&q) {
                out.push(MentionReference {
                    kind: MentionKind::Project,
                    id: p.project.id.clone(),
                    version_id: None,
                    scope: format!("project:{}", p.project.id),
                    excerpt_hash: hash_excerpt(&p.project.name),
                    label: format!("{} ({})", p.project.name, &p.project.id[..p.project.id.len().min(8)]),
                    valid: true,
                    error: None,
                });
            }
        }
    }
    if allow(MentionKind::Conversation) {
        for c in repo::conversation::list(&conn)? {
            if q.is_empty() || c.title.to_ascii_lowercase().contains(&q) {
                out.push(MentionReference {
                    kind: MentionKind::Conversation,
                    id: c.id.clone(),
                    version_id: None,
                    scope: format!("conversation:{}", c.id),
                    excerpt_hash: hash_excerpt(&c.title),
                    label: format!("{} ({})", c.title, &c.id[..c.id.len().min(8)]),
                    valid: true,
                    error: None,
                });
            }
        }
    }
    if allow(MentionKind::Message) {
        for m in repo::message::list(&conn, &conversation_id)? {
            if q.is_empty() || m.content.to_ascii_lowercase().contains(&q) {
                out.push(MentionReference {
                    kind: MentionKind::Message,
                    id: m.id.clone(),
                    version_id: None,
                    scope: format!("conversation:{}", conversation_id),
                    excerpt_hash: hash_excerpt(&m.content),
                    label: format!("{} ({})", m.content.chars().take(24).collect::<String>(), &m.id[..m.id.len().min(8)]),
                    valid: true,
                    error: None,
                });
            }
        }
    }
    if allow(MentionKind::Memory) {
        for mem in repo::memory::list(&conn)? {
            if mem.enabled && mem.send_to_model && (q.is_empty() || mem.content.to_ascii_lowercase().contains(&q)) {
                out.push(MentionReference {
                    kind: MentionKind::Memory,
                    id: mem.id.clone(),
                    version_id: None,
                    scope: "memory".into(),
                    excerpt_hash: hash_excerpt(&mem.content),
                    label: format!("{} ({})", mem.content.chars().take(24).collect::<String>(), &mem.id[..mem.id.len().min(8)]),
                    valid: true,
                    error: None,
                });
            }
        }
    }
    if allow(MentionKind::File) {
        if let Some(pid) = conv.project_id.as_deref() {
            for binding in repo::asset::list_for_project(&conn, pid)? {
                let name = if binding.display_name.trim().is_empty() {
                    binding.asset.original_name.clone()
                } else {
                    binding.display_name.clone()
                };
                if q.is_empty() || name.to_ascii_lowercase().contains(&q) {
                    out.push(MentionReference {
                        kind: MentionKind::File,
                        id: binding.asset.id.clone(),
                        version_id: None,
                        scope: format!("project:{pid}"),
                        excerpt_hash: binding.asset.sha256.clone(),
                        label: format!("{name} ({})", &binding.asset.id[..binding.asset.id.len().min(8)]),
                        valid: binding.asset.confirmed,
                        error: if binding.asset.confirmed { None } else { Some("文件尚未确认发送授权".into()) },
                    });
                }
            }
        }
    }
    if allow(MentionKind::Source) {
        let mut stmt = conn.prepare(
            "SELECT id, title, COALESCE(safe_url, ''), snippet, retrieved_at
             FROM source_snapshots
             ORDER BY retrieved_at DESC
             LIMIT 50",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        for row in rows {
            let (sid, title, url, snippet) = row?;
            if q.is_empty()
                || title.to_ascii_lowercase().contains(&q)
                || url.to_ascii_lowercase().contains(&q)
            {
                out.push(MentionReference {
                    kind: MentionKind::Source,
                    id: sid.clone(),
                    version_id: None,
                    scope: "source".into(),
                    excerpt_hash: hash_excerpt(&snippet),
                    label: format!("{title} ({})", &sid[..sid.len().min(8)]),
                    valid: true,
                    error: None,
                });
            }
        }
    }

    Ok(out)
}

pub(crate) fn mention_search_candidates_inner(
    conn: &rusqlite::Connection,
    conversation_id: &str,
    query: &str,
    kind: Option<MentionKind>,
) -> AppResult<Vec<MentionReference>> {
    let conv = repo::conversation::get(conn, conversation_id)?;
    let q = query.trim().to_ascii_lowercase();
    let allow = |k: MentionKind| kind.is_none() || kind == Some(k);
    let mut out: Vec<MentionReference> = Vec::new();

    if allow(MentionKind::ArtifactVersion) {
        for art in repo::artifact::list(conn, conversation_id)? {
            if q.is_empty() || art.title.to_ascii_lowercase().contains(&q) {
                let vid = art.current_version_id.clone();
                out.push(MentionReference {
                    kind: MentionKind::ArtifactVersion,
                    id: art.id.clone(),
                    version_id: Some(vid),
                    scope: format!("conversation:{}", conversation_id),
                    excerpt_hash: hash_excerpt(&art.title),
                    label: format!("{} ({})", art.title, &art.id[..art.id.len().min(8)]),
                    valid: true,
                    error: None,
                });
            }
        }
    }
    if allow(MentionKind::Conversation) {
        for c in repo::conversation::list(conn)? {
            if c.deleted_at.is_some() {
                continue;
            }
            if conv.project_id.is_some() && c.project_id != conv.project_id {
                continue;
            }
            if q.is_empty() || c.title.to_ascii_lowercase().contains(&q) {
                out.push(MentionReference {
                    kind: MentionKind::Conversation,
                    id: c.id.clone(),
                    version_id: None,
                    scope: "conversation".into(),
                    excerpt_hash: hash_excerpt(&c.title),
                    label: format!("{} ({})", c.title, &c.id[..c.id.len().min(8)]),
                    valid: true,
                    error: None,
                });
            }
        }
    }
    if allow(MentionKind::Message) {
        for m in repo::message::list(conn, conversation_id)? {
            if q.is_empty() || m.content.to_ascii_lowercase().contains(&q) {
                out.push(MentionReference {
                    kind: MentionKind::Message,
                    id: m.id.clone(),
                    version_id: None,
                    scope: format!("conversation:{}", conversation_id),
                    excerpt_hash: hash_excerpt(&m.content),
                    label: format!(
                        "{} ({})",
                        m.content.chars().take(24).collect::<String>(),
                        &m.id[..m.id.len().min(8)]
                    ),
                    valid: true,
                    error: None,
                });
            }
        }
    }
    if allow(MentionKind::Source) {
        let mut stmt = conn.prepare(
            "SELECT id, title, COALESCE(safe_url, ''), snippet, retrieved_at
             FROM source_snapshots
             ORDER BY retrieved_at DESC
             LIMIT 50",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        for row in rows {
            let (sid, title, url, snippet) = row?;
            if q.is_empty()
                || title.to_ascii_lowercase().contains(&q)
                || url.to_ascii_lowercase().contains(&q)
            {
                out.push(MentionReference {
                    kind: MentionKind::Source,
                    id: sid.clone(),
                    version_id: None,
                    scope: "source".into(),
                    excerpt_hash: hash_excerpt(&snippet),
                    label: format!("{title} ({})", &sid[..sid.len().min(8)]),
                    valid: true,
                    error: None,
                });
            }
        }
    }
    Ok(out)
}

pub(crate) fn mention_resolve_and_verify_inner(
    conn: &rusqlite::Connection,
    data_dir: &std::path::Path,
    conversation_id: &str,
    mentions: Vec<MentionReference>,
    persist_message_id: Option<&str>,
) -> AppResult<Vec<MentionReference>> {
    let current_conv = repo::conversation::get(conn, conversation_id)?;
    let now = repo::now_ms();
    let mut verified = Vec::with_capacity(mentions.len());
    for mut m in mentions {
        let check: AppResult<()> = match m.kind {
            MentionKind::ArtifactVersion => repo::artifact::read_scoped(
                conn,
                data_dir,
                conversation_id,
                &m.id,
                m.version_id.as_deref(),
            )
            .map(|_| ()),
            MentionKind::File => {
                repo::asset::validate_conversation_asset_access(conn, conversation_id, &m.id)
                    .map(|_| ())
            }
            MentionKind::Conversation => {
                if is_ephemeral_session(&m.id) {
                    Err(AppError::invalid("临时会话不可作为跨会话引用"))
                } else {
                    let c = repo::conversation::get(conn, &m.id)?;
                    if c.deleted_at.is_some() {
                        Err(AppError::invalid("引用的会话已移入回收站"))
                    } else if current_conv.project_id.is_some()
                        && c.project_id != current_conv.project_id
                    {
                        Err(AppError::invalid("禁止跨项目引用其他项目的会话"))
                    } else {
                        Ok(())
                    }
                }
            }
            MentionKind::Project => {
                if let Some(ref cur_pid) = current_conv.project_id {
                    if cur_pid != &m.id {
                        Err(AppError::invalid("禁止跨项目引用其他项目"))
                    } else {
                        Ok(())
                    }
                } else {
                    let exists: bool = conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1 AND archived = 0)",
                        [&m.id],
                        |r| r.get(0),
                    )?;
                    if exists {
                        Ok(())
                    } else {
                        Err(AppError::not_found("项目不存在或已归档"))
                    }
                }
            }
            MentionKind::Message => {
                let msg = repo::message::get(conn, &m.id)?;
                let msg_conv = repo::conversation::get(conn, &msg.conversation_id)?;
                if msg_conv.deleted_at.is_some() {
                    Err(AppError::invalid("引用的消息所属会话已移入回收站"))
                } else if msg.conversation_id != conversation_id
                    && (current_conv.project_id.is_none()
                        || msg_conv.project_id != current_conv.project_id)
                {
                    Err(AppError::invalid("禁止跨项目或越权引用其他会话消息"))
                } else {
                    Ok(())
                }
            }
            MentionKind::Memory => {
                let list = repo::memory::list(conn)?;
                match list.into_iter().find(|x| x.id == m.id) {
                    Some(mem) if mem.enabled && mem.send_to_model => Ok(()),
                    Some(_) => Err(AppError::invalid("该记忆已禁用或不允许发送给模型")),
                    None => Err(AppError::not_found("引用的记忆不存在")),
                }
            }
            MentionKind::Source => {
                let exists: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM source_snapshots WHERE id = ?1)",
                    [&m.id],
                    |r| r.get(0),
                )?;
                if exists {
                    Ok(())
                } else {
                    Err(AppError::not_found("引用的来源快照已过期或不存在"))
                }
            }
        };
        match check {
            Ok(()) => {
                m.valid = true;
                m.error = None;
                let kind_str = serde_json::to_string(&m.kind)
                    .unwrap_or_else(|_| "\"source\"".into())
                    .trim_matches('"')
                    .to_owned();
                conn.execute(
                    "INSERT INTO message_mentions
                     (id, conversation_id, message_id, kind, target_id, version_id, scope, excerpt_hash, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        repo::new_id(),
                        conversation_id,
                        persist_message_id,
                        kind_str,
                        m.id,
                        m.version_id,
                        m.scope,
                        m.excerpt_hash,
                        now,
                    ],
                )?;
            }
            Err(e) => {
                m.valid = false;
                m.error = Some(e.message);
            }
        }
        verified.push(m);
    }
    Ok(verified)
}

#[tauri::command]
pub fn mention_resolve_and_verify(
    state: State<'_, AppState>,
    conversation_id: String,
    mentions: Vec<MentionReference>,
) -> AppResult<Vec<MentionReference>> {
    let conn = lock_db(&state)?;
    mention_resolve_and_verify_inner(&conn, &state.data_dir, &conversation_id, mentions, None)
}

// ---------------------------------------------------------------- B04: Project Brands

const BUILTIN_SAFE_FONTS: &[&str] = &[
    "Google Sans",
    "Google Sans Code",
    "Noto Sans SC",
    "IBM Plex Mono",
    "system-ui",
    "sans-serif",
    "serif",
    "monospace",
];

fn detect_missing_fonts(font_refs: &[String]) -> Vec<String> {
    font_refs
        .iter()
        .filter(|f| {
            let trimmed = f.trim();
            !trimmed.is_empty()
                && !BUILTIN_SAFE_FONTS
                    .iter()
                    .any(|known| known.eq_ignore_ascii_case(trimmed))
        })
        .cloned()
        .collect()
}

#[tauri::command]
pub fn project_brand_get(
    state: State<'_, AppState>,
    project_id: String,
) -> AppResult<ProjectBrandProfile> {
    let conn = lock_db(&state)?;
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
        [&project_id],
        |r| r.get(0),
    )?;
    if !exists {
        return Err(AppError::not_found(format!("project {project_id} not found")));
    }
    let row = conn
        .query_row(
            "SELECT palette_json, font_refs_json, asset_ids_json, updated_at
             FROM project_brands WHERE project_id = ?1",
            [&project_id],
            |r| {
                let palette: Value = serde_json::from_str(&r.get::<_, String>(0)?).unwrap_or(serde_json::json!({}));
                let font_refs: Vec<String> = serde_json::from_str(&r.get::<_, String>(1)?).unwrap_or_default();
                let asset_ids: Vec<String> = serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default();
                let updated_at: i64 = r.get(3)?;
                Ok((palette, font_refs, asset_ids, updated_at))
            },
        )
        .optional()?;
    let (palette, font_refs, asset_ids, updated_at) =
        row.unwrap_or_else(|| (serde_json::json!({}), Vec::new(), Vec::new(), 0));
    let missing_fonts = detect_missing_fonts(&font_refs);
    Ok(ProjectBrandProfile {
        project_id,
        palette,
        font_refs,
        asset_ids,
        missing_fonts,
        updated_at,
    })
}

#[tauri::command]
pub fn project_brand_save(
    state: State<'_, AppState>,
    project_id: String,
    palette: Value,
    font_refs: Vec<String>,
    asset_ids: Vec<String>,
) -> AppResult<ProjectBrandProfile> {
    let conn = lock_db(&state)?;
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
        [&project_id],
        |r| r.get(0),
    )?;
    if !exists {
        return Err(AppError::not_found(format!("project {project_id} not found")));
    }
    let now = repo::now_ms();
    conn.execute(
        "INSERT INTO project_brands (project_id, palette_json, font_refs_json, asset_ids_json, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(project_id) DO UPDATE SET
            palette_json = excluded.palette_json,
            font_refs_json = excluded.font_refs_json,
            asset_ids_json = excluded.asset_ids_json,
            updated_at = excluded.updated_at",
        params![
            project_id,
            serde_json::to_string(&palette)?,
            serde_json::to_string(&font_refs)?,
            serde_json::to_string(&asset_ids)?,
            now,
        ],
    )?;
    let missing_fonts = detect_missing_fonts(&font_refs);
    Ok(ProjectBrandProfile {
        project_id,
        palette,
        font_refs,
        asset_ids,
        missing_fonts,
        updated_at: now,
    })
}

#[tauri::command]
pub fn project_brand_preview_diff(
    state: State<'_, AppState>,
    project_id: String,
    palette: Value,
    font_refs: Vec<String>,
    asset_ids: Vec<String>,
) -> AppResult<ProjectBrandDiffPreview> {
    let current = project_brand_get(state, project_id.clone())?;
    let mut changes = Vec::new();
    if current.palette != palette {
        changes.push("色板配置已更新".into());
    }
    if current.font_refs != font_refs {
        changes.push(format!("字体栈更新为：{}", font_refs.join(", ")));
    }
    if current.asset_ids != asset_ids {
        changes.push(format!("品牌资产数：{} → {}", current.asset_ids.len(), asset_ids.len()));
    }
    if changes.is_empty() {
        changes.push("与当前项目品牌规范一致，无变更".into());
    }
    let font_fallbacks = detect_missing_fonts(&font_refs)
        .into_iter()
        .map(|f| format!("缺少字体「{f}」，将回退至 Google Sans / Noto Sans SC"))
        .collect();
    Ok(ProjectBrandDiffPreview {
        project_id,
        changes,
        font_fallbacks,
    })
}

// ---------------------------------------------------------------- B05: Local Templates

#[tauri::command]
pub fn template_list(state: State<'_, AppState>) -> AppResult<Vec<LocalTemplate>> {
    repo::templates::list(&*lock_db(&state)?)
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateSaveInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub artifact_type: String,
    pub content: String,
    #[serde(default)]
    pub params: Vec<TemplateParamDef>,
    #[serde(default)]
    pub defaults: BTreeMap<String, String>,
    #[serde(default)]
    pub asset_hashes: Vec<String>,
}

#[tauri::command]
pub fn template_save(
    state: State<'_, AppState>,
    input: TemplateSaveInput,
) -> AppResult<LocalTemplate> {
    repo::templates::save(
        &*lock_db(&state)?,
        input.id.as_deref(),
        &input.name,
        &input.artifact_type,
        &input.content,
        &input.params,
        &input.defaults,
        &input.asset_hashes,
    )
}

#[tauri::command]
pub fn template_render(
    state: State<'_, AppState>,
    id: String,
    values: BTreeMap<String, String>,
) -> AppResult<TemplateRenderResult> {
    repo::templates::render(&*lock_db(&state)?, &id, &values)
}

#[tauri::command]
pub fn template_export(state: State<'_, AppState>, id: String) -> AppResult<String> {
    repo::templates::export_json(&*lock_db(&state)?, &id)
}

#[tauri::command]
pub fn template_import(state: State<'_, AppState>, raw_json: String) -> AppResult<LocalTemplate> {
    repo::templates::import_json(&*lock_db(&state)?, &raw_json)
}

// ---------------------------------------------------------------- B06: Context Plan Control

pub(crate) fn build_context_plan(conn: &Connection, conversation_id: &str) -> AppResult<ContextPlan> {
    let conv = repo::conversation::get(conn, conversation_id)?;
    let prefs = repo::settings::get_runtime_preferences(conn)?;
    let budget_tokens = conv
        .context_budget_tokens
        .or(prefs.context_budget_tokens)
        .unwrap_or(crate::runtime::DEFAULT_CONTEXT_BUDGET_TOKENS);

    let mut stmt = conn.prepare(
        "SELECT item_id, item_kind, pinned, excluded, token_estimate
         FROM conversation_context_items
         WHERE conversation_id = ?1
         ORDER BY updated_at ASC, id ASC",
    )?;
    let items: Vec<ContextItemPolicy> = stmt
        .query_map([conversation_id], |r| {
            let pinned_raw: i64 = r.get(2)?;
            let excluded_raw: i64 = r.get(3)?;
            // Exclusion strictly overrides pin per spec B06.
            let excluded = excluded_raw != 0;
            let pinned = !excluded && pinned_raw != 0;
            Ok(ContextItemPolicy {
                item_id: r.get(0)?,
                item_kind: r.get(1)?,
                pinned,
                excluded,
                token_estimate: r.get::<_, i64>(4)?.max(0) as u32,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;

    let mut pinned = Vec::new();
    let mut excluded = Vec::new();
    let mut pinned_tokens = 0u32;
    let mut included_tokens = 0u32;
    for it in &items {
        if it.excluded {
            excluded.push(it.item_id.clone());
        } else {
            included_tokens = included_tokens.saturating_add(it.token_estimate);
            if it.pinned {
                pinned.push(it.item_id.clone());
                pinned_tokens = pinned_tokens.saturating_add(it.token_estimate);
            }
        }
    }

    let (summary_revision, summary_text): (u32, String) = conn
        .query_row(
            "SELECT revision, summary_text FROM context_summaries WHERE conversation_id = ?1",
            [conversation_id],
            |r| Ok((r.get::<_, i64>(0)?.max(1) as u32, r.get(1)?)),
        )
        .optional()?
        .unwrap_or((1, String::new()));

    let blocked_reason = if pinned_tokens > budget_tokens {
        Some(format!(
            "已固定上下文项占用 {pinned_tokens} tokens，已超过当前预算上限 {budget_tokens} tokens，请取消部分固定项后再发送"
        ))
    } else {
        None
    };

    Ok(ContextPlan {
        conversation_id: conversation_id.to_owned(),
        budget_tokens,
        token_estimate: included_tokens,
        pinned,
        excluded,
        summary_revision,
        summary_text,
        blocked_reason,
        items,
    })
}

#[tauri::command]
pub fn context_plan_inspect(
    state: State<'_, AppState>,
    conversation_id: String,
) -> AppResult<ContextPlan> {
    build_context_plan(&*lock_db(&state)?, &conversation_id)
}

#[tauri::command]
pub fn context_item_set_policy(
    state: State<'_, AppState>,
    conversation_id: String,
    item_id: String,
    item_kind: String,
    pinned: bool,
    excluded: bool,
    token_estimate: Option<u32>,
) -> AppResult<ContextPlan> {
    let conn = lock_db(&state)?;
    repo::conversation::get(&conn, &conversation_id)?;
    // Exclusion overrides pin unconditionally.
    let eff_pinned = if excluded { false } else { pinned };
    conn.execute(
        "INSERT INTO conversation_context_items
         (id, conversation_id, item_id, item_kind, pinned, excluded, token_estimate, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(conversation_id, item_id) DO UPDATE SET
            item_kind = excluded.item_kind,
            pinned = excluded.pinned,
            excluded = excluded.excluded,
            token_estimate = COALESCE(?9, conversation_context_items.token_estimate),
            updated_at = excluded.updated_at",
        params![
            repo::new_id(),
            conversation_id,
            item_id,
            item_kind,
            if eff_pinned { 1i64 } else { 0i64 },
            if excluded { 1i64 } else { 0i64 },
            token_estimate.unwrap_or(256) as i64,
            repo::now_ms(),
            token_estimate.map(i64::from),
        ],
    )?;
    build_context_plan(&conn, &conversation_id)
}

#[tauri::command]
pub fn context_summary_update(
    state: State<'_, AppState>,
    conversation_id: String,
    summary_text: String,
    undo: Option<bool>,
) -> AppResult<ContextPlan> {
    let conn = lock_db(&state)?;
    repo::conversation::get(&conn, &conversation_id)?;
    let existing: Option<(i64, String, Option<String>)> = conn
        .query_row(
            "SELECT revision, summary_text, previous_summary_text FROM context_summaries WHERE conversation_id = ?1",
            [&conversation_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let now = repo::now_ms();
    if undo == Some(true) {
        if let Some((rev, cur, Some(prev))) = existing {
            conn.execute(
                "UPDATE context_summaries SET revision = ?1, summary_text = ?2, previous_summary_text = ?3, updated_at = ?4 WHERE conversation_id = ?5",
                params![rev + 1, prev, cur, now, conversation_id],
            )?;
        }
    } else {
        let (next_rev, prev_text) = match existing {
            Some((rev, cur, _)) => (rev + 1, Some(cur)),
            None => (1, None),
        };
        conn.execute(
            "INSERT INTO context_summaries (conversation_id, revision, summary_text, previous_summary_text, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(conversation_id) DO UPDATE SET
                revision = excluded.revision,
                summary_text = excluded.summary_text,
                previous_summary_text = excluded.previous_summary_text,
                updated_at = excluded.updated_at",
            params![conversation_id, next_rev, summary_text, prev_text, now],
        )?;
    }
    build_context_plan(&conn, &conversation_id)
}

// ---------------------------------------------------------------- B07: Ephemeral Sessions & Redacted Request Preview

#[derive(Debug, Clone)]
struct EphemeralSessionState {
    #[allow(dead_code)]
    conversation: Conversation,
    messages: Vec<Message>,
    audit_entries: Vec<crate::contract::OutboundAuditEntry>,
}

static EPHEMERAL_SESSIONS: LazyLock<Mutex<HashMap<String, EphemeralSessionState>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn is_ephemeral_session(conversation_id: &str) -> bool {
    EPHEMERAL_SESSIONS
        .lock()
        .map(|m| m.contains_key(conversation_id))
        .unwrap_or(false)
}

pub fn get_ephemeral_messages(conversation_id: &str) -> Option<Vec<Message>> {
    EPHEMERAL_SESSIONS
        .lock()
        .ok()
        .and_then(|m| m.get(conversation_id).map(|s| s.messages.clone()))
}

pub fn push_ephemeral_message(conversation_id: &str, msg: Message) -> bool {
    EPHEMERAL_SESSIONS
        .lock()
        .map(|mut m| {
            if let Some(s) = m.get_mut(conversation_id) {
                s.messages.push(msg);
                true
            } else {
                false
            }
        })
        .unwrap_or(false)
}

pub fn record_ephemeral_audit(conversation_id: &str, entry: crate::contract::OutboundAuditEntry) {
    if let Ok(mut m) = EPHEMERAL_SESSIONS.lock() {
        if let Some(s) = m.get_mut(conversation_id) {
            s.audit_entries.push(entry);
        }
    }
}

#[tauri::command]
pub fn ephemeral_session_create(title: Option<String>) -> AppResult<Conversation> {
    let now = repo::now_ms();
    let id = format!("ephemeral-{}", repo::new_id());
    let conv = Conversation {
        id: id.clone(),
        title: title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("临时会话（零落盘）")
            .to_owned(),
        project_id: None,
        system_prompt_mode: SystemPromptMode::Inherit,
        system_prompt_override: None,
        context_budget_tokens: None,
        preferred_model_id: None,
        tool_approval_policy: ToolApprovalPolicy::Ask,
        web_search_enabled: false,
        archived: false,
        archived_at: None,
        tags: Vec::new(),
        deleted_at: None,
        original_project_id: None,
        ephemeral: true,
        created_at: now,
        updated_at: now,
    };
    let mut map = EPHEMERAL_SESSIONS
        .lock()
        .map_err(|_| AppError::internal("ephemeral store poisoned"))?;
    map.insert(
        id,
        EphemeralSessionState {
            conversation: conv.clone(),
            messages: Vec::new(),
            audit_entries: Vec::new(),
        },
    );
    Ok(conv)
}

#[tauri::command]
pub fn ephemeral_session_close(conversation_id: String) -> AppResult<bool> {
    let mut map = EPHEMERAL_SESSIONS
        .lock()
        .map_err(|_| AppError::internal("ephemeral store poisoned"))?;
    Ok(map.remove(&conversation_id).is_some())
}

#[tauri::command]
pub fn chat_preview_redacted_request(
    state: State<'_, AppState>,
    conversation_id: String,
    model_id: String,
    draft_content: String,
    ephemeral: Option<bool>,
) -> AppResult<RedactedRequestPreview> {
    let is_ephemeral = ephemeral.unwrap_or(false) || is_ephemeral_session(&conversation_id);
    let messages = if is_ephemeral {
        let mut hist = get_ephemeral_messages(&conversation_id).unwrap_or_default();
        if !draft_content.trim().is_empty() {
            hist.push(Message {
                id: "ephemeral-draft".into(),
                conversation_id: conversation_id.clone(),
                role: MessageRole::User,
                content: draft_content,
                reasoning_content: None,
                status: MessageStatus::Done,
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
                created_at: repo::now_ms(),
            });
        }
        hist
    } else {
        let conn = lock_db(&state)?;
        let mut hist = repo::message::list(&conn, &conversation_id)?;
        if !draft_content.trim().is_empty() {
            hist.push(Message {
                id: "draft".into(),
                conversation_id: conversation_id.clone(),
                role: MessageRole::User,
                content: draft_content,
                reasoning_content: None,
                status: MessageStatus::Done,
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
                created_at: repo::now_ms(),
            });
        }
        hist
    };
    Ok(crate::runtime::build_redacted_request_preview(
        &conversation_id,
        &model_id,
        &messages,
        is_ephemeral,
    ))
}

#[cfg(test)]
mod b03_tests {
    use super::*;
    use crate::repo::test_conn;

    #[test]
    fn b03_mention_search_queries_real_source_snapshots_and_enforces_cross_project_and_trash_isolation() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-b03-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();

        let p1 = repo::new_id();
        let p2 = repo::new_id();
        conn.execute("INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at) VALUES (?1, '项目甲', '', 'folder', 0, 1, 1)", [&p1]).unwrap();
        conn.execute("INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at) VALUES (?1, '项目乙', '', 'folder', 0, 1, 1)", [&p2]).unwrap();

        let c1 = repo::conversation::create(&conn, "会话甲").unwrap();
        let c2 = repo::conversation::create(&conn, "会话乙").unwrap();
        let c_trashed = repo::conversation::create(&conn, "回收会话").unwrap();
        conn.execute("UPDATE conversations SET project_id = ?1 WHERE id = ?2", params![&p1, &c1.id]).unwrap();
        conn.execute("UPDATE conversations SET project_id = ?1 WHERE id = ?2", params![&p2, &c2.id]).unwrap();
        repo::conversation::trash(&conn, &c_trashed.id).unwrap();

        let m2 = repo::message::insert(&conn, &c2.id, MessageRole::User, "项目乙机密消息", MessageStatus::Done, None).unwrap();
        let m_trash = repo::message::insert(&conn, &c_trashed.id, MessageRole::User, "回收站消息", MessageStatus::Done, None).unwrap();

        let snap_id = repo::new_id();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES (?1, 'web', '规范文档', 'https://example.com/spec', 1000, '核心段落内容', 'searchSnippet', 1, 1000)",
            [&snap_id],
        ).unwrap();

        // 1. Source candidate search must succeed on real 0030 schema (no `no such column: url` crash!)
        let sources = mention_search_candidates_inner(&conn, &c1.id, "规范", Some(MentionKind::Source)).unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].id, snap_id);
        assert!(!sources[0].excerpt_hash.is_empty());

        // 2. Verify cross-project message & trashed message are REJECTED, while valid source is persisted to message_mentions
        let checked = mention_resolve_and_verify_inner(
            &conn,
            &dir,
            &c1.id,
            vec![
                sources[0].clone(),
                MentionReference {
                    kind: MentionKind::Message,
                    id: m2.id.clone(),
                    version_id: None,
                    scope: "message".into(),
                    excerpt_hash: String::new(),
                    label: "越界消息".into(),
                    valid: true,
                    error: None,
                },
                MentionReference {
                    kind: MentionKind::Message,
                    id: m_trash.id.clone(),
                    version_id: None,
                    scope: "message".into(),
                    excerpt_hash: String::new(),
                    label: "回收消息".into(),
                    valid: true,
                    error: None,
                },
            ],
            None,
        )
        .unwrap();
        assert!(checked[0].valid, "合法来源引用应通过校验");
        assert!(!checked[1].valid, "跨项目消息引用必须被拒绝");
        assert!(!checked[2].valid, "回收站消息引用必须被拒绝");

        let persisted: i64 = conn
            .query_row("SELECT COUNT(*) FROM message_mentions WHERE conversation_id = ?1", [&c1.id], |r| r.get(0))
            .unwrap();
        assert_eq!(persisted, 1, "已验证引用必须真实落盘至 message_mentions 表");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
