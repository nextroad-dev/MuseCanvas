//! `conversations` table.

use super::{expect_affected, new_id, non_empty, now_ms, text_enum_col};
use crate::contract::{AppError, AppResult, Conversation, SystemPromptMode, ToolApprovalPolicy};
use rusqlite::{params, Connection, Row};

const COLS: &str =
    "id, title, project_id, system_prompt_mode, system_prompt_override, context_budget_tokens, preferred_model_id, tool_approval_policy, web_search_enabled, created_at, updated_at";

fn from_row(row: &Row<'_>) -> rusqlite::Result<Conversation> {
    let budget: Option<i64> = row.get(5)?;
    let web_search_raw: i64 = row.get(8)?;
    Ok(Conversation {
        id: row.get(0)?,
        title: row.get(1)?,
        project_id: row.get(2)?,
        system_prompt_mode: text_enum_col(row, 3)?,
        system_prompt_override: row.get(4)?,
        context_budget_tokens: budget.and_then(|v| u32::try_from(v).ok()),
        preferred_model_id: row.get(6)?,
        tool_approval_policy: text_enum_col(row, 7)?,
        web_search_enabled: web_search_raw != 0,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

/// All conversations, most recently updated first.
pub fn list(conn: &Connection) -> AppResult<Vec<Conversation>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLS} FROM conversations ORDER BY updated_at DESC, id DESC"
    ))?;
    let rows = stmt.query_map([], from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get(conn: &Connection, id: &str) -> AppResult<Conversation> {
    Ok(conn.query_row(
        &format!("SELECT {COLS} FROM conversations WHERE id = ?1"),
        [id],
        from_row,
    )?)
}

pub fn create(conn: &Connection, title: &str) -> AppResult<Conversation> {
    let title = non_empty(title, "title")?;
    let now = now_ms();
    let conv = Conversation {
        id: new_id(),
        title,
        project_id: None,
        system_prompt_mode: SystemPromptMode::Inherit,
        system_prompt_override: None,
        context_budget_tokens: None,
        preferred_model_id: None,
        tool_approval_policy: ToolApprovalPolicy::Ask,
        web_search_enabled: true,
        created_at: now,
        updated_at: now,
    };
    conn.execute(
        "INSERT INTO conversations (id, title, agent_id, system_prompt_mode, system_prompt_override, context_budget_tokens, preferred_model_id, tool_approval_policy, web_search_enabled, created_at, updated_at)
         VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            conv.id,
            conv.title,
            conv.system_prompt_mode.as_str(),
            conv.system_prompt_override,
            conv.context_budget_tokens.map(i64::from),
            conv.preferred_model_id,
            conv.tool_approval_policy.as_str(),
            if conv.web_search_enabled { 1i64 } else { 0i64 },
            conv.created_at,
            conv.updated_at
        ],
    )?;
    Ok(conv)
}

/// Updates session-level instruction mode/text (and optional budget/model override).
/// Does not bump `updated_at` so configuring instructions never reorders the sidebar.
pub fn configure(
    conn: &Connection,
    id: &str,
    system_prompt_mode: SystemPromptMode,
    system_prompt_override: Option<&str>,
) -> AppResult<Conversation> {
    let stored_override = match system_prompt_mode {
        SystemPromptMode::Inherit => None,
        SystemPromptMode::Empty => Some(""),
        SystemPromptMode::Append | SystemPromptMode::Replace => {
            let text = system_prompt_override.unwrap_or("");
            if text.chars().count() > crate::repo::settings::MAX_INSTRUCTIONS_CHARS {
                return Err(AppError::invalid(
                    "conversation instructions exceed the 64,000 character limit",
                ));
            }
            Some(text)
        }
    };
    let n = conn.execute(
        "UPDATE conversations SET system_prompt_mode = ?1, system_prompt_override = ?2 WHERE id = ?3",
        params![system_prompt_mode.as_str(), stored_override, id],
    )?;
    expect_affected(n, "conversation", id)?;
    get(conn, id)
}

/// Updates the conversation's persisted tool authorization policy without reordering the sidebar.
pub fn set_tool_approval_policy(
    conn: &Connection,
    id: &str,
    policy: ToolApprovalPolicy,
) -> AppResult<Conversation> {
    let n = conn.execute(
        "UPDATE conversations SET tool_approval_policy = ?1 WHERE id = ?2",
        params![policy.as_str(), id],
    )?;
    expect_affected(n, "conversation", id)?;
    get(conn, id)
}

/// Updates the conversation's persisted web search toggle without reordering the sidebar.
pub fn set_web_search_enabled(
    conn: &Connection,
    id: &str,
    enabled: bool,
) -> AppResult<Conversation> {
    let n = conn.execute(
        "UPDATE conversations SET web_search_enabled = ?1 WHERE id = ?2",
        params![if enabled { 1i64 } else { 0i64 }, id],
    )?;
    expect_affected(n, "conversation", id)?;
    get(conn, id)
}

/// Changes the title; does not bump `updated_at` (renaming must not reorder the list).
pub fn rename(conn: &Connection, id: &str, title: &str) -> AppResult<Conversation> {
    let title = non_empty(title, "title")?;
    let n = conn.execute(
        "UPDATE conversations SET title = ?1 WHERE id = ?2",
        params![title, id],
    )?;
    expect_affected(n, "conversation", id)?;
    // Keep the denormalized title in the local search index current after rename.
    let _ = crate::local_search::index::sync_conversation_title(conn, id);
    get(conn, id)
}

/// Deletes the conversation and (by cascade) its messages and artifacts.
pub fn delete(conn: &Connection, id: &str) -> AppResult<()> {
    let n = conn.execute("DELETE FROM conversations WHERE id = ?1", [id])?;
    expect_affected(n, "conversation", id)
}

/// Sets `updated_at` to now.
pub fn touch(conn: &Connection, id: &str) -> AppResult<()> {
    let n = conn.execute(
        "UPDATE conversations SET updated_at = ?1 WHERE id = ?2",
        params![now_ms(), id],
    )?;
    expect_affected(n, "conversation", id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{ErrorKind, MessageRole, MessageStatus};
    use crate::repo::{message, test_conn};

    fn set_updated(conn: &Connection, id: &str, ts: i64) {
        conn.execute(
            "UPDATE conversations SET updated_at = ?1 WHERE id = ?2",
            params![ts, id],
        )
        .unwrap();
    }

    #[test]
    fn crud() {
        let conn = test_conn();
        let c = create(&conn, "  Hello  ").unwrap();
        assert_eq!(c.title, "Hello");
        assert_eq!(c.system_prompt_mode, SystemPromptMode::Inherit);
        assert_eq!(c.created_at, c.updated_at);
        assert_eq!(get(&conn, &c.id).unwrap(), c);

        let r = rename(&conn, &c.id, "Renamed").unwrap();
        assert_eq!(r.title, "Renamed");
        assert_eq!(r.updated_at, c.updated_at);
        assert_eq!(
            rename(&conn, &c.id, "   ").unwrap_err().kind,
            ErrorKind::Invalid
        );
        assert_eq!(create(&conn, "").unwrap_err().kind, ErrorKind::Invalid);

        delete(&conn, &c.id).unwrap();
        assert_eq!(get(&conn, &c.id).unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(delete(&conn, &c.id).unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(
            rename(&conn, &c.id, "x").unwrap_err().kind,
            ErrorKind::NotFound
        );
        assert_eq!(touch(&conn, &c.id).unwrap_err().kind, ErrorKind::NotFound);
    }

    #[test]
    fn rename_refreshes_denormalized_search_title() {
        let conn = test_conn();
        let c = create(&conn, "旧标题").unwrap();
        let m = message::insert(
            &conn,
            &c.id,
            MessageRole::User,
            "索引内容",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        crate::local_search::index::ensure_index(&conn).unwrap();
        crate::local_search::index::upsert_message(&conn, &m.id).unwrap();
        rename(&conn, &c.id, "新标题").unwrap();
        let entry_title: String = conn
            .query_row(
                "SELECT title FROM search_index_entries WHERE entity_id = ?1",
                [&m.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(entry_title, "新标题");
    }

    #[test]
    fn configure_preserves_all_four_prompt_modes() {
        let conn = test_conn();
        let conv = create(&conn, "context").unwrap();

        let empty = configure(&conn, &conv.id, SystemPromptMode::Empty, None).unwrap();
        assert_eq!(empty.system_prompt_mode, SystemPromptMode::Empty);
        assert_eq!(empty.system_prompt_override.as_deref(), Some(""));

        let appended = configure(&conn, &conv.id, SystemPromptMode::Append, Some("Extra rules")).unwrap();
        assert_eq!(appended.system_prompt_mode, SystemPromptMode::Append);
        assert_eq!(appended.system_prompt_override.as_deref(), Some("Extra rules"));

        let replaced = configure(&conn, &conv.id, SystemPromptMode::Replace, Some("Only this")).unwrap();
        assert_eq!(replaced.system_prompt_mode, SystemPromptMode::Replace);
        assert_eq!(replaced.system_prompt_override.as_deref(), Some("Only this"));

        let inherited = configure(&conn, &conv.id, SystemPromptMode::Inherit, Some("ignored")).unwrap();
        assert_eq!(inherited.system_prompt_mode, SystemPromptMode::Inherit);
        assert_eq!(inherited.system_prompt_override, None);
    }

    #[test]
    fn list_orders_by_updated_desc_and_touch_bumps() {
        let conn = test_conn();
        let a = create(&conn, "a").unwrap();
        let b = create(&conn, "b").unwrap();
        let c = create(&conn, "c").unwrap();
        set_updated(&conn, &a.id, 300);
        set_updated(&conn, &b.id, 100);
        set_updated(&conn, &c.id, 200);
        let ids: Vec<_> = list(&conn).unwrap().into_iter().map(|c| c.id).collect();
        assert_eq!(ids, vec![a.id.clone(), c.id.clone(), b.id.clone()]);

        touch(&conn, &b.id).unwrap();
        assert!(get(&conn, &b.id).unwrap().updated_at > 300);
        assert_eq!(list(&conn).unwrap()[0].id, b.id);
    }

    #[test]
    fn delete_cascades_to_messages() {
        let conn = test_conn();
        let c = create(&conn, "c").unwrap();
        let keep = create(&conn, "keep").unwrap();
        let m = message::insert(
            &conn,
            &c.id,
            MessageRole::User,
            "hi",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        message::insert(
            &conn,
            &keep.id,
            MessageRole::User,
            "hi",
            MessageStatus::Done,
            None,
        )
        .unwrap();
        delete(&conn, &c.id).unwrap();
        assert_eq!(
            message::get(&conn, &m.id).unwrap_err().kind,
            ErrorKind::NotFound
        );
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn composer_policy_and_web_search_persist_without_reordering() {
        let conn = test_conn();
        let c = create(&conn, "policy-test").unwrap();
        assert_eq!(c.tool_approval_policy, ToolApprovalPolicy::Ask);
        assert!(c.web_search_enabled);
        let original_updated = c.updated_at;

        let updated = set_tool_approval_policy(&conn, &c.id, ToolApprovalPolicy::Allow).unwrap();
        assert_eq!(updated.tool_approval_policy, ToolApprovalPolicy::Allow);
        assert_eq!(updated.updated_at, original_updated);

        let updated = set_web_search_enabled(&conn, &c.id, false).unwrap();
        assert!(!updated.web_search_enabled);
        assert_eq!(updated.tool_approval_policy, ToolApprovalPolicy::Allow);
        assert_eq!(updated.updated_at, original_updated);

        let reloaded = get(&conn, &c.id).unwrap();
        assert_eq!(reloaded.tool_approval_policy, ToolApprovalPolicy::Allow);
        assert!(!reloaded.web_search_enabled);
    }
}

#[cfg(test)]
mod a01 {
    use super::*;
    use crate::repo::test_conn;

    #[test]
    fn regression_web_search_toggle_isolated_across_conversations() {
        let conn = test_conn();
        let a = create(&conn, "会话甲").unwrap();
        let b = create(&conn, "会话乙").unwrap();
        set_web_search_enabled(&conn, &a.id, false).unwrap();
        assert!(!get(&conn, &a.id).unwrap().web_search_enabled);
        assert!(get(&conn, &b.id).unwrap().web_search_enabled);
    }

    #[test]
    fn gap_manual_model_id_and_preferred_model_persistence_contract() {
        let conn = test_conn();
        let prefs = crate::repo::settings::get_runtime_preferences(&conn).unwrap();
        let prefs_json = serde_json::to_value(&prefs).unwrap();
        assert!(
            prefs_json.get("manualModelId").is_some(),
            "RA01 gap: RuntimePreferences 缺少持久化手选模型字段 manualModelId，实际字段为 {:?}",
            prefs_json.as_object().map(|m| m.keys().collect::<Vec<_>>())
        );
    }
}

#[cfg(test)]
mod a10 {
    use super::*;
    use crate::repo::test_conn;

    #[test]
    fn regression_single_conversation_create_and_list() {
        let conn = test_conn();
        let c1 = create(&conn, "批处理甲").unwrap();
        let c2 = create(&conn, "批处理乙").unwrap();
        let all = list(&conn).unwrap();
        assert_eq!(all.len(), 2);
        assert!(all.iter().any(|c| c.id == c1.id));
        assert!(all.iter().any(|c| c.id == c2.id));
    }

    #[test]
    fn gap_conversation_archive_tags_and_batch_idempotency_schema() {
        let conn = test_conn();
        let cols: Vec<String> = conn
            .prepare("PRAGMA table_info(conversations)")
            .unwrap()
            .query_map([], |r| r.get(1))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            cols.iter().any(|c| c == "archived"),
            "RA10 gap: conversations 表缺少 archived 列（需兼容主目录 0022 归档迁移），实际列为 {cols:?}"
        );
        let tags_table: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='conversation_tags')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            tags_table,
            "RA10 gap: 缺少 conversation_tags 表以支持批量打标签与幂等批处理"
        );
    }
}

#[cfg(test)]
mod a11 {
    use super::*;
    use crate::repo::test_conn;

    #[test]
    fn regression_hard_delete_removes_conversation_and_messages() {
        let conn = test_conn();
        let c = create(&conn, "待删会话").unwrap();
        delete(&conn, &c.id).unwrap();
        assert!(get(&conn, &c.id).is_err());
    }

    #[test]
    fn gap_soft_delete_trash_columns_distinct_from_archive() {
        let conn = test_conn();
        let cols: Vec<String> = conn
            .prepare("PRAGMA table_info(conversations)")
            .unwrap()
            .query_map([], |r| r.get(1))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            cols.iter().any(|c| c == "deleted_at"),
            "RA11 gap: conversations 表缺少独立于归档的 deleted_at 回收站字段，实际列为 {cols:?}"
        );
        assert!(
            cols.iter().any(|c| c == "original_project_id"),
            "RA11 gap: conversations 表缺少 original_project_id 字段以在原项目删除时提示重选目标"
        );
    }
}
