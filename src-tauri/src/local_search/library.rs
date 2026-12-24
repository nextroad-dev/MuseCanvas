//! Artifact library listing and explicit cross-session/cross-project copying.

use crate::contract::{
    AppError, AppResult, ArtifactCopyResult, ArtifactType, LibraryArtifactItem, LibraryListQuery,
    LibraryListResult, SearchScope,
};
use crate::local_search::index::upsert_artifact;
use crate::local_search::probe::escape_like_literal;
use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter, Connection};
use std::path::Path;
use std::str::FromStr;

const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 100;

/// Lists current artifacts across All / Project / Conversation scopes with filtering & pagination.
pub fn list_artifacts(
    conn: &Connection,
    query: &LibraryListQuery,
) -> AppResult<LibraryListResult> {
    let mut clauses = vec!["c.deleted_at IS NULL".to_owned()];
    let mut params = Vec::new();

    match query.scope {
        SearchScope::Project => {
            let pid = query
                .project_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::invalid("projectId is required for project scope"))?;
            clauses.push("c.project_id = ?".to_owned());
            params.push(SqlValue::Text(pid.to_owned()));
        }
        SearchScope::Conversation => {
            let cid = query
                .conversation_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AppError::invalid("conversationId is required for conversation scope")
                })?;
            clauses.push("a.conversation_id = ?".to_owned());
            params.push(SqlValue::Text(cid.to_owned()));
        }
        SearchScope::All => {}
    }

    if let Some(art_type) = query.artifact_type {
        clauses.push("a.type = ?".to_owned());
        params.push(SqlValue::Text(art_type.as_str().to_owned()));
    }
    if let Some(from) = query.from_ms {
        clauses.push("a.updated_at >= ?".to_owned());
        params.push(SqlValue::Integer(from));
    }
    if let Some(to) = query.to_ms {
        clauses.push("a.updated_at <= ?".to_owned());
        params.push(SqlValue::Integer(to));
    }
    if let Some(raw_q) = query.query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let pat = format!("%{}%", escape_like_literal(raw_q));
        clauses.push(
            "(a.title LIKE ? ESCAPE '\\' OR c.title LIKE ? ESCAPE '\\' OR COALESCE(p.name, '') LIKE ? ESCAPE '\\')"
                .to_owned(),
        );
        params.push(SqlValue::Text(pat.clone()));
        params.push(SqlValue::Text(pat.clone()));
        params.push(SqlValue::Text(pat));
    }

    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    let count_sql = format!(
        "SELECT COUNT(*)
         FROM artifacts a
         JOIN conversations c ON c.id = a.conversation_id
         LEFT JOIN projects p ON p.id = c.project_id
         {where_sql}"
    );
    let total: i64 = conn.query_row(&count_sql, params_from_iter(params.iter()), |r| r.get(0))?;

    let limit = query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT) as usize;
    let offset = query.offset.unwrap_or(0) as usize;
    let mut page_params = params;
    page_params.push(SqlValue::Integer((limit + 1) as i64));
    page_params.push(SqlValue::Integer(offset as i64));

    let sql = format!(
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
         {where_sql}
         ORDER BY a.updated_at DESC, a.id ASC
         LIMIT ? OFFSET ?"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut items: Vec<LibraryArtifactItem> = stmt
        .query_map(params_from_iter(page_params.iter()), |row| {
            let art_type_str: String = row.get(5)?;
            let art_type = ArtifactType::from_str(&art_type_str).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    5,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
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
        })?
        .collect::<rusqlite::Result<_>>()?;
    let has_more = items.len() > limit;
    if has_more {
        items.truncate(limit);
    }

    Ok(LibraryListResult {
        items,
        total: u64::try_from(total.max(0)).unwrap_or(0),
        has_more,
    })
}

/// Explicitly copies an artifact (or specific historical version) into `target_conversation_id`.
///
/// Guarantees:
/// - Creates an independent NEW artifact ID + v1 in `target_conversation_id`.
/// - Persists `copied_from_artifact_id`, `copied_from_version_id`, and `copied_from_conversation_id`
///   without cascading FKs so later edits or deletion of the original never affect the copy.
/// - Leaves the original artifact and version completely untouched.
/// - Indexes the new artifact immediately in `local_search`.
pub fn copy_artifact_to_conversation(
    conn: &Connection,
    data_dir: &Path,
    source_artifact_id: &str,
    source_version_id: Option<&str>,
    target_conversation_id: &str,
) -> AppResult<ArtifactCopyResult> {
    // Verify target conversation exists up front.
    crate::repo::conversation::get(conn, target_conversation_id)?;
    // Read & verify integrity hash of the exact source version.
    let source_doc =
        crate::repo::artifact::read(conn, data_dir, source_artifact_id, source_version_id)?;
    let summary = format!("复制自 v{}", source_doc.version_number);

    let created = if source_doc.r#type == crate::contract::ArtifactType::WebApp {
        crate::repo::artifact::copy_imported_webapp(conn, data_dir, &source_doc.id,
            &source_doc.version_id, target_conversation_id)?
    } else { crate::repo::artifact::create_with_summary(
        conn,
        data_dir,
        target_conversation_id,
        source_doc.r#type,
        &source_doc.title,
        &source_doc.content,
        source_doc.language.as_deref(),
        "user",
        Some(&summary),
        None,
        None,
        None,
        None,
    )? };

    let finalize = (|| -> AppResult<()> {
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE artifact_versions
             SET copied_from_artifact_id = ?1,
                 copied_from_version_id = ?2,
                 copied_from_conversation_id = ?3
             WHERE id = ?4",
            params![
                source_doc.id,
                source_doc.version_id,
                source_doc.conversation_id,
                created.version_id,
            ],
        )?;

        // Copy retained source citation bindings from the exact source version so provenance stays traceable.
        let copied_sources: Vec<(String, String, String, Option<i64>, Option<String>, String, i64)> = {
            let mut stmt = tx.prepare(
                "SELECT source_id, local_label, label_group, position, anchor_json, verification_status, created_at
                 FROM artifact_version_sources
                 WHERE version_id = ?1",
            )?;
            let rows = stmt.query_map([&source_doc.version_id], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (src_id, label, group, pos, anchor, status, created_at) in copied_sources {
            let binding_id = crate::repo::new_id();
            tx.execute(
                "INSERT INTO artifact_version_sources
                 (id, artifact_id, version_id, source_id, local_label, label_group, position, anchor_json, verification_status, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    binding_id,
                    created.id,
                    created.version_id,
                    src_id,
                    label,
                    group,
                    pos,
                    anchor,
                    status,
                    created_at
                ],
            )?;
        }

        upsert_artifact(&tx, data_dir, &created.id)?;
        tx.commit()?;
        Ok(())
    })();

    if let Err(err) = finalize {
        // Compensate so no orphan v1 without `copied_from_*` provenance or source bindings survives.
        let file_rel: Option<String> = conn
            .query_row(
                "SELECT file_path FROM artifact_versions WHERE id = ?1",
                [&created.version_id],
                |r| r.get(0),
            )
            .ok()
            .flatten();
        let _ = conn.execute("DELETE FROM artifacts WHERE id = ?1", [&created.id]);
        let _ = crate::local_search::index::delete_artifact(conn, &created.id);
        if let Some(rel) = file_rel {
            let rel_path = Path::new(&rel);
            if !rel_path.is_absolute()
                && rel_path.components().count() == 2
                && rel_path.components().next()
                    == Some(std::path::Component::Normal("artifacts".as_ref()))
            {
                if let (Ok(root), Ok(resolved)) = (
                    std::fs::canonicalize(data_dir),
                    std::fs::canonicalize(data_dir.join(rel_path)),
                ) {
                    if resolved.starts_with(&root) {
                        let _ = std::fs::remove_file(resolved);
                    }
                }
            }
        }
        return Err(err);
    }

    Ok(ArtifactCopyResult {
        artifact: created,
        copied_from_artifact_id: source_doc.id,
        copied_from_version_id: source_doc.version_id,
        copied_from_conversation_id: source_doc.conversation_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{ArtifactDocument, ErrorKind};
    use crate::projects;
    use crate::repo::{artifact, conversation, test_conn};
    use rusqlite::params;
    use std::path::{Path, PathBuf};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(label: &str) -> Self {
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join("tmp")
                .join(format!(
                    "musecanvas-library-{label}-{}",
                    crate::repo::new_id()
                ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn create_artifact(
        conn: &Connection,
        data_dir: &Path,
        conversation_id: &str,
        artifact_type: ArtifactType,
        title: &str,
        content: &str,
        language: Option<&str>,
    ) -> ArtifactDocument {
        artifact::create(
            conn,
            data_dir,
            conversation_id,
            artifact_type,
            title,
            content,
            language,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap()
    }

    fn insert_source_binding(
        conn: &Connection,
        binding_id: &str,
        source_snapshot_id: &str,
        artifact_id: &str,
        version_id: &str,
    ) {
        conn.execute(
            "INSERT INTO source_snapshots
             (id, kind, title, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
             VALUES (?1, 'manual', '测试来源', 100, '摘要', 'manualEntry', 1, 100)",
            [source_snapshot_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact_version_sources
             (id, artifact_id, version_id, source_id, local_label, label_group, position, anchor_json, verification_status, created_at)
             VALUES (?1, ?2, ?3, ?4, 'A1', 'manual', 2, '{\"page\":1}', 'unverified', 123)",
            params![binding_id, artifact_id, version_id, source_snapshot_id],
        )
        .unwrap();
    }

    fn artifact_files(data_dir: &Path) -> Vec<String> {
        std::fs::read_dir(data_dir.join("artifacts"))
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn list_artifacts_validates_scope_and_returns_empty_for_unmatched_scope() {
        let conn = test_conn();
        let empty = list_artifacts(&conn, &LibraryListQuery::default()).unwrap();
        assert!(empty.items.is_empty());
        assert_eq!(empty.total, 0);
        assert!(!empty.has_more);

        for project_id in [None, Some(String::new()), Some("   ".to_owned())] {
            let err = list_artifacts(
                &conn,
                &LibraryListQuery {
                    scope: SearchScope::Project,
                    project_id,
                    ..Default::default()
                },
            )
            .unwrap_err();
            assert_eq!(err.kind, ErrorKind::Invalid);
            assert!(err.message.contains("projectId is required"));
        }
        for conversation_id in [None, Some(String::new()), Some("\t".to_owned())] {
            let err = list_artifacts(
                &conn,
                &LibraryListQuery {
                    scope: SearchScope::Conversation,
                    conversation_id,
                    ..Default::default()
                },
            )
            .unwrap_err();
            assert_eq!(err.kind, ErrorKind::Invalid);
            assert!(err.message.contains("conversationId is required"));
        }

        let missing_project = list_artifacts(
            &conn,
            &LibraryListQuery {
                scope: SearchScope::Project,
                project_id: Some("missing-project".to_owned()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(missing_project.items.is_empty());
        assert_eq!(missing_project.total, 0);

        let missing_conversation = list_artifacts(
            &conn,
            &LibraryListQuery {
                scope: SearchScope::Conversation,
                conversation_id: Some("missing-conversation".to_owned()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(missing_conversation.items.is_empty());
        assert_eq!(missing_conversation.total, 0);
    }

    #[test]
    fn list_artifacts_filters_sorts_paginates_and_escapes_like_queries() {
        let conn = test_conn();
        let dir = TestDir::new("list");
        let p1 = projects::repo::create(&conn, "阿尔法项目", None, None).unwrap();
        let p2 = projects::repo::create(&conn, "贝塔项目", None, None).unwrap();
        let conv1 = conversation::create(&conn, "一号会话").unwrap();
        let conv2 = conversation::create(&conn, "二号会话").unwrap();
        let conv3 = conversation::create(&conn, "三号会话").unwrap();
        projects::repo::move_conversation(&conn, &conv1.id, Some(&p1.id)).unwrap();
        projects::repo::move_conversation(&conn, &conv2.id, Some(&p2.id)).unwrap();

        let a1 = create_artifact(
            &conn,
            dir.path(),
            &conv1.id,
            ArtifactType::Markdown,
            "季度财务报告",
            "# v1",
            None,
        );
        let a1_v2 = artifact::update_with_options(
            &conn,
            dir.path(),
            &a1.id,
            &a1.version_id,
            "# v2",
            Some("季度财务报告（终稿）"),
            "user",
            Some("更新到终稿"),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let a2 = create_artifact(
            &conn,
            dir.path(),
            &conv1.id,
            ArtifactType::Code,
            "数据脚本",
            "print(1)",
            Some("py"),
        );
        let a3 = create_artifact(
            &conn,
            dir.path(),
            &conv2.id,
            ArtifactType::Markdown,
            "研发代码",
            "# dev",
            None,
        );
        let a4 = create_artifact(
            &conn,
            dir.path(),
            &conv3.id,
            ArtifactType::Markdown,
            "季度总结",
            "# summary",
            None,
        );
        let a5 = create_artifact(
            &conn,
            dir.path(),
            &conv3.id,
            ArtifactType::Markdown,
            "100%_完成",
            "# literal",
            None,
        );
        for (artifact_id, updated_at) in [
            (&a1.id, 1_000i64),
            (&a2.id, 2_000),
            (&a3.id, 3_000),
            (&a4.id, 4_000),
            (&a5.id, 5_000),
        ] {
            conn.execute(
                "UPDATE artifacts SET updated_at = ?1 WHERE id = ?2",
                params![updated_at, artifact_id],
            )
            .unwrap();
        }

        let all = list_artifacts(&conn, &LibraryListQuery::default()).unwrap();
        assert_eq!(all.total, 5);
        assert!(!all.has_more);
        let ids: Vec<&str> = all
            .items
            .iter()
            .map(|item| item.artifact_id.as_str())
            .collect();
        assert_eq!(
            ids,
            vec![
                a5.id.as_str(),
                a4.id.as_str(),
                a3.id.as_str(),
                a2.id.as_str(),
                a1.id.as_str()
            ]
        );
        let newest = &all.items[0];
        assert_eq!(newest.conversation_title, "三号会话");
        assert_eq!(newest.project_id, None);
        assert_eq!(newest.project_name, None);
        assert_eq!(newest.r#type, ArtifactType::Markdown);
        assert_eq!(newest.version_count, 1);
        assert_eq!(newest.copied_from_artifact_id, None);
        assert_eq!(newest.copied_from_version_id, None);

        let a1_item = all
            .items
            .iter()
            .find(|item| item.artifact_id == a1.id)
            .unwrap();
        assert_eq!(a1_item.title, "季度财务报告（终稿）");
        assert_eq!(a1_item.conversation_title, "一号会话");
        assert_eq!(a1_item.project_id.as_deref(), Some(p1.id.as_str()));
        assert_eq!(a1_item.project_name.as_deref(), Some("阿尔法项目"));
        assert_eq!(a1_item.current_version_id, a1_v2.version_id);
        assert_eq!(a1_item.version_count, 2);
        assert_eq!(a1_item.updated_at, 1_000);

        // Pagination and clamping.
        let page1 = list_artifacts(
            &conn,
            &LibraryListQuery {
                limit: Some(2),
                offset: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(page1.total, 5);
        assert!(page1.has_more);
        assert_eq!(
            page1
                .items
                .iter()
                .map(|i| i.artifact_id.as_str())
                .collect::<Vec<_>>(),
            vec![a5.id.as_str(), a4.id.as_str()]
        );
        let page2 = list_artifacts(
            &conn,
            &LibraryListQuery {
                limit: Some(2),
                offset: Some(2),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(page2.total, 5);
        assert!(page2.has_more);
        assert_eq!(
            page2
                .items
                .iter()
                .map(|i| i.artifact_id.as_str())
                .collect::<Vec<_>>(),
            vec![a3.id.as_str(), a2.id.as_str()]
        );
        let page3 = list_artifacts(
            &conn,
            &LibraryListQuery {
                limit: Some(2),
                offset: Some(4),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(page3.total, 5);
        assert!(!page3.has_more);
        assert_eq!(page3.items.len(), 1);
        assert_eq!(page3.items[0].artifact_id, a1.id);

        let beyond = list_artifacts(
            &conn,
            &LibraryListQuery {
                offset: Some(10),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(beyond.total, 5);
        assert!(beyond.items.is_empty());
        assert!(!beyond.has_more);

        let clamped_min = list_artifacts(
            &conn,
            &LibraryListQuery {
                limit: Some(0),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(clamped_min.items.len(), 1);
        assert!(clamped_min.has_more);

        let clamped_max = list_artifacts(
            &conn,
            &LibraryListQuery {
                limit: Some(500),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(clamped_max.items.len(), 5);
        assert!(!clamped_max.has_more);

        // Scope filters.
        let project_items = list_artifacts(
            &conn,
            &LibraryListQuery {
                scope: SearchScope::Project,
                project_id: Some(p1.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(project_items.total, 2);
        assert_eq!(
            project_items
                .items
                .iter()
                .map(|i| i.artifact_id.as_str())
                .collect::<Vec<_>>(),
            vec![a2.id.as_str(), a1.id.as_str()]
        );
        assert!(project_items
            .items
            .iter()
            .all(|i| i.project_id.as_deref() == Some(p1.id.as_str())));

        let conversation_items = list_artifacts(
            &conn,
            &LibraryListQuery {
                scope: SearchScope::Conversation,
                conversation_id: Some(conv2.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(conversation_items.total, 1);
        assert_eq!(conversation_items.items[0].artifact_id, a3.id);
        assert_eq!(
            conversation_items.items[0].project_name.as_deref(),
            Some("贝塔项目")
        );

        // Artifact type and updated-at range filters.
        let code_items = list_artifacts(
            &conn,
            &LibraryListQuery {
                artifact_type: Some(ArtifactType::Code),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(code_items.total, 1);
        assert_eq!(code_items.items[0].artifact_id, a2.id);

        let ranged = list_artifacts(
            &conn,
            &LibraryListQuery {
                from_ms: Some(2_000),
                to_ms: Some(3_000),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(ranged.total, 2);
        assert_eq!(
            ranged
                .items
                .iter()
                .map(|i| i.artifact_id.as_str())
                .collect::<Vec<_>>(),
            vec![a3.id.as_str(), a2.id.as_str()]
        );
        let from_only = list_artifacts(
            &conn,
            &LibraryListQuery {
                from_ms: Some(4_500),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(from_only.total, 1);
        assert_eq!(from_only.items[0].artifact_id, a5.id);
        let to_only = list_artifacts(
            &conn,
            &LibraryListQuery {
                to_ms: Some(1_500),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(to_only.total, 1);
        assert_eq!(to_only.items[0].artifact_id, a1.id);

        // LIKE query matches artifact title, conversation title, and project name (trimmed).
        let title_query = list_artifacts(
            &conn,
            &LibraryListQuery {
                query: Some("  季度  ".to_owned()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(title_query.total, 2);
        assert_eq!(
            title_query
                .items
                .iter()
                .map(|i| i.artifact_id.as_str())
                .collect::<Vec<_>>(),
            vec![a4.id.as_str(), a1.id.as_str()]
        );
        let project_query = list_artifacts(
            &conn,
            &LibraryListQuery {
                query: Some("贝塔".to_owned()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(project_query.total, 1);
        assert_eq!(project_query.items[0].artifact_id, a3.id);
        let conversation_query = list_artifacts(
            &conn,
            &LibraryListQuery {
                query: Some("二号".to_owned()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(conversation_query.total, 1);
        assert_eq!(conversation_query.items[0].artifact_id, a3.id);

        // Literal `%` and `_` are escaped instead of acting as SQL wildcards.
        let a6 = create_artifact(
            &conn,
            dir.path(),
            &conv3.id,
            ArtifactType::Markdown,
            "100XY",
            "# no literal",
            None,
        );
        conn.execute(
            "UPDATE artifacts SET updated_at = 6000 WHERE id = ?1",
            [&a6.id],
        )
        .unwrap();
        let percent_query = list_artifacts(
            &conn,
            &LibraryListQuery {
                query: Some("100%_".to_owned()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(percent_query.total, 1);
        assert_eq!(percent_query.items[0].artifact_id, a5.id);
        let plain_query = list_artifacts(
            &conn,
            &LibraryListQuery {
                query: Some("100".to_owned()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(plain_query.total, 2);
        let no_match = list_artifacts(
            &conn,
            &LibraryListQuery {
                query: Some("不存在的关键词".to_owned()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(no_match.total, 0);
        assert!(no_match.items.is_empty());
        let blank_query = list_artifacts(
            &conn,
            &LibraryListQuery {
                query: Some("   ".to_owned()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(blank_query.total, 6);
        assert_eq!(blank_query.items.len(), 6);

        // Explicitly copied artifact surfaces provenance columns in library listings.
        let copied = copy_artifact_to_conversation(
            &conn,
            dir.path(),
            &a1.id,
            Some(&a1_v2.version_id),
            &conv2.id,
        )
        .unwrap();
        let conv2_after = list_artifacts(
            &conn,
            &LibraryListQuery {
                scope: SearchScope::Conversation,
                conversation_id: Some(conv2.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(conv2_after.total, 2);
        let copied_item = conv2_after
            .items
            .iter()
            .find(|item| item.artifact_id == copied.artifact.id)
            .unwrap();
        assert_eq!(copied_item.version_count, 1);
        assert_eq!(copied_item.copied_from_artifact_id.as_deref(), Some(a1.id.as_str()));
        assert_eq!(
            copied_item.copied_from_version_id.as_deref(),
            Some(a1_v2.version_id.as_str())
        );
    }

    #[test]
    fn copy_artifact_handles_missing_records_copies_selected_or_current_version_and_sources() {
        let conn = test_conn();
        let dir = TestDir::new("copy");
        let conv_a = conversation::create(&conn, "源会话").unwrap();
        let conv_b = conversation::create(&conn, "目标会话").unwrap();

        let source = create_artifact(
            &conn,
            dir.path(),
            &conv_a.id,
            ArtifactType::Markdown,
            "源作品",
            "v1 body",
            Some("md"),
        );
        insert_source_binding(
            &conn,
            "bind-src-1",
            "snap-copy-1",
            &source.id,
            &source.version_id,
        );
        let v2 = artifact::update_with_options(
            &conn,
            dir.path(),
            &source.id,
            &source.version_id,
            "v2 body",
            Some("源作品 v2"),
            "user",
            Some("second version"),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();

        // Missing target conversation / missing artifact / missing historical version all fail.
        let missing_target =
            copy_artifact_to_conversation(&conn, dir.path(), &source.id, None, "missing-conv")
                .unwrap_err();
        assert_eq!(missing_target.kind, ErrorKind::NotFound);
        let missing_source = copy_artifact_to_conversation(
            &conn,
            dir.path(),
            "missing-artifact",
            None,
            &conv_b.id,
        )
        .unwrap_err();
        assert_eq!(missing_source.kind, ErrorKind::NotFound);
        let missing_version = copy_artifact_to_conversation(
            &conn,
            dir.path(),
            &source.id,
            Some("missing-version"),
            &conv_b.id,
        )
        .unwrap_err();
        assert_eq!(missing_version.kind, ErrorKind::NotFound);

        // Copy explicit historical version v1: content/title come from v1, provenance from exact source.
        let copied_v1 = copy_artifact_to_conversation(
            &conn,
            dir.path(),
            &source.id,
            Some(&source.version_id),
            &conv_b.id,
        )
        .unwrap();
        assert_ne!(copied_v1.artifact.id, source.id);
        assert_eq!(copied_v1.artifact.conversation_id, conv_b.id);
        assert_eq!(copied_v1.artifact.version_number, 1);
        assert_eq!(copied_v1.artifact.title, "源作品");
        assert_eq!(copied_v1.artifact.content, "v1 body");
        assert_eq!(copied_v1.artifact.language.as_deref(), Some("md"));
        assert_eq!(
            copied_v1.artifact.change_summary.as_deref(),
            Some("复制自 v1")
        );
        assert_eq!(copied_v1.copied_from_artifact_id, source.id);
        assert_eq!(copied_v1.copied_from_version_id, source.version_id);
        assert_eq!(copied_v1.copied_from_conversation_id, conv_a.id);

        let provenance: (Option<String>, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT copied_from_artifact_id, copied_from_version_id, copied_from_conversation_id
                 FROM artifact_versions WHERE id = ?1",
                [&copied_v1.artifact.version_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            provenance,
            (
                Some(source.id.clone()),
                Some(source.version_id.clone()),
                Some(conv_a.id.clone())
            )
        );

        // Retained source citations are cloned onto the new version with fresh binding ids.
        let bindings: Vec<(
            String,
            String,
            String,
            String,
            Option<i64>,
            Option<String>,
            String,
            i64,
        )> = {
            let mut stmt = conn
                .prepare(
                    "SELECT id, artifact_id, version_id, source_id, position, anchor_json,
                            verification_status, created_at
                     FROM artifact_version_sources WHERE version_id = ?1",
                )
                .unwrap();
            let rows = stmt
                .query_map([&copied_v1.artifact.version_id], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                    ))
                })
                .unwrap();
            rows.collect::<rusqlite::Result<_>>().unwrap()
        };
        assert_eq!(bindings.len(), 1);
        let (binding_id, artifact_id, version_id, source_id, position, anchor, status, created_at) =
            &bindings[0];
        assert_ne!(binding_id, "bind-src-1");
        assert_eq!(artifact_id, &copied_v1.artifact.id);
        assert_eq!(version_id, &copied_v1.artifact.version_id);
        assert_eq!(source_id, "snap-copy-1");
        assert_eq!(*position, Some(2));
        assert_eq!(anchor.as_deref(), Some("{\"page\":1}"));
        assert_eq!(status, "unverified");
        assert_eq!(*created_at, 123);

        // New artifact is indexed immediately in local search metadata.
        let indexed: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM search_index_entries
                 WHERE entity_kind = 'artifact' AND entity_id = ?1",
                [&copied_v1.artifact.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(indexed, 1);

        // Original artifact/version and its binding remain untouched.
        let original = artifact::read(&conn, dir.path(), &source.id, None).unwrap();
        assert_eq!(original.version_id, v2.version_id);
        assert_eq!(original.title, "源作品 v2");
        assert_eq!(original.content, "v2 body");
        let original_binding_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM artifact_version_sources WHERE id = 'bind-src-1' AND version_id = ?1",
                [&source.version_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(original_binding_count, 1);

        // Omitting source_version_id copies the current version.
        let copied_current =
            copy_artifact_to_conversation(&conn, dir.path(), &source.id, None, &conv_b.id).unwrap();
        assert_ne!(copied_current.artifact.id, copied_v1.artifact.id);
        assert_eq!(copied_current.artifact.title, "源作品 v2");
        assert_eq!(copied_current.artifact.content, "v2 body");
        assert_eq!(
            copied_current.artifact.change_summary.as_deref(),
            Some("复制自 v2")
        );
        assert_eq!(copied_current.copied_from_version_id, v2.version_id);
    }

    #[test]
    fn copy_failure_compensates_offloaded_file_and_leaves_no_orphans() {
        let conn = test_conn();
        let dir = TestDir::new("copy-rollback-file");
        let conv_a = conversation::create(&conn, "大文件源会话").unwrap();
        let conv_b = conversation::create(&conn, "大文件目标会话").unwrap();

        let large_content = "A".repeat(300 * 1024);
        let source = create_artifact(
            &conn,
            dir.path(),
            &conv_a.id,
            ArtifactType::Markdown,
            "大文件作品",
            &large_content,
            None,
        );
        assert_eq!(artifact_files(dir.path()).len(), 1);
        insert_source_binding(
            &conn,
            "bind-large-1",
            "snap-large-1",
            &source.id,
            &source.version_id,
        );
        conn.execute_batch(
            "CREATE TRIGGER fail_copy_binding BEFORE INSERT ON artifact_version_sources
             WHEN NEW.artifact_id != (SELECT artifact_id FROM artifact_version_sources WHERE id = 'bind-large-1')
             BEGIN
               SELECT RAISE(ABORT, 'simulated copy failure');
             END;",
        )
        .unwrap();

        let err = copy_artifact_to_conversation(
            &conn,
            dir.path(),
            &source.id,
            None,
            &conv_b.id,
        )
        .unwrap_err();
        assert!(err.message.contains("simulated copy failure"));

        let target_artifacts: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM artifacts WHERE conversation_id = ?1",
                [&conv_b.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(target_artifacts, 0);
        let target_index: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM search_index_entries WHERE conversation_id = ?1",
                [&conv_b.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(target_index, 0);
        // Only the source's offloaded content file remains; the orphan copy file was removed.
        assert_eq!(artifact_files(dir.path()).len(), 1);
    }

    #[test]
    fn list_artifacts_surfaces_corrupt_artifact_type_as_internal_error() {
        let conn = test_conn();
        let dir = TestDir::new("list-corrupt-type");
        let conv = conversation::create(&conn, "损坏类型会话").unwrap();
        let art = create_artifact(
            &conn,
            dir.path(),
            &conv.id,
            ArtifactType::Markdown,
            "正常作品",
            "# ok",
            None,
        );
        conn.execute_batch("PRAGMA ignore_check_constraints = ON;").unwrap();
        conn.execute("UPDATE artifacts SET type = 'bogusType' WHERE id = ?1", [&art.id])
            .unwrap();
        let err = list_artifacts(&conn, &LibraryListQuery::default()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        conn.execute_batch("PRAGMA ignore_check_constraints = OFF;").unwrap();
    }
}
