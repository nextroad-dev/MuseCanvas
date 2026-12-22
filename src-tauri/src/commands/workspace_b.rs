//! Commands for B01-B07: artifact tab layouts, message branching, @-mentions, project brands,
//! local templates, context plan control, and zero-persistence ephemeral sessions with redacted previews.

use super::conversation::lock_db;
use crate::contract::{
    AppError, AppResult, ArtifactEditTargetRef, ArtifactTabLayout, AttachedSearchSource,
    ContextItemPolicy, ContextPlan, Conversation, LocalTemplate, MentionKind, MentionReference,
    Message, MessageRole, MessageStatus, ProjectBrandDiffPreview, ProjectBrandProfile,
    RedactedRequestPreview, SystemPromptMode, TemplateParamDef, TemplateRenderResult,
    ToolApprovalPolicy,
};
use super::attachment::SendPreviewSliceInput;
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
    if messages.len() < 2 {
        return messages;
    }
    let id_to_idx: HashMap<String, usize> = messages
        .iter()
        .enumerate()
        .map(|(i, m)| (m.id.clone(), i))
        .collect();
    // Linear messages without an explicit parent_id follow the previous message in chronological
    // order; branched siblings carry `parent_message_id` pointing back to the parent message.
    let explicit_parent: Vec<Option<usize>> = messages
        .iter()
        .map(|m| {
            m.parent_message_id
                .as_deref()
                .and_then(|pid| id_to_idx.get(pid).copied())
        })
        .collect();
    let mut parent_of: Vec<Option<usize>> = vec![None; messages.len()];
    for i in 0..messages.len() {
        if let Some(pid_idx) = explicit_parent[i] {
            parent_of[i] = Some(pid_idx);
            continue;
        }
        if i == 0 {
            continue;
        }
        let candidate = i - 1;
        // Avoid cycles when an out-of-order variant's explicit parent points forward to `i`.
        let mut cursor = candidate;
        let mut creates_cycle = false;
        let mut hops = 0usize;
        while hops <= messages.len() {
            if cursor == i {
                creates_cycle = true;
                break;
            }
            match parent_of.get(cursor).copied().flatten() {
                Some(next) => {
                    cursor = next;
                    hops += 1;
                }
                None => break,
            }
        }
        if !creates_cycle {
            parent_of[i] = Some(candidate);
        }
    }
    let mut children_by_parent: HashMap<Option<usize>, Vec<usize>> = HashMap::new();
    for (i, parent) in parent_of.iter().enumerate() {
        children_by_parent.entry(*parent).or_default().push(i);
    }

    // Select exactly one active child for each parent (preserving a single branch path).
    let mut active_child: HashMap<Option<usize>, usize> = HashMap::new();
    for (parent_idx, kids) in &children_by_parent {
        if kids.len() == 1 {
            active_child.insert(*parent_idx, kids[0]);
            continue;
        }
        let original = kids
            .iter()
            .copied()
            .find(|&k| messages[k].variant_id.is_none());
        let variant_kids: Vec<usize> = kids
            .iter()
            .copied()
            .filter(|&k| messages[k].variant_id.is_some())
            .collect();
        let chosen_setting = parent_idx
            .and_then(|pi| messages.get(pi))
            .and_then(|pm| {
                repo::settings::get(
                    conn,
                    &branch_selection_key(conversation_id, &pm.id),
                )
                .ok()
                .flatten()
            });
        let chosen = match chosen_setting.as_deref().map(str::trim) {
            Some("__original__") => original,
            Some(vid) if !vid.is_empty() => variant_kids
                .iter()
                .copied()
                .find(|&k| messages[k].variant_id.as_deref() == Some(vid)),
            _ => None,
        }
        .or_else(|| variant_kids.last().copied())
        .or(original)
        .or_else(|| kids.last().copied());
        if let Some(chosen) = chosen {
            active_child.insert(*parent_idx, chosen);
        }
    }

    // Walk the selected path from each root, dropping unselected sibling branches AND their
    // follow-up turns (original replies included).
    let mut included: Vec<usize> = Vec::new();
    let mut stack: Vec<usize> = children_by_parent
        .get(&None)
        .cloned()
        .unwrap_or_default();
    stack.reverse();
    while let Some(idx) = stack.pop() {
        included.push(idx);
        if let Some(&next) = active_child.get(&Some(idx)) {
            stack.push(next);
        }
    }
    if included.is_empty() {
        return messages;
    }
    included.sort_unstable();
    included.dedup();
    included
        .into_iter()
        .map(|i| messages[i].clone())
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
    request_id: Option<String>,
) -> AppResult<Message> {
    // Ensure cached OAuth tokens are valid before adapter creation (strict offline is enforced inside).
    if content.as_deref().map(str::trim).unwrap_or("").is_empty() {
        super::chat::ensure_oauth_if_needed(&state, &model_id).await?;
    }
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
        let req_key = request_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("branch:{parent_message_id}:{}", repo::new_id()));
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
        if cancel.is_cancelled() {
            if let Ok(mut map) = state.inflight.lock() {
                map.remove(&req_key);
            }
            return Err(AppError::new(
                crate::contract::ErrorKind::Network,
                "分支重答已取消，未切换分支选择",
            ));
        }
        if collected.trim().is_empty() {
            if let Ok(mut map) = state.inflight.lock() {
                map.remove(&req_key);
            }
            return Err(AppError::new(
                crate::contract::ErrorKind::Provider,
                "分支重答返回为空，未切换分支选择",
            ));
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
    if variant_id.trim() == "__original__" {
        let parent = repo::message::get(&conn, &parent_message_id)?;
        if parent.conversation_id != conversation_id {
            return Err(AppError::invalid("父消息不属于当前会话"));
        }
        repo::settings::set(
            &conn,
            &branch_selection_key(&conversation_id, &parent_message_id),
            "__original__",
        )?;
        return Ok(parent);
    }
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

fn is_private_session(conn: &Connection, conversation_id: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM private_sessions WHERE id = ?1)",
        [conversation_id],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

/// A source snapshot is accessible only when every conversation/research owner is
/// non-private, non-trashed and in the same project (or the current conversation).
/// Snapshots without any verified conversation/research binding are rejected.
fn source_accessible_from_conversation(
    conn: &Connection,
    conv: &Conversation,
    source_id: &str,
) -> AppResult<bool> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT cid FROM (
            SELECT a.conversation_id AS cid
            FROM artifact_version_sources avs
            JOIN artifacts a ON a.id = avs.artifact_id
            WHERE avs.source_id = ?1
            UNION
            SELECT m.conversation_id AS cid
            FROM message_sources ms
            JOIN messages m ON m.id = ms.message_id
            WHERE ms.source_id = ?1
            UNION
            SELECT rr.conversation_id AS cid
            FROM source_snapshots s
            LEFT JOIN search_batches sb ON sb.id = s.batch_id
            JOIN research_runs rr ON rr.id = COALESCE(s.run_id, sb.run_id)
            WHERE s.id = ?1
         )",
    )?;
    let linked: Vec<String> = stmt
        .query_map([source_id], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if linked.is_empty() {
        // A snapshot with no conversation/research binding has no verified owner and must not
        // become a global cross-session mention source.
        return Ok(false);
    }
    for cid in linked {
        if is_private_session(conn, &cid) {
            return Ok(false);
        }
        let row: Option<(Option<String>, Option<i64>)> = conn
            .query_row(
                "SELECT project_id, deleted_at FROM conversations WHERE id = ?1",
                [&cid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((project_id, deleted_at)) = row else {
            continue;
        };
        if deleted_at.is_some() {
            return Ok(false);
        }
        if cid != conv.id && project_id != conv.project_id {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Real frozen excerpt text for a mention target (used for `excerptHash` and prompt injection).
pub(crate) fn mention_excerpt_for(
    conn: &Connection,
    data_dir: &std::path::Path,
    conversation_id: &str,
    kind: MentionKind,
    id: &str,
    version_id: Option<&str>,
) -> AppResult<String> {
    let excerpt = match kind {
        MentionKind::ArtifactVersion => {
            let doc = repo::artifact::read_scoped(conn, data_dir, conversation_id, id, version_id)?;
            format!(
                "{}: {}",
                doc.title,
                doc.content.chars().take(200).collect::<String>()
            )
        }
        MentionKind::File => {
            let asset = repo::asset::get(conn, id)?;
            format!("{} ({}, sha256={})", asset.original_name, asset.mime, asset.sha256)
        }
        MentionKind::Conversation => repo::conversation::get(conn, id)?.title,
        MentionKind::Project => {
            conn.query_row("SELECT name FROM projects WHERE id = ?1", [id], |r| {
                r.get::<_, String>(0)
            })?
        }
        MentionKind::Message => repo::message::get(conn, id)?
            .content
            .chars()
            .take(240)
            .collect(),
        MentionKind::Source => {
            let (title, snippet): (String, String) = conn.query_row(
                "SELECT title, COALESCE(snippet, '') FROM source_snapshots WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            format!("{title}: {}", snippet.chars().take(200).collect::<String>())
        }
        MentionKind::Memory => {
            let list = repo::memory::list(conn)?;
            list.into_iter()
                .find(|m| m.id == id)
                .map(|m| m.content.chars().take(200).collect())
                .unwrap_or_default()
        }
    };
    Ok(excerpt)
}

#[tauri::command]
pub fn mention_search_candidates(
    state: State<'_, AppState>,
    conversation_id: String,
    query: String,
    kind: Option<MentionKind>,
) -> AppResult<Vec<MentionReference>> {
    let conn = lock_db(&state)?;
    mention_search_candidates_inner(&conn, &conversation_id, &query, kind)
}

fn mention_candidate_label(
    excerpt: &str,
    id: &str,
    fallback: &str,
) -> String {
    let preview: String = excerpt.chars().take(24).collect();
    let short_id: String = id.chars().take(8).collect();
    if preview.trim().is_empty() {
        format!("{fallback} ({short_id})")
    } else {
        format!("{preview} ({short_id})")
    }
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
    let matches = |text: &str| q.is_empty() || text.to_ascii_lowercase().contains(&q);

    if allow(MentionKind::ArtifactVersion) {
        for art in repo::artifact::list(conn, conversation_id)? {
            if matches(&art.title) {
                let vid = art.current_version_id.clone();
                let excerpt = format!(
                    "{}: {}",
                    art.title,
                    art.id.chars().take(24).collect::<String>()
                );
                out.push(MentionReference {
                    kind: MentionKind::ArtifactVersion,
                    id: art.id.clone(),
                    version_id: Some(vid),
                    scope: format!("conversation:{conversation_id}"),
                    excerpt_hash: hash_excerpt(&excerpt),
                    label: format!("{} ({})", art.title, &art.id[..art.id.len().min(8)]),
                    valid: true,
                    error: None,
                });
            }
        }
    }
    if allow(MentionKind::Conversation) {
        for c in repo::conversation::list(conn)? {
            if c.deleted_at.is_some() || is_private_session(conn, &c.id) {
                continue;
            }
            // Same-project isolation: project-scoped conversations never leak across projects.
            if c.project_id != conv.project_id {
                continue;
            }
            if matches(&c.title) {
                let excerpt = c.title.clone();
                out.push(MentionReference {
                    kind: MentionKind::Conversation,
                    id: c.id.clone(),
                    version_id: None,
                    scope: format!("project:{:?}", c.project_id),
                    excerpt_hash: hash_excerpt(&excerpt),
                    label: format!("{} ({})", c.title, &c.id[..c.id.len().min(8)]),
                    valid: true,
                    error: None,
                });
            }
        }
    }
    if allow(MentionKind::Message) {
        let mut stmt = conn.prepare(
            "SELECT m.id, m.conversation_id, m.content
             FROM messages m
             JOIN conversations c ON c.id = m.conversation_id
             WHERE c.deleted_at IS NULL
               AND NOT EXISTS (SELECT 1 FROM private_sessions ps WHERE ps.id = c.id)
               AND (
                    c.id = ?1
                    OR (?2 IS NOT NULL AND c.project_id = ?2)
               )
             ORDER BY m.created_at DESC, m.id DESC
             LIMIT 200",
        )?;
        let rows = stmt
            .query_map(params![conversation_id, conv.project_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (mid, cid, content) in rows {
            if !matches(&content) {
                continue;
            }
            out.push(MentionReference {
                kind: MentionKind::Message,
                id: mid.clone(),
                version_id: None,
                scope: format!("conversation:{cid}"),
                excerpt_hash: hash_excerpt(&content),
                label: mention_candidate_label(&content, &mid, "消息"),
                valid: true,
                error: None,
            });
        }
    }
    if allow(MentionKind::Source) {
        // Scope filtering happens in SQL BEFORE any LIMIT so a flood of inaccessible snapshots
        // (other conversations/projects/private/trash) can never starve visible candidates.
        let mut stmt = conn.prepare(
            "SELECT s.id, s.title, COALESCE(s.safe_url, ''), COALESCE(s.snippet, ''), s.retrieved_at
             FROM source_snapshots s
             WHERE EXISTS (
                 SELECT 1 FROM (
                     SELECT a.conversation_id AS cid
                     FROM artifact_version_sources avs
                     JOIN artifacts a ON a.id = avs.artifact_id
                     WHERE avs.source_id = s.id
                     UNION
                     SELECT m.conversation_id AS cid
                     FROM message_sources ms
                     JOIN messages m ON m.id = ms.message_id
                     WHERE ms.source_id = s.id
                     UNION
                     SELECT rr.conversation_id AS cid
                     FROM source_snapshots s2
                     LEFT JOIN search_batches sb ON sb.id = s2.batch_id
                     JOIN research_runs rr ON rr.id = COALESCE(s2.run_id, sb.run_id)
                     WHERE s2.id = s.id
                 ) linked
                 WHERE linked.cid IS NOT NULL
             )
             AND NOT EXISTS (
                 SELECT 1 FROM (
                     SELECT a.conversation_id AS cid
                     FROM artifact_version_sources avs
                     JOIN artifacts a ON a.id = avs.artifact_id
                     WHERE avs.source_id = s.id
                     UNION
                     SELECT m.conversation_id AS cid
                     FROM message_sources ms
                     JOIN messages m ON m.id = ms.message_id
                     WHERE ms.source_id = s.id
                     UNION
                     SELECT rr.conversation_id AS cid
                     FROM source_snapshots s2
                     LEFT JOIN search_batches sb ON sb.id = s2.batch_id
                     JOIN research_runs rr ON rr.id = COALESCE(s2.run_id, sb.run_id)
                     WHERE s2.id = s.id
                 ) owned
                 LEFT JOIN conversations c ON c.id = owned.cid
                 WHERE EXISTS (SELECT 1 FROM private_sessions ps WHERE ps.id = owned.cid)
                    OR (c.id IS NOT NULL AND (
                        c.deleted_at IS NOT NULL
                        OR NOT (owned.cid = ?1 OR c.project_id IS ?2)
                    ))
             )
             AND (
                 ?3 = ''
                 OR instr(lower(s.title), ?3) > 0
                 OR instr(lower(COALESCE(s.safe_url, '')), ?3) > 0
                 OR instr(lower(COALESCE(s.snippet, '')), ?3) > 0
             )
             ORDER BY s.retrieved_at DESC, s.id DESC
             LIMIT 200",
        )?;
        let rows = stmt
            .query_map(
                params![conversation_id, conv.project_id.as_deref(), &q],
                |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (sid, title, url, snippet) in rows {
            if !source_accessible_from_conversation(conn, &conv, &sid)? {
                continue;
            }
            if matches(&title) || matches(&url) || matches(&snippet) {
                let excerpt = format!("{title}: {snippet}");
                out.push(MentionReference {
                    kind: MentionKind::Source,
                    id: sid.clone(),
                    version_id: None,
                    scope: "source".into(),
                    excerpt_hash: hash_excerpt(&excerpt),
                    label: format!("{title} ({})", &sid[..sid.len().min(8)]),
                    valid: true,
                    error: None,
                });
            }
        }
    }
    if allow(MentionKind::File) {
        for item in repo::asset::list_authorized_for_conversation(conn, conversation_id)? {
            let name = if item.display_name.trim().is_empty() {
                item.asset.original_name.clone()
            } else {
                item.display_name.clone()
            };
            if matches(&name) || matches(&item.asset.original_name) {
                let excerpt = format!(
                    "{} ({}, sha256={})",
                    name, item.asset.mime, item.asset.sha256
                );
                out.push(MentionReference {
                    kind: MentionKind::File,
                    id: item.asset.id.clone(),
                    version_id: None,
                    scope: format!("conversation:{conversation_id}"),
                    excerpt_hash: hash_excerpt(&excerpt),
                    label: format!("{} ({})", name, &item.asset.id[..item.asset.id.len().min(8)]),
                    valid: true,
                    error: None,
                });
            }
        }
    }
    if allow(MentionKind::Project) {
        let rows: Vec<(String, String)> = if let Some(ref pid) = conv.project_id {
            conn.query_row(
                "SELECT id, name FROM projects WHERE id = ?1 AND archived = 0",
                [pid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .into_iter()
            .collect()
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, name FROM projects WHERE archived = 0 ORDER BY updated_at DESC LIMIT 50",
            )?;
            let list = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            list
        };
        for (pid, name) in rows {
            if matches(&name) || matches(&pid) {
                let excerpt = name.clone();
                out.push(MentionReference {
                    kind: MentionKind::Project,
                    id: pid.clone(),
                    version_id: None,
                    scope: "project".into(),
                    excerpt_hash: hash_excerpt(&excerpt),
                    label: format!("{name} ({})", &pid[..pid.len().min(8)]),
                    valid: true,
                    error: None,
                });
            }
        }
    }
    if allow(MentionKind::Memory) {
        for mem in repo::memory::list(conn)? {
            if !mem.enabled || !mem.send_to_model {
                continue;
            }
            let accessible = match mem.source_conversation_id.as_deref() {
                None => true,
                Some(src) => {
                    if is_private_session(conn, src) {
                        false
                    } else {
                        let row: Option<(bool, Option<String>)> = conn
                            .query_row(
                                "SELECT (deleted_at IS NOT NULL), project_id FROM conversations WHERE id = ?1",
                                [src],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        match row {
                            None => false,
                            Some((true, _)) => false,
                            Some((false, source_project)) => {
                                source_project.as_deref() == conv.project_id.as_deref()
                            }
                        }
                    }
                }
            };
            if !accessible {
                continue;
            }
            let content_preview: String = mem.content.chars().take(200).collect();
            if matches(&mem.content) {
                out.push(MentionReference {
                    kind: MentionKind::Memory,
                    id: mem.id.clone(),
                    version_id: None,
                    scope: "memory".into(),
                    excerpt_hash: hash_excerpt(&content_preview),
                    label: mention_candidate_label(&mem.content, &mem.id, "记忆"),
                    valid: true,
                    error: None,
                });
            }
        }
    }
    Ok(out)
}

fn verify_single_mention(
    conn: &rusqlite::Connection,
    data_dir: &std::path::Path,
    conversation_id: &str,
    current_conv: &Conversation,
    m: &mut MentionReference,
) -> AppResult<()> {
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
            if is_ephemeral_session(&m.id) || is_private_session(conn, &m.id) {
                Err(AppError::invalid("临时或私密会话不可作为跨会话引用"))
            } else {
                let c = repo::conversation::get(conn, &m.id)?;
                if c.deleted_at.is_some() {
                    Err(AppError::invalid("引用的会话已移入回收站"))
                } else if c.project_id != current_conv.project_id {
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
            } else if msg.conversation_id != conversation_id {
                if is_private_session(conn, &msg_conv.id) {
                    Err(AppError::invalid("私密会话中的消息禁止跨会话引用"))
                } else if is_private_session(conn, conversation_id) {
                    Err(AppError::invalid("私密会话禁止引用其他会话消息"))
                } else if msg_conv.project_id != current_conv.project_id
                    || current_conv.project_id.is_none()
                {
                    Err(AppError::invalid("禁止跨项目或越权引用其他会话消息"))
                } else {
                    Ok(())
                }
            } else {
                Ok(())
            }
        }
        MentionKind::Memory => {
            let list = repo::memory::list(conn)?;
            match list.into_iter().find(|x| x.id == m.id) {
                Some(mem) if mem.enabled && mem.send_to_model => match mem.source_conversation_id.as_deref() {
                    None => Ok(()),
                    Some(source_cid) => {
                        if is_private_session(conn, source_cid) {
                            Err(AppError::invalid("memory source from private session is blocked"))
                        } else {
                            let row: Option<(bool, Option<String>)> = conn
                                .query_row(
                                    "SELECT (deleted_at IS NOT NULL), project_id FROM conversations WHERE id = ?1",
                                    [source_cid],
                                    |r| Ok((r.get(0)?, r.get(1)?)),
                                )
                                .optional()?;
                            match row {
                                None => Err(AppError::invalid("memory source conversation no longer exists")),
                                Some((true, _)) => Err(AppError::invalid("memory source conversation is in trash")),
                                Some((false, source_project))
                                    if source_project.as_deref() != current_conv.project_id.as_deref() =>
                                {
                                    Err(AppError::invalid("cross-project memory source is blocked"))
                                }
                                _ => Ok(()),
                            }
                        }
                    }
                },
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
            if !exists {
                Err(AppError::not_found("引用的来源快照已过期或不存在"))
            } else if !source_accessible_from_conversation(conn, current_conv, &m.id)? {
                Err(AppError::invalid("禁止引用跨项目或私密会话的来源快照"))
            } else {
                Ok(())
            }
        }
    };
    match check {
        Ok(()) => {
            m.valid = true;
            m.error = None;
            if let Ok(excerpt) = mention_excerpt_for(
                conn,
                data_dir,
                conversation_id,
                m.kind,
                &m.id,
                m.version_id.as_deref(),
            ) {
                m.excerpt_hash = hash_excerpt(&excerpt);
            }
            if m.excerpt_hash.is_empty() {
                m.excerpt_hash = hash_excerpt(&m.label);
            }
            if m.scope.trim().is_empty() {
                m.scope = serde_json::to_string(&m.kind)
                    .unwrap_or_else(|_| "\"source\"".into())
                    .trim_matches('"')
                    .to_owned();
            }
        }
        Err(e) => {
            m.valid = false;
            m.error = Some(e.message);
        }
    }
    Ok(())
}

#[allow(dead_code)]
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
    let persist_target = persist_message_id
        .map(str::trim)
        .filter(|s| !s.is_empty());
    for mut m in mentions {
        verify_single_mention(conn, data_dir, conversation_id, &current_conv, &mut m)?;
        if m.valid {
            if let Some(message_id) = persist_target {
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
                        message_id,
                        kind_str,
                        m.id,
                        m.version_id,
                        m.scope,
                        m.excerpt_hash,
                        now,
                    ],
                )?;
            }
        }
        verified.push(m);
    }
    Ok(verified)
}

/// Verification-only variant for `chat_send` preflight before writing message rows (no persistence).
pub(crate) fn mention_verify_only_inner(
    conn: &rusqlite::Connection,
    data_dir: &std::path::Path,
    conversation_id: &str,
    mentions: Vec<MentionReference>,
) -> AppResult<Vec<MentionReference>> {
    let current_conv = repo::conversation::get(conn, conversation_id)?;
    let mut verified = Vec::with_capacity(mentions.len());
    for mut m in mentions {
        verify_single_mention(conn, data_dir, conversation_id, &current_conv, &mut m)?;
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
    mention_verify_only_inner(&conn, &state.data_dir, &conversation_id, mentions)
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

pub fn project_brand_save_inner(
    conn: &Connection,
    project_id: &str,
    palette: Value,
    font_refs: Vec<String>,
    asset_ids: Vec<String>,
) -> AppResult<ProjectBrandProfile> {
    if !palette.is_object() {
        return Err(AppError::invalid("品牌色板必须为 JSON 对象"));
    }
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
        [project_id],
        |r| r.get(0),
    )?;
    if !exists {
        return Err(AppError::not_found(format!("project {project_id} not found")));
    }
    let mut unique_assets: Vec<String> = Vec::new();
    for raw in asset_ids {
        let aid = raw.trim();
        if aid.is_empty() || unique_assets.iter().any(|existing| existing == aid) {
            continue;
        }
        let belongs: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM project_assets WHERE project_id = ?1 AND asset_id = ?2)",
            params![project_id, aid],
            |r| r.get(0),
        )?;
        if !belongs {
            return Err(AppError::invalid(format!(
                "品牌资源「{aid}」未绑定到当前项目，拒绝跨项目引用"
            )));
        }
        unique_assets.push(aid.to_owned());
    }
    let old_assets: Vec<String> = conn
        .query_row(
            "SELECT asset_ids_json FROM project_brands WHERE project_id = ?1",
            [project_id],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .unwrap_or_default();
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
            serde_json::to_string(&unique_assets)?,
            now,
        ],
    )?;
    // Keep ref_count protection in sync for both previously and newly referenced assets.
    for aid in old_assets.iter().chain(unique_assets.iter()) {
        if repo::asset::get(conn, aid).is_ok() {
            repo::asset::recompute_ref_count(conn, aid)?;
        }
    }
    let missing_fonts = detect_missing_fonts(&font_refs);
    Ok(ProjectBrandProfile {
        project_id: project_id.to_owned(),
        palette,
        font_refs,
        asset_ids: unique_assets,
        missing_fonts,
        updated_at: now,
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
    project_brand_save_inner(&conn, &project_id, palette, font_refs, asset_ids)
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

pub(crate) fn context_budget_for_model(
    conn: &Connection,
    conversation_id: &str,
    model_id: &str,
    model_meta_cache: Option<&crate::provider::capabilities::ModelMetaCache>,
) -> AppResult<u32> {
    let conv = repo::conversation::get(conn, conversation_id)?;
    if let Some(budget) = conv.context_budget_tokens {
        return Ok(budget);
    }
    let caps = match model_meta_cache {
        Some(cache) => {
            crate::provider::capabilities::for_model_with_caches(conn, cache, model_id)?
        }
        None => crate::provider::capabilities::for_model(conn, model_id)?,
    };
    Ok(caps
        .max_input_tokens
        .or(caps.context_tokens)
        .unwrap_or(crate::runtime::DEFAULT_CONTEXT_BUDGET_TOKENS))
}

/// Shared B06 budget resolution: explicit conversation override wins, otherwise the explicit
/// model's capability budget, otherwise the conversation's preferred model, otherwise default.
pub(crate) fn context_budget_for_conversation(
    conn: &Connection,
    conversation_id: &str,
    model_id: Option<&str>,
    model_meta_cache: Option<&crate::provider::capabilities::ModelMetaCache>,
) -> AppResult<u32> {
    let conv = repo::conversation::get(conn, conversation_id)?;
    if let Some(budget) = conv.context_budget_tokens {
        return Ok(budget);
    }
    let effective_model = model_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or(conv.preferred_model_id)
        .or_else(|| {
            repo::settings::get(conn, repo::settings::KEY_MANUAL_MODEL_ID)
                .ok()
                .flatten()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        });
    if let Some(mid) = effective_model {
        return context_budget_for_model(conn, conversation_id, &mid, model_meta_cache);
    }
    Ok(crate::runtime::DEFAULT_CONTEXT_BUDGET_TOKENS)
}

pub(crate) fn build_context_plan_for_model(
    conn: &Connection,
    conversation_id: &str,
    model_id: Option<&str>,
    model_meta_cache: Option<&crate::provider::capabilities::ModelMetaCache>,
) -> AppResult<ContextPlan> {
    let budget = context_budget_for_conversation(conn, conversation_id, model_id, model_meta_cache)?;
    build_context_plan_with_budget(conn, conversation_id, budget)
}

#[allow(dead_code)]
pub(crate) fn build_context_plan(conn: &Connection, conversation_id: &str) -> AppResult<ContextPlan> {
    build_context_plan_for_model(conn, conversation_id, None, None)
}

pub(crate) fn build_context_plan_with_budget(
    conn: &Connection,
    conversation_id: &str,
    budget_tokens: u32,
) -> AppResult<ContextPlan> {
    repo::conversation::get(conn, conversation_id)?;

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
    model_id: Option<String>,
) -> AppResult<ContextPlan> {
    let conn = lock_db(&state)?;
    build_context_plan_for_model(
        &conn,
        &conversation_id,
        model_id.as_deref(),
        Some(&state.model_meta_cache),
    )
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn context_item_set_policy(
    state: State<'_, AppState>,
    conversation_id: String,
    item_id: String,
    item_kind: String,
    pinned: bool,
    excluded: bool,
    token_estimate: Option<u32>,
    model_id: Option<String>,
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
    build_context_plan_for_model(
        &conn,
        &conversation_id,
        model_id.as_deref(),
        Some(&state.model_meta_cache),
    )
}

#[tauri::command]
pub fn context_summary_update(
    state: State<'_, AppState>,
    conversation_id: String,
    summary_text: String,
    undo: Option<bool>,
    model_id: Option<String>,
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
    build_context_plan_for_model(
        &conn,
        &conversation_id,
        model_id.as_deref(),
        Some(&state.model_meta_cache),
    )
}

// ---------------------------------------------------------------- B07: Ephemeral Sessions & Redacted Request Preview

#[derive(Debug, Clone)]
struct EphemeralSessionState {
    #[allow(dead_code)]
    conversation: Conversation,
    messages: Vec<Message>,
    audit_entries: Vec<crate::contract::OutboundAuditEntry>,
    inflight: HashMap<String, tokio_util::sync::CancellationToken>,
}

static EPHEMERAL_SESSIONS: LazyLock<Mutex<HashMap<String, EphemeralSessionState>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Registers an in-flight ephemeral request token so closing the session cancels it.
pub fn register_ephemeral_inflight(
    conversation_id: &str,
    request_id: &str,
    token: tokio_util::sync::CancellationToken,
) {
    if let Ok(mut map) = EPHEMERAL_SESSIONS.lock() {
        if let Some(session) = map.get_mut(conversation_id) {
            session.inflight.insert(request_id.to_owned(), token);
        }
    }
}

pub fn unregister_ephemeral_inflight(conversation_id: &str, request_id: &str) {
    if let Ok(mut map) = EPHEMERAL_SESSIONS.lock() {
        if let Some(session) = map.get_mut(conversation_id) {
            session.inflight.remove(request_id);
        }
    }
}

#[cfg(test)]
pub(crate) fn ephemeral_inflight_count(conversation_id: &str) -> usize {
    EPHEMERAL_SESSIONS
        .lock()
        .ok()
        .and_then(|m| m.get(conversation_id).map(|s| s.inflight.len()))
        .unwrap_or(0)
}

pub fn is_ephemeral_session(conversation_id: &str) -> bool {
    EPHEMERAL_SESSIONS
        .lock()
        .map(|m| m.contains_key(conversation_id))
        .unwrap_or(false)
}

pub fn is_ephemeral_message(message_id: &str) -> bool {
    EPHEMERAL_SESSIONS
        .lock()
        .map(|m| {
            m.values()
                .any(|s| s.messages.iter().any(|msg| msg.id == message_id))
        })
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
            inflight: HashMap::new(),
        },
    );
    Ok(conv)
}

#[tauri::command]
pub fn ephemeral_session_close(conversation_id: String) -> AppResult<bool> {
    let removed = {
        let mut map = EPHEMERAL_SESSIONS
            .lock()
            .map_err(|_| AppError::internal("ephemeral store poisoned"))?;
        map.remove(&conversation_id)
    };
    let Some(state) = removed else {
        return Ok(false);
    };
    // Closing an ephemeral session cancels every in-flight request and discards all
    // in-memory messages/audit drafts (zero disk/DB persistence).
    for token in state.inflight.into_values() {
        token.cancel();
    }
    Ok(true)
}

fn preview_draft_message(conversation_id: &str, content: &str, sources: Vec<AttachedSearchSource>) -> Message {
    Message {
        id: "draft".into(),
        conversation_id: conversation_id.to_owned(),
        role: MessageRole::User,
        content: content.to_owned(),
        reasoning_content: None,
        status: MessageStatus::Done,
        model_id: None,
        usage: None,
        error: None,
        tool_calls: Vec::new(),
        blocks: Vec::new(),
        sources,
        attachments: Vec::new(),
        project_instruction_revision_id: None,
        project_instruction_revision: None,
        favorite: false,
        parent_message_id: None,
        variant_id: None,
        created_at: repo::now_ms(),
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn chat_preview_redacted_request(
    state: State<'_, AppState>,
    conversation_id: String,
    model_id: String,
    draft_content: String,
    ephemeral: Option<bool>,
    attachments: Option<Vec<SendPreviewSliceInput>>,
    sources: Option<Vec<AttachedSearchSource>>,
    edit_target: Option<ArtifactEditTargetRef>,
    active_artifact: Option<crate::contract::ActiveArtifactContext>,
    search_provider_id: Option<String>,
    web_search_enabled: Option<bool>,
    tool_approval_policy: Option<ToolApprovalPolicy>,
) -> AppResult<RedactedRequestPreview> {
    chat_preview_redacted_request_inner(
        &state,
        conversation_id,
        model_id,
        draft_content,
        ephemeral,
        attachments,
        sources,
        edit_target,
        active_artifact,
        search_provider_id,
        web_search_enabled,
        tool_approval_policy,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn chat_preview_redacted_request_inner(
    state: &AppState,
    conversation_id: String,
    model_id: String,
    draft_content: String,
    ephemeral: Option<bool>,
    attachments: Option<Vec<SendPreviewSliceInput>>,
    sources: Option<Vec<AttachedSearchSource>>,
    edit_target: Option<ArtifactEditTargetRef>,
    active_artifact: Option<crate::contract::ActiveArtifactContext>,
    search_provider_id: Option<String>,
    web_search_enabled: Option<bool>,
    tool_approval_policy: Option<ToolApprovalPolicy>,
) -> AppResult<RedactedRequestPreview> {
    let is_ephemeral = ephemeral.unwrap_or(false) || is_ephemeral_session(&conversation_id);
    let selected_attachments = attachments.unwrap_or_default();
    let attached_sources = sources.unwrap_or_default();
    if is_ephemeral {
        if !selected_attachments.is_empty()
            || !attached_sources.is_empty()
            || edit_target.is_some()
            || active_artifact.is_some()
        {
            return Err(AppError::invalid(
                "Ephemeral sessions do not support attachments, sources, artifacts, or edit targets",
            ));
        }
        let mut hist = get_ephemeral_messages(&conversation_id).unwrap_or_default();
        if !draft_content.trim().is_empty() {
            hist.push(preview_draft_message(&conversation_id, &draft_content, Vec::new()));
        }
        return Ok(crate::runtime::build_redacted_request_preview_full(
            &conversation_id,
            &model_id,
            &hist,
            None,
            &[],
            true,
        ));
    }
    let conn = lock_db(state)?;
    let conversation = repo::conversation::get(&conn, &conversation_id)?;
    let raw_hist = repo::message::list(&conn, &conversation_id)?;
    let branched = filter_active_branch_history(&conn, &conversation_id, raw_hist);
    let budget =
        context_budget_for_model(&conn, &conversation_id, &model_id, Some(&state.model_meta_cache))?;
    let ctx_plan = build_context_plan_with_budget(&conn, &conversation_id, budget)?;
    // Mirror real send: pinned over-budget plans block sending, but the preview still returns
    // the redacted request plus blocked metadata so the UI can explain why sending is blocked.
    let ctx_blocked_reason = ctx_plan.blocked_reason.clone();
    let pinned_set: std::collections::HashSet<String> =
        ctx_plan.pinned.iter().cloned().collect();
    let excluded_set: std::collections::HashSet<String> = ctx_plan.excluded.into_iter().collect();
    let mut hist: Vec<Message> = branched
        .into_iter()
        .filter(|m| !excluded_set.contains(&m.id))
        .collect();
    let effective_web_search = web_search_enabled.unwrap_or(conversation.web_search_enabled);
    let effective_policy = tool_approval_policy.unwrap_or(conversation.tool_approval_policy);
    let availability = crate::runtime::resolve_effective_tools_with_options(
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
    let effective_tools: Vec<String> = availability.effective_tools.clone();
    let (system, task, supports_system) = crate::runtime::preview_system_and_task(
        &conn,
        &conversation_id,
        &model_id,
        &draft_content,
        Some(effective_tools.as_slice()),
        Some(&state.model_meta_cache),
    );
    let mut preview_system = system.unwrap_or_default();
    let append_system = |sys: &mut String, block: &str| {
        if block.trim().is_empty() {
            return;
        }
        if !sys.is_empty() {
            sys.push_str("\n\n");
        }
        sys.push_str(block.trim());
    };
    if !ctx_plan.summary_text.trim().is_empty() {
        append_system(
            &mut preview_system,
            &format!(
                "[confirmed context summary rev={}]:\n{}",
                ctx_plan.summary_revision,
                ctx_plan.summary_text.trim()
            ),
        );
    }
    if let Some(t) = task {
        append_system(&mut preview_system, &t);
    }
    if supports_system {
        let now_snapshot = state.clock.now();
        append_system(
            &mut preview_system,
            &crate::clock::format_time_context_note(&now_snapshot),
        );
    }
    // Mirror real send: include active artifact metadata reference when artifact tools are active.
    let mut tmp_request = crate::runtime::build_request(&model_id, &[]);
    tmp_request.system = if preview_system.trim().is_empty() {
        None
    } else {
        Some(preview_system.clone())
    };
    crate::runtime::append_active_artifact_context(
        &conn,
        &mut tmp_request,
        &conversation_id,
        active_artifact.as_ref(),
        &effective_tools,
    );
    preview_system = tmp_request.system.unwrap_or_default();
    if let Some(target) = edit_target.as_ref() {
        let note = crate::runtime::resolve_edit_target_note(
            &conn,
            &state.data_dir,
            &conversation_id,
            target,
            &effective_tools,
        )?;
        // Real chat_send appends the edit-target note to the system prompt.
        append_system(&mut preview_system, &note);
    }
    let target = crate::runtime::resolve_target(&conn, &*state.creds, &model_id)?;
    let mut context_notes = super::chat::preview_turn_context_notes(
        &conn,
        state,
        &conversation_id,
        &target,
        &selected_attachments,
    )?;
    // B03: same mention verification + excerpt injection as real send.
    super::chat::verify_mentions_into_context_notes(
        &conn,
        &state.data_dir,
        &conversation_id,
        &draft_content,
        &mut context_notes,
    )?;
    if !draft_content.trim().is_empty() || !context_notes.is_empty() || !attached_sources.is_empty() {
        // Mirror begin_send_with_notes_and_clock: context notes are appended to the current
        // user message content, while sources are formatted as a listing on that message.
        let mut content = draft_content.clone();
        if !context_notes.is_empty() {
            if !content.is_empty() {
                content.push_str("\n\n");
            }
            content.push_str(&context_notes.join("\n\n"));
        }
        hist.push(preview_draft_message(&conversation_id, &content, attached_sources));
    }
    // Apply the same conservative context-budget trimming as real send. Preview never errors
    // on budget blocks: it reports blockedReason/trimmed metadata while keeping the built history.
    let mut blocked_reason = ctx_blocked_reason;
    let mut trimmed = false;
    if blocked_reason.is_none() {
        let trim_outcome = crate::runtime::trim_preview_messages(
            &mut hist,
            if preview_system.trim().is_empty() {
                None
            } else {
                Some(preview_system.as_str())
            },
            budget,
            &pinned_set,
        );
        blocked_reason = trim_outcome.blocked_reason;
        trimmed = trim_outcome.trimmed;
    }
    Ok(crate::runtime::build_redacted_request_preview_full_with_meta(
        &conversation_id,
        &model_id,
        &hist,
        if preview_system.trim().is_empty() {
            None
        } else {
            Some(preview_system.as_str())
        },
        // Notes are already merged into the draft message content (matching real send), so
        // contextNotes stays empty to avoid duplicate display.
        &[],
        false,
        crate::runtime::PreviewMetadata {
            blocked_reason,
            budget_tokens: Some(budget),
            trimmed,
        },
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

        let m1 = repo::message::insert(&conn, &c1.id, MessageRole::User, "项目甲消息", MessageStatus::Done, None).unwrap();
        let m2 = repo::message::insert(&conn, &c2.id, MessageRole::User, "项目乙机密消息", MessageStatus::Done, None).unwrap();
        let m_trash = repo::message::insert(&conn, &c_trashed.id, MessageRole::User, "回收站消息", MessageStatus::Done, None).unwrap();

        let snap_id = repo::new_id();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES (?1, 'web', '规范文档', 'https://example.com/spec', 1000, '核心段落内容', 'searchSnippet', 1, 1000)",
            [&snap_id],
        ).unwrap();
        let bound_msg = repo::message::insert(&conn, &c1.id, MessageRole::User, "项目甲引用来源", MessageStatus::Done, None).unwrap();
        conn.execute(
            "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, position, created_at)
             VALUES (?1, ?2, ?3, 'S1', 'manual', 0, 1000)",
            params![repo::new_id(), &bound_msg.id, &snap_id],
        ).unwrap();
        // Source snapshots need a verified same-conversation binding to be mentionable.
        conn.execute(
            "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, position, created_at)
             VALUES (?1, ?2, ?3, 'S1', 'manual', 0, 1000)",
            params![repo::new_id(), &m1.id, &snap_id],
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
            Some(&m1.id),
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

#[cfg(test)]
mod q02r2_06_b03_tests {
    use super::*;
    use crate::contract::{AssetKind, AssetParseStatus};
    use crate::repo::test_conn;

    #[test]
    fn q02r2_06_all_seven_mention_kinds_search_and_privacy_boundaries() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-q02r2-06-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p1 = repo::new_id();
        let p2 = repo::new_id();
        conn.execute("INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at) VALUES (?1, 'Alpha 项目', '', 'folder', 0, 1, 1)", [&p1]).unwrap();
        conn.execute("INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at) VALUES (?1, 'Beta 项目', '', 'folder', 0, 1, 1)", [&p2]).unwrap();
        let c1 = repo::conversation::create(&conn, "会话甲").unwrap();
        let c1b = repo::conversation::create(&conn, "Alpha 同项目会话").unwrap();
        let cp = repo::conversation::create(&conn, "Alpha 私密会话").unwrap();
        let c2 = repo::conversation::create(&conn, "Alpha 跨项目会话").unwrap();
        conn.execute("UPDATE conversations SET project_id = ?1 WHERE id = ?2", params![&p1, &c1.id]).unwrap();
        conn.execute("UPDATE conversations SET project_id = ?1 WHERE id = ?2", params![&p1, &c1b.id]).unwrap();
        conn.execute("UPDATE conversations SET project_id = ?1 WHERE id = ?2", params![&p1, &cp.id]).unwrap();
        conn.execute("UPDATE conversations SET project_id = ?1 WHERE id = ?2", params![&p2, &c2.id]).unwrap();
        conn.execute("INSERT INTO private_sessions(id) VALUES (?1)", [&cp.id]).unwrap();

        let artifact = repo::artifact::create(
            &conn, &dir, &c1.id, crate::contract::ArtifactType::Markdown, "Alpha 作品", "# Alpha", None, "user", None, None, None, None,
        ).unwrap();
        let user_msg = repo::message::insert(&conn, &c1.id, MessageRole::User, "Alpha 消息内容", MessageStatus::Done, None).unwrap();
        let same_proj_msg = repo::message::insert(&conn, &c1b.id, MessageRole::User, "Alpha 同项目消息", MessageStatus::Done, None).unwrap();
        let private_msg = repo::message::insert(&conn, &cp.id, MessageRole::User, "Alpha 私密消息", MessageStatus::Done, None).unwrap();
        let cross_msg = repo::message::insert(&conn, &c2.id, MessageRole::User, "Alpha 跨项目消息", MessageStatus::Done, None).unwrap();
        let snap = repo::new_id();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES (?1, 'web', 'Alpha 来源', 'https://example.com', 1000, 'Alpha 摘要', 'searchSnippet', 1, 1000)",
            [&snap],
        ).unwrap();
        conn.execute(
            "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, position, created_at)
             VALUES (?1, ?2, ?3, 'S1', 'manual', 0, 1000)",
            params![repo::new_id(), &user_msg.id, &snap],
        ).unwrap();
        // Source linked only to cross-project artifact must be rejected from c1.
        let foreign_art = repo::artifact::create(
            &conn, &dir, &c2.id, crate::contract::ArtifactType::Markdown, "Beta 作品", "# Beta", None, "user", None, None, None, None,
        ).unwrap();
        let foreign_snap = repo::new_id();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES (?1, 'web', 'Alpha 外部来源', 'https://example.org', 1000, 'Alpha 外部摘要', 'searchSnippet', 1, 1000)",
            [&foreign_snap],
        ).unwrap();
        conn.execute(
            "INSERT INTO artifact_version_sources (id, artifact_id, version_id, source_id, local_label, label_group, position, verification_status, created_at)
             VALUES (?1, ?2, ?3, ?4, 'S1', 'manual', 0, 'verified', 1000)",
            params![repo::new_id(), &foreign_art.id, &foreign_art.version_id, &foreign_snap],
        ).unwrap();

        // Authorized file asset bound to user message in c1.
        let asset = repo::asset::upsert_by_sha256(
            &conn,
            repo::asset::UpsertAssetInput {
                sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
                original_name: "Alpha-file.txt",
                kind: AssetKind::Text,
                mime: "text/plain",
                size_bytes: 5,
                relative_path: "assets/alpha-file.txt",
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        ).unwrap();
        repo::asset::attach_to_message(&conn, &user_msg.id, &asset.id, Some("F1"), None, true).unwrap();
        // Memory.
        let mem_id = repo::new_id();
        conn.execute(
            "INSERT INTO user_memories (id, category, content, enabled, send_to_model, source_conversation_id, created_at, updated_at)
             VALUES (?1, 'preference', 'Alpha 记忆内容', 1, 1, ?2, 1, 1)",
            params![&mem_id, &c1.id],
        ).unwrap();

        // Search each of the 7 kinds for "Alpha".
        let art = mention_search_candidates_inner(&conn, &c1.id, "Alpha", Some(MentionKind::ArtifactVersion)).unwrap();
        assert!(art.iter().any(|m| m.id == artifact.id && m.version_id.is_some()), "ArtifactVersion: {art:?}");
        let convs = mention_search_candidates_inner(&conn, &c1.id, "Alpha", Some(MentionKind::Conversation)).unwrap();
        assert!(convs.iter().any(|m| m.id == c1b.id));
        assert!(!convs.iter().any(|m| m.id == cp.id), "private conversation leaked");
        assert!(!convs.iter().any(|m| m.id == c2.id), "cross-project conversation leaked");
        let messages = mention_search_candidates_inner(&conn, &c1.id, "Alpha", Some(MentionKind::Message)).unwrap();
        assert!(messages.iter().any(|m| m.id == user_msg.id));
        assert!(messages.iter().any(|m| m.id == same_proj_msg.id));
        assert!(!messages.iter().any(|m| m.id == private_msg.id), "private session message leaked");
        assert!(!messages.iter().any(|m| m.id == cross_msg.id), "cross-project message leaked");
        let sources = mention_search_candidates_inner(&conn, &c1.id, "Alpha", Some(MentionKind::Source)).unwrap();
        assert!(sources.iter().any(|m| m.id == snap));
        assert!(!sources.iter().any(|m| m.id == foreign_snap), "cross-project source leaked");
        let files = mention_search_candidates_inner(&conn, &c1.id, "Alpha", Some(MentionKind::File)).unwrap();
        assert!(files.iter().any(|m| m.id == asset.id), "File candidate missing: {files:?}");
        let projects = mention_search_candidates_inner(&conn, &c1.id, "Alpha", Some(MentionKind::Project)).unwrap();
        assert!(projects.iter().any(|m| m.id == p1));
        let memories = mention_search_candidates_inner(&conn, &c1.id, "Alpha", Some(MentionKind::Memory)).unwrap();
        assert!(memories.iter().any(|m| m.id == mem_id), "Memory candidate missing: {memories:?}");

        // Resolve & verify: private/cross-project rejected; valid mentions persist with message_id & excerpt hash.
        let invalid_mentions = vec![
            MentionReference { kind: MentionKind::Message, id: private_msg.id.clone(), version_id: None, scope: "message".into(), excerpt_hash: String::new(), label: "private".into(), valid: true, error: None },
            MentionReference { kind: MentionKind::Message, id: cross_msg.id.clone(), version_id: None, scope: "message".into(), excerpt_hash: String::new(), label: "cross".into(), valid: true, error: None },
            MentionReference { kind: MentionKind::Conversation, id: cp.id.clone(), version_id: None, scope: "conversation".into(), excerpt_hash: String::new(), label: "private-conv".into(), valid: true, error: None },
            MentionReference { kind: MentionKind::Source, id: foreign_snap.clone(), version_id: None, scope: "source".into(), excerpt_hash: String::new(), label: "foreign-source".into(), valid: true, error: None },
            MentionReference { kind: MentionKind::Project, id: p2.clone(), version_id: None, scope: "project".into(), excerpt_hash: String::new(), label: "foreign-project".into(), valid: true, error: None },
        ];
        let checked_invalid = mention_resolve_and_verify_inner(&conn, &dir, &c1.id, invalid_mentions, Some(&user_msg.id)).unwrap();
        assert!(checked_invalid.iter().all(|m| !m.valid), "invalid mentions must be rejected: {checked_invalid:?}");

        let valid_mentions = vec![
            art[0].clone(),
            files[0].clone(),
            MentionReference { kind: MentionKind::Conversation, id: c1b.id.clone(), version_id: None, scope: "conversation".into(), excerpt_hash: String::new(), label: "conv".into(), valid: true, error: None },
            MentionReference { kind: MentionKind::Project, id: p1.clone(), version_id: None, scope: "project".into(), excerpt_hash: String::new(), label: "project".into(), valid: true, error: None },
            MentionReference { kind: MentionKind::Message, id: user_msg.id.clone(), version_id: None, scope: "message".into(), excerpt_hash: String::new(), label: "msg".into(), valid: true, error: None },
            sources[0].clone(),
            memories[0].clone(),
        ];
        let checked_valid = mention_resolve_and_verify_inner(&conn, &dir, &c1.id, valid_mentions, Some(&user_msg.id)).unwrap();
        assert!(checked_valid.iter().all(|m| m.valid), "valid mentions rejected: {checked_valid:?}");
        assert!(checked_valid.iter().all(|m| !m.excerpt_hash.is_empty()));
        let persisted: i64 = conn.query_row(
            "SELECT COUNT(*) FROM message_mentions WHERE message_id = ?1 AND length(excerpt_hash) = 64",
            [&user_msg.id],
            |r| r.get(0),
        ).unwrap();
        assert_eq!(persisted, 7, "all 7 mention kinds must persist with real message_id and excerpt hash");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod b02_tests {
    use super::*;
    use crate::repo::test_conn;

    #[test]
    fn q02r2_09_b02_filter_follows_selected_branch_path_and_isolates_followups() {
        let conn = test_conn();
        let conv = repo::conversation::create(&conn, "B02 Branch").unwrap();
        let mut ids = Vec::new();
        for (idx, content) in ["question", "original reply", "original follow-up", "variant reply", "variant follow-up", "second variant"].iter().enumerate() {
            let m = repo::message::insert(
                &conn,
                &conv.id,
                if idx % 2 == 0 { MessageRole::User } else { MessageRole::Assistant },
                content,
                MessageStatus::Done,
                None,
            )
            .unwrap();
            conn.execute("UPDATE messages SET created_at = ?1 WHERE id = ?2", params![(idx + 1) as i64, &m.id]).unwrap();
            ids.push(m.id);
        }
        // Variants are siblings of the original assistant reply (parent = question).
        conn.execute(
            "UPDATE messages SET parent_message_id = ?1, variant_id = 'var-a', created_at = 4 WHERE id = ?2",
            params![&ids[0], &ids[3]],
        )
        .unwrap();
        conn.execute(
            "UPDATE messages SET parent_message_id = ?1, variant_id = 'var-b', created_at = 6 WHERE id = ?2",
            params![&ids[0], &ids[5]],
        )
        .unwrap();

        // Select variant A: original reply + its follow-up and variant B must all be excluded.
        repo::settings::set(&conn, &branch_selection_key(&conv.id, &ids[0]), "var-a").unwrap();
        let all = repo::message::list(&conn, &conv.id).unwrap();
        let filtered = filter_active_branch_history(&conn, &conv.id, all.clone());
        let ids_a: Vec<String> = filtered.iter().map(|m| m.id.clone()).collect();
        assert_eq!(ids_a, vec![ids[0].clone(), ids[3].clone(), ids[4].clone()], "variant A path only");

        // Switch back to the original reply: variant branches and their follow-ups are excluded.
        repo::settings::set(&conn, &branch_selection_key(&conv.id, &ids[0]), "__original__").unwrap();
        let filtered_orig = filter_active_branch_history(&conn, &conv.id, repo::message::list(&conn, &conv.id).unwrap());
        let ids_orig: Vec<String> = filtered_orig.iter().map(|m| m.id.clone()).collect();
        assert_eq!(ids_orig, vec![ids[0].clone(), ids[1].clone(), ids[2].clone()], "original path only");

        // Selecting variant B follows B and drops A + its follow-up.
        repo::settings::set(&conn, &branch_selection_key(&conv.id, &ids[0]), "var-b").unwrap();
        let filtered_b = filter_active_branch_history(&conn, &conv.id, repo::message::list(&conn, &conv.id).unwrap());
        let ids_b: Vec<String> = filtered_b.iter().map(|m| m.id.clone()).collect();
        assert_eq!(ids_b, vec![ids[0].clone(), ids[5].clone()]);
    }
}

#[cfg(test)]
mod q02r2_09_b04_b06_tests {
    use super::*;
    use crate::repo::test_conn;

    #[test]
    fn q02r2_09_b04_brand_save_requires_project_asset_and_updates_ref_counts() {
        let conn = test_conn();
        let p1 = crate::projects::repo::create(&conn, "品牌项目一", None, None).unwrap();
        let p2 = crate::projects::repo::create(&conn, "品牌项目二", None, None).unwrap();
        let asset = repo::asset::upsert_by_sha256(
            &conn,
            repo::asset::UpsertAssetInput {
                sha256: "q02r2_b04_brand_asset",
                original_name: "logo.png",
                kind: crate::contract::AssetKind::Image,
                mime: "image/png",
                size_bytes: 1024,
                relative_path: "attachments/objects/zz/zz/logo.png",
                parse_status: crate::contract::AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        repo::asset::attach_to_project(&conn, &p1.id, &asset.id, Some("Logo"), None, false).unwrap();
        repo::asset::attach_to_project(&conn, &p2.id, &asset.id, Some("Other Logo"), None, false).unwrap();

        let saved = project_brand_save_inner(
            &conn,
            &p1.id,
            serde_json::json!({"primary": "#1E3A8A"}),
            vec!["Inter".into()],
            vec![asset.id.clone(), asset.id.clone()],
        )
        .unwrap();
        assert_eq!(saved.asset_ids, vec![asset.id.clone()]);
        assert_eq!(saved.palette["primary"], "#1E3A8A");
        let protected = repo::asset::get(&conn, &asset.id).unwrap();
        assert_eq!(protected.ref_count, 3, "2 project_assets bindings + 1 brand ref");

        // Removing brand reference recomputes ref_count downward.
        let cleared = project_brand_save_inner(&conn, &p1.id, serde_json::json!({}), vec![], vec![]).unwrap();
        assert!(cleared.asset_ids.is_empty());
        assert_eq!(repo::asset::get(&conn, &asset.id).unwrap().ref_count, 2);

        // Assets not attached to this project are rejected (cross-project isolation).
        let other_only = repo::asset::upsert_by_sha256(
            &conn,
            repo::asset::UpsertAssetInput {
                sha256: "q02r2_b04_other_asset",
                original_name: "other.png",
                kind: crate::contract::AssetKind::Image,
                mime: "image/png",
                size_bytes: 512,
                relative_path: "attachments/objects/yy/yy/other.png",
                parse_status: crate::contract::AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        repo::asset::attach_to_project(&conn, &p2.id, &other_only.id, None, None, false).unwrap();
        assert!(project_brand_save_inner(
            &conn,
            &p1.id,
            serde_json::json!({"primary": "#065F46"}),
            vec![],
            vec![other_only.id],
        )
        .is_err());
    }

    #[test]
    fn q02r2_09_b06_context_plan_pinned_over_budget_blocks_and_exclusion_overrides_pin() {
        let conn = test_conn();
        let conv = repo::conversation::create(&conn, "B06").unwrap();
        conn.execute(
            "UPDATE conversations SET context_budget_tokens = 100 WHERE id = ?1",
            [&conv.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversation_context_items (id, conversation_id, item_id, item_kind, pinned, excluded, token_estimate, updated_at)
             VALUES (?1, ?2, 'msg-1', 'message', 1, 0, 150, 1)",
            params![repo::new_id(), conv.id],
        )
        .unwrap();
        let blocked = build_context_plan(&conn, &conv.id).unwrap();
        assert!(blocked.blocked_reason.is_some());
        assert_eq!(blocked.pinned, vec!["msg-1"]);
        assert_eq!(blocked.token_estimate, 150);

        // Exclusion overrides pin, clearing the blocked state.
        conn.execute(
            "UPDATE conversation_context_items SET excluded = 1 WHERE conversation_id = ?1 AND item_id = 'msg-1'",
            [&conv.id],
        )
        .unwrap();
        let excluded_plan = build_context_plan(&conn, &conv.id).unwrap();
        assert!(excluded_plan.blocked_reason.is_none());
        assert!(excluded_plan.pinned.is_empty());
        assert_eq!(excluded_plan.excluded, vec!["msg-1"]);
    }
}


#[cfg(test)]
mod q02r4_workspace_b_tests {
    use super::*;
    use crate::contract::{
        AttachedSearchSource, AuthMode, CredentialStore, InMemoryCredentialStore, NewProvider,
        Protocol,
    };
    use crate::repo::test_conn;
    use crate::runtime::ChatTarget;
    use std::sync::Arc;

    fn mention(kind: MentionKind, id: &str) -> MentionReference {
        MentionReference {
            kind,
            id: id.to_owned(),
            version_id: None,
            scope: String::new(),
            excerpt_hash: String::new(),
            label: "m".into(),
            valid: true,
            error: None,
        }
    }

    #[test]
    fn q02r4_b03_verify_only_is_side_effect_free_and_scopes_sources_and_memories() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-q02r4-b03-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p1 = repo::new_id();
        let p2 = repo::new_id();
        conn.execute(
            "INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at) VALUES (?1, 'P1', '', 'folder', 0, 1, 1)",
            [&p1],
        ).unwrap();
        conn.execute(
            "INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at) VALUES (?1, 'P2', '', 'folder', 0, 1, 1)",
            [&p2],
        ).unwrap();
        let c1 = repo::conversation::create(&conn, "C1").unwrap();
        let c_same = repo::conversation::create(&conn, "CSame").unwrap();
        let c_priv = repo::conversation::create(&conn, "CPriv").unwrap();
        let c_trash = repo::conversation::create(&conn, "CTrash").unwrap();
        let c_cross = repo::conversation::create(&conn, "CCross").unwrap();
        for (cid, pid) in [
            (&c1.id, &p1),
            (&c_same.id, &p1),
            (&c_priv.id, &p1),
            (&c_trash.id, &p1),
            (&c_cross.id, &p2),
        ] {
            conn.execute(
                "UPDATE conversations SET project_id = ?1 WHERE id = ?2",
                params![pid, cid],
            )
            .unwrap();
        }
        conn.execute("INSERT INTO private_sessions(id) VALUES (?1)", [&c_priv.id])
            .unwrap();
        repo::conversation::trash(&conn, &c_trash.id).unwrap();

        let user_msg = repo::message::insert(
            &conn,
            &c1.id,
            MessageRole::User,
            "hello",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let snap_same = repo::new_id();
        let snap_unbound = repo::new_id();
        let snap_cross = repo::new_id();
        for (sid, title) in [
            (&snap_same, "Same"),
            (&snap_unbound, "Unbound"),
            (&snap_cross, "Cross"),
        ] {
            conn.execute(
                "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, snippet, snippet_basis, supports_facts, created_at) VALUES (?1, 'web', ?2, 'https://example.com/s', 1000, 'snip', 'searchSnippet', 1, 1000)",
                params![sid, title],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, position, created_at) VALUES (?1, ?2, ?3, 'S1', 'manual', 0, 1000)",
            params![repo::new_id(), &user_msg.id, &snap_same],
        )
        .unwrap();
        let cross_msg = repo::message::insert(
            &conn,
            &c_cross.id,
            MessageRole::User,
            "cross",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, position, created_at) VALUES (?1, ?2, ?3, 'S1', 'manual', 0, 1000)",
            params![repo::new_id(), &cross_msg.id, &snap_cross],
        )
        .unwrap();

        let make_mem = |content: &str, source: &str| {
            let id = repo::new_id();
            conn.execute(
                "INSERT INTO user_memories (id, category, content, enabled, send_to_model, source_conversation_id, created_at, updated_at) VALUES (?1, 'profile_context', ?2, 1, 1, ?3, 1, 1)",
                params![&id, content, source],
            )
            .unwrap();
            id
        };
        let mem_ok = make_mem("same project memory", &c_same.id);
        let mem_priv = make_mem("private memory", &c_priv.id);
        let mem_trash = make_mem("trash memory", &c_trash.id);
        let mem_cross = make_mem("cross memory", &c_cross.id);

        let mentions = vec![
            mention(MentionKind::Source, &snap_same),
            mention(MentionKind::Memory, &mem_ok),
            mention(MentionKind::Source, &snap_unbound),
            mention(MentionKind::Source, &snap_cross),
            mention(MentionKind::Memory, &mem_priv),
            mention(MentionKind::Memory, &mem_trash),
            mention(MentionKind::Memory, &mem_cross),
        ];
        let preflight = mention_resolve_and_verify_inner(&conn, &dir, &c1.id, mentions, None).unwrap();
        assert!(preflight[0].valid, "same-project bound source must pass: {preflight:?}");
        assert!(preflight[1].valid, "same-project memory source must pass: {preflight:?}");
        for rejected in &preflight[2..] {
            assert!(!rejected.valid, "unbound/cross/private/trash mention must be rejected: {rejected:?}");
            assert!(rejected.error.is_some());
        }
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM message_mentions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0, "read-only preflight must never write message_mentions");

        // The command entrypoint is also read-only.
        let cmd_checked = mention_verify_only_inner(&conn, &dir, &c1.id, vec![mention(MentionKind::Source, &snap_same)]).unwrap();
        assert!(cmd_checked[0].valid);
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM message_mentions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0);

        // Real persistence only happens when bound to an actual message id.
        let persisted = mention_resolve_and_verify_inner(
            &conn,
            &dir,
            &c1.id,
            vec![preflight[0].clone(), preflight[1].clone()],
            Some(&user_msg.id),
        )
        .unwrap();
        assert!(persisted.iter().all(|m| m.valid));
        let rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM message_mentions WHERE message_id = ?1 AND length(excerpt_hash) = 64",
                [&user_msg.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rows, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn q02r4_b02_b06_excluded_tail_keeps_parent_and_model_budget_wins_over_legacy_prefs() {
        let conn = test_conn();
        let provider = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let model = repo::model::add(&conn, &provider.id, "gpt-4o", "GPT-4o").unwrap();
        let target = ChatTarget {
            model: model.clone(),
            config: crate::provider::ProviderConfig {
                protocol: Protocol::OpenAiChat,
                base_url: provider.base_url.clone(),
                api_key: "sk-test".into(),
                auth_mode: AuthMode::ApiKey,
                account_id: None,
            },
        };
        let conv = repo::conversation::create(&conn, "B06").unwrap();
        conn.execute(
            "UPDATE conversations SET context_budget_tokens = 128000 WHERE id = ?1",
            [&conv.id],
        )
        .unwrap();
        let u1 = repo::message::insert(&conn, &conv.id, MessageRole::User, "U1", MessageStatus::Done, None).unwrap();
        let a1 = repo::message::insert(&conn, &conv.id, MessageRole::Assistant, "A1", MessageStatus::Done, None).unwrap();
        let u2 = repo::message::insert(&conn, &conv.id, MessageRole::User, "U2", MessageStatus::Done, None).unwrap();
        let a2 = repo::message::insert(&conn, &conv.id, MessageRole::Assistant, "A2", MessageStatus::Done, None).unwrap();
        for (idx, mid) in [&u1.id, &a1.id, &u2.id, &a2.id].iter().enumerate() {
            conn.execute("UPDATE messages SET created_at = ?1 WHERE id = ?2", params![(idx + 1) as i64, mid]).unwrap();
        }
        conn.execute("UPDATE messages SET parent_message_id = ?1 WHERE id = ?2", params![&u1.id, &a1.id]).unwrap();
        conn.execute("UPDATE messages SET parent_message_id = ?1 WHERE id = ?2", params![&a1.id, &u2.id]).unwrap();
        conn.execute("UPDATE messages SET parent_message_id = ?1 WHERE id = ?2", params![&u2.id, &a2.id]).unwrap();
        conn.execute(
            "INSERT INTO conversation_context_items (id, conversation_id, item_id, item_kind, pinned, excluded, token_estimate, updated_at) VALUES (?1, ?2, ?3, 'message', 0, 1, 10, 1)",
            params![repo::new_id(), &conv.id, &a2.id],
        )
        .unwrap();

        let prepared = crate::runtime::begin_send_with_notes_and_clock(
            &conn,
            &conv.id,
            &target,
            "U3",
            None,
            None,
            &[],
            None,
            None,
            &crate::clock::SystemClock,
        )
        .unwrap();
        let saved = repo::message::get(&conn, &prepared.user_message_id).unwrap();
        assert_eq!(
            saved.parent_message_id.as_deref(),
            Some(a2.id.as_str()),
            "excluded active tail must still be the parent of the new user turn"
        );
        assert!(prepared.request.messages.iter().all(|m| !m.content.contains("A2")));
        let all = repo::message::list(&conn, &conv.id).unwrap();
        let active = filter_active_branch_history(&conn, &conv.id, all);
        assert!(
            active.iter().any(|m| m.id == prepared.user_message_id),
            "new turn must remain on the active branch for the next send"
        );

        // Legacy runtime preference budget must not override model capability / explicit conv budget.
        repo::settings::update_runtime_preferences(
            &conn,
            &crate::contract::RuntimePreferencesPatch {
                context_budget_tokens: Some(8192),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(context_budget_for_model(&conn, &conv.id, &model.id, None).unwrap(), 128000);
        conn.execute(
            "UPDATE conversations SET context_budget_tokens = NULL WHERE id = ?1",
            [&conv.id],
        )
        .unwrap();
        let model_budget = context_budget_for_model(&conn, &conv.id, &model.id, None).unwrap();
        assert_ne!(model_budget, 999, "legacy preference must not be used as B06 budget");
        assert!(model_budget > 999);
    }

    #[test]
    fn q02r4_b07_preview_matches_send_notes_and_ephemeral_rejects_extras() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-q02r4-b07-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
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
        let model = repo::model::add(&conn, &provider.id, "gpt-4o", "GPT-4o").unwrap();
        let conv = repo::conversation::create(&conn, "B07").unwrap();
        let creds = Arc::new(InMemoryCredentialStore::new());
        creds.set(&provider.id, "sk-test").unwrap();
        let mut state = crate::AppState::new(conn, creds);
        state.data_dir = dir.clone();

        // Ephemeral: extras are rejected and draft preview never persists or leaks secrets.
        let eph = ephemeral_session_create(Some("ephemeral".into())).unwrap();
        let rejected = chat_preview_redacted_request_inner(
            &state,
            eph.id.clone(),
            model.id.clone(),
            "hello".into(),
            Some(true),
            Some(vec![SendPreviewSliceInput {
                asset_id: "asset-1".into(),
                slice: Default::default(),
            }]),
            None,
            None,
            None,
            None,
            None,
            None,
        );
        assert!(rejected.is_err());
        let secret = "Authorization: Bearer sk-secret-1234567890";
        let eph_preview = chat_preview_redacted_request_inner(
            &state,
            eph.id.clone(),
            model.id.clone(),
            secret.into(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert!(eph_preview.ephemeral);
        assert!(eph_preview.blocked_reason.is_none(), "ephemeral preview has no context budget block");
        assert!(eph_preview.budget_tokens.is_none(), "ephemeral preview has no persisted budget");
        assert!(!eph_preview.trimmed, "ephemeral preview is never budget-trimmed");
        let eph_value = serde_json::to_value(&eph_preview).unwrap();
        assert!(eph_value["blockedReason"].is_null());
        assert!(eph_value["budgetTokens"].is_null());
        assert_eq!(eph_value["trimmed"], false);
        let eph_json = eph_preview.redacted_preview.to_string();
        assert!(!eph_json.contains("sk-secret-1234567890"));
        assert_eq!(eph_preview.redacted_preview["messages"].as_array().unwrap().len(), 1);
        ephemeral_session_close(eph.id.clone()).unwrap();

        // Regular preview includes the same source listing and notes on the user message.
        let source = AttachedSearchSource {
            id: "src-1".into(),
            title: "Source One".into(),
            url: "https://example.com/source".into(),
            snippet: "Snippet".into(),
            published_at: None,
            retrieved_at: 1000,
            provider_id: "prov".into(),
            provider_name: "Provider".into(),
            query: "q".into(),
        };
        let preview = chat_preview_redacted_request_inner(
            &state,
            conv.id.clone(),
            model.id.clone(),
            "draft body".into(),
            Some(false),
            None,
            Some(vec![source]),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let preview_json = preview.redacted_preview.to_string();
        assert!(preview_json.contains("Source One"), "source listing missing: {preview_json}");
        let last_msg = preview.redacted_preview["messages"].as_array().unwrap().last().unwrap().clone();
        assert!(last_msg["content"].as_str().unwrap().contains("draft body"));
        assert_eq!(last_msg["sourceCount"], 1);
        assert!(preview.blocked_reason.is_none());
        assert!(preview.budget_tokens.is_some());
        assert!(!preview.trimmed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn q02r5_b03_source_and_memory_candidates_filter_scope_before_limit() {
        let conn = test_conn();
        let p1 = crate::projects::repo::create(&conn, "P1", None, None).unwrap();
        let p2 = crate::projects::repo::create(&conn, "P2", None, None).unwrap();
        let c1 = repo::conversation::create(&conn, "C1").unwrap();
        let c2 = repo::conversation::create(&conn, "C2").unwrap();
        conn.execute("UPDATE conversations SET project_id = ?1 WHERE id = ?2", params![&p1.id, &c1.id]).unwrap();
        conn.execute("UPDATE conversations SET project_id = ?1 WHERE id = ?2", params![&p2.id, &c2.id]).unwrap();
        let m2 = repo::message::insert(&conn, &c2.id, MessageRole::User, "other", MessageStatus::Done, None).unwrap();
        // 120 newer inaccessible sources (other project) must not starve the older visible one.
        for i in 0..120 {
            let sid = format!("hidden-{i}");
            conn.execute(
                "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
                 VALUES (?1, 'web', ?2, 'https://hidden.invalid/x', ?3, ?2, 'searchSnippet', 1, ?3)",
                params![&sid, format!("可见来源 hidden {i}"), 5000 + i],
            ).unwrap();
            let bid = format!("bind-hidden-{i}");
            conn.execute(
                "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, position, created_at)
                 VALUES (?1, ?2, ?3, ?4, 'manual', 0, 1)",
                params![&bid, &m2.id, &sid, format!("H{i}")],
            ).unwrap();
        }
        let m1 = repo::message::insert(&conn, &c1.id, MessageRole::User, "here", MessageStatus::Done, None).unwrap();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES ('visible-old', 'web', '可见来源 目标', 'https://visible.invalid/x', 100, '目标摘要', 'searchSnippet', 1, 100)",
            [],
        ).unwrap();
        conn.execute(
            "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, position, created_at)
             VALUES ('bind-visible', ?1, 'visible-old', 'A1', 'manual', 0, 1)",
            [&m1.id],
        ).unwrap();
        let sources = mention_search_candidates_inner(&conn, &c1.id, "可见来源", Some(MentionKind::Source)).unwrap();
        assert!(sources.iter().any(|s| s.id == "visible-old"), "visible source must be found past inaccessible newer rows: {sources:?}");
        assert!(!sources.iter().any(|s| s.id == "hidden-0"));

        // Memory candidates must reject trashed/cross-project/private source conversations.
        let c_trash = repo::conversation::create(&conn, "trash").unwrap();
        conn.execute("UPDATE conversations SET project_id = ?1, deleted_at = 42 WHERE id = ?2", params![&p1.id, &c_trash.id]).unwrap();
        let c_cross = repo::conversation::create(&conn, "cross").unwrap();
        conn.execute("UPDATE conversations SET project_id = ?1 WHERE id = ?2", params![&p2.id, &c_cross.id]).unwrap();
        let c_priv = repo::conversation::create(&conn, "priv").unwrap();
        conn.execute("UPDATE conversations SET project_id = ?1 WHERE id = ?2", params![&p1.id, &c_priv.id]).unwrap();
        conn.execute("INSERT INTO private_sessions(id) VALUES (?1)", [&c_priv.id]).unwrap();
        for (idx, src) in [&c_trash.id, &c_cross.id, &c_priv.id].iter().enumerate() {
            conn.execute(
                "INSERT INTO user_memories (id, category, content, enabled, send_to_model, source_conversation_id, created_at, updated_at)
                 VALUES (?1, 'profile_context', ?2, 1, 1, ?3, 1, 1)",
                params![format!("mem-bad-{idx}"), format!("记忆隔离 bad {idx}"), src],
            ).unwrap();
        }
        conn.execute(
            "INSERT INTO user_memories (id, category, content, enabled, send_to_model, source_conversation_id, created_at, updated_at)
             VALUES ('mem-good', 'profile_context', '记忆隔离 good', 1, 1, ?1, 1, 1)",
            [&c1.id],
        ).unwrap();
        let mems = mention_search_candidates_inner(&conn, &c1.id, "记忆隔离", Some(MentionKind::Memory)).unwrap();
        assert_eq!(mems.len(), 1, "only same-project live memory should be mentionable: {mems:?}");
        assert_eq!(mems[0].id, "mem-good");
    }

    #[test]
    fn q02r5_b06_b07_budget_preview_and_ephemeral_close() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-q02r5-b07-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let provider = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        ).unwrap();
        let model = repo::model::add(&conn, &provider.id, "gpt-4o", "GPT-4o").unwrap();
        let conv = repo::conversation::create(&conn, "B07").unwrap();
        let creds = Arc::new(InMemoryCredentialStore::new());
        creds.set(&provider.id, "sk-test").unwrap();
        let mut state = crate::AppState::new(conn, creds);
        state.data_dir = dir.clone();
        let conn = state.db.lock().unwrap();

        // B06: command budget helper resolves same model capability budget as send when no override.
        let model_budget = context_budget_for_model(&conn, &conv.id, &model.id, None).unwrap();
        let plan = build_context_plan_for_model(&conn, &conv.id, Some(&model.id), None).unwrap();
        assert_eq!(plan.budget_tokens, model_budget);

        // Blocked pinned plan must make preview fail (respect blocked_reason).
        conn.execute(
            "INSERT INTO conversation_context_items (id, conversation_id, item_id, item_kind, pinned, excluded, token_estimate, updated_at)
             VALUES (?1, ?2, 'huge', 'message', 1, 0, 99999999, 1)",
            params![repo::new_id(), &conv.id],
        ).unwrap();
        drop(conn);
        let blocked = chat_preview_redacted_request_inner(
            &state,
            conv.id.clone(),
            model.id.clone(),
            "blocked".into(),
            Some(false),
            None, None, None, None, None, None, None,
        )
        .expect("budget-blocked preview must still return redacted request metadata");
        let blocked_reason = blocked
            .blocked_reason
            .as_deref()
            .expect("blocked preview must explain why sending is blocked");
        assert!(
            blocked_reason.contains("固定") || blocked_reason.contains("预算"),
            "unexpected blocked reason: {blocked_reason}"
        );
        assert_eq!(blocked.budget_tokens, Some(model_budget));
        assert!(!blocked.trimmed, "blocked preview must keep history untrimmed");
        let blocked_value = serde_json::to_value(&blocked).unwrap();
        assert!(blocked_value["blockedReason"].is_string());
        assert_eq!(blocked_value["budgetTokens"], serde_json::json!(model_budget));
        assert_eq!(blocked_value["trimmed"], false);
        let blocked_last = blocked.redacted_preview["messages"]
            .as_array()
            .unwrap()
            .last()
            .expect("blocked preview must retain the built draft message")
            .clone();
        assert_eq!(blocked_last["content"], "blocked");
        {
            let conn = state.db.lock().unwrap();
            conn.execute("DELETE FROM conversation_context_items WHERE conversation_id = ?1", [&conv.id]).unwrap();
        }

        // Preview notes appear once in draft content and NOT duplicated in contextNotes.
        let draft = format!("hello @[会话](conversation:{})", conv.id);
        let preview = chat_preview_redacted_request_inner(
            &state,
            conv.id.clone(),
            model.id.clone(),
            draft,
            Some(false),
            None, None, None, None, None, None, None,
        ).unwrap();
        let last = preview.redacted_preview["messages"].as_array().unwrap().last().unwrap().clone();
        let content = last["content"].as_str().unwrap();
        assert_eq!(content.matches("[精确引用").count(), 1, "mention note must appear exactly once: {content}");
        assert_eq!(
            preview.redacted_preview["contextNotes"].as_array().unwrap().len(),
            0,
            "notes must not be duplicated in contextNotes"
        );

        // Ephemeral close cancels registered in-flight tokens and clears session state.
        let eph = ephemeral_session_create(None).unwrap();
        let token = tokio_util::sync::CancellationToken::new();
        register_ephemeral_inflight(&eph.id, "req-1", token.clone());
        assert_eq!(ephemeral_inflight_count(&eph.id), 1);
        assert!(ephemeral_session_close(eph.id.clone()).unwrap());
        assert!(token.is_cancelled());
        assert!(!is_ephemeral_session(&eph.id));
        assert_eq!(ephemeral_inflight_count(&eph.id), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn q02r6_b07_preview_reports_trimmed_metadata_when_older_turns_are_dropped() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-q02r6-b07-trim-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let provider = repo::provider::create(
            &conn,
            &NewProvider {
                name: "OpenAI".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "https://api.openai.com/v1".into(),
                preset_id: Some("openai".into()),
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let model = repo::model::add(&conn, &provider.id, "gpt-4o", "GPT-4o").unwrap();
        let conv = repo::conversation::create(&conn, "B07-trim").unwrap();
        let budget = 8192u32;
        conn.execute(
            "UPDATE conversations SET context_budget_tokens = ?1 WHERE id = ?2",
            params![budget, &conv.id],
        )
        .unwrap();
        let long_old_turn = "old context ".repeat(6000);
        repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::User,
            &long_old_turn,
            MessageStatus::Done,
            None,
        )
        .unwrap();
        repo::message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "old reply",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let creds = Arc::new(InMemoryCredentialStore::new());
        creds.set(&provider.id, "sk-test").unwrap();
        let mut state = crate::AppState::new(conn, creds);
        state.data_dir = dir.clone();

        let preview = chat_preview_redacted_request_inner(
            &state,
            conv.id.clone(),
            model.id.clone(),
            "latest draft".into(),
            Some(false),
            None, None, None, None, None, None, None,
        )
        .unwrap();
        assert!(preview.blocked_reason.is_none(), "trimmed preview must not be blocked");
        assert_eq!(preview.budget_tokens, Some(budget));
        assert!(preview.trimmed, "dropping an over-budget older turn must set trimmed=true");
        let messages = preview.redacted_preview["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 1, "older turn should be trimmed from preview history");
        assert!(messages[0]["content"].as_str().unwrap().contains("latest draft"));
        assert!(!messages[0]["content"].as_str().unwrap().contains("old context"));
        let value = serde_json::to_value(&preview).unwrap();
        assert!(value["blockedReason"].is_null());
        assert_eq!(value["budgetTokens"], serde_json::json!(budget));
        assert_eq!(value["trimmed"], true);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
