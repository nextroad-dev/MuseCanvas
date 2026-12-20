//! Strict project scope isolation and context-injection gating.
//!
//! Guarantees:
//! - Project A and Project B cannot see each other's assets or uncopied artifacts.
//! - Independent conversations (`project_id IS NULL`) never inherit project assets.
//! - Only CONFIRMED (`confirmed = 1`) and EXPLICITLY SELECTED (`selected_for_context = 1`
//!   and optionally filtered to caller-confirmed IDs) project assets enter model context.

use crate::contract::{AppError, AppResult, AssetSliceSelector};
use crate::projects::prompt::ProjectInstructionRef;
use rusqlite::{params, Connection, OptionalExtension};

/// A confirmed, explicitly selected project asset eligible for model context injection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedProjectAssetContext {
    pub project_id: String,
    pub asset_id: String,
    pub sha256: String,
    pub display_name: String,
    pub selected_slice: Option<AssetSliceSelector>,
}

/// Validates that `conversation_id` exists and belongs to `expected_project_id`.
/// Returns an `Invalid` error on cross-project mismatch and `NotFound` if missing.
pub fn validate_conversation_in_project(
    conn: &Connection,
    conversation_id: &str,
    expected_project_id: &str,
) -> AppResult<()> {
    let actual: Option<String> = conn
        .query_row(
            "SELECT project_id FROM conversations WHERE id = ?1",
            [conversation_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| AppError::not_found(format!("conversation {conversation_id} not found")))?;
    if actual.as_deref() != Some(expected_project_id) {
        return Err(AppError::invalid(
            "conversation does not belong to the requested project scope",
        ));
    }
    Ok(())
}

/// Validates that `asset_id` is accessible from `conversation_id` (and optional `project_id`).
/// Cross-project asset access is explicitly rejected.
pub fn validate_asset_access(
    conn: &Connection,
    conversation_id: &str,
    expected_project_id: Option<&str>,
    asset_id: &str,
) -> AppResult<()> {
    let conv_project: Option<String> = conn
        .query_row(
            "SELECT project_id FROM conversations WHERE id = ?1",
            [conversation_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| AppError::not_found(format!("conversation {conversation_id} not found")))?;

    if let Some(expected) = expected_project_id {
        if conv_project.as_deref() != Some(expected) {
            return Err(AppError::invalid(
                "conversation scope does not match requested project",
            ));
        }
    }

    let asset_exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM assets WHERE id = ?1)",
        [asset_id],
        |row| row.get(0),
    )?;
    if !asset_exists {
        return Err(AppError::not_found(format!("asset {asset_id} not found")));
    }

    // Check whether the asset is attached directly to this conversation's messages.
    let in_conversation: bool = conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM message_assets ma
            JOIN messages m ON m.id = ma.message_id
            WHERE m.conversation_id = ?1 AND ma.asset_id = ?2
        )",
        params![conversation_id, asset_id],
        |row| row.get(0),
    )?;
    if in_conversation {
        return Ok(());
    }

    // Otherwise, it must belong to the conversation's own project (never another project).
    if let Some(project_id) = conv_project.as_deref() {
        let in_project: bool = conn.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM project_assets
                WHERE project_id = ?1 AND asset_id = ?2
            )",
            params![project_id, asset_id],
            |row| row.get(0),
        )?;
        if in_project {
            return Ok(());
        }
    }

    Err(AppError::invalid(
        "asset is not accessible from this conversation or project scope",
    ))
}

/// Loads the active instruction revision for the conversation's current project, if any.
pub fn resolve_active_project_instruction(
    conn: &Connection,
    conversation_id: &str,
) -> AppResult<Option<ProjectInstructionRef>> {
    let row: Option<(String, i64, String)> = conn
        .query_row(
            "SELECT r.id, r.revision, r.content
             FROM conversations c
             JOIN projects p ON p.id = c.project_id
             JOIN project_instruction_revisions r ON r.id = p.current_instruction_revision_id
             WHERE c.id = ?1",
            [conversation_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    Ok(row.map(|(revision_id, revision, content)| ProjectInstructionRef {
        revision_id,
        revision: u32::try_from(revision.max(1)).unwrap_or(u32::MAX),
        content,
    }))
}

/// Returns ONLY confirmed, explicitly selected project assets belonging strictly to
/// `conversation_id`'s current project.
///
/// - If `conversation_id` is independent (`project_id IS NULL`), returns empty.
/// - Assets with `confirmed = 0` or `selected_for_context = 0` are NEVER returned.
/// - If `explicit_asset_ids` is provided (`Some`), any ID not bound to this project
///   is rejected (preventing silent cross-project leakage), and only the explicitly
///   requested subset is returned.
pub fn filter_context_project_assets(
    conn: &Connection,
    conversation_id: &str,
    explicit_asset_ids: Option<&[String]>,
) -> AppResult<Vec<SelectedProjectAssetContext>> {
    let project_id: Option<String> = conn
        .query_row(
            "SELECT project_id FROM conversations WHERE id = ?1",
            [conversation_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| AppError::not_found(format!("conversation {conversation_id} not found")))?;

    let Some(project_id) = project_id else {
        if explicit_asset_ids.is_some_and(|ids| !ids.is_empty()) {
            return Err(AppError::invalid(
                "independent conversation cannot inject project assets",
            ));
        }
        return Ok(Vec::new());
    };

    if let Some(requested) = explicit_asset_ids {
        for asset_id in requested {
            let valid: bool = conn.query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM project_assets pa
                    JOIN assets a ON a.id = pa.asset_id
                    WHERE pa.project_id = ?1 AND pa.asset_id = ?2
                      AND pa.selected_for_context = 1 AND a.confirmed = 1
                )",
                params![project_id, asset_id],
                |row| row.get(0),
            )?;
            if !valid {
                return Err(AppError::invalid(
                    "requested project asset is not confirmed, not selected for context, or belongs to another project",
                ));
            }
        }
    }

    let mut stmt = conn.prepare(
        "SELECT pa.project_id, pa.asset_id, a.sha256,
                COALESCE(NULLIF(trim(pa.display_name), ''), a.original_name),
                pa.selected_slice_json
         FROM project_assets pa
         JOIN assets a ON a.id = pa.asset_id
         WHERE pa.project_id = ?1
           AND pa.selected_for_context = 1
           AND a.confirmed = 1
         ORDER BY pa.added_at ASC, pa.asset_id ASC",
    )?;
    let rows = stmt.query_map([&project_id], |row| {
        let slice_json: Option<String> = row.get(4)?;
        let selected_slice = slice_json
            .as_deref()
            .map(serde_json::from_str::<AssetSliceSelector>)
            .transpose()
            .map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    4,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?;
        Ok(SelectedProjectAssetContext {
            project_id: row.get(0)?,
            asset_id: row.get(1)?,
            sha256: row.get(2)?,
            display_name: row.get(3)?,
            selected_slice,
        })
    })?;

    let mut out = Vec::new();
    for item in rows {
        let item = item?;
        if let Some(requested) = explicit_asset_ids {
            if !requested.iter().any(|id| id == &item.asset_id) {
                continue;
            }
        }
        out.push(item);
    }
    Ok(out)
}
