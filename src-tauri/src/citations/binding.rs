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
    let rows = stmt.query_map([message_id], |row| {
        let label_group = row
            .get::<_, String>(2)?
            .parse::<CitationLabelGroup>()
            .unwrap_or(CitationLabelGroup::AutoBatch);
        let anchor_raw: Option<String> = row.get(4)?;
        let anchor = anchor_raw.and_then(|s| serde_json::from_str(&s).ok());
        let snapshot = snapshot_from_row_offset(row, 5)?;
        let verification_status = derive_verification_status(&snapshot);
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
