//! Isolated SQLite performance benchmark for `002-conversation-reliability`.
//! Run explicitly with:
//! `cargo test --manifest-path src-tauri/Cargo.toml --test conversation_perf_bench -- --ignored --nocapture`

use musecanvas_lib::citations::binding::{
    bind_sources_to_message, insert_source_snapshot, list_message_sources, list_messages_sources,
};
use musecanvas_lib::citations::{
    CitationLabelGroup, SnippetBasis, SourceBindingDraft, SourceKind, SourceSnapshotInput,
};
use musecanvas_lib::contract::{
    AssetKind, AssetParseStatus, MessageRole, ToolCallStatus, ToolCallSummary,
};
use musecanvas_lib::db;
use musecanvas_lib::repo;
use musecanvas_lib::repo::asset::UpsertAssetInput;
use rusqlite::{ffi, Connection};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

fn bench_db_path(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("musecanvas-perf-bench");
    std::fs::create_dir_all(&dir).expect("create bench dir");
    let path = dir.join(name);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(format!("{}-wal", path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", path.display()));
    path
}

fn median_ms(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(|a, b| a.total_cmp(b));
    let mid = samples.len() / 2;
    if samples.len() % 2 == 1 {
        samples[mid]
    } else {
        (samples[mid - 1] + samples[mid]) / 2.0
    }
}

unsafe extern "C" fn trace_stmt_cb(
    _mask: std::ffi::c_uint,
    ctx: *mut c_void,
    _p: *mut c_void,
    _x: *mut c_void,
) -> std::ffi::c_int {
    if !ctx.is_null() {
        let counter = &*(ctx as *const AtomicUsize);
        counter.fetch_add(1, Ordering::Relaxed);
    }
    0
}

struct SeededSample {
    conversation_id: String,
    #[allow(dead_code)]
    total_messages: usize,
    cited_messages: usize,
    attached_messages: usize,
    sample_message_ids: Vec<String>,
}

fn seed_sample(
    conn: &mut Connection,
    title: &str,
    total_messages: usize,
    cited_target: usize,
    attached_target: usize,
) -> SeededSample {
    let conv = repo::conversation::create(conn, title).expect("create conversation");
    let tx = conn.transaction().expect("begin seed tx");

    let mut asset_ids = Vec::new();
    for i in 0..8 {
        let sha = format!("{:064x}", i + 1000 + total_messages * 100);
        let asset = repo::asset::upsert_by_sha256(
            &tx,
            UpsertAssetInput {
                sha256: &sha,
                original_name: &format!("report-{i}.pdf"),
                kind: AssetKind::Pdf,
                mime: "application/pdf",
                size_bytes: 128 * 1024,
                relative_path: &format!("assets/{sha}.pdf"),
                parse_status: AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .expect("upsert asset");
        asset_ids.push(asset.id);
    }

    let mut source_ids = Vec::new();
    for i in 0..12 {
        let snap = insert_source_snapshot(
            &tx,
            &SourceSnapshotInput {
                kind: SourceKind::Web,
                origin_key: Some(format!("bench:{title}:src:{i}")),
                title: format!("Benchmark Reference #{i}"),
                safe_url: Some(format!("https://example.invalid/ref/{i}")),
                canonical_url: Some(format!("https://example.invalid/ref/{i}")),
                domain: Some("example.invalid".to_owned()),
                retrieved_at: 1_700_000_000_000 + i as i64,
                published_at: None,
                provider_id: Some("bench-provider".to_owned()),
                provider_display_name: Some("BenchSearch".to_owned()),
                provider_kind: None,
                batch_id: None,
                run_id: None,
                query_text: Some("benchmark query".to_owned()),
                snippet: format!("Reference snippet {i} with concrete factual evidence for benchmark validation."),
                snippet_basis: SnippetBasis::SearchSnippet,
                supports_facts: true,
                asset_id: None,
                asset_sha256: None,
                asset_name: None,
                locator: None,
                warnings: Vec::new(),
                duplicate_of_source_id: None,
                republication_of_source_id: None,
            },
        )
        .expect("insert source snapshot");
        source_ids.push(snap.id);
    }

    let base_ts: i64 = 1_730_000_000_000;
    let mut cited_count = 0usize;
    let mut attached_count = 0usize;
    let mut sample_ids = Vec::with_capacity(total_messages);

    for idx in 0..total_messages {
        let is_assistant = idx % 2 == 1;
        let role = if is_assistant {
            MessageRole::Assistant
        } else {
            MessageRole::User
        };
        let wants_cite = is_assistant && cited_count < cited_target;
        let wants_attach = !is_assistant && attached_count < attached_target;

        let content = if is_assistant {
            let cite_suffix = if wants_cite { " [A1] [B1]" } else { "" };
            format!(
                "### 第 {idx} 轮分析结论{cite_suffix}\n\n这里是一段包含 **Markdown**、`code` 和表格的回复内容。\n\n```ts\nexport const step{idx} = {idx} * 2\n```\n\n| 指标 | 数值 |\n| --- | --- |\n| 序号 | {idx} |\n"
            )
        } else {
            format!("请分析第 {idx} 项业务指标并给出结构化总结。")
        };

        let msg_id = repo::new_id();
        let created_at = base_ts + (idx as i64) * 1000;
        let tool_calls_json = if is_assistant && idx % 6 == 1 {
            let calls = vec![ToolCallSummary {
                call_id: format!("call-{idx}"),
                tool_name: "web.search".to_owned(),
                tool_display_name: None,
                status: ToolCallStatus::Completed,
                summary: format!("已检索第 {idx} 组资料"),
                side_effect_committed: false,
                outcome_uncertain: false,
                artifact_id: None,
                artifact_version_id: None,
                artifact_title: None,
                artifact_type: None,
                artifact_operation: None,
                compute_result: None,
            }];
            Some(serde_json::to_string(&calls).unwrap())
        } else {
            None
        };

        tx.execute(
            "INSERT INTO messages (id, conversation_id, role, content, status, model_id, tool_calls, created_at)
             VALUES (?1, ?2, ?3, ?4, 'done', ?5, ?6, ?7)",
            rusqlite::params![
                msg_id,
                conv.id,
                role.as_str(),
                content,
                if is_assistant { Some("bench-model") } else { None::<&str> },
                tool_calls_json,
                created_at
            ],
        )
        .expect("insert message");

        if wants_cite {
            cited_count += 1;
            let s1 = &source_ids[idx % source_ids.len()];
            let s2 = &source_ids[(idx + 1) % source_ids.len()];
            bind_sources_to_message(
                &tx,
                &msg_id,
                &[
                    SourceBindingDraft {
                        source_id: s1.clone(),
                        local_label: "A1".to_owned(),
                        label_group: CitationLabelGroup::Manual,
                        position: Some(0),
                        anchor: None,
                    },
                    SourceBindingDraft {
                        source_id: s2.clone(),
                        local_label: "B1".to_owned(),
                        label_group: CitationLabelGroup::AutoBatch,
                        position: Some(1),
                        anchor: None,
                    },
                ],
            )
            .expect("bind message sources");
        }

        if wants_attach {
            attached_count += 1;
            let aid = &asset_ids[idx % asset_ids.len()];
            tx.execute(
                "INSERT INTO message_assets (id, message_id, asset_id, local_label, slice_json, selected_for_send, created_at)
                 VALUES (?1, ?2, ?3, 'F1', NULL, 1, ?4)",
                rusqlite::params![repo::new_id(), msg_id, aid, created_at],
            )
            .expect("insert message_asset");
        }

        sample_ids.push(msg_id);
    }

    tx.commit().expect("commit seed tx");
    SeededSample {
        conversation_id: conv.id,
        total_messages,
        cited_messages: cited_count,
        attached_messages: attached_count,
        sample_message_ids: sample_ids,
    }
}

fn is_cite_candidate(msg: &musecanvas_lib::contract::Message) -> bool {
    if msg.role != MessageRole::Assistant {
        return false;
    }
    if msg.content.contains("[A") || msg.content.contains("[B") || msg.content.contains("[F") {
        return true;
    }
    msg.tool_calls.iter().any(|tc| {
        tc.tool_name == "web.fetch" || tc.tool_name == "web.browse" || tc.tool_name == "web.search"
    })
}

#[test]
#[ignore]
fn baseline_sqlite_benchmark() {
    let db_path = bench_db_path("baseline_v1.db");
    let mut conn = db::open(&db_path).expect("open bench db");
    let sqlite_ver: String = conn
        .query_row("SELECT sqlite_version()", [], |r| r.get(0))
        .expect("sqlite version");
    let var_limit = unsafe { ffi::sqlite3_limit(conn.handle(), ffi::SQLITE_LIMIT_VARIABLE_NUMBER, -1) };
    println!("SQLite version: {sqlite_ver}");
    println!("SQLITE_LIMIT_VARIABLE_NUMBER: {var_limit}");

    let sample_a = seed_sample(&mut conn, "Sample A (200 cited)", 400, 200, 0);
    let sample_b = seed_sample(&mut conn, "Sample B (1000 mixed)", 1000, 100, 100);
    let sample_c = seed_sample(&mut conn, "Sample C (5000 mixed)", 5000, 200, 400);
    let sample_d = seed_sample(&mut conn, "Sample D (10000 mixed)", 10000, 200, 800);

    let sql_counter = Box::new(AtomicUsize::new(0));
    let counter_ptr = &*sql_counter as *const AtomicUsize as *mut c_void;
    unsafe {
        ffi::sqlite3_trace_v2(
            conn.handle(),
            ffi::SQLITE_TRACE_STMT as std::ffi::c_uint,
            Some(trace_stmt_cb),
            counter_ptr,
        );
    }

    for (label, sample) in [
        ("A: 400 msgs (200 cited)", &sample_a),
        ("B: 1000 mixed (100 cited, 100 att)", &sample_b),
        ("C: 5000 mixed (200 cited, 400 att)", &sample_c),
        ("D: 10000 mixed (200 cited, 800 att)", &sample_d),
    ] {
        // Warmup
        let _ = repo::message::list(&conn, &sample.conversation_id).unwrap();

        let mut list_times = Vec::new();
        let mut total_times = Vec::new();
        let mut last_sql_list = 0usize;
        let mut last_sql_total = 0usize;
        let mut last_msg_count = 0usize;
        let mut last_source_calls = 0usize;
        let mut last_payload_bytes = 0usize;

        for _ in 0..5 {
            sql_counter.store(0, Ordering::Relaxed);
            let t0 = Instant::now();
            let msgs = repo::message::list(&conn, &sample.conversation_id).unwrap();
            let t_list = t0.elapsed().as_secs_f64() * 1000.0;
            last_sql_list = sql_counter.load(Ordering::Relaxed);
            last_msg_count = msgs.len();
            last_payload_bytes = serde_json::to_vec(&msgs).unwrap().len();

            let candidates: Vec<&str> = msgs
                .iter()
                .filter(|m| is_cite_candidate(m))
                .map(|m| m.id.as_str())
                .collect();
            last_source_calls = candidates.len();
            for mid in &candidates {
                let _ = list_message_sources(&conn, mid).unwrap();
            }
            let t_total = t0.elapsed().as_secs_f64() * 1000.0;
            last_sql_total = sql_counter.load(Ordering::Relaxed);

            list_times.push(t_list);
            total_times.push(t_total);
        }

        println!(
            "[BEFORE] {label} | loaded_msgs={last_msg_count} | cited={} | att={} | list_median={:.2}ms | list+N+1_sources_median={:.2}ms | sql_list={last_sql_list} | sql_total={last_sql_total} | source_ipcs={last_source_calls} | json_bytes={last_payload_bytes}",
            sample.cited_messages,
            sample.attached_messages,
            median_ms(list_times),
            median_ms(total_times),
        );
    }

    // Verify SQLite parameter limit vulnerability on list_for_messages when limit is exceeded.
    unsafe {
        ffi::sqlite3_limit(conn.handle(), ffi::SQLITE_LIMIT_VARIABLE_NUMBER, 999);
    }
    let over_limit_ids: Vec<String> = sample_b.sample_message_ids.clone(); // 1000 > 999
    let raw_err = repo::asset::list_for_messages(&conn, &over_limit_ids);
    println!(
        "[BEFORE] list_for_messages(1000 ids with limit=999) result: is_err={} err={:?}",
        raw_err.is_err(),
        raw_err.err().map(|e| e.message)
    );
    let silent_list = repo::message::list(&conn, &sample_b.conversation_id).unwrap();
    let silent_att_count = silent_list.iter().filter(|m| !m.attachments.is_empty()).count();
    println!(
        "[BEFORE] repo::message::list(1000 msgs with limit=999) returned Ok with attachments_present={silent_att_count} (expected 100! silently dropped!)"
    );

    // Disable trace callback before dropping sql_counter
    unsafe {
        ffi::sqlite3_trace_v2(conn.handle(), 0, None, std::ptr::null_mut());
    }
    drop(conn);
    let _ = std::fs::remove_file(&db_path);
}

#[test]
#[ignore]
fn phase2_sqlite_benchmark() {
    let db_path = bench_db_path("phase2_v1.db");
    let mut conn = db::open(&db_path).expect("open bench db");
    let sample_a = seed_sample(&mut conn, "Sample A (200 cited)", 400, 200, 0);
    let sample_b = seed_sample(&mut conn, "Sample B (1000 mixed)", 1000, 100, 100);
    let sample_c = seed_sample(&mut conn, "Sample C (5000 mixed)", 5000, 200, 400);
    let sample_d = seed_sample(&mut conn, "Sample D (10000 mixed)", 10000, 200, 800);

    let sql_counter = Box::new(AtomicUsize::new(0));
    let counter_ptr = &*sql_counter as *const AtomicUsize as *mut c_void;
    unsafe {
        ffi::sqlite3_trace_v2(
            conn.handle(),
            ffi::SQLITE_TRACE_STMT as std::ffi::c_uint,
            Some(trace_stmt_cb),
            counter_ptr,
        );
    }

    for (label, sample) in [
        ("A: 400 msgs (200 cited)", &sample_a),
        ("B: 1000 mixed (100 cited, 100 att)", &sample_b),
        ("C: 5000 mixed (200 cited, 400 att)", &sample_c),
        ("D: 10000 mixed (200 cited, 800 att)", &sample_d),
    ] {
        let _ = repo::message::list(&conn, &sample.conversation_id).unwrap();
        let mut total_times = Vec::new();
        let mut last_sql_total = 0usize;
        let mut last_source_ipcs = 0usize;
        for _ in 0..5 {
            sql_counter.store(0, Ordering::Relaxed);
            let t0 = Instant::now();
            let msgs = repo::message::list(&conn, &sample.conversation_id).unwrap();
            let candidates: Vec<String> = msgs
                .iter()
                .filter(|m| is_cite_candidate(m))
                .map(|m| m.id.clone())
                .collect();
            last_source_ipcs = candidates.len().div_ceil(100);
            for chunk in candidates.chunks(100) {
                let _ = list_messages_sources(&conn, &sample.conversation_id, chunk).unwrap();
            }
            total_times.push(t0.elapsed().as_secs_f64() * 1000.0);
            last_sql_total = sql_counter.load(Ordering::Relaxed);
        }
        println!(
            "[PHASE2] {label} | list+batched_sources_median={:.2}ms | sql_total={last_sql_total} | source_ipcs={last_source_ipcs}",
            median_ms(total_times),
        );
    }

    // Verify chunked attachments succeed under limit=999 with 100% attachments preserved!
    unsafe {
        ffi::sqlite3_limit(conn.handle(), ffi::SQLITE_LIMIT_VARIABLE_NUMBER, 999);
    }
    let msgs_b = repo::message::list(&conn, &sample_b.conversation_id).unwrap();
    let att_count = msgs_b.iter().filter(|m| !m.attachments.is_empty()).count();
    println!("[PHASE2] repo::message::list(1000 msgs with limit=999) attachments_present={att_count} (expected 100)");
    assert_eq!(att_count, 100);

    unsafe {
        ffi::sqlite3_trace_v2(conn.handle(), 0, None, std::ptr::null_mut());
    }
    drop(conn);
    let _ = std::fs::remove_file(&db_path);
}

#[test]
#[ignore]
fn phase3_sqlite_benchmark() {
    let db_path = bench_db_path("phase3_v1.db");
    let mut conn = db::open(&db_path).expect("open bench db");
    let sample_a = seed_sample(&mut conn, "Sample A (200 cited)", 400, 200, 0);
    let sample_b = seed_sample(&mut conn, "Sample B (1000 mixed)", 1000, 100, 100);
    let sample_c = seed_sample(&mut conn, "Sample C (5000 mixed)", 5000, 200, 400);
    let sample_d = seed_sample(&mut conn, "Sample D (10000 mixed)", 10000, 200, 800);

    let sql_counter = Box::new(AtomicUsize::new(0));
    let counter_ptr = &*sql_counter as *const AtomicUsize as *mut c_void;
    unsafe {
        ffi::sqlite3_trace_v2(
            conn.handle(),
            ffi::SQLITE_TRACE_STMT as std::ffi::c_uint,
            Some(trace_stmt_cb),
            counter_ptr,
        );
    }

    for (label, sample) in [
        ("A: 400 msgs (200 cited)", &sample_a),
        ("B: 1000 mixed (100 cited, 100 att)", &sample_b),
        ("C: 5000 mixed (200 cited, 400 att)", &sample_c),
        ("D: 10000 mixed (200 cited, 800 att)", &sample_d),
    ] {
        // Warmup
        let _ = repo::message::list_page_before(&conn, &sample.conversation_id, None, 100).unwrap();

        let mut page_times = Vec::new();
        let mut total_times = Vec::new();
        let mut last_sql_page = 0usize;
        let mut last_sql_total = 0usize;
        let mut last_loaded = 0usize;
        let mut last_source_ipcs = 0usize;
        let mut last_payload_bytes = 0usize;

        for _ in 0..5 {
            sql_counter.store(0, Ordering::Relaxed);
            let t0 = Instant::now();
            let page =
                repo::message::list_page_before(&conn, &sample.conversation_id, None, 100).unwrap();
            let t_page = t0.elapsed().as_secs_f64() * 1000.0;
            last_sql_page = sql_counter.load(Ordering::Relaxed);
            last_loaded = page.messages.len();
            last_payload_bytes = serde_json::to_vec(&page).unwrap().len();

            let candidates: Vec<String> = page
                .messages
                .iter()
                .filter(|m| is_cite_candidate(m))
                .map(|m| m.id.clone())
                .collect();
            last_source_ipcs = candidates.len().div_ceil(100);
            for chunk in candidates.chunks(100) {
                let _ = list_messages_sources(&conn, &sample.conversation_id, chunk).unwrap();
            }
            let t_total = t0.elapsed().as_secs_f64() * 1000.0;
            last_sql_total = sql_counter.load(Ordering::Relaxed);

            page_times.push(t_page);
            total_times.push(t_total);
        }

        println!(
            "[PHASE3] {label} | loaded_msgs={last_loaded} | page_median={:.2}ms | page+batched_sources_median={:.2}ms | sql_page={last_sql_page} | sql_total={last_sql_total} | source_ipcs={last_source_ipcs} | json_bytes={last_payload_bytes}",
            median_ms(page_times),
            median_ms(total_times),
        );
    }

    // Also measure Sample C jump-around middle (#2500)
    let mid_id = &sample_c.sample_message_ids[2500];
    let mut jump_times = Vec::new();
    let mut jump_sql = 0usize;
    let mut jump_loaded = 0usize;
    for _ in 0..5 {
        sql_counter.store(0, Ordering::Relaxed);
        let t0 = Instant::now();
        let around =
            repo::message::list_page_around(&conn, &sample_c.conversation_id, mid_id, 50, 50)
                .unwrap();
        jump_times.push(t0.elapsed().as_secs_f64() * 1000.0);
        jump_sql = sql_counter.load(Ordering::Relaxed);
        jump_loaded = around.messages.len();
    }
    println!(
        "[PHASE3] C jump_around(#2500/5000) | loaded_msgs={jump_loaded} | median={:.2}ms | sql_total={jump_sql}",
        median_ms(jump_times),
    );

    unsafe {
        ffi::sqlite3_trace_v2(conn.handle(), 0, None, std::ptr::null_mut());
    }
    drop(conn);
    let _ = std::fs::remove_file(&db_path);
}
