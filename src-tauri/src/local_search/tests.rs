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

fn search_query(
    text: &str,
    scope: SearchScope,
    project_id: Option<&str>,
    conversation_id: Option<&str>,
    entity_kind: SearchEntityKind,
    include_historical: bool,
) -> LocalSearchQuery {
    LocalSearchQuery {
        query: text.to_owned(),
        scope,
        project_id: project_id.map(str::to_owned),
        conversation_id: conversation_id.map(str::to_owned),
        entity_kind,
        artifact_type: None,
        include_historical_versions: include_historical,
        from_ms: None,
        to_ms: None,
        limit: Some(50),
        offset: Some(0),
        search_id: None,
    }
}

#[test]
fn search_scope_validation_history_time_range_and_empty_where_clause() {
    let data_dir = temp_dir("scope-filters");
    let conn = test_conn();
    let cancel = CancellationToken::new();

    let project = projects::repo::create(&conn, "检索项目", None, None).unwrap();
    let conv1 = conversation::create(&conn, "索引会话一").unwrap();
    let conv2 = conversation::create(&conn, "索引会话二").unwrap();
    projects::repo::move_conversation(&conn, &conv1.id, Some(&project.id)).unwrap();

    let m1 = message::insert(&conn, &conv1.id, MessageRole::User, "ALPHA_ONE 第一条", MessageStatus::Done, None).unwrap();
    let m2 = message::insert(&conn, &conv1.id, MessageRole::Assistant, "BETA_TWO 第二条", MessageStatus::Done, None).unwrap();
    let m3 = message::insert(&conn, &conv1.id, MessageRole::User, "GAMMA_THREE 第三条", MessageStatus::Done, None).unwrap();
    let m4 = message::insert(&conn, &conv2.id, MessageRole::User, "ALPHA_FOUR 第四条", MessageStatus::Done, None).unwrap();
    for (id, ts) in [(&m1.id, 1_000i64), (&m2.id, 2_000), (&m3.id, 3_000), (&m4.id, 4_000)] {
        conn.execute("UPDATE messages SET created_at = ?1 WHERE id = ?2", params![ts, id])
            .unwrap();
    }
    rebuild_all(&conn, &data_dir, &cancel).unwrap();

    // Scope parameter validation.
    for bad in [
        search_query("alpha", SearchScope::Project, None, None, SearchEntityKind::All, false),
        search_query("alpha", SearchScope::Project, Some("  "), None, SearchEntityKind::All, false),
    ] {
        let err = search(&conn, &data_dir, &bad, &cancel).unwrap_err();
        assert_eq!(err.kind, crate::contract::ErrorKind::Invalid);
        assert!(err.message.contains("projectId"));
    }
    for bad in [
        search_query("alpha", SearchScope::Conversation, None, None, SearchEntityKind::All, false),
        search_query("alpha", SearchScope::Conversation, None, Some("\t"), SearchEntityKind::All, false),
    ] {
        let err = search(&conn, &data_dir, &bad, &cancel).unwrap_err();
        assert_eq!(err.kind, crate::contract::ErrorKind::Invalid);
        assert!(err.message.contains("conversationId"));
    }

    // Conversation-scoped search only matches messages in that conversation.
    let scoped = search(
        &conn,
        &data_dir,
        &search_query("ALPHA", SearchScope::Conversation, None, Some(&conv1.id), SearchEntityKind::All, false),
        &cancel,
    )
    .unwrap();
    assert_eq!(scoped.hits.len(), 1);
    assert_eq!(scoped.hits[0].conversation_id, conv1.id);
    let scoped2 = search(
        &conn,
        &data_dir,
        &search_query("ALPHA", SearchScope::Conversation, None, Some(&conv2.id), SearchEntityKind::All, false),
        &cancel,
    )
    .unwrap();
    assert_eq!(scoped2.hits.len(), 1);
    assert_eq!(scoped2.hits[0].conversation_id, conv2.id);

    // Time range filtering and pagination on empty query.
    let mut ranged = search_query("", SearchScope::All, None, None, SearchEntityKind::All, true);
    ranged.from_ms = Some(1_000);
    ranged.to_ms = Some(2_000);
    ranged.limit = Some(1);
    ranged.offset = Some(0);
    let ranged_res = search(&conn, &data_dir, &ranged, &cancel).unwrap();
    assert_eq!(ranged_res.hits.len(), 1);
    assert!(ranged_res.has_more);
    assert_eq!(ranged_res.total_approx, 2);

    // Empty query with no filters exercises empty WHERE clause and truncation.
    let mut all = search_query("", SearchScope::All, None, None, SearchEntityKind::All, true);
    all.limit = Some(2);
    all.offset = Some(1);
    let all_res = search(&conn, &data_dir, &all, &cancel).unwrap();
    assert_eq!(all_res.hits.len(), 2);
    assert!(all_res.has_more);
    assert_eq!(all_res.total_approx, 4);

    // Empty query for artifact type filter with no artifacts returns empty.
    let mut art_only = search_query("", SearchScope::All, None, None, SearchEntityKind::Artifact, true);
    art_only.limit = Some(10);
    let art_res = search(&conn, &data_dir, &art_only, &cancel).unwrap();
    assert!(art_res.hits.is_empty());

    // Pre-cancelled token returns cancelled result before running the query.
    let cancelled_token = CancellationToken::new();
    cancelled_token.cancel();
    let cancelled = search(
        &conn,
        &data_dir,
        &search_query("ALPHA", SearchScope::All, None, None, SearchEntityKind::All, false),
        &cancelled_token,
    )
    .unwrap();
    assert!(cancelled.cancelled);
    assert!(cancelled.hits.is_empty());

    // Corrupt artifact_type in an entry surfaces as an internal conversion error.
    conn.execute(
        "UPDATE search_index_entries SET artifact_type = 'bogusType' WHERE doc_id = ?1",
        [format!("msg:{}", m1.id)],
    )
    .unwrap();
    let bad = search(
        &conn,
        &data_dir,
        &search_query("", SearchScope::All, None, None, SearchEntityKind::All, true),
        &cancel,
    )
    .unwrap_err();
    assert_eq!(bad.kind, crate::contract::ErrorKind::Internal);

    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn fallback_chunking_disk_artifacts_composition_and_missing_versions() {
    let data_dir = temp_dir("fallback-chunks");
    let conn = test_conn();
    let cancel = CancellationToken::new();
    let conv = conversation::create(&conn, "分块检索会话").unwrap();

    // 1200 messages so a short-term LIKE fallback requires a second cursor chunk.
    {
        let tx = conn.unchecked_transaction().unwrap();
        let mut stmt = tx
            .prepare(
                "INSERT INTO messages (id, conversation_id, role, content, status, created_at)
                 VALUES (?1, ?2, 'user', ?3, 'done', ?4)",
            )
            .unwrap();
        let base = 1_700_000_000_000i64;
        for i in 0..1_200i64 {
            let content = if i == 0 {
                "最早的 复盘 特殊标记".to_owned()
            } else {
                format!("普通内容条目 {i}")
            };
            stmt.execute(params![format!("m-chunk-{i:04}"), conv.id, content, base + i * 1000])
                .unwrap();
        }
        drop(stmt);
        tx.commit().unwrap();
    }
    rebuild_all(&conn, &data_dir, &cancel).unwrap();

    let found = search(
        &conn,
        &data_dir,
        &search_query("复", SearchScope::All, None, None, SearchEntityKind::Message, false),
        &cancel,
    )
    .unwrap();
    assert_eq!(found.hits.len(), 1);
    assert!(found.hits[0].title.contains("分块"));

    let none = search(
        &conn,
        &data_dir,
        &search_query("缺", SearchScope::All, None, None, SearchEntityKind::Message, false),
        &cancel,
    )
    .unwrap();
    assert!(none.hits.is_empty());

    // Off-DB large artifact is read from disk during fallback matching.
    let big_content = format!("{}盘{}", "字".repeat(300 * 1024), "盘".repeat(16));
    let big = artifact::create(
        &conn,
        &data_dir,
        &conv.id,
        ArtifactType::Markdown,
        "大文件作品",
        &big_content,
        None,
        "user",
        None,
        None,
        None,
        None,
    )
    .unwrap();
    upsert_artifact(&conn, &data_dir, &big.id).unwrap();
    let disk_hit = search(
        &conn,
        &data_dir,
        &search_query("盘", SearchScope::All, None, None, SearchEntityKind::Artifact, false),
        &cancel,
    )
    .unwrap();
    assert_eq!(disk_hit.hits.len(), 1);
    assert_eq!(disk_hit.hits[0].entity_id, big.id);
    let disk_miss = search(
        &conn,
        &data_dir,
        &search_query("缺", SearchScope::All, None, None, SearchEntityKind::Artifact, false),
        &cancel,
    )
    .unwrap();
    assert!(disk_miss.hits.is_empty());

    // Composition artifacts pass through composer::visible during indexing and search.
    let comp_art_id = crate::repo::new_id();
    let comp_ver_id = crate::repo::new_id();
    let now = crate::repo::now_ms();
    conn.execute(
        "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
         VALUES (?1, ?2, 'composition', '组合作品 盘', ?3, ?4, ?4)",
        params![comp_art_id, conv.id, comp_ver_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO artifact_versions (id, artifact_id, source, content, created_at, title)
         VALUES (?1, ?2, 'user', '{\"schemaVersion\":1}', ?3, NULL)",
        params![comp_ver_id, comp_art_id, now],
    )
    .unwrap();
    upsert_artifact(&conn, &data_dir, &comp_art_id).unwrap();
    let comp_hit = search(
        &conn,
        &data_dir,
        &search_query("组", SearchScope::All, None, None, SearchEntityKind::Artifact, false),
        &cancel,
    )
    .unwrap();
    assert!(comp_hit.hits.iter().any(|h| h.entity_id == comp_art_id));

    // Manual entries with missing version row and NULL version_id yield empty bodies.
    conn.execute(
        "INSERT INTO search_index_entries
         (doc_id, entity_kind, entity_id, conversation_id, project_id, version_id, version_number,
          is_current_version, artifact_type, title, created_at, updated_at)
         VALUES ('art:missing-version', 'artifact', 'art-missing', ?1, NULL, 'ver-missing', 1, 1, 'markdown', '缺失版本作品', 10, 10)",
        [&conv.id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO search_index_entries
         (doc_id, entity_kind, entity_id, conversation_id, project_id, version_id, version_number,
          is_current_version, artifact_type, title, created_at, updated_at)
         VALUES ('art:null-version', 'artifact', 'art-null', ?1, NULL, NULL, 1, 1, 'markdown', '无版本作品', 11, 11)",
        [&conv.id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO search_index_entries
         (doc_id, entity_kind, entity_id, conversation_id, project_id, version_id, version_number,
          is_current_version, artifact_type, title, created_at, updated_at)
         VALUES ('msg:missing-row', 'message', 'missing-message-id', ?1, NULL, NULL, NULL, 1, NULL, '缺行标题', 9999999999999, 9999999999999)",
        [&conv.id],
    )
    .unwrap();
    let mut artifacts_all = search_query("", SearchScope::All, None, None, SearchEntityKind::Artifact, true);
    artifacts_all.limit = Some(50);
    let manual = search(&conn, &data_dir, &artifacts_all, &cancel).unwrap();
    assert!(manual.hits.iter().any(|h| h.doc_id == "art:missing-version"));
    assert!(manual.hits.iter().any(|h| h.doc_id == "art:null-version"));
    let messages_all = search(
        &conn,
        &data_dir,
        &search_query("", SearchScope::All, None, None, SearchEntityKind::Message, true),
        &cancel,
    )
    .unwrap();
    assert!(messages_all.hits.iter().any(|h| h.doc_id == "msg:missing-row"));

    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn index_edge_cases_truncation_composition_deletes_and_cancellation() {
    use crate::local_search::index::read_version_text_best_effort;

    let data_dir = temp_dir("index-edges");
    let conn = test_conn();
    ensure_index(&conn).unwrap();

    // Missing message and filtered role/status/content docs are no-ops.
    upsert_message(&conn, "missing-message").unwrap();
    upsert_artifact(&conn, &data_dir, "missing-artifact").unwrap();
    let conv = conversation::create(&conn, "边界会话").unwrap();
    let system_msg = message::insert(&conn, &conv.id, MessageRole::System, "系统", MessageStatus::Done, None).unwrap();
    upsert_message(&conn, &system_msg.id).unwrap();
    let streaming = message::insert(&conn, &conv.id, MessageRole::Assistant, "流式中", MessageStatus::Streaming, None).unwrap();
    upsert_message(&conn, &streaming.id).unwrap();
    let blank = message::insert(&conn, &conv.id, MessageRole::User, "   ", MessageStatus::Done, None).unwrap();
    upsert_message(&conn, &blank.id).unwrap();
    let cancelled_msg = message::insert(&conn, &conv.id, MessageRole::Assistant, "已取消但可用", MessageStatus::Cancelled, None).unwrap();
    upsert_message(&conn, &cancelled_msg.id).unwrap();
    let msg_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM search_index_entries WHERE entity_id IN (?1, ?2, ?3)",
            params![system_msg.id, streaming.id, blank.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(msg_count, 0);

    // Very long message content is truncated on a UTF-8 boundary for FTS.
    let long_content = format!("a{}", "中".repeat(300_000));
    let long_msg = message::insert(&conn, &conv.id, MessageRole::User, &long_content, MessageStatus::Done, None).unwrap();
    upsert_message(&conn, &long_msg.id).unwrap();
    let body_len: i64 = conn
        .query_row(
            "SELECT length(CAST(body AS BLOB)) FROM search_fts WHERE doc_id = ?1",
            [format!("msg:{}", long_msg.id)],
            |r| r.get(0),
        )
        .unwrap();
    assert!(body_len > 0);
    assert!(body_len <= 512 * 1024);
    // Indexed body must still be valid UTF-8 text.
    let body: String = conn
        .query_row(
            "SELECT body FROM search_fts WHERE doc_id = ?1",
            [format!("msg:{}", long_msg.id)],
            |r| r.get(0),
        )
        .unwrap();
    assert!(body.starts_with('a'));

    // Artifact version with blank title falls back to artifact title.
    let art = artifact::create(
        &conn,
        &data_dir,
        &conv.id,
        ArtifactType::Markdown,
        "原始标题",
        "小内容",
        None,
        "user",
        None,
        None,
        None,
        None,
    )
    .unwrap();
    conn.execute(
        "UPDATE artifact_versions SET title = '   ' WHERE id = ?1",
        [&art.version_id],
    )
    .unwrap();
    upsert_artifact(&conn, &data_dir, &art.id).unwrap();
    let indexed_title: String = conn
        .query_row(
            "SELECT title FROM search_index_entries WHERE doc_id = ?1",
            [format!("art:{}:{}", art.id, art.version_id)],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(indexed_title, "原始标题");

    // Manual composition artifact exercises composer::visible in upsert_artifact.
    let comp_id = crate::repo::new_id();
    let comp_ver = crate::repo::new_id();
    let now = crate::repo::now_ms();
    conn.execute(
        "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
         VALUES (?1, ?2, 'composition', '组合索引', ?3, ?4, ?4)",
        params![comp_id, conv.id, comp_ver, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO artifact_versions (id, artifact_id, source, content, created_at, title)
         VALUES (?1, ?2, 'user', '{\"schemaVersion\":1}', ?3, NULL)",
        params![comp_ver, comp_id, now],
    )
    .unwrap();
    upsert_artifact(&conn, &data_dir, &comp_id).unwrap();

    // Title sync updates denormalized conversation title in entries and FTS.
    let conv2 = conversation::create(&conn, "旧标题").unwrap();
    let sync_msg = message::insert(&conn, &conv2.id, MessageRole::User, "同步标题内容", MessageStatus::Done, None).unwrap();
    upsert_message(&conn, &sync_msg.id).unwrap();
    conn.execute("UPDATE conversations SET title = '新标题' WHERE id = ?1", [&conv2.id])
        .unwrap();
    crate::local_search::index::sync_conversation_title(&conn, &conv2.id).unwrap();
    let synced_title: String = conn
        .query_row(
            "SELECT title FROM search_index_entries WHERE doc_id = ?1",
            [format!("msg:{}", sync_msg.id)],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(synced_title, "新标题");

    // Detach/conversation sync helpers.
    let project = projects::repo::create(&conn, "同步项目", None, None).unwrap();
    crate::local_search::index::sync_conversation_project(&conn, &conv.id, Some(&project.id)).unwrap();
    let proj_col: Option<String> = conn
        .query_row(
            "SELECT project_id FROM search_index_entries WHERE doc_id = ?1",
            [format!("msg:{}", cancelled_msg.id)],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(proj_col.as_deref(), Some(project.id.as_str()));
    crate::local_search::index::sync_project_removed(&conn, &project.id).unwrap();
    let proj_after: Option<String> = conn
        .query_row(
            "SELECT project_id FROM search_index_entries WHERE doc_id = ?1",
            [format!("msg:{}", cancelled_msg.id)],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(proj_after, None);

    // Deletion helpers remove entries and FTS rows.
    delete_message(&conn, &cancelled_msg.id).unwrap();
    delete_artifact(&conn, &art.id).unwrap();
    delete_artifact(&conn, &comp_id).unwrap();
    delete_artifact(&conn, "missing-artifact").unwrap();
    delete_conversation(&conn, &conv.id).unwrap();
    let remaining_conv: i64 = conn
        .query_row("SELECT COUNT(*) FROM search_index_entries WHERE conversation_id = ?1", [&conv.id], |r| r.get(0))
        .unwrap();
    assert_eq!(remaining_conv, 0);
    let remaining_no_fts: i64 = conn
        .query_row("SELECT COUNT(*) FROM search_fts WHERE doc_id = ?1", [format!("msg:{}", long_msg.id)], |r| r.get(0))
        .unwrap();
    assert_eq!(remaining_no_fts, 0);
    delete_conversation(&conn, &conv2.id).unwrap();

    // read_version_text_best_effort validates paths and reads safe two-component artifact files.
    assert_eq!(
        read_version_text_best_effort(&data_dir, Some("inline".to_owned()), None),
        "inline"
    );
    assert_eq!(read_version_text_best_effort(&data_dir, None, None), "");
    for bad in [
        "C:\\Windows\\system.ini",
        "/etc/passwd",
        "../escape.txt",
        "artifacts/../escape.txt",
        "only.txt",
        "artifacts/sub/deep.txt",
        "elsewhere/file.txt",
    ] {
        assert_eq!(
            read_version_text_best_effort(&data_dir, None, Some(bad.to_owned())),
            "",
            "bad path {bad}"
        );
    }
    assert_eq!(
        read_version_text_best_effort(&data_dir, None, Some("artifacts/missing.txt".to_owned())),
        ""
    );
    let art_dir = data_dir.join("artifacts");
    std::fs::create_dir_all(&art_dir).unwrap();
    std::fs::write(art_dir.join("ok.txt"), "disk text").unwrap();
    assert_eq!(
        read_version_text_best_effort(&data_dir, None, Some("artifacts/ok.txt".to_owned())),
        "disk text"
    );
    std::fs::write(art_dir.join("bad.txt"), [0xFFu8, 0xFE, 0xFD]).unwrap();
    assert_eq!(
        read_version_text_best_effort(&data_dir, None, Some("artifacts/bad.txt".to_owned())),
        ""
    );
    assert_eq!(
        read_version_text_best_effort(
            &data_dir.join("does-not-exist"),
            None,
            Some("artifacts/ok.txt".to_owned())
        ),
        ""
    );

    // A symlink under artifacts/ pointing outside data_dir is rejected after canonicalization.
    let outside_dir = temp_dir("index-outside");
    let outside_file = outside_dir.join("secret.txt");
    std::fs::write(&outside_file, "secret").unwrap();
    let link_path = art_dir.join("link.txt");
    #[cfg(unix)]
    let link_ok = std::os::unix::fs::symlink(&outside_file, &link_path).is_ok();
    #[cfg(windows)]
    let link_ok = std::os::windows::fs::symlink_file(&outside_file, &link_path).is_ok();
    if link_ok {
        assert_eq!(
            read_version_text_best_effort(&data_dir, None, Some("artifacts/link.txt".to_owned())),
            ""
        );
    }
    let _ = std::fs::remove_dir_all(&outside_dir);

    // Pre-cancelled rebuilds abort on both message and artifact phases.
    let cancel_msg = CancellationToken::new();
    cancel_msg.cancel();
    let err = rebuild_all(&conn, &data_dir, &cancel_msg).unwrap_err();
    assert!(err.message.contains("cancelled"));

    let conn_art = test_conn();
    let conv_art = conversation::create(&conn_art, "仅作品").unwrap();
    let art_only = artifact::create(
        &conn_art,
        &data_dir,
        &conv_art.id,
        ArtifactType::Markdown,
        "仅作品",
        "内容",
        None,
        "user",
        None,
        None,
        None,
        None,
    )
    .unwrap();
    let err_art = rebuild_all(&conn_art, &data_dir, &cancel_msg).unwrap_err();
    assert!(err_art.message.contains("cancelled"));

    // Successful rebuild indexes composition artifacts through visible().
    let conn_comp = test_conn();
    let conv_comp = conversation::create(&conn_comp, "重建组合").unwrap();
    let c_id = crate::repo::new_id();
    let v_id = crate::repo::new_id();
    let ts = crate::repo::now_ms();
    conn_comp
        .execute(
            "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
             VALUES (?1, ?2, 'composition', '组合重建', ?3, ?4, ?4)",
            params![c_id, conv_comp.id, v_id, ts],
        )
        .unwrap();
    conn_comp
        .execute(
            "INSERT INTO artifact_versions (id, artifact_id, source, content, created_at, title)
             VALUES (?1, ?2, 'user', '{\"schemaVersion\":1}', ?3, NULL)",
            params![v_id, c_id, ts],
        )
        .unwrap();
    let rebuilt = rebuild_all(&conn_comp, &data_dir, &CancellationToken::new()).unwrap();
    assert_eq!(rebuilt.indexed_artifacts, 1);
    let _ = art_only;

    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn backend_mode_mapping_and_capability_info_cover_modes() {
    use crate::contract::LocalSearchMode;
    use crate::local_search::index::{capability_info, to_contract_mode};
    use crate::local_search::probe::SearchBackendMode;

    assert_eq!(
        to_contract_mode(SearchBackendMode::Fts5Trigram),
        LocalSearchMode::Fts5Trigram
    );
    assert_eq!(
        to_contract_mode(SearchBackendMode::Fts5Unicode),
        LocalSearchMode::Fts5Unicode
    );
    assert_eq!(
        to_contract_mode(SearchBackendMode::LikeFallback),
        LocalSearchMode::LikeFallback
    );
    let info = capability_info(&test_conn());
    assert!(!info.note.is_empty());
    assert_eq!(info.mode == LocalSearchMode::LikeFallback, !info.fts5_available);
}
