//! Transaction-safe citation binding helpers for messages and immutable artifact versions.
//!
//! S1 (`repo::artifact`) holds the artifact write transaction and calls these helpers so
//! version creation, text edits, deletion of citations, and revert-to-old-version stay
//! atomic and never rewrite historical versions.

use super::parser::{resolve_markers, unique_referenced_labels};
use super::{
    CitationLabelGroup, RevalidationReport, SnippetBasis, SourceBindingDraft, SourceBindingView,
    SourceKind, SourceSnapshot, SourceSnapshotInput, SourceVerificationStatus,
};
use crate::contract::{AppError, AppResult, SearchProviderKind};
use crate::repo::{new_id, now_ms};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::collections::{HashMap, HashSet};

/// Inserts an immutable `source_snapshots` row and returns its stable `source_id`.
/// Idempotent when `origin_key` is provided. Deleting a search provider or local
/// attachment never alters historical snapshots.
pub fn insert_source_snapshot(
    conn: &Connection,
    input: &SourceSnapshotInput,
) -> AppResult<SourceSnapshot> {
    if let Some(ref origin_key) = input.origin_key {
        if let Some(existing_id) = conn
            .query_row(
                "SELECT id FROM source_snapshots WHERE origin_key = ?1 LIMIT 1",
                [origin_key],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            return get_source_snapshot(conn, &existing_id);
        }
    }

    let id = new_id();
    let created_at = now_ms();
    let locator_json = input
        .locator
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    let warnings_json = serde_json::to_string(&input.warnings)?;

    conn.execute(
        "INSERT INTO source_snapshots (
            id, kind, origin_key, title, safe_url, canonical_url, domain,
            retrieved_at, published_at, provider_id, provider_display_name, provider_kind,
            batch_id, run_id, query_text, snippet, snippet_basis, supports_facts,
            asset_id, asset_sha256, asset_name, locator_json, warnings_json,
            duplicate_of_source_id, republication_of_source_id, created_at
         ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7,
            ?8, ?9, ?10, ?11, ?12,
            ?13, ?14, ?15, ?16, ?17, ?18,
            ?19, ?20, ?21, ?22, ?23,
            ?24, ?25, ?26
         )",
        params![
            id,
            input.kind.as_str(),
            input.origin_key,
            input.title,
            input.safe_url,
            input.canonical_url,
            input.domain,
            input.retrieved_at,
            input.published_at,
            input.provider_id,
            input.provider_display_name,
            input.provider_kind.map(|k| k.as_str()),
            input.batch_id,
            input.run_id,
            input.query_text,
            input.snippet,
            input.snippet_basis.as_str(),
            if input.supports_facts { 1 } else { 0 },
            input.asset_id,
            input.asset_sha256,
            input.asset_name,
            locator_json,
            warnings_json,
            input.duplicate_of_source_id,
            input.republication_of_source_id,
            created_at,
        ],
    )?;

    get_source_snapshot(conn, &id)
}

pub fn get_source_snapshot(conn: &Connection, source_id: &str) -> AppResult<SourceSnapshot> {
    conn.query_row(
        "SELECT id, kind, title, safe_url, canonical_url, domain, retrieved_at, published_at,
                provider_id, provider_display_name, provider_kind, batch_id, run_id, query_text,
                snippet, snippet_basis, supports_facts, asset_id, asset_sha256, asset_name,
                locator_json, warnings_json, duplicate_of_source_id, republication_of_source_id,
                created_at
         FROM source_snapshots WHERE id = ?1",
        [source_id],
        |row| snapshot_from_row_offset(row, 0),
    )
    .map_err(Into::into)
}

pub fn list_snapshots_for_run(conn: &Connection, run_id: &str) -> AppResult<Vec<SourceSnapshot>> {
    let mut stmt = conn.prepare(
        "SELECT id, kind, title, safe_url, canonical_url, domain, retrieved_at, published_at,
                provider_id, provider_display_name, provider_kind, batch_id, run_id, query_text,
                snippet, snippet_basis, supports_facts, asset_id, asset_sha256, asset_name,
                locator_json, warnings_json, duplicate_of_source_id, republication_of_source_id,
                created_at
         FROM source_snapshots WHERE run_id = ?1 ORDER BY created_at ASC, id ASC",
    )?;
    let rows = stmt.query_map([run_id], |row| snapshot_from_row_offset(row, 0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Binds stable source snapshots to a chat message inside the caller's connection/transaction.
pub fn bind_sources_to_message(
    conn: &Connection,
    message_id: &str,
    bindings: &[SourceBindingDraft],
) -> AppResult<Vec<SourceBindingView>> {
    let mut seen = HashSet::new();
    let created_at = now_ms();
    for b in bindings {
        if !seen.insert(b.local_label.clone()) {
            return Err(AppError::invalid(format!(
                "duplicate local citation label: {}",
                b.local_label
            )));
        }
        let anchor_json = b
            .anchor
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        conn.execute(
            "INSERT INTO message_sources (id, message_id, source_id, local_label, label_group, position, anchor_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                new_id(),
                message_id,
                b.source_id,
                b.local_label,
                b.label_group.as_str(),
                b.position,
                anchor_json,
                created_at,
            ],
        )?;
    }
    list_message_sources(conn, message_id)
}

pub const MESSAGE_SOURCES_SQL_CHUNK_SIZE: usize = 100;

fn source_binding_view_from_row(row: &Row<'_>, off: usize) -> rusqlite::Result<SourceBindingView> {
    let label_group = row
        .get::<_, String>(off + 2)?
        .parse::<CitationLabelGroup>()
        .unwrap_or(CitationLabelGroup::AutoBatch);
    let anchor_raw: Option<String> = row.get(off + 4)?;
    let anchor = anchor_raw.and_then(|s| serde_json::from_str(&s).ok());
    let snapshot = snapshot_from_row_offset(row, off + 5)?;
    let verification_status = derive_verification_status(&snapshot);
    Ok(SourceBindingView {
        binding_id: row.get(off)?,
        local_label: row.get(off + 1)?,
        label_group,
        position: row.get(off + 3)?,
        anchor,
        verification_status,
        snapshot,
    })
}

pub fn list_message_sources(
    conn: &Connection,
    message_id: &str,
) -> AppResult<Vec<SourceBindingView>> {
    let mut stmt = conn.prepare(
        "SELECT ms.id, ms.local_label, ms.label_group, ms.position, ms.anchor_json,
                s.id, s.kind, s.title, s.safe_url, s.canonical_url, s.domain, s.retrieved_at,
                s.published_at, s.provider_id, s.provider_display_name, s.provider_kind,
                s.batch_id, s.run_id, s.query_text, s.snippet, s.snippet_basis, s.supports_facts,
                s.asset_id, s.asset_sha256, s.asset_name, s.locator_json, s.warnings_json,
                s.duplicate_of_source_id, s.republication_of_source_id, s.created_at
         FROM message_sources ms
         JOIN source_snapshots s ON s.id = ms.source_id
         WHERE ms.message_id = ?1
         ORDER BY COALESCE(ms.position, 999999) ASC, ms.local_label ASC",
    )?;
    let rows = stmt.query_map([message_id], |row| source_binding_view_from_row(row, 0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// D04: Explicit scope for resolving which binding of a source snapshot belongs to the
/// current conversation (and optionally a specific message/artifact/version/binding).
#[derive(Debug, Clone, Copy)]
pub struct SourceBindingScope<'a> {
    pub conversation_id: &'a str,
    pub binding_id: Option<&'a str>,
    pub message_id: Option<&'a str>,
    pub artifact_id: Option<&'a str>,
    pub version_id: Option<&'a str>,
}

impl<'a> SourceBindingScope<'a> {
    pub fn conversation(conversation_id: &'a str) -> Self {
        Self {
            conversation_id,
            binding_id: None,
            message_id: None,
            artifact_id: None,
            version_id: None,
        }
    }

    fn has_entity_filter(&self) -> bool {
        self.binding_id.is_some()
            || self.message_id.is_some()
            || self.artifact_id.is_some()
            || self.version_id.is_some()
    }
}

/// Resolves a source snapshot's binding ID strictly within `scope.conversation_id`.
/// Never falls back to a global first binding from another conversation or project.
pub fn resolve_scoped_binding_id(
    conn: &Connection,
    scope: &SourceBindingScope<'_>,
    snapshot_id: &str,
) -> AppResult<Option<String>> {
    // An explicit binding ID is authoritative: resolve that exact binding inside the
    // conversation and ignore any other message/artifact/version filters supplied alongside it.
    if let Some(wanted_binding) = scope.binding_id {
        let message_binding: Option<String> = conn
            .query_row(
                "SELECT ms.id
                 FROM message_sources ms
                 JOIN messages m ON m.id = ms.message_id
                 WHERE ms.id = ?1 AND ms.source_id = ?2 AND m.conversation_id = ?3",
                params![wanted_binding, snapshot_id, scope.conversation_id],
                |r| r.get(0),
            )
            .optional()?;
        if message_binding.is_some() {
            return Ok(message_binding);
        }
        let artifact_binding: Option<String> = conn
            .query_row(
                "SELECT avs.id
                 FROM artifact_version_sources avs
                 JOIN artifacts a ON a.id = avs.artifact_id
                 WHERE avs.id = ?1 AND avs.source_id = ?2 AND a.conversation_id = ?3",
                params![wanted_binding, snapshot_id, scope.conversation_id],
                |r| r.get(0),
            )
            .optional()?;
        return Ok(artifact_binding);
    }

    // Without an explicit binding ID, entity filters are OR-compatible across categories:
    // a snapshot matches if it has a message binding matching `message_id` OR an
    // artifact/version binding matching `artifact_id`/`version_id`.
    let message_category_active = scope.message_id.is_some()
        || (scope.artifact_id.is_none() && scope.version_id.is_none());
    if message_category_active {
        let mut stmt = conn.prepare(
            "SELECT ms.id, ms.message_id
             FROM message_sources ms
             JOIN messages m ON m.id = ms.message_id
             WHERE ms.source_id = ?1 AND m.conversation_id = ?2
             ORDER BY ms.id ASC",
        )?;
        let rows = stmt.query_map(params![snapshot_id, scope.conversation_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (binding_id, message_id) = row?;
            if let Some(wanted) = scope.message_id {
                if message_id != wanted {
                    continue;
                }
            }
            return Ok(Some(binding_id));
        }
    }

    let artifact_category_active = scope.artifact_id.is_some()
        || scope.version_id.is_some()
        || scope.message_id.is_none();
    if artifact_category_active {
        let mut stmt = conn.prepare(
            "SELECT avs.id, avs.artifact_id, avs.version_id
             FROM artifact_version_sources avs
             JOIN artifacts a ON a.id = avs.artifact_id
             WHERE avs.source_id = ?1 AND a.conversation_id = ?2
             ORDER BY avs.id ASC",
        )?;
        let rows = stmt.query_map(params![snapshot_id, scope.conversation_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (binding_id, artifact_id, version_id) = row?;
            if let Some(wanted) = scope.artifact_id {
                if artifact_id != wanted {
                    continue;
                }
            }
            if let Some(wanted) = scope.version_id {
                if version_id != wanted {
                    continue;
                }
            }
            return Ok(Some(binding_id));
        }
    }

    Ok(None)
}

/// D04: Returns true only when the snapshot is visible inside the supplied scope.
/// - With an explicit entity filter (binding/message/artifact/version), the snapshot must
///   have a matching binding in the current conversation.
/// - Without an entity filter, a snapshot bound exclusively to other conversations/projects
///   is rejected; an unbound snapshot (legacy/manual rows) remains accessible because it
///   cannot leak another conversation's data.
pub fn snapshot_accessible_in_scope(
    conn: &Connection,
    scope: &SourceBindingScope<'_>,
    snapshot_id: &str,
) -> AppResult<bool> {
    let scoped_binding = resolve_scoped_binding_id(conn, scope, snapshot_id)?;
    if scope.has_entity_filter() {
        return Ok(scoped_binding.is_some());
    }
    if scoped_binding.is_some() {
        return Ok(true);
    }
    let bound_anywhere: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM message_sources WHERE source_id = ?1)
             OR EXISTS(SELECT 1 FROM artifact_version_sources WHERE source_id = ?1)",
        [snapshot_id],
        |r| r.get(0),
    )?;
    Ok(!bound_anywhere)
}

pub fn list_message_sources_scoped(
    conn: &Connection,
    conversation_id: &str,
    message_id: &str,
) -> AppResult<Vec<SourceBindingView>> {
    let mut stmt = conn.prepare(
        "SELECT ms.id, ms.local_label, ms.label_group, ms.position, ms.anchor_json,
                s.id, s.kind, s.title, s.safe_url, s.canonical_url, s.domain, s.retrieved_at,
                s.published_at, s.provider_id, s.provider_display_name, s.provider_kind,
                s.batch_id, s.run_id, s.query_text, s.snippet, s.snippet_basis, s.supports_facts,
                s.asset_id, s.asset_sha256, s.asset_name, s.locator_json, s.warnings_json,
                s.duplicate_of_source_id, s.republication_of_source_id, s.created_at
         FROM message_sources ms
         JOIN messages m ON m.id = ms.message_id
         JOIN source_snapshots s ON s.id = ms.source_id
         WHERE m.conversation_id = ?1 AND ms.message_id = ?2
         ORDER BY COALESCE(ms.position, 999999) ASC, ms.local_label ASC",
    )?;
    let rows = stmt.query_map(params![conversation_id, message_id], |row| {
        source_binding_view_from_row(row, 0)
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Batch-loads bound sources for a set of message IDs scoped strictly to `conversation_id`.
/// Deduplicates input IDs, ignores non-existent/deleted/cross-conversation IDs, executes one
/// set-based SQL query per chunk (up to `MESSAGE_SOURCES_SQL_CHUNK_SIZE` IDs), and preserves
/// the exact per-message ordering and verification semantics of `list_message_sources`.
pub fn list_messages_sources(
    conn: &Connection,
    conversation_id: &str,
    message_ids: &[String],
) -> AppResult<HashMap<String, Vec<SourceBindingView>>> {
    let mut map: HashMap<String, Vec<SourceBindingView>> = HashMap::new();
    if message_ids.is_empty() {
        return Ok(map);
    }
    let mut seen = HashSet::with_capacity(message_ids.len());
    let unique_ids: Vec<&str> = message_ids
        .iter()
        .map(String::as_str)
        .filter(|id| !id.is_empty() && seen.insert(*id))
        .collect();
    if unique_ids.is_empty() {
        return Ok(map);
    }
    for chunk in unique_ids.chunks(MESSAGE_SOURCES_SQL_CHUNK_SIZE) {
        let placeholders = std::iter::repeat_n("?", chunk.len())
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT ms.message_id, ms.id, ms.local_label, ms.label_group, ms.position, ms.anchor_json,
                    s.id, s.kind, s.title, s.safe_url, s.canonical_url, s.domain, s.retrieved_at,
                    s.published_at, s.provider_id, s.provider_display_name, s.provider_kind,
                    s.batch_id, s.run_id, s.query_text, s.snippet, s.snippet_basis, s.supports_facts,
                    s.asset_id, s.asset_sha256, s.asset_name, s.locator_json, s.warnings_json,
                    s.duplicate_of_source_id, s.republication_of_source_id, s.created_at
             FROM message_sources ms
             JOIN messages m ON m.id = ms.message_id
             JOIN source_snapshots s ON s.id = ms.source_id
             WHERE m.conversation_id = ?
               AND ms.message_id IN ({placeholders})
             ORDER BY ms.message_id ASC, COALESCE(ms.position, 999999) ASC, ms.local_label ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut params_vec: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() + 1);
        params_vec.push(&conversation_id);
        for id in chunk {
            params_vec.push(id);
        }
        let rows = stmt.query_map(params_vec.as_slice(), |row| {
            let message_id: String = row.get(0)?;
            let view = source_binding_view_from_row(row, 1)?;
            Ok((message_id, view))
        })?;
        for entry in rows {
            let (message_id, view) = entry?;
            map.entry(message_id).or_default().push(view);
        }
    }
    Ok(map)
}

/// Binds stable source snapshots to an artifact version inside S1's write transaction.
pub fn bind_sources_to_version(
    tx: &Connection,
    artifact_id: &str,
    version_id: &str,
    bindings: &[SourceBindingDraft],
) -> AppResult<Vec<SourceBindingView>> {
    let mut seen = HashSet::new();
    let created_at = now_ms();
    for b in bindings {
        if !seen.insert(b.local_label.clone()) {
            return Err(AppError::invalid(format!(
                "duplicate citation label in artifact version: {}",
                b.local_label
            )));
        }
        let snapshot = get_source_snapshot(tx, &b.source_id)?;
        let status = derive_verification_status(&snapshot);
        let anchor_json = b
            .anchor
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        tx.execute(
            "INSERT INTO artifact_version_sources (
                id, artifact_id, version_id, source_id, local_label, label_group,
                position, anchor_json, verification_status, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                new_id(),
                artifact_id,
                version_id,
                b.source_id,
                b.local_label,
                b.label_group.as_str(),
                b.position,
                anchor_json,
                status.as_str(),
                created_at,
            ],
        )?;
    }
    list_version_sources(tx, artifact_id, version_id)
}

/// Copies retained source bindings from `from_version_id` into `to_version_id`.
/// Historical rows in `from_version_id` are never modified.
/// When `retained_labels` is `Some`, only labels in that slice are copied (deletion affects only the new version).
pub fn copy_bindings_to_version(
    tx: &Connection,
    artifact_id: &str,
    from_version_id: &str,
    to_version_id: &str,
    retained_labels: Option<&[String]>,
) -> AppResult<Vec<SourceBindingView>> {
    let retained_set: Option<HashSet<&str>> =
        retained_labels.map(|list| list.iter().map(String::as_str).collect());
    let existing = list_version_sources(tx, artifact_id, from_version_id)?;
    let drafts: Vec<SourceBindingDraft> = existing
        .into_iter()
        .filter(|b| {
            retained_set
                .as_ref()
                .is_none_or(|set| set.contains(b.local_label.as_str()))
        })
        .map(|b| SourceBindingDraft {
            source_id: b.snapshot.id,
            local_label: b.local_label,
            label_group: b.label_group,
            position: b.position,
            anchor: b.anchor,
        })
        .collect();
    bind_sources_to_version(tx, artifact_id, to_version_id, &drafts)
}

/// Restores exact source bindings from a historical version into a newly created reverted version.
pub fn restore_version_bindings(
    tx: &Connection,
    artifact_id: &str,
    from_version_id: &str,
    to_version_id: &str,
) -> AppResult<Vec<SourceBindingView>> {
    copy_bindings_to_version(tx, artifact_id, from_version_id, to_version_id, None)
}

/// Copies bindings from `from_version_id` to `to_version_id` while excluding `removed_labels`.
pub fn delete_bindings_from_new_version(
    tx: &Connection,
    artifact_id: &str,
    from_version_id: &str,
    to_version_id: &str,
    removed_labels: &[String],
) -> AppResult<Vec<SourceBindingView>> {
    let remove_set: HashSet<&str> = removed_labels.iter().map(String::as_str).collect();
    let retained: Vec<String> = list_version_sources(tx, artifact_id, from_version_id)?
        .into_iter()
        .map(|b| b.local_label)
        .filter(|label| !remove_set.contains(label.as_str()))
        .collect();
    copy_bindings_to_version(tx, artifact_id, from_version_id, to_version_id, Some(&retained))
}

/// Revalidates citations referenced inside `text` against the version's bound sources.
/// Updates `position`, `anchor_json`, and `verification_status` for `version_id` only;
/// returns unknown citation labels so UI/export renders them as "来源待核实".
pub fn revalidate_version_bindings(
    tx: &Connection,
    artifact_id: &str,
    version_id: &str,
    text: &str,
) -> AppResult<RevalidationReport> {
    let bound = list_version_sources(tx, artifact_id, version_id)?;
    let bound_labels: HashSet<String> = bound.iter().map(|b| b.local_label.clone()).collect();
    let resolved = resolve_markers(text, &bound_labels);

    let mut positions: HashMap<String, i64> = HashMap::new();
    let mut anchors_by_label: HashMap<String, Vec<serde_json::Value>> = HashMap::new();
    let mut unresolved_labels = Vec::new();
    let mut unresolved_seen = HashSet::new();

    for (idx, marker) in resolved.iter().enumerate() {
        if marker.bound {
            positions.entry(marker.label.clone()).or_insert(idx as i64);
            anchors_by_label
                .entry(marker.label.clone())
                .or_default()
                .push(serde_json::json!({
                    "byteStart": marker.byte_start,
                    "byteEnd": marker.byte_end,
                }));
        } else if unresolved_seen.insert(marker.label.clone()) {
            unresolved_labels.push(marker.label.clone());
        }
    }

    let referenced_set: HashSet<String> = unique_referenced_labels(text).into_iter().collect();
    let mut verified_labels = Vec::new();
    let mut missing_asset_labels = Vec::new();
    let mut link_lead_labels = Vec::new();
    let mut unreferenced_bound_labels = Vec::new();

    for b in &bound {
        let pos = positions.get(&b.local_label).copied();
        let anchor_json = anchors_by_label
            .get(&b.local_label)
            .map(serde_json::to_string)
            .transpose()?;
        tx.execute(
            "UPDATE artifact_version_sources
             SET position = ?1, anchor_json = ?2, verification_status = ?3
             WHERE artifact_id = ?4 AND version_id = ?5 AND local_label = ?6",
            params![
                pos,
                anchor_json,
                b.verification_status.as_str(),
                artifact_id,
                version_id,
                b.local_label,
            ],
        )?;

        if !referenced_set.contains(&b.local_label) {
            unreferenced_bound_labels.push(b.local_label.clone());
        }
        match b.verification_status {
            SourceVerificationStatus::Verified => verified_labels.push(b.local_label.clone()),
            SourceVerificationStatus::AssetMissing => {
                missing_asset_labels.push(b.local_label.clone())
            }
            SourceVerificationStatus::LinkLeadOnly => link_lead_labels.push(b.local_label.clone()),
            SourceVerificationStatus::Unverified => {}
        }
    }

    Ok(RevalidationReport {
        verified_labels,
        unresolved_labels,
        missing_asset_labels,
        link_lead_labels,
        unreferenced_bound_labels,
    })
}

pub fn list_version_sources_scoped(
    conn: &Connection,
    conversation_id: &str,
    artifact_id: &str,
    version_id: &str,
) -> AppResult<Vec<SourceBindingView>> {
    let mut stmt = conn.prepare(
        "SELECT avs.id, avs.local_label, avs.label_group, avs.position, avs.anchor_json, avs.verification_status,
                s.id, s.kind, s.title, s.safe_url, s.canonical_url, s.domain, s.retrieved_at,
                s.published_at, s.provider_id, s.provider_display_name, s.provider_kind,
                s.batch_id, s.run_id, s.query_text, s.snippet, s.snippet_basis, s.supports_facts,
                s.asset_id, s.asset_sha256, s.asset_name, s.locator_json, s.warnings_json,
                s.duplicate_of_source_id, s.republication_of_source_id, s.created_at
         FROM artifact_version_sources avs
         JOIN artifacts a ON a.id = avs.artifact_id
         JOIN source_snapshots s ON s.id = avs.source_id
         WHERE a.conversation_id = ?1 AND avs.artifact_id = ?2 AND avs.version_id = ?3
         ORDER BY COALESCE(avs.position, 999999) ASC, avs.local_label ASC",
    )?;
    let rows = stmt.query_map(params![conversation_id, artifact_id, version_id], |row| {
        let label_group = row
            .get::<_, String>(2)?
            .parse::<CitationLabelGroup>()
            .unwrap_or(CitationLabelGroup::AutoBatch);
        let anchor_raw: Option<String> = row.get(4)?;
        let anchor = anchor_raw.and_then(|s| serde_json::from_str(&s).ok());
        let snapshot = snapshot_from_row_offset(row, 6)?;
        let stored_status = row
            .get::<_, String>(5)?
            .parse::<SourceVerificationStatus>()
            .ok();
        let live_status = derive_verification_status(&snapshot);
        let verification_status = if live_status == SourceVerificationStatus::AssetMissing {
            SourceVerificationStatus::AssetMissing
        } else {
            stored_status.unwrap_or(live_status)
        };
        Ok(SourceBindingView {
            binding_id: row.get(0)?,
            local_label: row.get(1)?,
            label_group,
            position: row.get(3)?,
            anchor,
            verification_status,
            snapshot,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn list_version_sources(
    conn: &Connection,
    artifact_id: &str,
    version_id: &str,
) -> AppResult<Vec<SourceBindingView>> {
    let mut stmt = conn.prepare(
        "SELECT avs.id, avs.local_label, avs.label_group, avs.position, avs.anchor_json, avs.verification_status,
                s.id, s.kind, s.title, s.safe_url, s.canonical_url, s.domain, s.retrieved_at,
                s.published_at, s.provider_id, s.provider_display_name, s.provider_kind,
                s.batch_id, s.run_id, s.query_text, s.snippet, s.snippet_basis, s.supports_facts,
                s.asset_id, s.asset_sha256, s.asset_name, s.locator_json, s.warnings_json,
                s.duplicate_of_source_id, s.republication_of_source_id, s.created_at
         FROM artifact_version_sources avs
         JOIN source_snapshots s ON s.id = avs.source_id
         WHERE avs.artifact_id = ?1 AND avs.version_id = ?2
         ORDER BY COALESCE(avs.position, 999999) ASC, avs.local_label ASC",
    )?;
    let rows = stmt.query_map(params![artifact_id, version_id], |row| {
        let label_group = row
            .get::<_, String>(2)?
            .parse::<CitationLabelGroup>()
            .unwrap_or(CitationLabelGroup::AutoBatch);
        let anchor_raw: Option<String> = row.get(4)?;
        let anchor = anchor_raw.and_then(|s| serde_json::from_str(&s).ok());
        let snapshot = snapshot_from_row_offset(row, 6)?;
        let stored_status = row
            .get::<_, String>(5)?
            .parse::<SourceVerificationStatus>()
            .ok();
        let live_status = derive_verification_status(&snapshot);
        let verification_status = if live_status == SourceVerificationStatus::AssetMissing {
            SourceVerificationStatus::AssetMissing
        } else {
            stored_status.unwrap_or(live_status)
        };
        Ok(SourceBindingView {
            binding_id: row.get(0)?,
            local_label: row.get(1)?,
            label_group,
            position: row.get(3)?,
            anchor,
            verification_status,
            snapshot,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn derive_verification_status(snapshot: &SourceSnapshot) -> SourceVerificationStatus {
    if snapshot.warnings.iter().any(|w| w == "assetMissing") {
        SourceVerificationStatus::AssetMissing
    } else if !snapshot.supports_facts || snapshot.snippet_basis == SnippetBasis::LinkLeadOnly {
        SourceVerificationStatus::LinkLeadOnly
    } else {
        SourceVerificationStatus::Verified
    }
}

fn snapshot_from_row_offset(row: &Row<'_>, off: usize) -> rusqlite::Result<SourceSnapshot> {
    let kind = row
        .get::<_, String>(off + 1)?
        .parse::<SourceKind>()
        .unwrap_or(SourceKind::Web);
    let provider_kind = row
        .get::<_, Option<String>>(off + 10)?
        .and_then(|s| s.parse::<SearchProviderKind>().ok());
    let snippet_basis = row
        .get::<_, String>(off + 15)?
        .parse::<SnippetBasis>()
        .unwrap_or(SnippetBasis::SearchSnippet);
    let locator_raw: Option<String> = row.get(off + 20)?;
    let locator = locator_raw.and_then(|s| serde_json::from_str(&s).ok());
    let warnings_raw: String = row.get(off + 21)?;
    let mut warnings: Vec<String> = serde_json::from_str(&warnings_raw).unwrap_or_default();
    let asset_id: Option<String> = row.get(off + 17)?;
    let asset_sha256: Option<String> = row.get(off + 18)?;
    let asset_name: Option<String> = row.get(off + 19)?;
    if matches!(kind, SourceKind::AttachmentPage | SourceKind::TableRow)
        && asset_id.is_none()
        && (asset_name.is_some() || asset_sha256.is_some())
        && !warnings.iter().any(|w| w == "assetMissing")
    {
        warnings.push("assetMissing".to_owned());
    }

    Ok(SourceSnapshot {
        id: row.get(off)?,
        kind,
        title: row.get(off + 2)?,
        safe_url: row.get(off + 3)?,
        canonical_url: row.get(off + 4)?,
        domain: row.get(off + 5)?,
        retrieved_at: row.get(off + 6)?,
        published_at: row.get(off + 7)?,
        provider_id: row.get(off + 8)?,
        provider_display_name: row.get(off + 9)?,
        provider_kind,
        batch_id: row.get(off + 11)?,
        run_id: row.get(off + 12)?,
        query_text: row.get(off + 13)?,
        snippet: row.get(off + 14)?,
        snippet_basis,
        supports_facts: row.get::<_, i64>(off + 16)? != 0,
        asset_id,
        asset_sha256,
        asset_name,
        locator,
        warnings,
        duplicate_of_source_id: row.get(off + 22)?,
        republication_of_source_id: row.get(off + 23)?,
        created_at: row.get(off + 24)?,
    })
}

#[cfg(test)]
mod batch_tests {
    use super::*;
    use crate::contract::{MessageRole, MessageStatus};
    use crate::repo::{conversation, message, test_conn};
    use rusqlite::ffi;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicUsize, Ordering};

    unsafe extern "C" fn count_stmt_cb(
        _mask: std::ffi::c_uint,
        ctx: *mut c_void,
        _p: *mut c_void,
        _x: *mut c_void,
    ) -> std::ffi::c_int {
        if !ctx.is_null() {
            let counter = &*(ctx as *const AtomicUsize);
            counter.fetch_add(1, Ordering::Relaxed);
        }
        0
    }

    fn seed_snapshot(conn: &Connection, tag: &str) -> SourceSnapshot {
        insert_source_snapshot(
            conn,
            &SourceSnapshotInput {
                kind: SourceKind::Web,
                origin_key: Some(format!("batch-test:{tag}")),
                title: format!("Source {tag}"),
                safe_url: Some(format!("https://example.invalid/{tag}")),
                canonical_url: Some(format!("https://example.invalid/{tag}")),
                domain: Some("example.invalid".to_owned()),
                retrieved_at: 1000,
                published_at: None,
                provider_id: Some("sp1".to_owned()),
                provider_display_name: Some("Search".to_owned()),
                provider_kind: None,
                batch_id: None,
                run_id: None,
                query_text: Some("query".to_owned()),
                snippet: format!("Snippet {tag}"),
                snippet_basis: SnippetBasis::SearchSnippet,
                supports_facts: true,
                asset_id: None,
                asset_sha256: None,
                asset_name: None,
                locator: None,
                warnings: Vec::new(),
                duplicate_of_source_id: None,
                republication_of_source_id: None,
            },
        )
        .unwrap()
    }

    #[test]
    fn batch_sources_match_single_query_with_dedup_cross_conversation_and_sql_count() {
        let conn = test_conn();
        let conv_a = conversation::create(&conn, "conv-a").unwrap();
        let conv_b = conversation::create(&conn, "conv-b").unwrap();

        let s1 = seed_snapshot(&conn, "s1");
        let s2 = seed_snapshot(&conn, "s2");
        let s3 = seed_snapshot(&conn, "s3");

        let m_a1 = message::insert(&conn, &conv_a.id, MessageRole::Assistant, "[A1] [B1]", MessageStatus::Done, None).unwrap();
        let m_a2 = message::insert(&conn, &conv_a.id, MessageRole::Assistant, "no sources", MessageStatus::Done, None).unwrap();
        let m_b1 = message::insert(&conn, &conv_b.id, MessageRole::Assistant, "[A1]", MessageStatus::Done, None).unwrap();

        // Bind with intentional position ordering (position 2 before position 0, plus NULL position)
        bind_sources_to_message(
            &conn,
            &m_a1.id,
            &[
                SourceBindingDraft {
                    source_id: s2.id.clone(),
                    local_label: "B2".to_owned(),
                    label_group: CitationLabelGroup::AutoBatch,
                    position: Some(2),
                    anchor: None,
                },
                SourceBindingDraft {
                    source_id: s1.id.clone(),
                    local_label: "A1".to_owned(),
                    label_group: CitationLabelGroup::Manual,
                    position: Some(0),
                    anchor: None,
                },
                SourceBindingDraft {
                    source_id: s3.id.clone(),
                    local_label: "A2".to_owned(),
                    label_group: CitationLabelGroup::Manual,
                    position: None,
                    anchor: None,
                },
            ],
        )
        .unwrap();
        bind_sources_to_message(
            &conn,
            &m_b1.id,
            &[SourceBindingDraft {
                source_id: s1.id.clone(),
                local_label: "A1".to_owned(),
                label_group: CitationLabelGroup::Manual,
                position: Some(0),
                anchor: None,
            }],
        )
        .unwrap();

        // Empty input returns empty map
        assert!(list_messages_sources(&conn, &conv_a.id, &[]).unwrap().is_empty());

        // Duplicate IDs + missing ID + cross-conversation ID
        let batch = list_messages_sources(
            &conn,
            &conv_a.id,
            &[
                m_a1.id.clone(),
                m_a1.id.clone(),
                m_a2.id.clone(),
                m_b1.id.clone(),
                "non-existent-id".to_owned(),
            ],
        )
        .unwrap();

        // Exact parity with single-message query
        let single_a1 = list_message_sources(&conn, &m_a1.id).unwrap();
        assert_eq!(batch.get(&m_a1.id).unwrap(), &single_a1);
        assert_eq!(
            single_a1.iter().map(|v| v.local_label.as_str()).collect::<Vec<_>>(),
            vec!["A1", "B2", "A2"]
        );
        // No-source message, missing ID, and cross-conversation message must be absent
        assert!(!batch.contains_key(&m_a2.id));
        assert!(!batch.contains_key(&m_b1.id));
        assert!(!batch.contains_key("non-existent-id"));

        // Verify SQL statement count for 205 messages is 3 (ceil(205 / 100)), NOT 205
        let mut ids_205 = Vec::with_capacity(205);
        for i in 0..205 {
            let m = message::insert(&conn, &conv_a.id, MessageRole::Assistant, &format!("[A1] #{i}"), MessageStatus::Done, None).unwrap();
            bind_sources_to_message(
                &conn,
                &m.id,
                &[SourceBindingDraft {
                    source_id: s1.id.clone(),
                    local_label: "A1".to_owned(),
                    label_group: CitationLabelGroup::Manual,
                    position: Some(0),
                    anchor: None,
                }],
            )
            .unwrap();
            ids_205.push(m.id);
        }

        let counter = Box::new(AtomicUsize::new(0));
        let ptr = &*counter as *const AtomicUsize as *mut c_void;
        unsafe {
            ffi::sqlite3_trace_v2(
                conn.handle(),
                ffi::SQLITE_TRACE_STMT as std::ffi::c_uint,
                Some(count_stmt_cb),
                ptr,
            );
        }
        let batch_205 = list_messages_sources(&conn, &conv_a.id, &ids_205).unwrap();
        unsafe {
            ffi::sqlite3_trace_v2(conn.handle(), 0, None, std::ptr::null_mut());
        }
        assert_eq!(batch_205.len(), 205);
        assert_eq!(counter.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn d04_scoped_binding_resolution_and_listing_never_leak_cross_conversation() {
        let conn = test_conn();
        let conv_a = conversation::create(&conn, "scope-a").unwrap();
        let conv_b = conversation::create(&conn, "scope-b").unwrap();
        let snap = seed_snapshot(&conn, "scope");
        let msg_a = message::insert(&conn, &conv_a.id, MessageRole::Assistant, "[A1]", MessageStatus::Done, None).unwrap();
        let msg_b = message::insert(&conn, &conv_b.id, MessageRole::Assistant, "[A1]", MessageStatus::Done, None).unwrap();
        let binding_a = bind_sources_to_message(
            &conn,
            &msg_a.id,
            &[SourceBindingDraft {
                source_id: snap.id.clone(),
                local_label: "A1".to_owned(),
                label_group: CitationLabelGroup::Manual,
                position: Some(0),
                anchor: None,
            }],
        )
        .unwrap()[0]
            .binding_id
            .clone();
        let binding_b = bind_sources_to_message(
            &conn,
            &msg_b.id,
            &[SourceBindingDraft {
                source_id: snap.id.clone(),
                local_label: "A1".to_owned(),
                label_group: CitationLabelGroup::Manual,
                position: Some(0),
                anchor: None,
            }],
        )
        .unwrap()[0]
            .binding_id
            .clone();

        let scope_a = SourceBindingScope::conversation(&conv_a.id);
        let scope_b = SourceBindingScope::conversation(&conv_b.id);
        assert_eq!(
            resolve_scoped_binding_id(&conn, &scope_a, &snap.id).unwrap().as_deref(),
            Some(binding_a.as_str())
        );
        assert_eq!(
            resolve_scoped_binding_id(&conn, &scope_b, &snap.id).unwrap().as_deref(),
            Some(binding_b.as_str())
        );
        // Explicit binding from another conversation must not resolve in scope A.
        let cross_scope = SourceBindingScope {
            binding_id: Some(binding_b.as_str()),
            ..scope_a
        };
        assert_eq!(resolve_scoped_binding_id(&conn, &cross_scope, &snap.id).unwrap(), None);
        assert!(!snapshot_accessible_in_scope(&conn, &cross_scope, &snap.id).unwrap());
        // Explicit message from another conversation is rejected as well.
        let cross_msg = SourceBindingScope {
            message_id: Some(msg_b.id.as_str()),
            ..scope_a
        };
        assert!(!snapshot_accessible_in_scope(&conn, &cross_msg, &snap.id).unwrap());
        // Scoped listing filters cross-conversation message IDs.
        assert_eq!(list_message_sources_scoped(&conn, &conv_a.id, &msg_a.id).unwrap().len(), 1);
        assert!(list_message_sources_scoped(&conn, &conv_a.id, &msg_b.id).unwrap().is_empty());

        // A snapshot bound only to conv B is not accessible from conv A.
        let snap_b_only = seed_snapshot(&conn, "b-only");
        let msg_b2 = message::insert(&conn, &conv_b.id, MessageRole::Assistant, "[B1]", MessageStatus::Done, None).unwrap();
        bind_sources_to_message(
            &conn,
            &msg_b2.id,
            &[SourceBindingDraft {
                source_id: snap_b_only.id.clone(),
                local_label: "B1".to_owned(),
                label_group: CitationLabelGroup::Manual,
                position: Some(0),
                anchor: None,
            }],
        )
        .unwrap();
        assert!(!snapshot_accessible_in_scope(&conn, &scope_a, &snap_b_only.id).unwrap());
        assert!(snapshot_accessible_in_scope(&conn, &scope_b, &snap_b_only.id).unwrap());
        assert_eq!(resolve_scoped_binding_id(&conn, &scope_a, &snap_b_only.id).unwrap(), None);
    }
}

#[cfg(test)]
mod coverage_gaps {
    use super::*;
    use crate::contract::{ArtifactType, MessageRole, MessageStatus};
    use crate::repo::{artifact, conversation, message, test_conn};
    use std::path::{Path, PathBuf};

    fn temp_dir(label: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("musecanvas-binding-{label}-{}", crate::repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn snapshot_input(tag: &str) -> SourceSnapshotInput {
        SourceSnapshotInput {
            kind: SourceKind::Web,
            origin_key: Some(format!("binding-cov:{tag}")),
            title: format!("Source {tag}"),
            safe_url: Some(format!("https://example.invalid/{tag}")),
            canonical_url: Some(format!("https://example.invalid/{tag}")),
            domain: Some("example.invalid".to_owned()),
            retrieved_at: 1000,
            published_at: None,
            provider_id: None,
            provider_display_name: None,
            provider_kind: None,
            batch_id: None,
            run_id: None,
            query_text: None,
            snippet: format!("Snippet {tag}"),
            snippet_basis: SnippetBasis::SearchSnippet,
            supports_facts: true,
            asset_id: None,
            asset_sha256: None,
            asset_name: None,
            locator: None,
            warnings: Vec::new(),
            duplicate_of_source_id: None,
            republication_of_source_id: None,
        }
    }

    fn seed(conn: &Connection, tag: &str) -> SourceSnapshot {
        insert_source_snapshot(conn, &snapshot_input(tag)).unwrap()
    }

    fn make_artifact(
        conn: &Connection,
        dir: &Path,
        conv_id: &str,
        title: &str,
    ) -> crate::contract::ArtifactDocument {
        artifact::create(
            conn,
            dir,
            conv_id,
            ArtifactType::Markdown,
            title,
            "# body",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap()
    }

    fn draft(source_id: &str, label: &str) -> SourceBindingDraft {
        SourceBindingDraft {
            source_id: source_id.to_owned(),
            local_label: label.to_owned(),
            label_group: CitationLabelGroup::Manual,
            position: Some(0),
            anchor: None,
        }
    }

    #[test]
    fn snapshot_origin_idempotency_and_insert_error_paths() {
        let conn = test_conn();
        let first = insert_source_snapshot(&conn, &snapshot_input("dup")).unwrap();
        let second = insert_source_snapshot(&conn, &snapshot_input("dup")).unwrap();
        assert_eq!(first.id, second.id);

        // Query error on origin_key lookup.
        let bad = test_conn();
        bad.execute_batch("DROP TABLE source_snapshots;").unwrap();
        assert!(insert_source_snapshot(&bad, &snapshot_input("x")).is_err());

        // Execute error when inserting with no origin_key.
        let bad2 = test_conn();
        bad2.execute_batch(
            "CREATE TRIGGER fail_snapshot_insert BEFORE INSERT ON source_snapshots
             BEGIN SELECT RAISE(ABORT, 'snapshot insert blocked'); END;",
        )
        .unwrap();
        let mut input = snapshot_input("no-origin");
        input.origin_key = None;
        let err = insert_source_snapshot(&bad2, &input).unwrap_err();
        assert!(err.message.contains("snapshot insert blocked"));
    }

    #[test]
    fn bind_duplicate_labels_and_empty_batch_ids_are_rejected() {
        let conn = test_conn();
        let conv = conversation::create(&conn, "重复标签").unwrap();
        let msg = message::insert(
            &conn,
            &conv.id,
            MessageRole::Assistant,
            "[A1]",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        let snap = seed(&conn, "dup-label");
        let drafts = vec![draft(&snap.id, "A1"), draft(&snap.id, "A1")];
        let err = bind_sources_to_message(&conn, &msg.id, &drafts).unwrap_err();
        assert!(err.message.contains("duplicate local citation label"));

        // Blank message IDs are filtered to an empty set and short-circuit.
        let map = list_messages_sources(
            &conn,
            &conv.id,
            &["".to_owned(), "".to_owned()],
        )
        .unwrap();
        assert!(map.is_empty());

        let dir = temp_dir("dup-version");
        let art = make_artifact(&conn, &dir, &conv.id, "作品");
        let err = bind_sources_to_version(&conn, &art.id, &art.version_id, &drafts).unwrap_err();
        assert!(err.message.contains("duplicate citation label in artifact version"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_explicit_binding_query_errors_and_artifact_filters() {
        // Explicit binding lookup on message_sources fails.
        let conn = test_conn();
        conn.execute_batch("DROP TABLE message_sources;").unwrap();
        let scope = SourceBindingScope {
            binding_id: Some("b1"),
            ..SourceBindingScope::conversation("conv")
        };
        assert!(resolve_scoped_binding_id(&conn, &scope, "snap").is_err());

        // Message lookup returns none, then artifact lookup fails.
        let conn = test_conn();
        conn.execute_batch("DROP TABLE artifact_version_sources;").unwrap();
        assert!(resolve_scoped_binding_id(&conn, &scope, "snap").is_err());

        // Artifact binding resolution respects artifact/version filters.
        let dir = temp_dir("artifact-filters");
        let conn = test_conn();
        let conv = conversation::create(&conn, "过滤").unwrap();
        let art = make_artifact(&conn, &dir, &conv.id, "过滤作品");
        let snap = seed(&conn, "filter");
        let bound = bind_sources_to_version(
            &conn,
            &art.id,
            &art.version_id,
            &[draft(&snap.id, "A1")],
        )
        .unwrap();
        let binding_id = bound[0].binding_id.clone();

        let wrong_artifact = SourceBindingScope {
            conversation_id: &conv.id,
            binding_id: None,
            message_id: None,
            artifact_id: Some("other-artifact"),
            version_id: None,
        };
        assert_eq!(
            resolve_scoped_binding_id(&conn, &wrong_artifact, &snap.id).unwrap(),
            None
        );
        let wrong_version = SourceBindingScope {
            conversation_id: &conv.id,
            binding_id: None,
            message_id: None,
            artifact_id: Some(&art.id),
            version_id: Some("other-version"),
        };
        assert_eq!(
            resolve_scoped_binding_id(&conn, &wrong_version, &snap.id).unwrap(),
            None
        );
        let exact = SourceBindingScope {
            conversation_id: &conv.id,
            binding_id: None,
            message_id: None,
            artifact_id: Some(&art.id),
            version_id: Some(&art.version_id),
        };
        assert_eq!(
            resolve_scoped_binding_id(&conn, &exact, &snap.id).unwrap().as_deref(),
            Some(binding_id.as_str())
        );

        // Unbound snapshots remain accessible without entity filters.
        let unbound = seed(&conn, "unbound");
        assert!(snapshot_accessible_in_scope(
            &conn,
            &SourceBindingScope::conversation(&conv.id),
            &unbound.id
        )
        .unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scoped_version_listing_and_revalidation_cover_all_status_branches() {
        let dir = temp_dir("statuses");
        let conn = test_conn();
        let conv = conversation::create(&conn, "状态会话").unwrap();
        let art = make_artifact(&conn, &dir, &conv.id, "状态作品");

        let normal = seed(&conn, "normal");
        let mut missing_input = snapshot_input("missing");
        missing_input.kind = SourceKind::AttachmentPage;
        missing_input.asset_name = Some("gone.csv".to_owned());
        let missing = insert_source_snapshot(&conn, &missing_input).unwrap();
        let mut lead_input = snapshot_input("lead");
        let lead = {
            lead_input.snippet_basis = SnippetBasis::LinkLeadOnly;
            lead_input.supports_facts = false;
            insert_source_snapshot(&conn, &lead_input).unwrap()
        };

        bind_sources_to_version(
            &conn,
            &art.id,
            &art.version_id,
            &[
                draft(&normal.id, "A1"),
                draft(&missing.id, "A2"),
                draft(&lead.id, "A3"),
            ],
        )
        .unwrap();

        // Make A1 stored status invalid/unverified and metadata corrupt to exercise fallbacks.
        conn.execute_batch("PRAGMA ignore_check_constraints = ON;").unwrap();
        conn.execute(
            "UPDATE artifact_version_sources
             SET label_group = 'bogusGroup', anchor_json = 'not-json', verification_status = 'bogusStatus'
             WHERE local_label = 'A1'",
            [],
        )
        .unwrap();
        let scoped = list_version_sources_scoped(&conn, &conv.id, &art.id, &art.version_id).unwrap();
        assert_eq!(scoped.len(), 3);
        let a1 = scoped.iter().find(|b| b.local_label == "A1").unwrap();
        assert_eq!(a1.label_group, CitationLabelGroup::AutoBatch);
        assert_eq!(a1.anchor, None);
        assert_eq!(a1.verification_status, SourceVerificationStatus::Verified);
        let a2 = scoped.iter().find(|b| b.local_label == "A2").unwrap();
        assert_eq!(a2.verification_status, SourceVerificationStatus::AssetMissing);
        let a3 = scoped.iter().find(|b| b.local_label == "A3").unwrap();
        assert_eq!(a3.verification_status, SourceVerificationStatus::LinkLeadOnly);

        // Stored unverified status overrides a live Verified snapshot.
        conn.execute(
            "UPDATE artifact_version_sources SET verification_status = 'unverified'
             WHERE local_label = 'A1'",
            [],
        )
        .unwrap();
        conn.execute_batch("PRAGMA ignore_check_constraints = OFF;").unwrap();
        let scoped = list_version_sources_scoped(&conn, &conv.id, &art.id, &art.version_id).unwrap();
        let a1 = scoped.iter().find(|b| b.local_label == "A1").unwrap();
        assert_eq!(a1.verification_status, SourceVerificationStatus::Unverified);

        // Revalidate with duplicate unresolved markers, all status classes, unreferenced labels.
        let report = revalidate_version_bindings(
            &conn,
            &art.id,
            &art.version_id,
            "引用 [A1] [A2] [A3] 未知 [B99] [B99]",
        )
        .unwrap();
        assert_eq!(report.unresolved_labels, vec!["B99".to_owned()]);
        assert_eq!(report.missing_asset_labels, vec!["A2".to_owned()]);
        assert_eq!(report.link_lead_labels, vec!["A3".to_owned()]);
        assert!(report.verified_labels.is_empty());
        assert!(report.unreferenced_bound_labels.is_empty());

        // Only A1 referenced -> A2 and A3 reported unreferenced.
        let report2 = revalidate_version_bindings(&conn, &art.id, &art.version_id, "[A1]").unwrap();
        assert_eq!(
            report2.unreferenced_bound_labels,
            vec!["A2".to_owned(), "A3".to_owned()]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
