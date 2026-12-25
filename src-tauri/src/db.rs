//! SQLite storage and a minimal forward-only migration runner.
//!
//! Migrations live in `migrations/NNNN_name.sql`, are embedded at compile time and
//! applied in order. `PRAGMA user_version` records the last applied migration.

use rusqlite::Connection;
use std::fs;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("database schema v{found} is newer than supported v{supported}; use a compatible app version")]
    NewerSchema { found: i64, supported: i64 },
    #[error("interrupted restore recovery failed: {0}")]
    Recovery(String),
}

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_init.sql"),
    include_str!("../migrations/0002_message_status.sql"),
    include_str!("../migrations/0003_provider_auth.sql"),
    include_str!("../migrations/0004_conversation_prompt_override.sql"),
    include_str!("../migrations/0005_artifact_tool_idempotency.sql"),
    include_str!("../migrations/0006_single_agent_settings.sql"),
    include_str!("../migrations/0007_artifact_workspace.sql"),
    include_str!("../migrations/0008_capabilities_search_preferences.sql"),
    include_str!("../migrations/0009_creation_workflow.sql"),
    include_str!("../migrations/0010_project_icon_and_capability_catalog.sql"),
    include_str!("../migrations/0011_composer_permissions_and_search.sql"),
    include_str!("../migrations/0012_message_reasoning_and_metrics.sql"),
    include_str!("../migrations/0013_message_blocks.sql"),
    include_str!("../migrations/0014_component_chat.sql"),
    include_str!("../migrations/0015_message_edit_target.sql"),
    include_str!("../migrations/0016_user_memories.sql"),
    include_str!("../migrations/0017_source_snapshot_web_fetch.sql"),
    include_str!("../migrations/0018_conversation_task_progress.sql"),
    include_str!("../migrations/0019_smart_memory.sql"),
    include_str!("../migrations/0020_personalization_styles.sql"),
    include_str!("../migrations/0021_web_fetch_providers.sql"),
    include_str!("../migrations/0022_conversation_archive.sql"),
    include_str!("../migrations/0023_strict_offline_and_audit.sql"),
    include_str!("../migrations/0024_artifact_version_branches_and_meta.sql"),
    include_str!("../migrations/0025_favorites_filters_tags_trash.sql"),
    include_str!("../migrations/0026_creative_assets_b01_b07.sql"),
    include_str!("../migrations/0027_visual_editing_c01_c04.sql"),
    include_str!("../migrations/0028_agent_and_evidence_d01_d05.sql"),
    include_str!("../migrations/0029_new_artifacts_e01_e06.sql"),
    include_str!("../migrations/0030_project_platform_and_sync_f01_f08.sql"),
    include_str!("../migrations/0031_webapp_artifact.sql"),
    include_str!("../migrations/0032_drop_task_routing_rules.sql"),
    include_str!("../migrations/0033_remove_cross_device_sync.sql"),
    include_str!("../migrations/0034_drop_smart_filters.sql"),
];

pub fn open(path: &Path) -> Result<Connection, DbError> {
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) {
        crate::backup::rollback::recover_interrupted_restore(parent, name)
            .map_err(|e| DbError::Recovery(e.message))?;
    }
    open_without_recovery(path)
}

/// Restore already owns the persisted recovery journal until all resources and
/// the reopened database have been checked. Normal callers must use `open`.
pub(crate) fn open_without_recovery(path: &Path) -> Result<Connection, DbError> {
    let mut conn = Connection::open(path)?;
    let current = schema_version(&conn)?;
    check_supported_schema(current)?;
    if current > 0 && current < latest_schema_version() && path.is_file() {
        capture_pre_upgrade_snapshot(&conn, path, current)?;
    }
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")?;
    migrate(&mut conn)?;
    Ok(conn)
}

fn check_supported_schema(current: i64) -> Result<(), DbError> {
    if current > latest_schema_version() {
        return Err(DbError::NewerSchema { found: current, supported: latest_schema_version() });
    }
    Ok(())
}

fn capture_pre_upgrade_snapshot(conn: &Connection, path: &Path, current: i64) -> Result<(), DbError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let directory = parent.join(".upgrade");
    fs::create_dir_all(&directory)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let snapshot = directory.join(format!("{name}.v{current}-{}.db", uuid::Uuid::now_v7()));
    conn.execute("VACUUM INTO ?1", [snapshot.to_string_lossy().as_ref()])?;
    fs::OpenOptions::new().write(true).open(&snapshot)?.sync_all()?;
    #[cfg(unix)]
    fs::File::open(&directory)?.sync_all()?;
    Ok(())
}

pub fn schema_version(conn: &Connection) -> Result<i64, DbError> {
    Ok(conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

pub fn latest_schema_version() -> i64 {
    MIGRATIONS.len() as i64
}

fn migrate(conn: &mut Connection) -> Result<(), DbError> {
    let current = schema_version(conn)?;
    check_supported_schema(current)?;
    let current = current as usize;
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(current) {
        let toggle_fk = sql.contains("-- requires-foreign-keys-off");
        let fk_was_on: i64 = if toggle_fk {
            conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?
        } else {
            0
        };
        if fk_was_on != 0 {
            conn.pragma_update(None, "foreign_keys", "OFF")?;
        }
        let result = (|| -> Result<(), DbError> {
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            if toggle_fk {
                let mut stmt = tx.prepare("PRAGMA foreign_key_check")?;
                let first_violation: Option<String> = stmt
                    .query_map([], |row| row.get::<_, String>(0))?
                    .next()
                    .transpose()?;
                drop(stmt);
                if let Some(table) = first_violation {
                    return Err(DbError::Sqlite(rusqlite::Error::SqliteFailure(
                        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY),
                        Some(format!("foreign key check failed on table {table}")),
                    )));
                }
            }
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
            Ok(())
        })();
        if fk_was_on != 0 {
            let _ = conn.pragma_update(None, "foreign_keys", "ON");
        }
        result?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_rejects_newer_schema_without_mutating_the_database() {
        let root = std::env::temp_dir().join(format!("mc-newer-schema-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("musecanvas.db");
        let connection = Connection::open(&path).unwrap();
        connection.pragma_update(None, "user_version", latest_schema_version() + 1).unwrap();
        drop(connection);
        let before = fs::read(&path).unwrap();
        assert!(matches!(open(&path), Err(DbError::NewerSchema { .. })));
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(!root.join(".upgrade").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn upgrade_captures_a_wal_consistent_pre_migration_database() {
        let root = std::env::temp_dir().join(format!("mc-upgrade-snapshot-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("musecanvas.db");
        let old = Connection::open(&path).unwrap();
        old.pragma_update(None, "foreign_keys", "OFF").unwrap();
        for sql in MIGRATIONS.iter().take(30) { old.execute_batch(sql).unwrap(); }
        old.execute_batch("PRAGMA user_version=30; PRAGMA journal_mode=WAL; INSERT INTO conversations(id,title,created_at,updated_at) VALUES('before-upgrade','preserved',1,1);").unwrap();
        let upgraded = open(&path).unwrap();
        assert_eq!(schema_version(&upgraded).unwrap(), latest_schema_version());
        let snapshots: Vec<_> = fs::read_dir(root.join(".upgrade")).unwrap().map(|e| e.unwrap().path()).collect();
        assert_eq!(snapshots.len(), 1);
        let snapshot = Connection::open(&snapshots[0]).unwrap();
        assert_eq!(schema_version(&snapshot).unwrap(), 30);
        assert_eq!(snapshot.query_row("SELECT title FROM conversations WHERE id='before-upgrade'", [], |r| r.get::<_, String>(0)).unwrap(), "preserved");
        drop(snapshot); drop(upgraded); drop(old);
        let reopened = open(&path).unwrap();
        assert_eq!(fs::read_dir(root.join(".upgrade")).unwrap().count(), 1);
        drop(reopened);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn migration_0031_webapp_preserves_artifact_versions_and_foreign_keys() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        for sql in MIGRATIONS.iter().take(30) {
            conn.execute_batch(sql).unwrap();
        }
        conn.execute_batch("PRAGMA user_version = 30; PRAGMA foreign_keys = ON;
            INSERT INTO conversations(id,title,created_at,updated_at) VALUES('webapp-c','c',1,1);
            INSERT INTO artifacts(id,conversation_id,type,title,current_version_id,created_at,updated_at)
              VALUES('webapp-old','webapp-c','html','old','webapp-v',1,1);
            INSERT INTO artifact_versions(id,artifact_id,source,content,sha256,created_at)
              VALUES('webapp-v','webapp-old','user','<p>old</p>','unchanged',1);").unwrap();
        migrate(&mut conn).unwrap();
        conn.execute("INSERT INTO artifacts(id,conversation_id,type,title,created_at,updated_at)
            VALUES('webapp-new','webapp-c','webapp','dist',2,2)", []).unwrap();
        let content: String = conn.query_row(
            "SELECT content FROM artifact_versions WHERE id='webapp-v'", [], |r| r.get(0),
        ).unwrap();
        assert_eq!(content, "<p>old</p>");
        assert_eq!(conn.query_row("PRAGMA foreign_keys", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        let violations = conn.prepare("PRAGMA foreign_key_check").unwrap()
            .query_map([], |_| Ok(())).unwrap().count();
        assert_eq!(violations, 0);
        migrate(&mut conn).unwrap();
        assert!(conn.execute("INSERT INTO artifacts(id,conversation_id,type,title,created_at,updated_at)
            VALUES('webapp-bad','webapp-c','arbitrary-executable','bad',2,2)", []).is_err());
    }

    #[test]
    fn migration_0034_drops_smart_filters_and_preserves_message_favorites() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        for sql in MIGRATIONS.iter().take(33) {
            conn.execute_batch(sql).unwrap();
        }
        conn.execute_batch(
            "PRAGMA user_version = 33; PRAGMA foreign_keys = ON;
            INSERT INTO conversations(id,title,created_at,updated_at) VALUES('c34','chat',1,1);
            INSERT INTO messages(id,conversation_id,role,content,status,favorite,created_at)
              VALUES('m34','c34','user','fav','done',1,1);
            INSERT INTO smart_filters(id,name,project_id,filter_ast,created_at,updated_at)
              VALUES('sf34','legacy',NULL,'{}',1,1);",
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), latest_schema_version());

        let sf_exists: i64 = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='smart_filters')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sf_exists, 0);

        let fav: i64 = conn
            .query_row("SELECT favorite FROM messages WHERE id='m34'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fav, 1);

        let violations = conn
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .query_map([], |_| Ok(()))
            .unwrap()
            .count();
        assert_eq!(violations, 0);

        // Idempotent when re-run.
        migrate(&mut conn).unwrap();
    }

    #[test]
    fn migration_smart_memory_preserves_privacy_and_links() {
        let mut c=Connection::open_in_memory().unwrap();
        c.pragma_update(None,"foreign_keys","OFF").unwrap();
        for sql in &MIGRATIONS[..18] { c.execute_batch(sql).unwrap(); }
        c.execute_batch("PRAGMA user_version=18; PRAGMA foreign_keys=ON;
        INSERT INTO conversations(id,title,created_at,updated_at) VALUES('s','title',1,2);
        INSERT INTO user_memories VALUES('m','style','old',0,0,'s',1,2);
        INSERT INTO memory_proposals(id,conversation_id,category,proposed_content,existing_memory_id,created_at) VALUES('p','s','style','new','m',2);").unwrap();
        migrate(&mut c).unwrap();
        assert_eq!(c.query_row("SELECT count(*) FROM memory_proposals p JOIN user_memories m ON m.id=p.existing_memory_id WHERE m.category='creative_style' AND m.enabled=0 AND m.send_to_model=0 AND m.source_title='title' AND m.hit_count=1 AND m.content='old'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        c.execute("DELETE FROM conversations",[]).unwrap();
        assert_eq!(c.query_row("SELECT source_conversation_id FROM user_memories",[],|r|r.get::<_,Option<String>>(0)).unwrap(),None);
    }

    #[test]
    fn migrations_apply_and_are_idempotent() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);
        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);
    }

    #[test]
    fn migration_0021_adds_fetch_providers_and_preserves_existing_rows() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
        for (i, sql) in MIGRATIONS.iter().take(20).enumerate() {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", (i + 1) as i64)
                .unwrap();
            tx.commit().unwrap();
        }
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        conn.execute(
            "INSERT INTO search_providers (id, kind, name, revision, credential_ref, created_at, updated_at)
             VALUES ('sp1', 'tavily', 'Tavily', 1, 'musecanvas:search:tavily:sp1', 100, 100)",
            [],
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);
        // Existing search_providers row remains untouched.
        let sp_count: i64 = conn
            .query_row("SELECT count(*) FROM search_providers WHERE id = 'sp1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(sp_count, 1);

        // New fetch_providers table enforces kind and status constraints.
        conn.execute(
            "INSERT INTO fetch_providers (id, kind, name, base_url, account_id, auth_optional, revision, credential_ref, created_at, updated_at)
             VALUES ('fp1', 'firecrawl', 'Firecrawl', NULL, NULL, 0, 1, 'musecanvas:fetch:firecrawl:fp1', 200, 200)",
            [],
        )
        .unwrap();
        assert!(conn
            .execute(
                "INSERT INTO fetch_providers (id, kind, name, auth_optional, revision, credential_ref, created_at, updated_at)
                 VALUES ('fp_bad', 'unknown_kind', 'Bad', 0, 1, 'ref', 200, 200)",
                [],
            )
            .is_err());
    }

    #[test]
    fn migration_0003_defaults_existing_providers_to_api_key_and_null_meta() {
        let mut conn = Connection::open_in_memory().unwrap();
        for (i, sql) in MIGRATIONS.iter().take(2).enumerate() {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", (i + 1) as i64)
                .unwrap();
            tx.commit().unwrap();
        }
        conn.execute(
            "INSERT INTO providers (id, preset_id, name, protocol, base_url, enabled, created_at)
             VALUES ('p1', 'openai', 'OpenAI', 'openai-chat', 'https://api.openai.com/v1', 1, 1000)",
            [],
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);

        let (auth_mode, account_meta): (String, Option<String>) = conn
            .query_row(
                "SELECT auth_mode, account_meta FROM providers WHERE id = 'p1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(auth_mode, "api-key");
        assert_eq!(account_meta, None);
    }

    #[test]
    fn migration_0004_keeps_existing_conversations_and_adds_inherited_prompt_state() {
        let mut conn = Connection::open_in_memory().unwrap();
        for (i, sql) in MIGRATIONS.iter().take(3).enumerate() {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", (i + 1) as i64)
                .unwrap();
            tx.commit().unwrap();
        }
        conn.execute(
            "INSERT INTO conversations (id, title, created_at, updated_at) VALUES ('c1', 'Old chat', 1, 1)",
            [],
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        let (title, prompt): (String, Option<String>) = conn
            .query_row(
                "SELECT title, system_prompt_override FROM conversations WHERE id = 'c1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);
        assert_eq!(title, "Old chat");
        assert_eq!(prompt, None);
    }

    #[test]
    fn migration_0005_preserves_existing_artifacts_from_schema_v4() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        for (i, sql) in MIGRATIONS.iter().take(4).enumerate() {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", (i + 1) as i64)
                .unwrap();
            tx.commit().unwrap();
        }
        conn.execute(
            "INSERT INTO conversations (id, title, created_at, updated_at) VALUES ('c1', 'existing', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
             VALUES ('a1', 'c1', 'markdown', 'Notes', 'v1', 2, 2)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact_versions (id, artifact_id, source, content, sha256, created_at)
             VALUES ('v1', 'a1', 'user', 'saved before upgrade', 'hash-v1', 2)",
            [],
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        let (content, request_id, tool_call_id): (String, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT content, request_id, tool_call_id FROM artifact_versions WHERE id = 'v1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);
        assert_eq!(content, "saved before upgrade");
        assert_eq!(request_id, None);
        assert_eq!(tool_call_id, None);
    }

    #[test]
    fn migration_0005_adds_artifact_tool_call_idempotency_columns_and_index() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);

        let columns = conn
            .prepare("PRAGMA table_info(artifact_versions)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(columns.iter().any(|column| column == "request_id"));
        assert!(columns.iter().any(|column| column == "tool_call_id"));
        assert!(columns.iter().any(|column| column == "call_hash"));

        let index_exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = 'artifact_versions_request_tool_call')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(index_exists);
    }

    #[test]
    fn migration_0006_snapshots_legacy_agents_without_merging_permissions() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        for (i, sql) in MIGRATIONS.iter().take(5).enumerate() {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", (i + 1) as i64)
                .unwrap();
            tx.commit().unwrap();
        }
        conn.execute(
            "INSERT INTO providers (id, preset_id, name, protocol, base_url, enabled, created_at)
             VALUES ('p1', 'openai', 'OpenAI', 'openai-responses', 'https://api.openai.com/v1', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO models (id, provider_id, remote_id, name)
             VALUES ('m1', 'p1', 'gpt-5.4', 'GPT-5.4')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO agents (id, name, system_prompt, model_id, config, created_at, updated_at)
             VALUES
               ('a1', 'Writer', 'Write concisely', 'm1', '{\"enabledTools\":[\"artifact.create\"],\"contextBudgetTokens\":32000}', 1, 1),
               ('a2', 'Coder', 'Think in code', 'deleted-model', '{\"enabledTools\":[\"web.search\"],\"contextBudgetTokens\":64000}', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversations (id, title, agent_id, system_prompt_override, created_at, updated_at)
             VALUES
               ('c_writer', 'Writer Conv', 'a1', NULL, 1, 1),
               ('c_empty', 'Empty Override', 'a1', '', 2, 2),
               ('c_coder', 'Coder Conv', 'a2', NULL, 3, 3),
               ('c_unbound', 'Plain Conv', NULL, NULL, 4, 4)",
            [],
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        // Idempotent re-run must not mutate or fail.
        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);

        let row = |id: &str| {
            conn.query_row(
                "SELECT system_prompt_mode, system_prompt_override, context_budget_tokens, preferred_model_id
                 FROM conversations WHERE id = ?1",
                [id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<i64>>(2)?, r.get::<_, Option<String>>(3)?)),
            )
            .unwrap()
        };

        assert_eq!(
            row("c_writer"),
            ("replace".into(), Some("Write concisely".into()), Some(32000), Some("m1".into()))
        );
        assert_eq!(
            row("c_empty"),
            ("empty".into(), Some("".into()), Some(32000), Some("m1".into()))
        );
        // Invalid/deleted model_id must NOT be snapshotted.
        assert_eq!(
            row("c_coder"),
            ("replace".into(), Some("Think in code".into()), Some(64000), None)
        );
        assert_eq!(
            row("c_unbound"),
            ("inherit".into(), None, None, None)
        );
        // Legacy agent permissions MUST NOT be auto-granted to global settings.
        let allowed_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM settings WHERE key IN ('tools.allowed', 'agent.instructions')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(allowed_count, 0);
        // Legacy agents table remains intact for recovery.
        let agents_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM agents", [], |r| r.get(0))
            .unwrap();
        assert_eq!(agents_count, 2);
    }

    #[test]
    fn migration_0007_adds_composition_type_and_preserves_artifacts_and_fks() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        for (i, sql) in MIGRATIONS.iter().take(6).enumerate() {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", (i + 1) as i64)
                .unwrap();
            tx.commit().unwrap();
        }
        conn.execute(
            "INSERT INTO conversations (id, title, created_at, updated_at) VALUES ('c1', 'Report', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (id, conversation_id, role, content, created_at) VALUES ('m1', 'c1', 'assistant', 'done', 2)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
             VALUES ('art1', 'c1', 'markdown', 'Old Spec', 'v2', 10, 20)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact_versions (id, artifact_id, parent_id, source, message_id, language, content, file_path, sha256, created_at, request_id, tool_call_id, call_hash)
             VALUES
               ('v1', 'art1', NULL, 'agent', 'm1', NULL, '# v1', NULL, 'h1', 10, 'r1', 'tc1', 'ch1'),
               ('v2', 'art1', 'v1', 'user', NULL, NULL, '# v2', NULL, 'h2', 20, NULL, NULL, NULL)",
            [],
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);

        let fk_violations: i64 = conn
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .query_map([], |_| Ok(1i64))
            .unwrap()
            .count() as i64;
        assert_eq!(fk_violations, 0);

        let (title, summary, reverted_from, req_id): (Option<String>, Option<String>, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT title, change_summary, reverted_from_version_id, request_id FROM artifact_versions WHERE id = 'v1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(title.as_deref(), Some("Old Spec"));
        assert_eq!(summary, None);
        assert_eq!(reverted_from, None);
        assert_eq!(req_id.as_deref(), Some("r1"));

        // `composition` type is now accepted, while unknown types remain rejected.
        conn.execute(
            "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
             VALUES ('art2', 'c1', 'composition', 'Monthly', NULL, 30, 30)",
            [],
        )
        .unwrap();
        assert!(conn
            .execute(
                "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
                 VALUES ('art3', 'c1', 'invalid', 'Bad', NULL, 30, 30)",
                [],
            )
            .is_err());

        // Unique partial index still blocks duplicate (request_id, tool_call_id).
        assert!(conn
            .execute(
                "INSERT INTO artifact_versions (id, artifact_id, parent_id, source, content, sha256, created_at, request_id, tool_call_id, call_hash)
                 VALUES ('v_dup', 'art1', 'v2', 'agent', 'dup', 'h3', 30, 'r1', 'tc1', 'ch1')",
                [],
            )
            .is_err());

        // Foreign keys must be restored to ON and cascade delete must still work.
        let fk_on: i64 = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0)).unwrap();
        assert_eq!(fk_on, 1);
        conn.execute("DELETE FROM conversations WHERE id = 'c1'", [])
            .unwrap();
        let remaining: i64 = conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM artifacts) + (SELECT COUNT(*) FROM artifact_versions)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 0);
    }

    #[test]
    fn migration_0008_creates_cache_search_tables_and_message_sources_column() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        for (i, sql) in MIGRATIONS.iter().take(7).enumerate() {
            let toggle = sql.contains("-- requires-foreign-keys-off");
            if toggle {
                conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
            }
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", (i + 1) as i64)
                .unwrap();
            tx.commit().unwrap();
            if toggle {
                conn.pragma_update(None, "foreign_keys", "ON").unwrap();
            }
        }
        conn.execute(
            "INSERT INTO conversations (id, title, created_at, updated_at) VALUES ('c1', 'Legacy', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (id, conversation_id, role, content, created_at) VALUES ('m1', 'c1', 'user', 'hi', 2)",
            [],
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);

        let (content, sources): (String, Option<String>) = conn
            .query_row("SELECT content, sources FROM messages WHERE id = 'm1'", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(content, "hi");
        assert_eq!(sources, None);

        conn.execute(
            "INSERT INTO search_providers (id, kind, name, revision, credential_ref, created_at, updated_at)
             VALUES ('sp1', 'exa', 'Exa Work', 1, 'musecanvas:search:exa:sp1', 10, 10)",
            [],
        )
        .unwrap();
        assert!(conn
            .execute(
                "INSERT INTO search_providers (id, kind, name, revision, credential_ref, created_at, updated_at)
                 VALUES ('sp2', 'google', 'Invalid', 1, 'ref', 10, 10)",
                [],
            )
            .is_err());

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM model_capability_cache", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
        let sync_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM model_sync_state", [], |r| r.get(0))
            .unwrap();
        assert_eq!(sync_count, 0);
    }

    #[test]
    fn migration_0009_supports_projects_assets_evidence_and_preserves_history() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        for (i, sql) in MIGRATIONS.iter().take(8).enumerate() {
            let toggle = sql.contains("-- requires-foreign-keys-off");
            if toggle {
                conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
            }
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", (i + 1) as i64)
                .unwrap();
            tx.commit().unwrap();
            if toggle {
                conn.pragma_update(None, "foreign_keys", "ON").unwrap();
            }
        }
        conn.execute(
            "INSERT INTO conversations (id, title, created_at, updated_at) VALUES ('c1', 'Legacy Standalone', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
             VALUES ('a1', 'c1', 'markdown', 'Report', 'v1', 2, 2)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact_versions (id, artifact_id, source, content, sha256, created_at)
             VALUES ('v1', 'a1', 'user', '# Old', 'h1', 2)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO search_providers (id, kind, name, revision, credential_ref, created_at, updated_at)
             VALUES ('sp1', 'tavily', 'Old Tavily', 1, 'ref-sp1', 3, 3)",
            [],
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);

        let project_id: Option<String> = conn
            .query_row("SELECT project_id FROM conversations WHERE id = 'c1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(project_id, None);

        // Removing a project sets conversations.project_id = NULL without deleting conversation or artifact.
        conn.execute(
            "INSERT INTO projects (id, name, created_at, updated_at) VALUES ('p1', '季度经营复盘', 10, 10)",
            [],
        )
        .unwrap();
        conn.execute("UPDATE conversations SET project_id = 'p1' WHERE id = 'c1'", [])
            .unwrap();
        conn.execute("DELETE FROM projects WHERE id = 'p1'", []).unwrap();
        let (conv_exists, proj_after): (i64, Option<String>) = conn
            .query_row(
                "SELECT COUNT(*), MAX(project_id) FROM conversations WHERE id = 'c1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(conv_exists, 1);
        assert_eq!(proj_after, None);
        let art_exists: i64 = conn
            .query_row("SELECT COUNT(*) FROM artifacts WHERE id = 'a1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(art_exists, 1);

        // Deleting search provider does not remove historical research_runs or source_snapshots.
        conn.execute(
            "INSERT INTO research_runs (id, conversation_id, mode, stage, allowed_provider_id, allowed_provider_name, allowed_provider_kind, allowed_provider_revision, budget_limit, budget_used, created_at, updated_at)
             VALUES ('r1', 'c1', 'research', 'completed', 'sp1', 'Old Tavily', 'tavily', 1, 2, 1, 20, 20)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO search_batches (id, run_id, seq, provider_id, provider_kind, provider_name, provider_revision, query_hash, status, result_count, created_at)
             VALUES ('b1', 'r1', 1, 'sp1', 'tavily', 'Old Tavily', 1, 'qh1', 'completed', 1, 20)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, canonical_url, retrieved_at, provider_id, provider_display_name, snippet, snippet_basis, batch_id, created_at)
             VALUES ('src1', 'web', 'Official', 'https://example.com/report', 'https://example.com/report', 20, 'sp1', 'Old Tavily', 'Summary', 'searchSnippet', 'b1', 20)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact_version_sources (id, artifact_id, version_id, source_id, local_label, label_group, created_at)
             VALUES ('avs1', 'a1', 'v1', 'src1', 'B1', 'autoBatch', 20)",
            [],
        )
        .unwrap();
        conn.execute("DELETE FROM search_providers WHERE id = 'sp1'", []).unwrap();
        let src_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM source_snapshots WHERE id = 'src1'", [], |r| r.get(0))
            .unwrap();
        let bind_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM artifact_version_sources WHERE version_id = 'v1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(src_count, 1);
        assert_eq!(bind_count, 1);

        // Unique local_label per artifact version.
        assert!(conn
            .execute(
                "INSERT INTO artifact_version_sources (id, artifact_id, version_id, source_id, local_label, label_group, created_at)
                 VALUES ('avs2', 'a1', 'v1', 'src1', 'B1', 'autoBatch', 21)",
                [],
            )
            .is_err());

        // Check duplicate-name projects are allowed.
        conn.execute(
            "INSERT INTO projects (id, name, created_at, updated_at) VALUES ('p2', '同名项目', 30, 30), ('p3', '同名项目', 31, 31)",
            [],
        )
        .unwrap();

        // Check FK integrity.
        let fk_violations: i64 = conn
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .query_map([], |_| Ok(1i64))
            .unwrap()
            .count() as i64;
        assert_eq!(fk_violations, 0);
    }

    #[test]
    fn bundled_sqlite_supports_fts5_and_trigram_tokenizer() {
        let conn = Connection::open_in_memory().unwrap();
        let version: String = conn
            .query_row("SELECT sqlite_version()", [], |r| r.get(0))
            .unwrap();
        let fts_ok = conn
            .execute_batch(
                "CREATE VIRTUAL TABLE t_fts USING fts5(title, body, tokenize='trigram');
                 INSERT INTO t_fts(title, body) VALUES ('季度经营复盘', '2026年Q4收入增长18%，MuseCanvas 本地检索验证。');",
            )
            .is_ok();
        assert!(fts_ok, "expected FTS5 trigram support in SQLite {version}");
        let hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM t_fts WHERE t_fts MATCH '\"经营复\"'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hits, 1, "expected trigram CJK match in SQLite {version}");
    }

    #[test]
    fn vertical_slice_attachment_and_search_sources_immutable_across_versions() {
        let conn = open(Path::new(":memory:")).unwrap();
        let data_dir = std::env::temp_dir().join(format!("mc-slice-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&data_dir).unwrap();

        let conv = crate::repo::conversation::create(&conn, "季度经营复盘").unwrap();
        let v1 = crate::repo::artifact::create(
            &conn,
            &data_dir,
            &conv.id,
            crate::contract::ArtifactType::Markdown,
            "经营报告",
            "# Q4 报告\n\n收入增长 18% [F1]，行业增速 12% [B1]。",
            None,
            "agent",
            None,
            None,
            None,
            None,
        )
        .unwrap();

        // 1 synthetic attachment asset + snapshot
        conn.execute(
            "INSERT INTO assets (id, sha256, original_name, kind, mime, size_bytes, relative_path, parse_status, ref_count, confirmed, created_at, updated_at)
             VALUES ('asset-csv', 'sha-csv-001', 'q4.csv', 'csv', 'text/csv', 128, 'assets/sha-csv-001', 'parsed', 1, 1, 100, 100)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, retrieved_at, snippet, snippet_basis, supports_facts, asset_id, asset_sha256, asset_name, locator_json, created_at)
             VALUES ('src-att', 'tableRow', 'q4.csv', 100, 'revenue=118,growth=18%', 'tableRow', 1, 'asset-csv', 'sha-csv-001', 'q4.csv', '{\"rowStart\":2,\"rowEnd\":2}', 100)",
            [],
        )
        .unwrap();

        // 1 synthetic search run + batch + snapshot
        conn.execute(
            "INSERT INTO research_runs (id, conversation_id, mode, stage, allowed_provider_id, allowed_provider_name, allowed_provider_kind, allowed_provider_revision, budget_limit, budget_used, created_at, updated_at)
             VALUES ('run-1', ?1, 'model', 'completed', 'sp-exa', 'Exa Work', 'exa', 1, 2, 1, 100, 100)",
            [&conv.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO search_batches (id, run_id, seq, provider_id, provider_name, provider_kind, provider_revision, query_hash, query_text, status, counted_toward_budget, result_count, created_at, completed_at)
             VALUES ('batch-1', 'run-1', 1, 'sp-exa', 'Exa Work', 'exa', 1, 'qh-1', 'Q4 industry growth', 'completed', 1, 1, 100, 101)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, safe_url, canonical_url, domain, retrieved_at, published_at, provider_id, provider_display_name, provider_kind, batch_id, run_id, snippet, snippet_basis, supports_facts, created_at)
             VALUES ('src-web', 'web', 'Industry Report', 'https://example.org/q4', 'https://example.org/q4', 'example.org', 101, '2026-12-10', 'sp-exa', 'Exa Work', 'exa', 'batch-1', 'run-1', 'Industry grew 12% YoY.', 'searchSnippet', 1, 101)",
            [],
        )
        .unwrap();

        // Bind both F1 and B1 to v1.
        conn.execute(
            "INSERT INTO artifact_version_sources (id, artifact_id, version_id, source_id, local_label, label_group, position, verification_status, created_at)
             VALUES
               ('b-v1-f1', ?1, ?2, 'src-att', 'F1', 'attachment', 1, 'verified', 102),
               ('b-v1-b1', ?1, ?2, 'src-web', 'B1', 'autoBatch', 2, 'verified', 102)",
            rusqlite::params![v1.id, v1.version_id],
        )
        .unwrap();

        // Create v2 dropping B1 (keeping only F1).
        let v2 = crate::repo::artifact::update(
            &conn,
            &data_dir,
            &v1.id,
            &v1.version_id,
            "# Q4 报告\n\n收入增长 18% [F1]。",
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact_version_sources (id, artifact_id, version_id, source_id, local_label, label_group, position, verification_status, created_at)
             VALUES ('b-v2-f1', ?1, ?2, 'src-att', 'F1', 'attachment', 1, 'verified', 103)",
            rusqlite::params![v2.id, v2.version_id],
        )
        .unwrap();

        let read_labels = |vid: &str| -> Vec<(String, String, String)> {
            let mut stmt = conn
                .prepare(
                    "SELECT avs.local_label, ss.kind, ss.snippet
                     FROM artifact_version_sources avs
                     JOIN source_snapshots ss ON ss.id = avs.source_id
                     WHERE avs.version_id = ?1
                     ORDER BY avs.local_label ASC",
                )
                .unwrap();
            stmt.query_map([vid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        };

        assert_eq!(
            read_labels(&v1.version_id),
            vec![
                ("B1".into(), "web".into(), "Industry grew 12% YoY.".into()),
                ("F1".into(), "tableRow".into(), "revenue=118,growth=18%".into()),
            ]
        );
        assert_eq!(
            read_labels(&v2.version_id),
            vec![("F1".into(), "tableRow".into(), "revenue=118,growth=18%".into())]
        );

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn migration_0010_adds_project_icon_and_capability_catalog() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);

        conn.execute(
            "INSERT INTO projects (id, name, description, archived, created_at, updated_at)
             VALUES ('p-icon', 'Test', '', 0, 1, 1)",
            [],
        )
        .unwrap();
        let icon: String = conn
            .query_row("SELECT icon FROM projects WHERE id = 'p-icon'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(icon, "folder");

        conn.execute(
            "INSERT INTO model_capability_catalog (
                catalog_source, provider_key, model_id, normalized_id, display_name,
                tool_call, vision, reasoning, temperature, context_tokens,
                max_input_tokens, max_output_tokens, fetched_at
             ) VALUES ('models.dev', 'openai', 'gpt-4.1', 'gpt-4.1', 'GPT-4.1', 1, 1, 0, 1, 1000000, 1000000, 32768, 123)",
            [],
        )
        .unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM model_capability_catalog", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn migration_0011_adds_composer_columns_and_heals_locked_settings() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        // Run migrations 1..=10 first (respecting requires-foreign-keys-off) to simulate an existing user database.
        for (i, sql) in MIGRATIONS.iter().take(10).enumerate() {
            let toggle_fk = sql.contains("-- requires-foreign-keys-off");
            if toggle_fk {
                conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
            }
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", (i + 1) as i64)
                .unwrap();
            tx.commit().unwrap();
            if toggle_fk {
                conn.pragma_update(None, "foreign_keys", "ON").unwrap();
            }
        }
        conn.execute(
            "INSERT INTO conversations (id, title, created_at, updated_at) VALUES ('c-old', 'Old', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO settings (key, value) VALUES ('web.search.mode', 'off'), ('web.search.enabled', 'false'), ('agent.tools.enabled', 'false'), ('artifact.enabled', 'false')",
            [],
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);

        let (policy, web_search): (String, i64) = conn
            .query_row(
                "SELECT tool_approval_policy, web_search_enabled FROM conversations WHERE id = 'c-old'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(policy, "ask");
        assert_eq!(web_search, 1);

        let get_setting = |k: &str| -> String {
            conn.query_row("SELECT value FROM settings WHERE key = ?1", [k], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(get_setting("web.search.mode"), "model");
        assert_eq!(get_setting("web.search.enabled"), "true");
        assert_eq!(get_setting("agent.tools.enabled"), "true");
        assert_eq!(get_setting("artifact.enabled"), "true");
    }

    #[test]
    fn migration_0012_adds_nullable_reasoning_content_column() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        for (i, sql) in MIGRATIONS.iter().take(11).enumerate() {
            let toggle_fk = sql.contains("-- requires-foreign-keys-off");
            if toggle_fk {
                conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
            }
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", (i + 1) as i64)
                .unwrap();
            tx.commit().unwrap();
            if toggle_fk {
                conn.pragma_update(None, "foreign_keys", "ON").unwrap();
            }
        }
        conn.execute(
            "INSERT INTO conversations (id, title, created_at, updated_at) VALUES ('c-r', 'R', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (id, conversation_id, role, content, status, created_at) VALUES ('m-r', 'c-r', 'assistant', 'hi', 'done', 1)",
            [],
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);

        let existing: Option<String> = conn
            .query_row(
                "SELECT reasoning_content FROM messages WHERE id = 'm-r'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(existing, None);

        conn.execute(
            "UPDATE messages SET reasoning_content = 'step 1' WHERE id = 'm-r'",
            [],
        )
        .unwrap();
        let updated: Option<String> = conn
            .query_row(
                "SELECT reasoning_content FROM messages WHERE id = 'm-r'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(updated.as_deref(), Some("step 1"));
    }

    #[test]
    fn migration_0014_is_idempotent_and_scopes_chat(){
        let mut conn=Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        migrate(&mut conn).unwrap();
        migrate(&mut conn).unwrap();
        assert!(crate::repo::component_chat::append(&conn,"missing","component","question","answer","missing").is_err());
        assert_eq!(conn.query_row("SELECT count(*) FROM component_chat_turns",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    }

    #[test]
    fn migration_0013_adds_nullable_blocks_column() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        for (i, sql) in MIGRATIONS.iter().take(12).enumerate() {
            let toggle_fk = sql.contains("-- requires-foreign-keys-off");
            if toggle_fk {
                conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
            }
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", (i + 1) as i64)
                .unwrap();
            tx.commit().unwrap();
            if toggle_fk {
                conn.pragma_update(None, "foreign_keys", "ON").unwrap();
            }
        }
        conn.execute(
            "INSERT INTO conversations (id, title, created_at, updated_at) VALUES ('c-b', 'B', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (id, conversation_id, role, content, status, created_at) VALUES ('m-b', 'c-b', 'assistant', 'hi', 'done', 1)",
            [],
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);

        let existing: Option<String> = conn
            .query_row("SELECT blocks FROM messages WHERE id = 'm-b'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(existing, None);
    }

    #[test]
    fn migration_0015_adds_nullable_edit_target_column() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        for (i, sql) in MIGRATIONS.iter().take(14).enumerate() {
            let toggle_fk = sql.contains("-- requires-foreign-keys-off");
            if toggle_fk {
                conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
            }
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", (i + 1) as i64)
                .unwrap();
            tx.commit().unwrap();
            if toggle_fk {
                conn.pragma_update(None, "foreign_keys", "ON").unwrap();
            }
        }
        conn.execute(
            "INSERT INTO conversations (id, title, created_at, updated_at) VALUES ('c-et', 'ET', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (id, conversation_id, role, content, status, created_at) VALUES ('m-et', 'c-et', 'user', 'hi', 'done', 1)",
            [],
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);
        // A second call is a no-op once user_version is recorded.
        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);

        let existing: Option<String> = conn
            .query_row(
                "SELECT edit_target_json FROM messages WHERE id = 'm-et'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(existing, None);

        conn.execute(
            "UPDATE messages SET edit_target_json = '{\"artifactId\":\"a\"}' WHERE id = 'm-et'",
            [],
        )
        .unwrap();
        let updated: Option<String> = conn
            .query_row(
                "SELECT edit_target_json FROM messages WHERE id = 'm-et'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(updated.as_deref(), Some("{\"artifactId\":\"a\"}"));
    }

    #[test]
    fn migration_0016_0018_upgrade_preserves_sources_and_enforces_cascades() {
        let mut conn = Connection::open_in_memory().unwrap();
        for (i, sql) in MIGRATIONS.iter().take(15).enumerate() {
            let toggle_fk = sql.contains("-- requires-foreign-keys-off");
            if toggle_fk {
                conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
            }
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", (i + 1) as i64)
                .unwrap();
            tx.commit().unwrap();
            if toggle_fk {
                conn.pragma_update(None, "foreign_keys", "ON").unwrap();
            }
        }
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        conn.execute(
            "INSERT INTO conversations (id, title, created_at, updated_at) VALUES ('c1', 'T', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES ('s1', 'web', 'Old', 1, 'old snippet', 'searchSnippet', 1, 1)",
            [],
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);

        // Existing source snapshot preserved and webPageBody now accepted.
        let basis: String = conn
            .query_row("SELECT snippet_basis FROM source_snapshots WHERE id = 's1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(basis, "searchSnippet");
        conn.execute(
            "INSERT INTO source_snapshots (id, kind, title, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES ('s2', 'web', 'Body', 2, 'full body', 'webPageBody', 1, 2)",
            [],
        )
        .unwrap();

        // Memory + proposal + task cascades.
        conn.execute(
            "INSERT INTO user_memories (id, category, content, enabled, send_to_model, source_conversation_id, created_at, updated_at)
             VALUES ('mem1', 'name', 'Jude', 1, 1, 'c1', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO memory_proposals (id, conversation_id, category, proposed_content, status, created_at)
             VALUES ('mp1', 'c1', 'style', '简洁', 'pending', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversation_tasks (id, conversation_id, title, status, created_at, updated_at)
             VALUES ('t1', 'c1', 'Analyze', 'running', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversation_task_steps (id, task_id, seq, title, status, updated_at)
             VALUES ('ts1', 't1', 1, 'Read CSV', 'completed', 1)",
            [],
        )
        .unwrap();

        conn.execute("DELETE FROM conversations WHERE id = 'c1'", []).unwrap();

        let mem_src: Option<String> = conn
            .query_row("SELECT source_conversation_id FROM user_memories WHERE id = 'mem1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mem_src, None);
        let prop_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM memory_proposals WHERE id = 'mp1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(prop_count, 0);
        let task_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM conversation_tasks WHERE id = 't1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(task_count, 0);
        let step_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM conversation_task_steps WHERE id = 'ts1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(step_count, 0);
    }

    #[test]
    fn migration_0020_adds_style_packs_and_project_style_override() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        for (i, sql) in MIGRATIONS.iter().take(19).enumerate() {
            let toggle = sql.contains("-- requires-foreign-keys-off");
            if toggle {
                conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
            }
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", (i + 1) as i64)
                .unwrap();
            tx.commit().unwrap();
            if toggle {
                conn.pragma_update(None, "foreign_keys", "ON").unwrap();
            }
        }
        conn.execute(
            "INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at)
             VALUES ('p-style', 'Legacy Project', 'desc', 'folder', 0, 100, 100)",
            [],
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);

        let override_json: Option<String> = conn
            .query_row(
                "SELECT style_override_json FROM projects WHERE id = 'p-style'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(override_json, None);

        conn.execute(
            "INSERT INTO style_packs (id, name, description, config_json, created_at, updated_at)
             VALUES ('sp-1', '周报模式', '简洁正式', '{\"languageStyle\":\"professional\"}', 200, 200)",
            [],
        )
        .unwrap();
        let pack_name: String = conn
            .query_row("SELECT name FROM style_packs WHERE id = 'sp-1'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(pack_name, "周报模式");

        let fk_violations: i64 = conn
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .query_map([], |_| Ok(1i64))
            .unwrap()
            .count() as i64;
        assert_eq!(fk_violations, 0);
    }

    #[test]
    fn migration_0022_adds_conversation_archive_columns_and_preserves_rows() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        for (i, sql) in MIGRATIONS.iter().take(21).enumerate() {
            let toggle = sql.contains("-- requires-foreign-keys-off");
            if toggle {
                conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
            }
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", (i + 1) as i64)
                .unwrap();
            tx.commit().unwrap();
            if toggle {
                conn.pragma_update(None, "foreign_keys", "ON").unwrap();
            }
        }
        conn.execute(
            "INSERT INTO conversations (id, title, created_at, updated_at)
             VALUES ('c-legacy', 'Old chat', 100, 200)",
            [],
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);

        let (archived, archived_at): (i64, Option<i64>) = conn
            .query_row(
                "SELECT archived, archived_at FROM conversations WHERE id = 'c-legacy'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(archived, 0);
        assert_eq!(archived_at, None);

        // CHECK constraint rejects values outside 0/1.
        assert!(conn
            .execute(
                "UPDATE conversations SET archived = 2 WHERE id = 'c-legacy'",
                [],
            )
            .is_err());

        conn.execute(
            "UPDATE conversations SET archived = 1, archived_at = 999 WHERE id = 'c-legacy'",
            [],
        )
        .unwrap();
        let (archived2, archived_at2): (i64, Option<i64>) = conn
            .query_row(
                "SELECT archived, archived_at FROM conversations WHERE id = 'c-legacy'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(archived2, 1);
        assert_eq!(archived_at2, Some(999));
    }

    #[test]
    fn group4_legacy_db_0021_and_0022_upgrade_to_0030_preserves_data_and_is_idempotent() {
        let dir = std::env::temp_dir().join(format!(
            "musecanvas-legacy-mig-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        for base_version in [21usize, 22usize] {
            let db_path = dir.join(format!("legacy_v{base_version}.db"));
            {
                let mut conn = Connection::open(&db_path).unwrap();
                conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")
                    .unwrap();
                for (i, sql) in MIGRATIONS.iter().take(base_version).enumerate() {
                    let toggle = sql.contains("-- requires-foreign-keys-off");
                    if toggle {
                        conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
                    }
                    let tx = conn.transaction().unwrap();
                    tx.execute_batch(sql).unwrap();
                    tx.pragma_update(None, "user_version", (i + 1) as i64)
                        .unwrap();
                    tx.commit().unwrap();
                    if toggle {
                        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
                    }
                }
                // Populate real legacy entities before upgrade: provider, model, project, conversation,
                // message, artifact + version with sha256, and zero default-model injection.
                conn.execute(
                    "INSERT INTO providers (id, preset_id, name, protocol, base_url, enabled, created_at)
                     VALUES ('prov-leg', 'openai', 'Legacy Provider', 'openai-chat', 'https://api.example.invalid/v1', 1, 100)",
                    [],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO models (id, provider_id, remote_id, name, config)
                     VALUES ('mod-leg', 'prov-leg', 'gpt-legacy', 'Legacy Model', '{}')",
                    [],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO projects (id, name, description, created_at, updated_at)
                     VALUES ('proj-leg', '历史创作项目', '保留数据测试', 100, 100)",
                    [],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO conversations (id, title, project_id, created_at, updated_at)
                     VALUES ('conv-leg', '历史会话', 'proj-leg', 100, 200)",
                    [],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO messages (id, conversation_id, role, content, status, created_at)
                     VALUES ('msg-leg', 'conv-leg', 'user', '请保留这段历史对话', 'done', 150)",
                    [],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
                     VALUES ('art-leg', 'conv-leg', 'markdown', '历史策划案', 'ver-leg-1', 160, 160)",
                    [],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO artifact_versions (id, artifact_id, source, content, sha256, created_at)
                     VALUES ('ver-leg-1', 'art-leg', 'user', '# 历史正文', 'sha256-legacy-preserved', 160)",
                    [],
                )
                .unwrap();
                if base_version >= 22 {
                    conn.execute(
                        "UPDATE conversations SET archived = 1, archived_at = 250 WHERE id = 'conv-leg'",
                        [],
                    )
                    .unwrap();
                }
            }

            // First open: upgrades 0021/0022 -> 0030
            let conn1 = open(&db_path).unwrap();
            assert_eq!(schema_version(&conn1).unwrap(), MIGRATIONS.len() as i64);
            let integrity: String = conn1
                .query_row("PRAGMA integrity_check", [], |r| r.get(0))
                .unwrap();
            assert_eq!(integrity, "ok");
            let fk_errors: i64 = conn1
                .prepare("PRAGMA foreign_key_check")
                .unwrap()
                .query_map([], |_| Ok(1i64))
                .unwrap()
                .count() as i64;
            assert_eq!(fk_errors, 0);

            // Verify legacy rows, sha256, archive bit, and new 0023-0030 defaults preserved
            let (title, sha, content): (String, String, String) = conn1
                .query_row(
                    "SELECT a.title, v.sha256, v.content
                     FROM artifacts a JOIN artifact_versions v ON v.id = a.current_version_id
                     WHERE a.id = 'art-leg'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(title, "历史策划案");
            assert_eq!(sha, "sha256-legacy-preserved");
            assert_eq!(content, "# 历史正文");

            let archived: i64 = conn1
                .query_row(
                    "SELECT archived FROM conversations WHERE id = 'conv-leg'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(archived, if base_version >= 22 { 1 } else { 0 });

            // Verify strict_offline default is not enabled in settings and key 0023..0030 tables exist
            let strict_offline_setting: Option<String> = conn1
                .query_row(
                    "SELECT value FROM settings WHERE key = 'strict_offline'",
                    [],
                    |r| r.get(0),
                )
                .ok();
            assert_ne!(strict_offline_setting.as_deref(), Some("true"));

            for tbl in [
                "outbound_audit_logs",
                "project_brands",
                "project_boards",
                "project_workflows",
            ] {
                let exists: i64 = conn1
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                        [tbl],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(exists, 1, "expected migrated table {tbl} to exist");
            }
            for removed_tbl in ["smart_filters", "sync_projects", "sync_cursors", "sync_tombstones"] {
                let exists: i64 = conn1
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                        [removed_tbl],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(exists, 0, "expected removed table {removed_tbl} to not exist");
            }
            drop(conn1);

            // Second open: must be strictly idempotent
            let conn2 = open(&db_path).unwrap();
            assert_eq!(schema_version(&conn2).unwrap(), MIGRATIONS.len() as i64);
            let msg_body: String = conn2
                .query_row("SELECT content FROM messages WHERE id = 'msg-leg'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(msg_body, "请保留这段历史对话");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn group4_migration_failure_rolls_back_atomically_without_corrupting_old_data() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        for (i, sql) in MIGRATIONS.iter().take(22).enumerate() {
            let toggle = sql.contains("-- requires-foreign-keys-off");
            if toggle {
                conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
            }
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", (i + 1) as i64)
                .unwrap();
            tx.commit().unwrap();
            if toggle {
                conn.pragma_update(None, "foreign_keys", "ON").unwrap();
            }
        }
        conn.execute(
            "INSERT INTO conversations (id, title, created_at, updated_at) VALUES ('c-rollback', '不可损坏会话', 1, 1)",
            [],
        )
        .unwrap();

        // Pre-create a conflicting column in artifact_versions so migration 0024 fails mid-flight
        conn.execute_batch("ALTER TABLE artifact_versions ADD COLUMN label TEXT;")
            .unwrap();
        let err = migrate(&mut conn);
        assert!(err.is_err(), "duplicate column must fail migration 0024");

        // Verify transaction rolled back cleanly: migration 0023 succeeded (v23), 0024 rolled back, old row intact
        assert_eq!(schema_version(&conn).unwrap(), 23);
        let title: String = conn
            .query_row(
                "SELECT title FROM conversations WHERE id = 'c-rollback'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(title, "不可损坏会话");
    }

    #[test]
    fn migration_0033_removes_cross_device_sync_tables_and_settings() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        for (i, sql) in MIGRATIONS.iter().take(32).enumerate() {
            let toggle = sql.contains("-- requires-foreign-keys-off");
            if toggle {
                conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
            }
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", (i + 1) as i64)
                .unwrap();
            tx.commit().unwrap();
            if toggle {
                conn.pragma_update(None, "foreign_keys", "ON").unwrap();
            }
        }
        conn.execute(
            "INSERT INTO projects (id, name, created_at, updated_at) VALUES ('p-sync', '项目', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sync_projects (project_id, enabled, selected_versions_json, include_assets, include_board, updated_at)
             VALUES ('p-sync', 1, '[]', 1, 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sync_cursors (endpoint, cursor, updated_at) VALUES ('https://sync.example', 'cur-1', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sync_tombstones (id, project_id, object_id, deleted_at, remote_confirmed, receipt_id)
             VALUES ('t-1', 'p-sync', 'obj-1', 1, 1, 'rec-1')",
            [],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT OR REPLACE INTO settings (key, value) VALUES
             ('sync.enabled', 'true'),
             ('sync.endpoint', 'https://sync.example'),
             ('sync.paired_device_id', 'dev-1'),
             ('theme', 'dark');",
        )
        .unwrap();

        migrate(&mut conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), MIGRATIONS.len() as i64);

        for tbl in ["sync_projects", "sync_cursors", "sync_tombstones"] {
            let exists: i64 = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                    [tbl],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(exists, 0, "table {tbl} should be dropped");
        }
        let sync_keys: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM settings WHERE key IN ('sync.enabled', 'sync.endpoint', 'sync.paired_device_id')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sync_keys, 0);
        let theme: String = conn
            .query_row("SELECT value FROM settings WHERE key = 'theme'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(theme, "dark");
    }
}
