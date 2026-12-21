//! SQLite repository for project spaces, versioned instructions, conversation membership,
//! and project asset bindings.
//!
//! Safety guarantees:
//! - Duplicate project names are allowed (differentiated strictly by UUID v7 `id`).
//! - Removing a project defaults to unassigning conversations (`project_id = NULL`),
//!   detaches `project_assets` links, updates `assets.ref_count`, and NEVER deletes
//!   conversations, artifacts, asset rows, or source files on disk.
//! - Editing project instructions creates a new immutable revision row in
//!   `project_instruction_revisions`, leaving historical revision references intact.

use crate::contract::{
    AppError, AppResult, AssetKind, AssetParseStatus, AssetRecord, AssetSliceSelector,
    ArtifactType, Conversation, LibraryArtifactItem, Project, ProjectAssetBinding,
    ProjectDeleteImpact, ProjectDeleteResult, ProjectDetail, ProjectInstructionRevision,
    ProjectStyleOverride, ProjectSummary, SystemPromptMode, ToolApprovalPolicy,
};
use crate::repo::{new_id, now_ms};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::str::FromStr;

pub const MAX_PROJECT_NAME_CHARS: usize = 120;
pub const MAX_PROJECT_DESCRIPTION_CHARS: usize = 2_000;
pub const MAX_PROJECT_INSTRUCTIONS_CHARS: usize = 64_000;
pub const DEFAULT_PROJECT_ICON: &str = "folder";

fn validate_icon(icon: Option<&str>) -> AppResult<String> {
    let trimmed = icon.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        return Ok(DEFAULT_PROJECT_ICON.to_owned());
    }
    if trimmed.len() > 32
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(AppError::invalid("invalid project icon identifier"));
    }
    Ok(trimmed.to_owned())
}

fn validate_project_name(name: &str) -> AppResult<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid("project name must not be empty"));
    }
    if trimmed.chars().count() > MAX_PROJECT_NAME_CHARS {
        return Err(AppError::invalid("project name exceeds 120 characters"));
    }
    Ok(trimmed.to_owned())
}

fn validate_description(description: &str) -> AppResult<String> {
    if description.chars().count() > MAX_PROJECT_DESCRIPTION_CHARS {
        return Err(AppError::invalid(
            "project description exceeds 2,000 characters",
        ));
    }
    Ok(description.to_owned())
}

fn validate_instructions(content: &str) -> AppResult<()> {
    if content.chars().count() > MAX_PROJECT_INSTRUCTIONS_CHARS {
        return Err(AppError::invalid(
            "project instructions exceed the 64,000 character limit",
        ));
    }
    Ok(())
}

fn project_from_row(row: &Row<'_>) -> rusqlite::Result<Project> {
    let archived_int: i64 = row.get(4)?;
    let rev_num: Option<i64> = row.get(6)?;
    let raw_style_override: Option<String> = row.get(7)?;
    let style_override = raw_style_override
        .as_deref()
        .and_then(|raw| serde_json::from_str::<ProjectStyleOverride>(raw).ok());
    Ok(Project {
        id: row.get(0)?,
        name: row.get(1)?,
        description: row.get(2)?,
        icon: row.get(3)?,
        archived: archived_int != 0,
        current_instruction_revision_id: row.get(5)?,
        current_instruction_revision: rev_num.and_then(|v| u32::try_from(v).ok()),
        style_override,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

fn revision_from_row(row: &Row<'_>) -> rusqlite::Result<ProjectInstructionRevision> {
    let rev: i64 = row.get(2)?;
    Ok(ProjectInstructionRevision {
        id: row.get(0)?,
        project_id: row.get(1)?,
        revision: u32::try_from(rev.max(1)).unwrap_or(u32::MAX),
        content: row.get(3)?,
        created_at: row.get(4)?,
    })
}

fn conversation_from_row(row: &Row<'_>) -> rusqlite::Result<Conversation> {
    let mode_str: String = row.get(3)?;
    let mode = SystemPromptMode::from_str(&mode_str).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let budget: Option<i64> = row.get(5)?;
    let policy_str: String = row.get(7)?;
    let policy = ToolApprovalPolicy::from_str(&policy_str).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(7, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let web_search_raw: i64 = row.get(8)?;
    let archived_raw: i64 = row.get(9)?;
    Ok(Conversation {
        id: row.get(0)?,
        title: row.get(1)?,
        project_id: row.get(2)?,
        system_prompt_mode: mode,
        system_prompt_override: row.get(4)?,
        context_budget_tokens: budget.and_then(|v| u32::try_from(v).ok()),
        preferred_model_id: row.get(6)?,
        tool_approval_policy: policy,
        web_search_enabled: web_search_raw != 0,
        archived: archived_raw != 0,
        archived_at: row.get(10)?,
        tags: Vec::new(),
        deleted_at: None,
        original_project_id: None,
        ephemeral: false,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

/// Lists all projects with aggregated counts (duplicate names preserved as distinct rows).
pub fn list(conn: &Connection, include_archived: bool) -> AppResult<Vec<ProjectSummary>> {
    let sql = if include_archived {
        "SELECT p.id, p.name, p.description, p.icon, p.archived, p.current_instruction_revision_id,
                r.revision, p.style_override_json, p.created_at, p.updated_at,
                (SELECT COUNT(*) FROM conversations c WHERE c.project_id = p.id),
                (SELECT COUNT(*) FROM artifacts a JOIN conversations c ON c.id = a.conversation_id WHERE c.project_id = p.id),
                (SELECT COUNT(*) FROM project_assets pa WHERE pa.project_id = p.id)
         FROM projects p
         LEFT JOIN project_instruction_revisions r ON r.id = p.current_instruction_revision_id
         ORDER BY p.archived ASC, p.updated_at DESC, p.id DESC"
    } else {
        "SELECT p.id, p.name, p.description, p.icon, p.archived, p.current_instruction_revision_id,
                r.revision, p.style_override_json, p.created_at, p.updated_at,
                (SELECT COUNT(*) FROM conversations c WHERE c.project_id = p.id),
                (SELECT COUNT(*) FROM artifacts a JOIN conversations c ON c.id = a.conversation_id WHERE c.project_id = p.id),
                (SELECT COUNT(*) FROM project_assets pa WHERE pa.project_id = p.id)
         FROM projects p
         LEFT JOIN project_instruction_revisions r ON r.id = p.current_instruction_revision_id
         WHERE p.archived = 0
         ORDER BY p.updated_at DESC, p.id DESC"
    };
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |row| {
        let project = project_from_row(row)?;
        let convs: i64 = row.get(10)?;
        let arts: i64 = row.get(11)?;
        let assets: i64 = row.get(12)?;
        Ok(ProjectSummary {
            project,
            conversation_count: u32::try_from(convs.max(0)).unwrap_or(u32::MAX),
            artifact_count: u32::try_from(arts.max(0)).unwrap_or(u32::MAX),
            asset_count: u32::try_from(assets.max(0)).unwrap_or(u32::MAX),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get_project(conn: &Connection, project_id: &str) -> AppResult<Project> {
    conn.query_row(
        "SELECT p.id, p.name, p.description, p.icon, p.archived, p.current_instruction_revision_id,
                r.revision, p.style_override_json, p.created_at, p.updated_at
         FROM projects p
         LEFT JOIN project_instruction_revisions r ON r.id = p.current_instruction_revision_id
         WHERE p.id = ?1",
        [project_id],
        project_from_row,
    )
    .optional()?
    .ok_or_else(|| AppError::not_found(format!("project {project_id} not found")))
}

/// Returns full project workspace detail (instructions history, chats, artifacts, assets).
pub fn get_detail(conn: &Connection, project_id: &str) -> AppResult<ProjectDetail> {
    let project = get_project(conn, project_id)?;
    let instruction_history = list_instruction_revisions(conn, project_id)?;
    let current_instructions = project
        .current_instruction_revision_id
        .as_deref()
        .and_then(|cur_id| instruction_history.iter().find(|r| r.id == cur_id).cloned());
    let conversations = list_conversations(conn, project_id)?;
    let artifacts = list_artifacts_in_project(conn, project_id)?;
    let assets = list_assets(conn, project_id)?;
    Ok(ProjectDetail {
        project,
        current_instructions,
        instruction_history,
        conversations,
        artifacts,
        assets,
    })
}

/// Creates a new project with default icon.
pub fn create(
    conn: &Connection,
    name: &str,
    description: Option<&str>,
    initial_instructions: Option<&str>,
) -> AppResult<Project> {
    create_with_icon(conn, name, description, initial_instructions, None)
}

/// Creates a new project with an explicit icon identifier.
pub fn create_with_icon(
    conn: &Connection,
    name: &str,
    description: Option<&str>,
    initial_instructions: Option<&str>,
    icon: Option<&str>,
) -> AppResult<Project> {
    let name = validate_project_name(name)?;
    let description = validate_description(description.unwrap_or(""))?;
    let icon = validate_icon(icon)?;
    let now = now_ms();
    let project_id = new_id();

    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO projects (id, name, description, icon, archived, current_instruction_revision_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 0, NULL, ?5, ?5)",
        params![project_id, name, description, icon, now],
    )?;

    if let Some(content) = initial_instructions {
        if !content.trim().is_empty() {
            validate_instructions(content)?;
            let rev_id = new_id();
            tx.execute(
                "INSERT INTO project_instruction_revisions (id, project_id, revision, content, created_at)
                 VALUES (?1, ?2, 1, ?3, ?4)",
                params![rev_id, project_id, content, now],
            )?;
            tx.execute(
                "UPDATE projects SET current_instruction_revision_id = ?1 WHERE id = ?2",
                params![rev_id, project_id],
            )?;
        }
    }

    tx.commit()?;
    get_project(conn, &project_id)
}

pub fn update_icon(conn: &Connection, project_id: &str, icon: &str) -> AppResult<Project> {
    let icon = validate_icon(Some(icon))?;
    let now = now_ms();
    let affected = conn.execute(
        "UPDATE projects SET icon = ?1, updated_at = ?2 WHERE id = ?3",
        params![icon, now, project_id],
    )?;
    if affected == 0 {
        return Err(AppError::not_found(format!("project {project_id} not found")));
    }
    get_project(conn, project_id)
}

pub fn rename(conn: &Connection, project_id: &str, name: &str) -> AppResult<Project> {
    let name = validate_project_name(name)?;
    let now = now_ms();
    let affected = conn.execute(
        "UPDATE projects SET name = ?1, updated_at = ?2 WHERE id = ?3",
        params![name, now, project_id],
    )?;
    if affected == 0 {
        return Err(AppError::not_found(format!("project {project_id} not found")));
    }
    get_project(conn, project_id)
}

pub fn update_description(
    conn: &Connection,
    project_id: &str,
    description: &str,
) -> AppResult<Project> {
    let description = validate_description(description)?;
    let now = now_ms();
    let affected = conn.execute(
        "UPDATE projects SET description = ?1, updated_at = ?2 WHERE id = ?3",
        params![description, now, project_id],
    )?;
    if affected == 0 {
        return Err(AppError::not_found(format!("project {project_id} not found")));
    }
    get_project(conn, project_id)
}

pub fn set_archived(conn: &Connection, project_id: &str, archived: bool) -> AppResult<Project> {
    let now = now_ms();
    let affected = conn.execute(
        "UPDATE projects SET archived = ?1, updated_at = ?2 WHERE id = ?3",
        params![if archived { 1 } else { 0 }, now, project_id],
    )?;
    if affected == 0 {
        return Err(AppError::not_found(format!("project {project_id} not found")));
    }
    get_project(conn, project_id)
}

/// Sets or clears (`None` = inherit global) the project-level style override.
pub fn update_style_override(
    conn: &Connection,
    project_id: &str,
    style_override: Option<&ProjectStyleOverride>,
) -> AppResult<Project> {
    let serialized = match style_override {
        Some(ov) => {
            let validated = crate::style::validate_project_override(conn, ov)?;
            Some(serde_json::to_string(&validated)?)
        }
        None => None,
    };
    let now = now_ms();
    let affected = conn.execute(
        "UPDATE projects SET style_override_json = ?1, updated_at = ?2 WHERE id = ?3",
        params![serialized, now, project_id],
    )?;
    if affected == 0 {
        return Err(AppError::not_found(format!("project {project_id} not found")));
    }
    get_project(conn, project_id)
}

/// Appends a new immutable instruction revision for `project_id`.
/// Existing messages retain their historical `project_instruction_revision_id` / `revision` reference.
pub fn update_instructions(
    conn: &Connection,
    project_id: &str,
    content: &str,
) -> AppResult<ProjectInstructionRevision> {
    validate_instructions(content)?;
    let now = now_ms();
    let tx = conn.unchecked_transaction()?;

    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
        [project_id],
        |r| r.get(0),
    )?;
    if !exists {
        return Err(AppError::not_found(format!("project {project_id} not found")));
    }

    let next_rev: i64 = tx.query_row(
        "SELECT COALESCE(MAX(revision), 0) + 1 FROM project_instruction_revisions WHERE project_id = ?1",
        [project_id],
        |r| r.get(0),
    )?;
    let rev_id = new_id();
    tx.execute(
        "INSERT INTO project_instruction_revisions (id, project_id, revision, content, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![rev_id, project_id, next_rev, content, now],
    )?;
    tx.execute(
        "UPDATE projects SET current_instruction_revision_id = ?1, updated_at = ?2 WHERE id = ?3",
        params![rev_id, now, project_id],
    )?;
    tx.commit()?;

    Ok(ProjectInstructionRevision {
        id: rev_id,
        project_id: project_id.to_owned(),
        revision: u32::try_from(next_rev.max(1)).unwrap_or(u32::MAX),
        content: content.to_owned(),
        created_at: now,
    })
}

pub fn list_instruction_revisions(
    conn: &Connection,
    project_id: &str,
) -> AppResult<Vec<ProjectInstructionRevision>> {
    let mut stmt = conn.prepare(
        "SELECT id, project_id, revision, content, created_at
         FROM project_instruction_revisions
         WHERE project_id = ?1
         ORDER BY revision DESC",
    )?;
    let rows = stmt.query_map([project_id], revision_from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Computes non-destructive reference impact before removing a project.
pub fn delete_impact(conn: &Connection, project_id: &str) -> AppResult<ProjectDeleteImpact> {
    let project = get_project(conn, project_id)?;
    let conversation_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM conversations WHERE project_id = ?1",
        [project_id],
        |r| r.get(0),
    )?;
    let artifact_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM artifacts a
         JOIN conversations c ON c.id = a.conversation_id
         WHERE c.project_id = ?1",
        [project_id],
        |r| r.get(0),
    )?;
    let asset_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM project_assets WHERE project_id = ?1",
        [project_id],
        |r| r.get(0),
    )?;
    Ok(ProjectDeleteImpact {
        project_id: project.id,
        name: project.name,
        conversation_count: u32::try_from(conversation_count.max(0)).unwrap_or(u32::MAX),
        artifact_count: u32::try_from(artifact_count.max(0)).unwrap_or(u32::MAX),
        asset_count: u32::try_from(asset_count.max(0)).unwrap_or(u32::MAX),
    })
}

/// Removes a project WITHOUT cascade-deleting conversations, artifacts, assets, or source files.
/// Conversations are unassigned to independent (`project_id = NULL`), project asset links are
/// detached with `assets.ref_count` recomputed, and search index entries are updated.
pub fn delete(conn: &Connection, project_id: &str) -> AppResult<ProjectDeleteResult> {
    let tx = conn.unchecked_transaction()?;
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
        [project_id],
        |r| r.get(0),
    )?;
    if !exists {
        return Err(AppError::not_found(format!("project {project_id} not found")));
    }

    // Collect affected asset IDs so ref_count stays accurate without deleting any asset row/file.
    let asset_ids: Vec<String> = {
        let mut stmt = tx.prepare("SELECT asset_id FROM project_assets WHERE project_id = ?1")?;
        let rows = stmt.query_map([project_id], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };

    let unassigned = tx.execute(
        "UPDATE conversations SET project_id = NULL WHERE project_id = ?1",
        [project_id],
    )?;

    tx.execute(
        "DELETE FROM project_assets WHERE project_id = ?1",
        [project_id],
    )?;
    for asset_id in &asset_ids {
        recompute_asset_ref_count(&tx, asset_id)?;
    }

    tx.execute(
        "DELETE FROM project_instruction_revisions WHERE project_id = ?1",
        [project_id],
    )?;
    tx.execute("DELETE FROM projects WHERE id = ?1", [project_id])?;

    // Sync local search metadata so removed project no longer matches project-scoped queries.
    crate::local_search::index::sync_project_removed(&tx, project_id)?;

    tx.commit()?;
    Ok(ProjectDeleteResult {
        deleted_project_id: project_id.to_owned(),
        unassigned_conversations: u32::try_from(unassigned).unwrap_or(u32::MAX),
    })
}

/// Moves a conversation into `target_project_id` (`Some`) or out to independent (`None`).
/// Syncs the search index's denormalized `project_id`.
pub fn move_conversation(
    conn: &Connection,
    conversation_id: &str,
    target_project_id: Option<&str>,
) -> AppResult<Conversation> {
    let tx = conn.unchecked_transaction()?;
    if let Some(pid) = target_project_id {
        let project_exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
            [pid],
            |r| r.get(0),
        )?;
        if !project_exists {
            return Err(AppError::not_found(format!("project {pid} not found")));
        }
    }
    let affected = tx.execute(
        "UPDATE conversations SET project_id = ?1 WHERE id = ?2",
        params![target_project_id, conversation_id],
    )?;
    if affected == 0 {
        return Err(AppError::not_found(format!(
            "conversation {conversation_id} not found"
        )));
    }
    crate::local_search::index::sync_conversation_project(&tx, conversation_id, target_project_id)?;
    let updated = tx.query_row(
        "SELECT id, title, project_id, system_prompt_mode, system_prompt_override,
                context_budget_tokens, preferred_model_id, tool_approval_policy, web_search_enabled, archived, archived_at, created_at, updated_at
         FROM conversations WHERE id = ?1",
        [conversation_id],
        conversation_from_row,
    )?;
    tx.commit()?;
    Ok(updated)
}

pub fn list_conversations(conn: &Connection, project_id: &str) -> AppResult<Vec<Conversation>> {
    let mut stmt = conn.prepare(
        "SELECT id, title, project_id, system_prompt_mode, system_prompt_override,
                context_budget_tokens, preferred_model_id, tool_approval_policy, web_search_enabled, archived, archived_at, created_at, updated_at
         FROM conversations
         WHERE project_id = ?1
         ORDER BY updated_at DESC, id DESC",
    )?;
    let rows = stmt.query_map([project_id], conversation_from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn list_artifacts_in_project(
    conn: &Connection,
    project_id: &str,
) -> AppResult<Vec<LibraryArtifactItem>> {
    let mut stmt = conn.prepare(
        "SELECT a.id, a.conversation_id, c.title, c.project_id, p.name, a.type, a.title,
                a.current_version_id,
                (SELECT COUNT(*) FROM artifact_versions v WHERE v.artifact_id = a.id),
                a.updated_at,
                cv.copied_from_artifact_id,
                cv.copied_from_version_id
         FROM artifacts a
         JOIN conversations c ON c.id = a.conversation_id
         LEFT JOIN projects p ON p.id = c.project_id
         LEFT JOIN artifact_versions cv ON cv.id = a.current_version_id
         WHERE c.project_id = ?1
         ORDER BY a.updated_at DESC, a.id ASC",
    )?;
    let rows = stmt.query_map([project_id], |row| {
        let art_type_str: String = row.get(5)?;
        let art_type = ArtifactType::from_str(&art_type_str).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, Box::new(e))
        })?;
        let ver_count: i64 = row.get(8)?;
        Ok(LibraryArtifactItem {
            artifact_id: row.get(0)?,
            conversation_id: row.get(1)?,
            conversation_title: row.get(2)?,
            project_id: row.get(3)?,
            project_name: row.get(4)?,
            r#type: art_type,
            title: row.get(6)?,
            current_version_id: row.get(7)?,
            version_count: u32::try_from(ver_count.max(1)).unwrap_or(u32::MAX),
            updated_at: row.get(9)?,
            copied_from_artifact_id: row.get(10)?,
            copied_from_version_id: row.get(11)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn asset_binding_from_row(row: &Row<'_>) -> rusqlite::Result<ProjectAssetBinding> {
    let kind_str: String = row.get(4)?;
    let kind = AssetKind::from_str(&kind_str).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let parse_status_str: String = row.get(7)?;
    let parse_status = AssetParseStatus::from_str(&parse_status_str).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(7, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let size_bytes: i64 = row.get(6)?;
    let meta_json: Option<String> = row.get(9)?;
    let meta = meta_json
        .as_deref()
        .map(serde_json::from_str::<serde_json::Value>)
        .transpose()
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(9, rusqlite::types::Type::Text, Box::new(e))
        })?;
    let ref_count: i64 = row.get(10)?;
    let confirmed: i64 = row.get(11)?;
    let slice_json: Option<String> = row.get(15)?;
    let selected_slice = slice_json
        .as_deref()
        .map(serde_json::from_str::<AssetSliceSelector>)
        .transpose()
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(15, rusqlite::types::Type::Text, Box::new(e))
        })?;
    let selected_for_context: i64 = row.get(16)?;
    let original_name: String = row.get(3)?;
    let display_name: Option<String> = row.get(14)?;

    Ok(ProjectAssetBinding {
        project_id: row.get(0)?,
        asset: AssetRecord {
            id: row.get(1)?,
            sha256: row.get(2)?,
            original_name: original_name.clone(),
            kind,
            mime: row.get(5)?,
            size_bytes: u64::try_from(size_bytes.max(0)).unwrap_or(0),
            parse_status,
            parse_error: row.get(8)?,
            meta,
            ref_count: u32::try_from(ref_count.max(0)).unwrap_or(u32::MAX),
            confirmed: confirmed != 0,
            created_at: row.get(12)?,
            updated_at: row.get(13)?,
        },
        display_name: display_name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(original_name),
        selected_slice,
        selected_for_context: selected_for_context != 0,
        added_at: row.get(17)?,
    })
}

pub fn list_assets(conn: &Connection, project_id: &str) -> AppResult<Vec<ProjectAssetBinding>> {
    let mut stmt = conn.prepare(
        "SELECT pa.project_id, a.id, a.sha256, a.original_name, a.kind, a.mime, a.size_bytes,
                a.parse_status, a.parse_error, a.meta_json, a.ref_count, a.confirmed,
                a.created_at, a.updated_at, pa.display_name, pa.selected_slice_json,
                pa.selected_for_context, pa.added_at
         FROM project_assets pa
         JOIN assets a ON a.id = pa.asset_id
         WHERE pa.project_id = ?1
         ORDER BY pa.added_at DESC, pa.asset_id ASC",
    )?;
    let rows = stmt.query_map([project_id], asset_binding_from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn attach_asset(
    conn: &Connection,
    project_id: &str,
    asset_id: &str,
    display_name: Option<&str>,
    selected_slice: Option<&AssetSliceSelector>,
    selected_for_context: bool,
) -> AppResult<ProjectAssetBinding> {
    let tx = conn.unchecked_transaction()?;
    let project_exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
        [project_id],
        |r| r.get(0),
    )?;
    if !project_exists {
        return Err(AppError::not_found(format!("project {project_id} not found")));
    }
    let confirmed: Option<i64> = tx
        .query_row(
            "SELECT confirmed FROM assets WHERE id = ?1",
            [asset_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(confirmed) = confirmed else {
        return Err(AppError::not_found(format!("asset {asset_id} not found")));
    };
    if selected_for_context && confirmed == 0 {
        return Err(AppError::invalid(
            "unconfirmed asset cannot be selected for model context",
        ));
    }

    let slice_json = selected_slice
        .map(serde_json::to_string)
        .transpose()?;
    let cleaned_name = display_name.map(str::trim).filter(|s| !s.is_empty());
    let now = now_ms();
    tx.execute(
        "INSERT INTO project_assets (project_id, asset_id, display_name, selected_slice_json, selected_for_context, added_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(project_id, asset_id) DO UPDATE SET
           display_name = COALESCE(excluded.display_name, project_assets.display_name),
           selected_slice_json = COALESCE(excluded.selected_slice_json, project_assets.selected_slice_json),
           selected_for_context = excluded.selected_for_context",
        params![
            project_id,
            asset_id,
            cleaned_name,
            slice_json,
            if selected_for_context { 1 } else { 0 },
            now,
        ],
    )?;
    recompute_asset_ref_count(&tx, asset_id)?;
    let binding = tx.query_row(
        "SELECT pa.project_id, a.id, a.sha256, a.original_name, a.kind, a.mime, a.size_bytes,
                a.parse_status, a.parse_error, a.meta_json, a.ref_count, a.confirmed,
                a.created_at, a.updated_at, pa.display_name, pa.selected_slice_json,
                pa.selected_for_context, pa.added_at
         FROM project_assets pa
         JOIN assets a ON a.id = pa.asset_id
         WHERE pa.project_id = ?1 AND pa.asset_id = ?2",
        params![project_id, asset_id],
        asset_binding_from_row,
    )?;
    tx.commit()?;
    Ok(binding)
}

/// Detaches an asset from `project_id` WITHOUT deleting the `assets` row or file on disk.
/// Returns the updated reference count across messages, projects, and source snapshots.
pub fn detach_asset(conn: &Connection, project_id: &str, asset_id: &str) -> AppResult<u32> {
    let tx = conn.unchecked_transaction()?;
    let affected = tx.execute(
        "DELETE FROM project_assets WHERE project_id = ?1 AND asset_id = ?2",
        params![project_id, asset_id],
    )?;
    if affected == 0 {
        return Err(AppError::not_found(format!(
            "asset {asset_id} is not attached to project {project_id}"
        )));
    }
    let remaining = recompute_asset_ref_count(&tx, asset_id)?;
    tx.commit()?;
    Ok(remaining)
}

/// Explicitly toggles whether a project asset (and optional slice) is selected for model context.
pub fn set_asset_selected(
    conn: &Connection,
    project_id: &str,
    asset_id: &str,
    selected_for_context: bool,
    selected_slice: Option<&AssetSliceSelector>,
) -> AppResult<ProjectAssetBinding> {
    let tx = conn.unchecked_transaction()?;
    let confirmed: Option<i64> = tx
        .query_row(
            "SELECT a.confirmed FROM project_assets pa
             JOIN assets a ON a.id = pa.asset_id
             WHERE pa.project_id = ?1 AND pa.asset_id = ?2",
            params![project_id, asset_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(confirmed) = confirmed else {
        return Err(AppError::not_found(format!(
            "asset {asset_id} is not attached to project {project_id}"
        )));
    };
    if selected_for_context && confirmed == 0 {
        return Err(AppError::invalid(
            "unconfirmed asset cannot be selected for model context",
        ));
    }
    let slice_json = selected_slice
        .map(serde_json::to_string)
        .transpose()?;
    if selected_slice.is_some() {
        tx.execute(
            "UPDATE project_assets
             SET selected_for_context = ?1, selected_slice_json = ?2
             WHERE project_id = ?3 AND asset_id = ?4",
            params![
                if selected_for_context { 1 } else { 0 },
                slice_json,
                project_id,
                asset_id
            ],
        )?;
    } else {
        tx.execute(
            "UPDATE project_assets
             SET selected_for_context = ?1
             WHERE project_id = ?2 AND asset_id = ?3",
            params![if selected_for_context { 1 } else { 0 }, project_id, asset_id],
        )?;
    }
    let binding = tx.query_row(
        "SELECT pa.project_id, a.id, a.sha256, a.original_name, a.kind, a.mime, a.size_bytes,
                a.parse_status, a.parse_error, a.meta_json, a.ref_count, a.confirmed,
                a.created_at, a.updated_at, pa.display_name, pa.selected_slice_json,
                pa.selected_for_context, pa.added_at
         FROM project_assets pa
         JOIN assets a ON a.id = pa.asset_id
         WHERE pa.project_id = ?1 AND pa.asset_id = ?2",
        params![project_id, asset_id],
        asset_binding_from_row,
    )?;
    tx.commit()?;
    Ok(binding)
}

fn recompute_asset_ref_count(conn: &Connection, asset_id: &str) -> AppResult<u32> {
    let total: i64 = conn.query_row(
        "SELECT (SELECT COUNT(*) FROM message_assets WHERE asset_id = ?1)
              + (SELECT COUNT(*) FROM project_assets WHERE asset_id = ?1)
              + (SELECT COUNT(*) FROM source_snapshots WHERE asset_id = ?1)",
        [asset_id],
        |r| r.get(0),
    )?;
    conn.execute(
        "UPDATE assets SET ref_count = ?1, updated_at = ?2 WHERE id = ?3",
        params![total, now_ms(), asset_id],
    )?;
    Ok(u32::try_from(total.max(0)).unwrap_or(u32::MAX))
}

#[cfg(test)]
mod f01 {
    use super::*;
    use crate::repo::test_conn;

    #[test]
    fn regression_project_create_and_get_detail() {
        let conn = test_conn();
        let p = create(&conn, "自由画布项目", Some("描述"), None).unwrap();
        let detail = get_detail(&conn, &p.id).unwrap();
        assert_eq!(detail.project.name, "自由画布项目");
    }

    #[test]
    fn gap_project_freeform_board_nodes_and_edges_tables() {
        let conn = test_conn();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='project_boards')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            exists,
            "RF01 gap: 缺少 project_boards 表保存世界坐标节点 (nodes)、连线 (edges)、视口变换 (transform) 与框选交 AI 预览"
        );
    }
}
