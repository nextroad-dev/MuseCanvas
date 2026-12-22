use super::*;
use crate::contract::{
    ArtifactType, LocalSearchQuery, MessageRole, MessageStatus, SearchEntityKind, SearchScope,
};
use crate::projects;
use crate::repo::{artifact, conversation, message, test_conn};
use rusqlite::params;
use std::path::PathBuf;
use std::time::Instant;
use tokio_util::sync::CancellationToken;

fn temp_dir(label: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("tmp")
        .join(format!("musecanvas-search-{label}-{}", crate::repo::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn cjk_english_mixed_symbols_and_short_term_fallback() {
    let data_dir = temp_dir("fixtures");
    let conn = test_conn();
    let cancel = CancellationToken::new();

    let conv = conversation::create(&conn, "混合检索夹具").unwrap();
    let m1 = message::insert(
        &conn,
        &conv.id,
        MessageRole::User,
        "第三季度EBITDA%同比增长12.5%，重点复盘华东渠道与C++引擎延迟优化。",
        MessageStatus::Done,
        None,
    )
    .unwrap();
    let m2 = message::insert(
        &conn,
        &conv.id,
        MessageRole::Assistant,
        "Release candidate v1.2-rc3 passes latency SLO; focus on gross margin.",
        MessageStatus::Done,
        None,
    )
    .unwrap();
    upsert_message(&conn, &m1.id).unwrap();
    upsert_message(&conn, &m2.id).unwrap();

    // 1-char and 2-char CJK short terms (must hit via bounded LIKE fallback even with trigram!)
    for q in ["复", "复盘", "渠道", "EBITDA%", "C++", "v1.2-rc3", "gross margin"] {
        let res = search(
            &conn,
            &data_dir,
            &LocalSearchQuery {
                query: q.to_owned(),
                scope: SearchScope::All,
                project_id: None,
                conversation_id: None,
                entity_kind: SearchEntityKind::All,
                artifact_type: None,
                include_historical_versions: false,
                from_ms: None,
                to_ms: None,
                limit: Some(20),
                offset: Some(0),
                search_id: None,
            },
            &cancel,
        )
        .unwrap();
        assert!(!res.cancelled);
        assert_eq!(res.hits.len(), 1, "expected 1 hit for query={q}");
    }

    // FTS5 special operator characters must never throw syntax errors.
    let weird = search(
        &conn,
        &data_dir,
        &LocalSearchQuery {
            query: r#""OR NEAR" 100%_test"#.to_owned(),
            scope: SearchScope::All,
            project_id: None,
            conversation_id: None,
            entity_kind: SearchEntityKind::All,
            artifact_type: None,
            include_historical_versions: false,
            from_ms: None,
            to_ms: None,
            limit: Some(20),
            offset: Some(0),
            search_id: None,
        },
        &cancel,
    )
    .unwrap();
    assert!(weird.hits.is_empty());

    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn excludes_secrets_diagnostics_and_unconfirmed_attachments() {
    let data_dir = temp_dir("privacy");
    let conn = test_conn();
    let cancel = CancellationToken::new();

    let conv = conversation::create(&conn, "隐私边界测试").unwrap();
    // Raw diagnostic error text in `messages.error` or `status='error'` must NEVER be indexed.
    let err_msg = message::insert(
        &conn,
        &conv.id,
        MessageRole::Assistant,
        "SECRET_DIAG_RAW_TRACE",
        MessageStatus::Error,
        None,
    )
    .unwrap();
    message::finish(
        &conn,
        &err_msg.id,
        MessageStatus::Error,
        None,
        Some(&crate::contract::AppError::invalid("SECRET_API_KEY_LEAK")),
    )
    .unwrap();
    // Unconfirmed asset name/content must NOT be indexed.
    conn.execute(
        "INSERT INTO assets (id, sha256, original_name, kind, mime, size_bytes, relative_path, parse_status, ref_count, confirmed, created_at, updated_at)
         VALUES ('ast-unconf', 'sha-unconf', 'UNCONFIRMED_SECRET.csv', 'csv', 'text/csv', 12, 'assets/sha-unconf.csv', 'parsed', 0, 0, 100, 100)",
        [],
    )
    .unwrap();

    rebuild_all(&conn, &data_dir, &cancel).unwrap();

    for needle in ["SECRET_DIAG_RAW_TRACE", "SECRET_API_KEY_LEAK", "UNCONFIRMED_SECRET"] {
        let res = search(
            &conn,
            &data_dir,
            &LocalSearchQuery {
                query: needle.to_owned(),
                scope: SearchScope::All,
                project_id: None,
                conversation_id: None,
                entity_kind: SearchEntityKind::All,
                artifact_type: None,
                include_historical_versions: true,
                from_ms: None,
                to_ms: None,
                limit: Some(10),
                offset: Some(0),
                search_id: None,
            },
            &cancel,
        )
        .unwrap();
        assert!(res.hits.is_empty(), "must never index {needle}");
    }

    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn project_isolation_historical_versions_and_independent_copy() {
    let data_dir = temp_dir("scope-copy");
    let conn = test_conn();
    let cancel = CancellationToken::new();

    let proj_a = projects::repo::create(&conn, "项目甲", None, None).unwrap();
    let proj_b = projects::repo::create(&conn, "项目乙", None, None).unwrap();
    let conv_a = conversation::create(&conn, "甲对话").unwrap();
    let conv_b = conversation::create(&conn, "乙对话").unwrap();
    projects::repo::move_conversation(&conn, &conv_a.id, Some(&proj_a.id)).unwrap();
    projects::repo::move_conversation(&conn, &conv_b.id, Some(&proj_b.id)).unwrap();

    let v1 = artifact::create(
        &conn,
        &data_dir,
        &conv_a.id,
        ArtifactType::Markdown,
        "季度复盘",
        "# 早期版本标记ALPHA_V1\n甲项目独有数据",
        None,
        "user",
        None,
        None,
        None,
        None,
    )
    .unwrap();
    let v2 = artifact::update_with_options(
        &conn,
        &data_dir,
        &v1.id,
        &v1.version_id,
        "# 最新版本标记BETA_V2\n甲项目独有数据",
        Some("季度复盘-终稿"),
        "user",
        Some("更新到终稿"),
        None,
        None,
        None,
        None,
        None,
    )
    .unwrap();
    upsert_artifact(&conn, &data_dir, &v1.id).unwrap();

    // Default search only indexes current version (v2), NOT v1.
    let def_v1 = search(
        &conn,
        &data_dir,
        &LocalSearchQuery {
            query: "ALPHA_V1".to_owned(),
            scope: SearchScope::Project,
            project_id: Some(proj_a.id.clone()),
            conversation_id: None,
            entity_kind: SearchEntityKind::Artifact,
            artifact_type: Some(ArtifactType::Markdown),
            include_historical_versions: false,
            from_ms: None,
            to_ms: None,
            limit: Some(10),
            offset: Some(0),
            search_id: None,
        },
        &cancel,
    )
    .unwrap();
    assert!(def_v1.hits.is_empty());

    // Opt-in historical search finds exact v1.
    let hist_v1 = search(
        &conn,
        &data_dir,
        &LocalSearchQuery {
            query: "ALPHA_V1".to_owned(),
            scope: SearchScope::Project,
            project_id: Some(proj_a.id.clone()),
            conversation_id: None,
            entity_kind: SearchEntityKind::Artifact,
            artifact_type: Some(ArtifactType::Markdown),
            include_historical_versions: true,
            from_ms: None,
            to_ms: None,
            limit: Some(10),
            offset: Some(0),
            search_id: None,
        },
        &cancel,
    )
    .unwrap();
    assert_eq!(hist_v1.hits.len(), 1);
    assert_eq!(hist_v1.hits[0].version_id.as_deref(), Some(v1.version_id.as_str()));
    assert!(!hist_v1.hits[0].is_current_version);

    // Project B search returns ZERO hits for Project A data.
    let leak_check = search(
        &conn,
        &data_dir,
        &LocalSearchQuery {
            query: "甲项目独有数据".to_owned(),
            scope: SearchScope::Project,
            project_id: Some(proj_b.id.clone()),
            conversation_id: None,
            entity_kind: SearchEntityKind::All,
            artifact_type: None,
            include_historical_versions: true,
            from_ms: None,
            to_ms: None,
            limit: Some(10),
            offset: Some(0),
            search_id: None,
        },
        &cancel,
    )
    .unwrap();
    assert!(leak_check.hits.is_empty());

    // Explicit copy creates independent new artifact ID + v1 with provenance, leaving original untouched.
    let copied = copy_artifact_to_conversation(
        &conn,
        &data_dir,
        &v1.id,
        Some(&v1.version_id),
        &conv_b.id,
    )
    .unwrap();
    assert_ne!(copied.artifact.id, v1.id);
    assert_eq!(copied.artifact.conversation_id, conv_b.id);
    assert_eq!(copied.artifact.version_number, 1);
    assert_eq!(copied.artifact.content, "# 早期版本标记ALPHA_V1\n甲项目独有数据");
    assert_eq!(copied.copied_from_artifact_id, v1.id);
    assert_eq!(copied.copied_from_version_id, v1.version_id);
    assert_eq!(copied.copied_from_conversation_id, conv_a.id);

    // Original v2 remains untouched!
    let orig_after = artifact::read(&conn, &data_dir, &v1.id, None).unwrap();
    assert_eq!(orig_after.version_id, v2.version_id);
    assert_eq!(orig_after.title, "季度复盘-终稿");

    // Project B can now find the explicitly copied artifact.
    let found_copy = search(
        &conn,
        &data_dir,
        &LocalSearchQuery {
            query: "ALPHA_V1".to_owned(),
            scope: SearchScope::Project,
            project_id: Some(proj_b.id.clone()),
            conversation_id: None,
            entity_kind: SearchEntityKind::Artifact,
            artifact_type: None,
            include_historical_versions: false,
            from_ms: None,
            to_ms: None,
            limit: Some(10),
            offset: Some(0),
            search_id: None,
        },
        &cancel,
    )
    .unwrap();
    assert_eq!(found_copy.hits.len(), 1);
    assert_eq!(found_copy.hits[0].entity_id, copied.artifact.id);

    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn copy_artifact_failure_rolls_back_orphan_version() {
    let data_dir = temp_dir("copy-rollback");
    let conn = test_conn();

    let conv_a = conversation::create(&conn, "源对话").unwrap();
    let conv_b = conversation::create(&conn, "目标对话").unwrap();
    let source_art = artifact::create(
        &conn,
        &data_dir,
        &conv_a.id,
        ArtifactType::Markdown,
        "带来源作品",
        "# 需要原子复制",
        None,
        "user",
        None,
        None,
        None,
        None,
    )
    .unwrap();
    conn.execute(
        "INSERT INTO source_snapshots
         (id, kind, title, retrieved_at, snippet, snippet_basis, supports_facts, created_at)
         VALUES ('snap-copy-1', 'manual', '测试来源', 100, '摘要', 'manualEntry', 1, 100)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO artifact_version_sources
         (id, artifact_id, version_id, source_id, local_label, label_group, created_at)
         VALUES ('bind-copy-1', ?1, ?2, 'snap-copy-1', 'A1', 'manual', 100)",
        params![source_art.id, source_art.version_id],
    )
    .unwrap();
    // Simulate a DB write failure during source-binding copy for conv_b.
    conn.execute_batch(
        "CREATE TRIGGER fail_copy_binding BEFORE INSERT ON artifact_version_sources
         WHEN NEW.artifact_id != (SELECT artifact_id FROM artifact_version_sources WHERE id = 'bind-copy-1')
         BEGIN
           SELECT RAISE(ABORT, 'simulated copy failure');
         END;",
    )
    .unwrap();

    let err = copy_artifact_to_conversation(
        &conn,
        &data_dir,
        &source_art.id,
        Some(&source_art.version_id),
        &conv_b.id,
    )
    .unwrap_err();
    assert!(err.message.contains("simulated copy failure"));

    // Zero orphan artifacts/versions in target conversation and zero orphan search index entries!
    let target_art_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM artifacts WHERE conversation_id = ?1",
            [&conv_b.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(target_art_count, 0);
    let idx_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM search_index_entries WHERE conversation_id = ?1",
            [&conv_b.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(idx_count, 0);

    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn benchmark_10k_messages_build_incremental_cjk_cancel_delete_and_p95() {
    let data_dir = temp_dir("bench-10k");
    let conn = test_conn();
    let cancel = CancellationToken::new();

    let conv = conversation::create(&conn, "合成压测会话").unwrap();
    const TOTAL: usize = 10_000;
    {
        let tx = conn.unchecked_transaction().unwrap();
        let mut stmt = tx
            .prepare(
                "INSERT INTO messages (id, conversation_id, role, content, status, created_at)
                 VALUES (?1, ?2, ?3, ?4, 'done', ?5)",
            )
            .unwrap();
        let base_ts = 1_700_000_000_000i64;
        for i in 0..TOTAL {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            let tag = match i % 5 {
                0 => "季度经营复盘 EBITDA% 华东区增长",
                1 => "供应链成本控制 毛利率 趋势图分析",
                2 => "API gateway latency v1.2-rc3 C++",
                3 => "研发效能评估 用户留存率 净推荐值",
                _ => "年度战略规划 风险矩阵 现金流预测",
            };
            let content = format!(
                "第 {i} 条合成测试消息：{tag}。补充说明文档编号 REF-{i:05}，确保离线索引覆盖中文、英文和混合符号。"
            );
            stmt.execute(params![
                format!("m-bench-{i:05}"),
                conv.id,
                role,
                content,
                base_ts + i as i64 * 1000
            ])
            .unwrap();
        }
        drop(stmt);
        tx.commit().unwrap();
    }

    // 1. Initial full rebuild
    let rebuild = rebuild_all(&conn, &data_dir, &cancel).unwrap();
    assert_eq!(rebuild.indexed_messages, TOTAL as u64);

    // 2. Incremental insert & update
    let inc_start = Instant::now();
    let inc_msg = message::insert(
        &conn,
        &conv.id,
        MessageRole::User,
        "UNIQUE_INCREMENTAL_TOKEN 复盘新增条目",
        MessageStatus::Done,
        None,
    )
    .unwrap();
    upsert_message(&conn, &inc_msg.id).unwrap();
    let inc_ms = inc_start.elapsed().as_secs_f64() * 1000.0;

    // 3. Delete-no-longer-hits
    let before_del = search(
        &conn,
        &data_dir,
        &LocalSearchQuery {
            query: "UNIQUE_INCREMENTAL_TOKEN".to_owned(),
            scope: SearchScope::All,
            project_id: None,
            conversation_id: None,
            entity_kind: SearchEntityKind::Message,
            artifact_type: None,
            include_historical_versions: false,
            from_ms: None,
            to_ms: None,
            limit: Some(10),
            offset: Some(0),
            search_id: None,
        },
        &cancel,
    )
    .unwrap();
    assert_eq!(before_del.hits.len(), 1);
    message::delete(&conn, &inc_msg.id).unwrap();
    delete_message(&conn, &inc_msg.id).unwrap();
    let after_del = search(
        &conn,
        &data_dir,
        &LocalSearchQuery {
            query: "UNIQUE_INCREMENTAL_TOKEN".to_owned(),
            scope: SearchScope::All,
            project_id: None,
            conversation_id: None,
            entity_kind: SearchEntityKind::Message,
            artifact_type: None,
            include_historical_versions: false,
            from_ms: None,
            to_ms: None,
            limit: Some(10),
            offset: Some(0),
            search_id: None,
        },
        &cancel,
    )
    .unwrap();
    assert!(after_del.hits.is_empty());

    // 4. Cancellation check
    let cancelled_token = CancellationToken::new();
    cancelled_token.cancel();
    let cancelled_res = search(
        &conn,
        &data_dir,
        &LocalSearchQuery {
            query: "复盘".to_owned(),
            scope: SearchScope::All,
            project_id: None,
            conversation_id: None,
            entity_kind: SearchEntityKind::Message,
            artifact_type: None,
            include_historical_versions: false,
            from_ms: None,
            to_ms: None,
            limit: Some(20),
            offset: Some(0),
            search_id: None,
        },
        &cancelled_token,
    )
    .unwrap();
    assert!(cancelled_res.cancelled);
    assert!(cancelled_res.hits.is_empty());

    // 5. CJK short-term (1-char & 2-char) latency
    let cjk_short_start = Instant::now();
    let cjk_short = search(
        &conn,
        &data_dir,
        &LocalSearchQuery {
            query: "复盘".to_owned(),
            scope: SearchScope::All,
            project_id: None,
            conversation_id: None,
            entity_kind: SearchEntityKind::Message,
            artifact_type: None,
            include_historical_versions: false,
            from_ms: None,
            to_ms: None,
            limit: Some(20),
            offset: Some(0),
            search_id: None,
        },
        &cancel,
    )
    .unwrap();
    let cjk_short_ms = cjk_short_start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(cjk_short.hits.len(), 20);
    assert!(cjk_short.has_more);

    // 6. Warm query P95 (30 FTS5 trigram queries + 10 short-term CJK queries)
    let queries = [
        "季度经营复盘",
        "EBITDA%",
        "毛利率",
        "v1.2-rc3",
        "研发效能评估",
        "REF-09500",
        "风险矩阵",
        "净推荐值",
        "现金流预测",
        "gateway latency",
    ];
    let mut fts_latencies = Vec::new();
    for round in 0..3 {
        for q in &queries {
            let t0 = Instant::now();
            let res = search(
                &conn,
                &data_dir,
                &LocalSearchQuery {
                    query: (*q).to_owned(),
                    scope: SearchScope::All,
                    project_id: None,
                    conversation_id: None,
                    entity_kind: SearchEntityKind::Message,
                    artifact_type: None,
                    include_historical_versions: false,
                    from_ms: None,
                    to_ms: None,
                    limit: Some(20),
                    offset: Some(0),
                    search_id: None,
                },
                &cancel,
            )
            .unwrap();
            let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            assert!(!res.hits.is_empty(), "round={round} q={q} returned 0 hits");
            fts_latencies.push(elapsed_ms);
        }
    }
    fts_latencies.sort_by(|a, b| a.total_cmp(b));
    let p95_idx = ((fts_latencies.len() as f64) * 0.95).ceil() as usize - 1;
    let p95_fts_ms = fts_latencies[p95_idx.min(fts_latencies.len() - 1)];

    println!(
        "[BENCH 10k] mode={:?} rebuild={}ms inc_upsert={:.2}ms cjk_2char={:.2}ms fts_p95={:.2}ms os={} arch={}",
        rebuild.mode,
        rebuild.duration_ms,
        inc_ms,
        cjk_short_ms,
        p95_fts_ms,
        std::env::consts::OS,
        std::env::consts::ARCH
    );

    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn q02r2_09_a11_trashed_conversation_hidden_from_library_and_search_and_restored() {
    let data_dir = temp_dir("a11-trash-scope");
    let conn = test_conn();
    let conv = conversation::create(&conn, "A11 Trash Scope").unwrap();
    let msg = message::insert(
        &conn,
        &conv.id,
        MessageRole::User,
        "alpha trash keyword message",
        MessageStatus::Done,
        None,
    )
    .unwrap();
    upsert_message(&conn, &msg.id).unwrap();
    let art = artifact::create(
        &conn,
        &data_dir,
        &conv.id,
        ArtifactType::Markdown,
        "Trash Art",
        "# alpha trash keyword art",
        None,
        "user",
        None,
        None,
        None,
        None,
    )
    .unwrap();
    upsert_artifact(&conn, &data_dir, &art.id).unwrap();
    let list_query = || crate::contract::LibraryListQuery {
        scope: SearchScope::All,
        project_id: None,
        conversation_id: None,
        artifact_type: None,
        from_ms: None,
        to_ms: None,
        query: None,
        limit: None,
        offset: None,
    };
    let search_query = || LocalSearchQuery {
        query: "alpha".to_owned(),
        scope: SearchScope::All,
        project_id: None,
        conversation_id: None,
        entity_kind: SearchEntityKind::All,
        artifact_type: None,
        include_historical_versions: false,
        from_ms: None,
        to_ms: None,
        limit: Some(20),
        offset: Some(0),
        search_id: None,
    };
    let cancel = CancellationToken::new();
    assert_eq!(list_artifacts(&conn, &list_query()).unwrap().total, 1);
    assert!(!search(&conn, &data_dir, &search_query(), &cancel).unwrap().hits.is_empty());

    conversation::trash(&conn, &conv.id).unwrap();
    assert_eq!(list_artifacts(&conn, &list_query()).unwrap().total, 0);
    assert_eq!(search(&conn, &data_dir, &search_query(), &cancel).unwrap().hits.len(), 0);

    // Even a full rebuild must not re-index a trashed conversation.
    rebuild_all(&conn, &data_dir, &cancel).unwrap();
    assert_eq!(list_artifacts(&conn, &list_query()).unwrap().total, 0);
    assert_eq!(search(&conn, &data_dir, &search_query(), &cancel).unwrap().hits.len(), 0);

    // Restoring the conversation + reindex makes it searchable again.
    conversation::restore(&conn, &conv.id, None).unwrap();
    crate::local_search::index::reindex_conversation(&conn, &data_dir, &conv.id).unwrap();
    assert_eq!(list_artifacts(&conn, &list_query()).unwrap().total, 1);
    assert!(!search(&conn, &data_dir, &search_query(), &cancel).unwrap().hits.is_empty());
    let _ = std::fs::remove_dir_all(&data_dir);
}
