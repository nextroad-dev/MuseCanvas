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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projects;
    use crate::repo::{conversation, message, new_id, now_ms, test_conn};
    use crate::contract::{ErrorKind, MessageRole, MessageStatus};
    use rusqlite::params;

    fn insert_asset(conn: &Connection, sha: &str, name: &str, confirmed: bool) -> String {
        let id = new_id();
        let now = now_ms();
        conn.execute(
            "INSERT INTO assets (id, sha256, original_name, kind, mime, size_bytes, relative_path, parse_status, ref_count, confirmed, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'csv', 'text/csv', 128, ?4, 'parsed', 0, ?5, ?6, ?6)",
            params![
                id,
                sha,
                name,
                format!("assets/{sha}.csv"),
                if confirmed { 1 } else { 0 },
                now
            ],
        )
        .unwrap();
        id
    }

    fn attach(conn: &Connection, project_id: &str, asset_id: &str, selected: bool, slice_json: Option<&str>) {
        conn.execute(
            "INSERT INTO project_assets (project_id, asset_id, display_name, selected_slice_json, selected_for_context, added_at)
             VALUES (?1, ?2, NULL, ?3, ?4, ?5)",
            params![project_id, asset_id, slice_json, if selected { 1 } else { 0 }, now_ms()],
        )
        .unwrap();
    }

    #[test]
    fn conversation_project_validation_covers_missing_success_and_mismatch() {
        let conn = test_conn();
        let p1 = projects::repo::create(&conn, "项目一", None, None).unwrap();
        let p2 = projects::repo::create(&conn, "项目二", None, None).unwrap();
        let conv = conversation::create(&conn, "会话").unwrap();

        let missing = validate_conversation_in_project(&conn, "missing-conv", &p1.id).unwrap_err();
        assert_eq!(missing.kind, ErrorKind::NotFound);

        // Conversation exists but currently independent -> mismatch.
        let mismatch = validate_conversation_in_project(&conn, &conv.id, &p1.id).unwrap_err();
        assert_eq!(mismatch.kind, ErrorKind::Invalid);

        projects::repo::move_conversation(&conn, &conv.id, Some(&p1.id)).unwrap();
        validate_conversation_in_project(&conn, &conv.id, &p1.id).unwrap();
        let wrong = validate_conversation_in_project(&conn, &conv.id, &p2.id).unwrap_err();
        assert_eq!(wrong.kind, ErrorKind::Invalid);
    }

    #[test]
    fn asset_access_validation_checks_missing_wrong_scope_and_both_access_paths() {
        let conn = test_conn();
        let p1 = projects::repo::create(&conn, "甲", None, None).unwrap();
        let p2 = projects::repo::create(&conn, "乙", None, None).unwrap();
        let conv = conversation::create(&conn, "会话").unwrap();
        let ind = conversation::create(&conn, "独立").unwrap();
        projects::repo::move_conversation(&conn, &conv.id, Some(&p1.id)).unwrap();

        let missing_conv = validate_asset_access(&conn, "missing-conv", None, "anything").unwrap_err();
        assert_eq!(missing_conv.kind, ErrorKind::NotFound);

        let asset_attached = insert_asset(&conn, "sha-a", "a.csv", true);
        let asset_project = insert_asset(&conn, "sha-p", "p.csv", true);
        let asset_unbound = insert_asset(&conn, "sha-u", "u.csv", true);

        let wrong_project =
            validate_asset_access(&conn, &conv.id, Some(&p2.id), &asset_attached).unwrap_err();
        assert_eq!(wrong_project.kind, ErrorKind::Invalid);

        let missing_asset = validate_asset_access(&conn, &conv.id, None, "asset-missing").unwrap_err();
        assert_eq!(missing_asset.kind, ErrorKind::NotFound);

        let unbound = validate_asset_access(&conn, &conv.id, Some(&p1.id), &asset_unbound).unwrap_err();
        assert_eq!(unbound.kind, ErrorKind::Invalid);

        let msg = message::insert(
            &conn,
            &conv.id,
            MessageRole::User,
            "hello",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message_assets (id, message_id, asset_id, selected_for_send, created_at)
             VALUES (?1, ?2, ?3, 1, ?4)",
            params![new_id(), msg.id, asset_attached, now_ms()],
        )
        .unwrap();
        validate_asset_access(&conn, &conv.id, Some(&p1.id), &asset_attached).unwrap();
        validate_asset_access(&conn, &conv.id, None, &asset_attached).unwrap();

        attach(&conn, &p1.id, &asset_project, false, None);
        validate_asset_access(&conn, &conv.id, Some(&p1.id), &asset_project).unwrap();
        validate_asset_access(&conn, &conv.id, None, &asset_project).unwrap();

        // Message attachment in another conversation does not grant access here.
        let msg2 = message::insert(
            &conn,
            &ind.id,
            MessageRole::User,
            "hi",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message_assets (id, message_id, asset_id, selected_for_send, created_at)
             VALUES (?1, ?2, ?3, 1, ?4)",
            params![new_id(), msg2.id, asset_unbound, now_ms()],
        )
        .unwrap();
        let other_conv = validate_asset_access(&conn, &conv.id, Some(&p1.id), &asset_unbound).unwrap_err();
        assert_eq!(other_conv.kind, ErrorKind::Invalid);
        validate_asset_access(&conn, &ind.id, None, &asset_unbound).unwrap();
    }

    #[test]
    fn active_instruction_lookup_handles_missing_instruction_and_clamped_revision() {
        let conn = test_conn();
        let p = projects::repo::create(&conn, "无指令项目", None, None).unwrap();
        let conv = conversation::create(&conn, "会话").unwrap();
        projects::repo::move_conversation(&conn, &conv.id, Some(&p.id)).unwrap();
        assert!(resolve_active_project_instruction(&conn, &conv.id)
            .unwrap()
            .is_none());

        let p2 = projects::repo::create(&conn, "有指令", None, Some("初始规则")).unwrap();
        projects::repo::move_conversation(&conn, &conv.id, Some(&p2.id)).unwrap();
        let rev = resolve_active_project_instruction(&conn, &conv.id)
            .unwrap()
            .unwrap();
        assert_eq!(rev.revision, 1);
        assert_eq!(rev.content, "初始规则");

        conn.execute_batch("PRAGMA ignore_check_constraints = ON;").unwrap();
        conn.execute(
            "UPDATE project_instruction_revisions SET revision = 0 WHERE project_id = ?1",
            [&p2.id],
        )
        .unwrap();
        let clamped = resolve_active_project_instruction(&conn, &conv.id)
            .unwrap()
            .unwrap();
        assert_eq!(clamped.revision, 1);

        conn.execute(
            "UPDATE project_instruction_revisions SET revision = -5 WHERE project_id = ?1",
            [&p2.id],
        )
        .unwrap();
        let clamped_neg = resolve_active_project_instruction(&conn, &conv.id)
            .unwrap()
            .unwrap();
        assert_eq!(clamped_neg.revision, 1);
        conn.execute_batch("PRAGMA ignore_check_constraints = OFF;").unwrap();
    }

    #[test]
    fn filter_context_assets_validates_membership_subset_and_slice_json() {
        let conn = test_conn();
        let p1 = projects::repo::create(&conn, "甲", None, None).unwrap();
        let p2 = projects::repo::create(&conn, "乙", None, None).unwrap();
        let conv = conversation::create(&conn, "会话").unwrap();
        let ind = conversation::create(&conn, "独立").unwrap();
        projects::repo::move_conversation(&conn, &conv.id, Some(&p1.id)).unwrap();

        let missing = filter_context_project_assets(&conn, "missing-conv", None).unwrap_err();
        assert_eq!(missing.kind, ErrorKind::NotFound);

        // Independent conversation with an empty explicit slice behaves like None.
        assert!(filter_context_project_assets(&conn, &ind.id, Some(&[]))
            .unwrap()
            .is_empty());
        let ind_err = filter_context_project_assets(&conn, &ind.id, Some(&["a".to_owned()]))
            .unwrap_err();
        assert_eq!(ind_err.kind, ErrorKind::Invalid);

        let a = insert_asset(&conn, "sha-1", "one.csv", true);
        let b = insert_asset(&conn, "sha-2", "two.csv", true);
        let c = insert_asset(&conn, "sha-3", "three.csv", true);
        let unconfirmed = insert_asset(&conn, "sha-4", "draft.csv", false);
        attach(&conn, &p1.id, &a, true, Some("{\"lineStart\":1,\"lineEnd\":2}"));
        attach(&conn, &p1.id, &b, true, None);
        attach(&conn, &p1.id, &c, false, None);
        attach(&conn, &p1.id, &unconfirmed, false, None);

        let all = filter_context_project_assets(&conn, &conv.id, None).unwrap();
        assert_eq!(all.len(), 2);
        let a_ctx = all.iter().find(|x| x.asset_id == a).unwrap();
        assert_eq!(a_ctx.selected_slice.as_ref().unwrap().line_start, Some(1));
        assert_eq!(a_ctx.selected_slice.as_ref().unwrap().line_end, Some(2));
        let b_ctx = all.iter().find(|x| x.asset_id == b).unwrap();
        assert!(b_ctx.selected_slice.is_none());

        // Explicit subset filtering keeps only requested assets.
        let subset =
            filter_context_project_assets(&conn, &conv.id, Some(&[b.clone()])).unwrap();
        assert_eq!(subset.len(), 1);
        assert_eq!(subset[0].asset_id, b);

        // Requesting a non-selected or unconfirmed asset fails loudly.
        let err = filter_context_project_assets(&conn, &conv.id, Some(&[c.clone()]))
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        let err = filter_context_project_assets(&conn, &conv.id, Some(&[unconfirmed.clone()]))
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);

        // Asset bound to another project is rejected.
        let foreign = insert_asset(&conn, "sha-5", "foreign.csv", true);
        attach(&conn, &p2.id, &foreign, true, None);
        let err = filter_context_project_assets(&conn, &conv.id, Some(&[foreign.clone()]))
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);

        // Corrupt slice JSON surfaces a conversion error.
        conn.execute(
            "UPDATE project_assets SET selected_slice_json = '{bad' WHERE project_id = ?1 AND asset_id = ?2",
            params![p1.id, a],
        )
        .unwrap();
        let bad_slice = filter_context_project_assets(&conn, &conv.id, None).unwrap_err();
        assert_eq!(bad_slice.kind, ErrorKind::Internal);
    }
}
