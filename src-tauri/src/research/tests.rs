use super::*;
use crate::citations::binding::{
    bind_sources_to_version, copy_bindings_to_version, delete_bindings_from_new_version,
    insert_source_snapshot, list_version_sources, restore_version_bindings,
    revalidate_version_bindings,
};
use crate::citations::export::{
    to_json_manifest, to_markdown_footnotes, to_png_attribution_summary,
};
use crate::citations::{
    CitationLabelGroup, LabelAllocator, LabelGroup, SnippetBasis, SourceBindingDraft, SourceKind,
    SourceSnapshotInput, SourceVerificationStatus,
};
use crate::contract::{
    AppError, ErrorKind, SearchProviderKind, WebSearchResult, WebSearchSource,
};
use crate::repo;

fn setup_conv_and_artifact() -> (rusqlite::Connection, String, String, String) {
    let conn = repo::test_conn();
    let conv = repo::conversation::create(&conn, "季度经营复盘").unwrap();
    let art_id = repo::new_id();
    let v1_id = repo::new_id();
    let now = repo::now_ms();
    conn.execute(
        "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
         VALUES (?1, ?2, 'markdown', '季度研究报告', NULL, ?3, ?3)",
        rusqlite::params![art_id, conv.id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO artifact_versions (id, artifact_id, source, content, sha256, created_at)
         VALUES (?1, ?2, 'agent', 'v1', 'h1', ?3)",
        rusqlite::params![v1_id, art_id, now],
    )
    .unwrap();
    conn.execute(
        "UPDATE artifacts SET current_version_id = ?1 WHERE id = ?2",
        rusqlite::params![v1_id, art_id],
    )
    .unwrap();
    (conn, conv.id, art_id, v1_id)
}

fn insert_version(conn: &rusqlite::Connection, art_id: &str, parent_id: &str, content: &str, hash: &str) -> String {
    let vid = repo::new_id();
    conn.execute(
        "INSERT INTO artifact_versions (id, artifact_id, parent_id, source, content, sha256, created_at)
         VALUES (?1, ?2, ?3, 'user', ?4, ?5, ?6)",
        rusqlite::params![vid, art_id, parent_id, content, hash, repo::now_ms()],
    )
    .unwrap();
    vid
}

fn make_search_result(
    provider_id: &str,
    provider_name: &str,
    kind: &str,
    title: &str,
    url: &str,
    snippet: &str,
    published_at: Option<&str>,
) -> WebSearchResult {
    WebSearchResult {
        provider: kind.to_owned(),
        search_depth: "basic".to_owned(),
        retrieved_at: 1_766_000_000_000,
        provider_id: Some(provider_id.to_owned()),
        provider_name: Some(provider_name.to_owned()),
        provider_revision: Some(1),
        query: Some("test".to_owned()),
        unsupported_filters: Vec::new(),
        sources: vec![WebSearchSource {
            id: "S1".to_owned(), // Both rounds deliberately return rank 1 ("S1")!
            title: title.to_owned(),
            url: url.to_owned(),
            snippet: snippet.to_owned(),
            published_at: published_at.map(str::to_owned),
            retrieved_at: 1_766_000_000_000,
            provider_id: Some(provider_id.to_owned()),
            provider_name: Some(provider_name.to_owned()),
            snippet_basis: Some(if snippet.is_empty() { "linkLeadOnly" } else { "searchSnippet" }.to_owned()),
            supports_facts: Some(!snippet.is_empty()),
            domain: None,
            canonical_url: None,
            warnings: Vec::new(),
            source_id: None,
            local_label: None,
            duplicate_of: None,
            republication_of: None,
        }],
    }
}

#[test]
fn two_rank1_rounds_plus_csv_and_manual_keep_stable_bindings_across_reorder_delete_revert_and_provider_deletion() {
    let (conn, conv_id, art_id, v1_id) = setup_conv_and_artifact();
    let sp = repo::search::create(&conn, SearchProviderKind::Exa, "Exa Work").unwrap();
    let run = create_run(
        &conn,
        &CreateRunInput {
            conversation_id: conv_id.clone(),
            request_id: Some("req-1".into()),
            goal: "季度经营行业对标".into(),
            subquestions: vec!["毛利率对比".into(), "研发费用率".into()],
            expected_output: Some("markdown".into()),
            mode: ResearchMode::Research,
            allowed_provider_id: Some(sp.id.clone()),
            allowed_provider_name: Some(sp.name.clone()),
            allowed_provider_kind: Some(sp.kind),
            allowed_provider_revision: Some(sp.revision),
            budget_limit: Some(4),
            initial_stage: ResearchStage::Draft,
        },
    )
    .unwrap();
    let run = transition_stage(&conn, &run.id, ResearchStage::AwaitingConfirm, None, None).unwrap();
    let run = transition_stage(&conn, &run.id, ResearchStage::Searching, None, None).unwrap();

    // Insert a real CSV asset so deletion triggers ON DELETE SET NULL -> assetMissing notice.
    let asset_id = repo::new_id();
    conn.execute(
        "INSERT INTO assets (id, sha256, original_name, kind, mime, size_bytes, relative_path, parse_status, ref_count, confirmed, created_at, updated_at)
         VALUES (?1, 'csv-sha-1', 'q4_sales.csv', 'csv', 'text/csv', 120, 'assets/csv-sha-1.csv', 'parsed', 1, 1, 100, 100)",
        [&asset_id],
    )
    .unwrap();

    let mut alloc = LabelAllocator::new();

    // Round 1 (rank 1 = S1) -> B1
    let d1 = begin_batch_dispatch(
        &conn,
        &DispatchBatchInput {
            run_id: run.id.clone(),
            call_id: Some("c1".into()),
            turn_index: 1,
            query_hash: compute_query_hash(&sp.id, Some(1), "q1", None, None, 5, false),
            query_text: "q1".into(),
            filters: serde_json::json!({}),
            provider_id: sp.id.clone(),
            provider_name: sp.name.clone(),
            provider_kind: sp.kind,
            provider_revision: sp.revision,
        },
    )
    .unwrap();
    let b1 = match d1 {
        DispatchOutcome::Proceed(b) => b,
        other => panic!("expected proceed, got {other:?}"),
    };
    let res1 = make_search_result(
        &sp.id,
        "Exa Work",
        "exa",
        "权威行业基准报告",
        "https://industry.example.org/2026/q4?utm_source=exa",
        "2026年第四季度行业平均毛利率为 68%，领先企业研发费用率控制在 18% 以内。",
        Some("2026-12-01"),
    );
    let round1_bound = persist_search_result_snapshots(
        &conn,
        Some(&run.id),
        Some(&b1.id),
        "q1",
        LabelGroup::AutoBatch,
        &res1,
        &mut alloc,
    )
    .unwrap();
    finish_batch(&conn, &b1.id, BatchStatus::Completed, 120, 1, None).unwrap();

    // Round 2 (also returns rank 1 = S1, near-duplicate text on another domain!) -> B2 flagged可能转载
    let d2 = begin_batch_dispatch(
        &conn,
        &DispatchBatchInput {
            run_id: run.id.clone(),
            call_id: Some("c2".into()),
            turn_index: 1,
            query_hash: compute_query_hash(&sp.id, Some(1), "q2", None, None, 5, false),
            query_text: "q2".into(),
            filters: serde_json::json!({}),
            provider_id: sp.id.clone(),
            provider_name: sp.name.clone(),
            provider_kind: sp.kind,
            provider_revision: sp.revision,
        },
    )
    .unwrap();
    let b2 = match d2 {
        DispatchOutcome::Proceed(b) => b,
        other => panic!("expected proceed, got {other:?}"),
    };
    let res2 = make_search_result(
        &sp.id,
        "Exa Work",
        "exa",
        "权威行业基准报告",
        "https://mirror.example.net/repost-q4",
        "2026年第四季度行业平均毛利率为 68%，领先企业研发费用率控制在 18% 以内！",
        None,
    );
    let round2_bound = persist_search_result_snapshots(
        &conn,
        Some(&run.id),
        Some(&b2.id),
        "q2",
        LabelGroup::AutoBatch,
        &res2,
        &mut alloc,
    )
    .unwrap();
    finish_batch(&conn, &b2.id, BatchStatus::Completed, 140, 1, None).unwrap();

    // Manual result -> A1
    let manual_res = make_search_result(
        &sp.id,
        "Brave Manual",
        "brave",
        "手动补充说明",
        "https://manual.example.com/brief",
        "分析师手动补充的口径说明。",
        Some("2026-12-12"),
    );
    let manual_bound = persist_search_result_snapshots(
        &conn,
        Some(&run.id),
        None,
        "manual brief",
        LabelGroup::Manual,
        &manual_res,
        &mut alloc,
    )
    .unwrap();

    // CSV attachment -> F1
    let csv_snap = insert_source_snapshot(
        &conn,
        &SourceSnapshotInput {
            kind: SourceKind::TableRow,
            origin_key: Some("csv:q4_sales:r1-r5".into()),
            title: "q4_sales.csv".into(),
            safe_url: None,
            canonical_url: None,
            domain: None,
            retrieved_at: 1_766_000_000_000,
            published_at: None,
            provider_id: None,
            provider_display_name: Some("本地附件".into()),
            provider_kind: None,
            batch_id: None,
            run_id: Some(run.id.clone()),
            query_text: None,
            snippet: "Q4 revenue = 1,240,000".into(),
            snippet_basis: SnippetBasis::TableRow,
            supports_facts: true,
            asset_id: Some(asset_id.clone()),
            asset_sha256: Some("csv-sha-1".into()),
            asset_name: Some("q4_sales.csv".into()),
            locator: Some(serde_json::json!({"rowStart": 1, "rowEnd": 5})),
            warnings: Vec::new(),
            duplicate_of_source_id: None,
            republication_of_source_id: None,
        },
    )
    .unwrap();
    let f1_label = alloc.next(LabelGroup::Attachment);

    assert_eq!(round1_bound[0].local_label, "B1");
    assert_eq!(round2_bound[0].local_label, "B2");
    assert!(round2_bound[0].snapshot.warnings.iter().any(|w| w == "possibleRepublication"));
    assert_eq!(manual_bound[0].local_label, "A1");
    assert_eq!(f1_label, "F1");

    // Bind all 4 sources into v1.
    let mut drafts = to_binding_drafts(&round1_bound);
    drafts.extend(to_binding_drafts(&round2_bound));
    drafts.extend(to_binding_drafts(&manual_bound));
    drafts.push(SourceBindingDraft {
        source_id: csv_snap.id.clone(),
        local_label: f1_label.clone(),
        label_group: CitationLabelGroup::Attachment,
        position: Some(3),
        anchor: None,
    });
    let v1_text = "结论：毛利率达标 [B1]，转载参考 [B2]，内部销售数据 [F1]，口径 [A1]，未知 [B99]。";
    let v1_bound = bind_sources_to_version(&conn, &art_id, &v1_id, &drafts).unwrap();
    assert_eq!(v1_bound.len(), 4);
    let report = revalidate_version_bindings(&conn, &art_id, &v1_id, v1_text).unwrap();
    assert_eq!(report.unresolved_labels, vec!["B99".to_owned()]);

    // Reorder & remove B2 in v2 only; v1 MUST stay intact.
    let v2_text = "重排：先看内部 [F1]，再看手册 [A1] 与行业 [B1]。";
    let v2_id = insert_version(&conn, &art_id, &v1_id, v2_text, "h2");
    let v2_bound = delete_bindings_from_new_version(&conn, &art_id, &v1_id, &v2_id, &["B2".into()]).unwrap();
    revalidate_version_bindings(&conn, &art_id, &v2_id, v2_text).unwrap();
    assert_eq!(v2_bound.len(), 3);
    assert_eq!(list_version_sources(&conn, &art_id, &v1_id).unwrap().len(), 4);

    // Revert to v1 creating v3 -> restores all 4 exact snapshot IDs.
    let v3_id = insert_version(&conn, &art_id, &v2_id, v1_text, "h3");
    let v3_bound = restore_version_bindings(&conn, &art_id, &v1_id, &v3_id).unwrap();
    assert_eq!(v3_bound.len(), 4);
    let snap_map_v1: std::collections::HashMap<_, _> = list_version_sources(&conn, &art_id, &v1_id)
        .unwrap()
        .into_iter()
        .map(|b| (b.local_label, b.snapshot.id))
        .collect();
    let snap_map_v3: std::collections::HashMap<_, _> = v3_bound
        .into_iter()
        .map(|b| (b.local_label, b.snapshot.id))
        .collect();
    assert_eq!(snap_map_v1, snap_map_v3);

    // Delete search provider -> historical run, batches, snapshots & version bindings MUST remain!
    repo::search::delete(&conn, &sp.id).unwrap();
    assert!(repo::search::find(&conn, &sp.id).unwrap().is_none());
    let detail = get_run_detail(&conn, &run.id).unwrap();
    assert_eq!(detail.batches.len(), 2);
    assert_eq!(detail.sources.len(), 4);
    assert_eq!(list_version_sources(&conn, &art_id, &v1_id).unwrap().len(), 4);

    // Delete local CSV asset row -> snapshot survives with assetMissing warning + hash intact!
    conn.execute("DELETE FROM assets WHERE id = ?1", [&asset_id]).unwrap();
    let reloaded_v1 = list_version_sources(&conn, &art_id, &v1_id).unwrap();
    let f1_after = reloaded_v1.iter().find(|b| b.local_label == "F1").unwrap();
    assert_eq!(f1_after.verification_status, SourceVerificationStatus::AssetMissing);
    assert_eq!(f1_after.snapshot.asset_sha256.as_deref(), Some("csv-sha-1"));
    assert!(f1_after.snapshot.warnings.iter().any(|w| w == "assetMissing"));

    // Verify exports (Markdown footnotes, JSON manifest, PNG attribution summary).
    let md = to_markdown_footnotes(v1_text, &reloaded_v1);
    assert!(md.contains("根据搜索摘要"));
    assert!(md.contains("来源待核实"));
    assert!(md.contains("[可能转载]"));
    assert!(md.contains("日期未知"));
    assert!(md.contains("原附件已移除"));

    let manifest = to_json_manifest("artifact", &art_id, Some(&v1_id), v1_text, &reloaded_v1);
    assert_eq!(manifest.sources.len(), 4);
    assert_eq!(manifest.unverified_labels, vec!["B99".to_owned()]);

    let png_note = to_png_attribution_summary("季度研究报告", v1_text, &reloaded_v1);
    assert!(png_note.contains("根据搜索摘要"));
    assert!(png_note.contains("[B99] 来源待核实"));

    // Copy retained bindings smoke check.
    let v4_id = insert_version(&conn, &art_id, &v3_id, "v4", "h4");
    let copied = copy_bindings_to_version(&conn, &art_id, &v3_id, &v4_id, Some(&["B1".into(), "F1".into()])).unwrap();
    assert_eq!(copied.len(), 2);
}

#[test]
fn budget_ledger_enforces_idempotency_reuse_timeout_billing_zero_reject_and_restart_reconfirm() {
    let (conn, conv_id, _, _) = setup_conv_and_artifact();
    let run = create_run(
        &conn,
        &CreateRunInput {
            conversation_id: conv_id,
            request_id: Some("req-b".into()),
            goal: "预算控制测试".into(),
            subquestions: Vec::new(),
            expected_output: None,
            mode: ResearchMode::Research,
            allowed_provider_id: Some("p1".into()),
            allowed_provider_name: Some("Exa".into()),
            allowed_provider_kind: Some(SearchProviderKind::Exa),
            allowed_provider_revision: Some(1),
            budget_limit: None, // default = 2
            initial_stage: ResearchStage::Draft,
        },
    )
    .unwrap();
    assert_eq!(run.budget_limit, 2);
    assert_eq!(run.budget_used, 0);
    transition_stage(&conn, &run.id, ResearchStage::AwaitingConfirm, None, None).unwrap();
    transition_stage(&conn, &run.id, ResearchStage::Searching, None, None).unwrap();

    let base_input = |call_id: &str, query: &str, turn: u32| DispatchBatchInput {
        run_id: run.id.clone(),
        call_id: Some(call_id.into()),
        turn_index: turn,
        query_hash: compute_query_hash("p1", Some(1), query, None, None, 5, false),
        query_text: query.into(),
        filters: serde_json::json!({}),
        provider_id: "p1".into(),
        provider_name: "Exa".into(),
        provider_kind: SearchProviderKind::Exa,
        provider_revision: 1,
    };

    // Rejected attempt = 0 budget spent.
    let rej = record_unbilled_batch(&conn, &base_input("rej-1", "secret", 1), BatchStatus::Rejected, Some("user denied")).unwrap();
    assert!(!rej.counted_toward_budget);
    assert_eq!(get_run(&conn, &run.id).unwrap().budget_used, 0);

    // First sent request succeeds (budget_used = 1).
    let b1 = match begin_batch_dispatch(&conn, &base_input("call-1", "alpha", 1)).unwrap() {
        DispatchOutcome::Proceed(b) => b,
        other => panic!("expected proceed, got {other:?}"),
    };
    finish_batch(&conn, &b1.id, BatchStatus::Completed, 90, 2, None).unwrap();
    assert_eq!(get_run(&conn, &run.id).unwrap().budget_used, 1);

    // Same (run_id, call_id) is strictly idempotent (0 extra spend).
    assert!(matches!(
        begin_batch_dispatch(&conn, &base_input("call-1", "alpha", 1)).unwrap(),
        DispatchOutcome::IdempotentExisting(_)
    ));
    assert_eq!(get_run(&conn, &run.id).unwrap().budget_used, 1);

    // Identical query+filter with new call_id reuses completed batch (0 extra spend).
    assert!(matches!(
        begin_batch_dispatch(&conn, &base_input("call-2", "  ALPHA  ", 1)).unwrap(),
        DispatchOutcome::ReuseExisting { .. }
    ));
    assert_eq!(get_run(&conn, &run.id).unwrap().budget_used, 1);

    // Second sent request times out -> STILL counts as used (budget_used = 2)!
    let b2 = match begin_batch_dispatch(&conn, &base_input("call-3", "beta", 1)).unwrap() {
        DispatchOutcome::Proceed(b) => b,
        other => panic!("expected proceed, got {other:?}"),
    };
    finish_batch(
        &conn,
        &b2.id,
        BatchStatus::Timeout,
        10_000,
        0,
        Some(&AppError::new(ErrorKind::Network, "timed out")),
    )
    .unwrap();
    assert_eq!(get_run(&conn, &run.id).unwrap().budget_used, 2);

    // Third request blocked BEFORE sending (budget exhausted AND turn cap reached).
    assert!(begin_batch_dispatch(&conn, &base_input("call-4", "gamma", 1)).is_err());

    // Raising budget above 6 rejected; raising to 3 allows turn 2 ONLY (turn 1 stays capped at 2).
    assert!(update_budget_limit(&conn, &run.id, 7).is_err());
    update_budget_limit(&conn, &run.id, 3).unwrap();
    assert!(begin_batch_dispatch(&conn, &base_input("call-4", "gamma", 1)).is_err());

    // Simulate offline/restart -> reconfirm required, blocks dispatch until confirm_resume.
    assert_eq!(pause_active_runs_for_restart(&conn).unwrap(), 1);
    let paused = get_run(&conn, &run.id).unwrap();
    assert!(paused.reconfirm_required);
    assert_eq!(paused.stage, ResearchStage::AwaitingConfirm);
    assert!(begin_batch_dispatch(&conn, &base_input("call-4", "gamma", 2)).is_err());

    let resumed = confirm_resume(&conn, &run.id, Some("继续核验 gamma"), Some(3)).unwrap();
    assert!(!resumed.reconfirm_required);
    transition_stage(&conn, &run.id, ResearchStage::Searching, None, None).unwrap();
    assert!(matches!(
        begin_batch_dispatch(&conn, &base_input("call-4", "gamma", 2)).unwrap(),
        DispatchOutcome::Proceed(_)
    ));
    assert_eq!(get_run(&conn, &run.id).unwrap().budget_used, 3);
}
