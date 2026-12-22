use super::*;
use crate::contract::{ErrorKind, MessageRole, MessageStatus, SystemPromptMode};
use crate::repo::{artifact, conversation, message, test_conn};
use rusqlite::params;
use std::path::PathBuf;

fn temp_dir(label: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("tmp")
        .join(format!("musecanvas-projects-{label}-{}", crate::repo::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn insert_asset(
    conn: &rusqlite::Connection,
    sha: &str,
    name: &str,
    confirmed: bool,
) -> String {
    let id = crate::repo::new_id();
    let now = crate::repo::now_ms();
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

#[test]
fn duplicate_project_names_are_allowed_and_isolated_by_id() {
    let conn = test_conn();
    let a = repo::create(&conn, "季度经营复盘", Some("项目甲"), Some("甲指令")).unwrap();
    let b = repo::create(&conn, "季度经营复盘", Some("项目乙"), Some("乙指令")).unwrap();
    assert_ne!(a.id, b.id);
    assert_eq!(a.name, b.name);

    let list = repo::list(&conn, false).unwrap();
    assert_eq!(list.len(), 2);

    let renamed = repo::rename(&conn, &a.id, "季度经营复盘-已改名").unwrap();
    assert_eq!(renamed.name, "季度经营复盘-已改名");
    assert_eq!(repo::get_project(&conn, &b.id).unwrap().name, "季度经营复盘");

    let archived = repo::set_archived(&conn, &b.id, true).unwrap();
    assert!(archived.archived);
    assert_eq!(repo::list(&conn, false).unwrap().len(), 1);
    assert_eq!(repo::list(&conn, true).unwrap().len(), 2);
}

#[test]
fn editing_instructions_versions_revisions_without_mutating_history() {
    let conn = test_conn();
    let p = repo::create(&conn, "季度经营复盘", None, Some("v1 rule")).unwrap();
    assert_eq!(p.current_instruction_revision, Some(1));
    let conv = conversation::create(&conn, "分析").unwrap();
    repo::move_conversation(&conn, &conv.id, Some(&p.id)).unwrap();

    let rev1 = resolve_active_project_instruction(&conn, &conv.id)
        .unwrap()
        .unwrap();
    assert_eq!(rev1.revision, 1);
    assert_eq!(rev1.content, "v1 rule");

    // Simulate historical message recording revision 1.
    let msg1 = message::insert(
        &conn,
        &conv.id,
        MessageRole::User,
        "第一轮请求",
        MessageStatus::Done,
        None,
    )
    .unwrap();
    conn.execute(
        "UPDATE messages SET project_instruction_revision_id = ?1, project_instruction_revision = ?2 WHERE id = ?3",
        params![rev1.revision_id, rev1.revision as i64, msg1.id],
    )
    .unwrap();

    let rev2 = repo::update_instructions(&conn, &p.id, "v2 rule").unwrap();
    assert_eq!(rev2.revision, 2);
    assert_ne!(rev2.id, rev1.revision_id);

    // Subsequent request sees v2, historical message retains v1 reference!
    let active_after = resolve_active_project_instruction(&conn, &conv.id)
        .unwrap()
        .unwrap();
    assert_eq!(active_after.revision, 2);
    assert_eq!(active_after.content, "v2 rule");

    let (hist_rev_id, hist_rev_num): (String, i64) = conn
        .query_row(
            "SELECT project_instruction_revision_id, project_instruction_revision FROM messages WHERE id = ?1",
            [&msg1.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(hist_rev_id, rev1.revision_id);
    assert_eq!(hist_rev_num, 1);

    let history = repo::list_instruction_revisions(&conn, &p.id).unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].content, "v2 rule");
    assert_eq!(history[1].content, "v1 rule");
}

#[test]
fn conversation_migration_and_project_delete_never_cascade_data() {
    let data_dir = temp_dir("no-cascade");
    let conn = test_conn();
    let p = repo::create(&conn, "待删除项目", None, Some("规则")).unwrap();
    let conv = conversation::create(&conn, "重要对话").unwrap();
    let msg = message::insert(
        &conn,
        &conv.id,
        MessageRole::User,
        "不能丢失的消息",
        MessageStatus::Done,
        None,
    )
    .unwrap();
    let art = artifact::create(
        &conn,
        &data_dir,
        &conv.id,
        crate::contract::ArtifactType::Markdown,
        "重要报告",
        "# 不应被删除",
        None,
        "user",
        Some(&msg.id),
        None,
        None,
        None,
    )
    .unwrap();
    let asset_id = insert_asset(&conn, "sha-keep-me", "revenue.csv", true);
    let asset_file = data_dir.join("assets").join("sha-keep-me.csv");
    std::fs::create_dir_all(asset_file.parent().unwrap()).unwrap();
    std::fs::write(&asset_file, "q,rev\nQ1,100\n").unwrap();

    repo::move_conversation(&conn, &conv.id, Some(&p.id)).unwrap();
    repo::attach_asset(&conn, &p.id, &asset_id, None, None, true).unwrap();

    let impact = repo::delete_impact(&conn, &p.id).unwrap();
    assert_eq!(impact.conversation_count, 1);
    assert_eq!(impact.artifact_count, 1);
    assert_eq!(impact.asset_count, 1);

    let res = repo::delete(&conn, &p.id).unwrap();
    assert_eq!(res.unassigned_conversations, 1);

    // Conversation becomes independent (NULL project_id), messages/artifacts/assets/file intact!
    let proj_after: Option<String> = conn
        .query_row(
            "SELECT project_id FROM conversations WHERE id = ?1",
            [&conv.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(proj_after, None);
    assert_eq!(message::get(&conn, &msg.id).unwrap().content, "不能丢失的消息");
    assert_eq!(
        artifact::read(&conn, &data_dir, &art.id, None)
            .unwrap()
            .content,
        "# 不应被删除"
    );
    let ref_count: i64 = conn
        .query_row("SELECT ref_count FROM assets WHERE id = ?1", [&asset_id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(ref_count, 0);
    assert!(asset_file.exists());

    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn project_a_and_b_same_filename_zero_cross_project_leakage_and_revocation() {
    let conn = test_conn();
    let proj_a = repo::create(&conn, "项目甲", None, None).unwrap();
    let proj_b = repo::create(&conn, "项目乙", None, None).unwrap();

    let conv_a = conversation::create(&conn, "甲会话").unwrap();
    let conv_b = conversation::create(&conn, "乙会话").unwrap();
    let conv_ind = conversation::create(&conn, "独立会话").unwrap();
    repo::move_conversation(&conn, &conv_a.id, Some(&proj_a.id)).unwrap();
    repo::move_conversation(&conn, &conv_b.id, Some(&proj_b.id)).unwrap();

    // Same filename, different content hashes (isolated assets).
    let asset_a = insert_asset(&conn, "sha-project-a-data", "report.csv", true);
    let asset_b = insert_asset(&conn, "sha-project-b-data", "report.csv", true);
    let asset_unconfirmed = insert_asset(&conn, "sha-unconfirmed", "draft.csv", false);

    // Default visibility != sendability (unselected asset must NOT enter context).
    repo::attach_asset(&conn, &proj_a.id, &asset_a, None, None, false).unwrap();
    assert!(filter_context_project_assets(&conn, &conv_a.id, None)
        .unwrap()
        .is_empty());

    // Unconfirmed asset cannot be selected for model context.
    let err = repo::attach_asset(&conn, &proj_a.id, &asset_unconfirmed, None, None, true)
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Invalid);

    // Explicit opt-in selects only project A's asset for conv_a.
    repo::set_asset_selected(&conn, &proj_a.id, &asset_a, true, None).unwrap();
    repo::attach_asset(&conn, &proj_b.id, &asset_b, None, None, true).unwrap();

    let ctx_a = filter_context_project_assets(&conn, &conv_a.id, None).unwrap();
    assert_eq!(ctx_a.len(), 1);
    assert_eq!(ctx_a[0].asset_id, asset_a);
    assert_eq!(ctx_a[0].sha256, "sha-project-a-data");

    // Cross-project explicit request MUST fail loudly.
    assert_eq!(
        filter_context_project_assets(&conn, &conv_a.id, Some(&[asset_b.clone()]))
            .unwrap_err()
            .kind,
        ErrorKind::Invalid
    );
    assert_eq!(
        validate_asset_access(&conn, &conv_a.id, Some(&proj_a.id), &asset_b)
            .unwrap_err()
            .kind,
        ErrorKind::Invalid
    );
    assert_eq!(
        validate_conversation_in_project(&conn, &conv_b.id, &proj_a.id)
            .unwrap_err()
            .kind,
        ErrorKind::Invalid
    );

    // Independent conversation cannot access or inject project assets.
    assert!(filter_context_project_assets(&conn, &conv_ind.id, None)
        .unwrap()
        .is_empty());
    assert_eq!(
        filter_context_project_assets(&conn, &conv_ind.id, Some(&[asset_a.clone()]))
            .unwrap_err()
            .kind,
        ErrorKind::Invalid
    );

    // Permission revocation: unselecting removes it from context immediately.
    repo::set_asset_selected(&conn, &proj_a.id, &asset_a, false, None).unwrap();
    assert!(filter_context_project_assets(&conn, &conv_a.id, None)
        .unwrap()
        .is_empty());
}

#[test]
fn context_conflict_modes_and_legacy_null_project_id() {
    let conn = test_conn();
    let legacy_conv = conversation::create(&conn, "旧版独立会话").unwrap();
    let project_id: Option<String> = conn
        .query_row(
            "SELECT project_id FROM conversations WHERE id = ?1",
            [&legacy_conv.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(project_id, None);
    assert!(resolve_active_project_instruction(&conn, &legacy_conv.id)
        .unwrap()
        .is_none());

    let p = repo::create(&conn, "项目", None, Some("PROJECT INS")).unwrap();
    repo::move_conversation(&conn, &legacy_conv.id, Some(&p.id)).unwrap();
    let pref = resolve_active_project_instruction(&conn, &legacy_conv.id)
        .unwrap()
        .unwrap();

    let append_res = compose_user_instructions(
        "GLOBAL INS",
        Some(&pref),
        SystemPromptMode::Append,
        Some("CONV INS"),
    );
    assert_eq!(
        append_res.text.as_deref(),
        Some("GLOBAL INS\n\nPROJECT INS\n\nCONV INS")
    );
    assert_eq!(append_res.project_instruction_revision, Some(1));

    let replace_res = compose_user_instructions(
        "GLOBAL INS",
        Some(&pref),
        SystemPromptMode::Replace,
        Some("CONV REPLACE"),
    );
    assert_eq!(replace_res.text.as_deref(), Some("CONV REPLACE"));
    assert!(replace_res.overrode_project_instructions);
    assert_eq!(
        attach_builtin_rules(replace_res.text, &["MANDATORY TOOL APPROVAL"]).as_deref(),
        Some("CONV REPLACE\n\nMANDATORY TOOL APPROVAL")
    );

    let empty_res = compose_user_instructions("GLOBAL INS", Some(&pref), SystemPromptMode::Empty, None);
    assert_eq!(empty_res.text, None);
    assert_eq!(
        attach_builtin_rules(empty_res.text, &["MANDATORY TOOL APPROVAL"]).as_deref(),
        Some("MANDATORY TOOL APPROVAL")
    );
}

#[test]
fn repo_validation_limits_icons_and_missing_project_errors() {
    use crate::contract::ProjectStyleOverride;

    let conn = test_conn();

    assert!(repo::create(&conn, "   ", None, None).is_err());
    assert!(repo::create(&conn, &"名".repeat(repo::MAX_PROJECT_NAME_CHARS + 1), None, None).is_err());
    assert!(repo::create(
        &conn,
        "有效项目",
        Some(&"d".repeat(repo::MAX_PROJECT_DESCRIPTION_CHARS + 1)),
        None
    )
    .is_err());
    assert!(repo::create(
        &conn,
        "有效项目",
        None,
        Some(&"x".repeat(repo::MAX_PROJECT_INSTRUCTIONS_CHARS + 1))
    )
    .is_err());

    // Blank initial instructions are ignored rather than creating an empty revision.
    let blank = repo::create(&conn, " 空白指令 ", Some(" 描述 "), Some("   \n ")).unwrap();
    assert_eq!(blank.name, "空白指令");
    assert_eq!(blank.description, " 描述 ");
    assert_eq!(blank.current_instruction_revision, None);
    assert!(repo::list_instruction_revisions(&conn, &blank.id).unwrap().is_empty());

    // Icon validation and defaulting.
    let default_icon =
        repo::create_with_icon(&conn, "图标1", None, None, Some("   ")).unwrap();
    assert_eq!(default_icon.icon, repo::DEFAULT_PROJECT_ICON);
    let custom_icon =
        repo::create_with_icon(&conn, "图标2", None, None, Some(" folder-2 ")).unwrap();
    assert_eq!(custom_icon.icon, "folder-2");
    assert!(repo::create_with_icon(&conn, "图标3", None, None, Some("BAD")).is_err());
    assert!(repo::create_with_icon(&conn, "图标4", None, None, Some("bad_icon")).is_err());
    assert!(
        repo::create_with_icon(&conn, "图标5", None, None, Some(&"a".repeat(33))).is_err()
    );
    assert!(repo::update_icon(&conn, &default_icon.id, "BAD").is_err());
    let updated_icon = repo::update_icon(&conn, &default_icon.id, "briefcase").unwrap();
    assert_eq!(updated_icon.icon, "briefcase");

    // Missing project updates return NotFound.
    for err in [
        repo::update_icon(&conn, "missing", "folder").unwrap_err(),
        repo::rename(&conn, "missing", "新名字").unwrap_err(),
        repo::update_description(&conn, "missing", "新描述").unwrap_err(),
        repo::set_archived(&conn, "missing", true).unwrap_err(),
        repo::update_style_override(&conn, "missing", None).unwrap_err(),
        repo::update_instructions(&conn, "missing", "规则").unwrap_err(),
        repo::delete_impact(&conn, "missing").unwrap_err(),
        repo::delete(&conn, "missing").unwrap_err(),
    ] {
        assert_eq!(err.kind, ErrorKind::NotFound);
        assert!(err.message.contains("missing"));
    }

    assert!(repo::rename(&conn, &blank.id, "长".repeat(repo::MAX_PROJECT_NAME_CHARS + 1).as_str()).is_err());
    assert!(repo::update_description(
        &conn,
        &blank.id,
        &"d".repeat(repo::MAX_PROJECT_DESCRIPTION_CHARS + 1)
    )
    .is_err());

    // Instruction revision increments from zero and rejects oversized content.
    let rev1 = repo::update_instructions(&conn, &blank.id, "第一版").unwrap();
    assert_eq!(rev1.revision, 1);
    let rev2 = repo::update_instructions(&conn, &blank.id, "第二版").unwrap();
    assert_eq!(rev2.revision, 2);
    assert!(repo::update_instructions(
        &conn,
        &blank.id,
        &"x".repeat(repo::MAX_PROJECT_INSTRUCTIONS_CHARS + 1)
    )
    .is_err());

    // Style override round-trip (valid custom and cleared None).
    let ov = ProjectStyleOverride::Custom {
        config: Default::default(),
    };
    let styled = repo::update_style_override(&conn, &blank.id, Some(&ov)).unwrap();
    assert_eq!(styled.style_override, Some(ov.clone()));
    let cleared = repo::update_style_override(&conn, &blank.id, None).unwrap();
    assert_eq!(cleared.style_override, None);

    // Corrupt style JSON in the row is tolerated as None.
    conn.execute(
        "UPDATE projects SET style_override_json = '{bad' WHERE id = ?1",
        [&blank.id],
    )
    .unwrap();
    assert_eq!(repo::get_project(&conn, &blank.id).unwrap().style_override, None);

    // Archive toggle false is accepted.
    let archived = repo::set_archived(&conn, &blank.id, true).unwrap();
    assert!(archived.archived);
    let unarchived = repo::set_archived(&conn, &blank.id, false).unwrap();
    assert!(!unarchived.archived);
}

#[test]
fn repo_move_conversation_validates_targets_and_decoding_errors() {
    let conn = test_conn();
    let p = repo::create(&conn, "移动目标", None, None).unwrap();
    let conv = conversation::create(&conn, "待移动会话").unwrap();

    let missing_project =
        repo::move_conversation(&conn, &conv.id, Some("missing-project")).unwrap_err();
    assert_eq!(missing_project.kind, ErrorKind::NotFound);

    let missing_conv =
        repo::move_conversation(&conn, "missing-conv", Some(&p.id)).unwrap_err();
    assert_eq!(missing_conv.kind, ErrorKind::NotFound);

    let moved = repo::move_conversation(&conn, &conv.id, Some(&p.id)).unwrap();
    assert_eq!(moved.project_id.as_deref(), Some(p.id.as_str()));
    assert_eq!(repo::list_conversations(&conn, &p.id).unwrap().len(), 1);

    let detached = repo::move_conversation(&conn, &conv.id, None).unwrap();
    assert_eq!(detached.project_id, None);
    assert!(repo::list_conversations(&conn, &p.id).unwrap().is_empty());

    // Invalid enum values persisted in conversations surface conversion errors.
    conn.execute(
        "UPDATE conversations SET system_prompt_mode = 'bogus' WHERE id = ?1",
        [&conv.id],
    )
    .unwrap();
    let bad_mode = repo::move_conversation(&conn, &conv.id, None).unwrap_err();
    assert_eq!(bad_mode.kind, ErrorKind::Internal);
    conn.execute(
        "UPDATE conversations SET system_prompt_mode = 'inherit' WHERE id = ?1",
        [&conv.id],
    )
    .unwrap();

    conn.execute(
        "UPDATE conversations SET tool_approval_policy = 'bogus' WHERE id = ?1",
        [&conv.id],
    )
    .unwrap();
    let bad_policy = repo::move_conversation(&conn, &conv.id, None).unwrap_err();
    assert_eq!(bad_policy.kind, ErrorKind::Internal);
    conn.execute(
        "UPDATE conversations SET tool_approval_policy = 'ask' WHERE id = ?1",
        [&conv.id],
    )
    .unwrap();

    // Negative context budget decodes as None; web_search/archived flags round-trip.
    conn.execute(
        "UPDATE conversations SET context_budget_tokens = -5, web_search_enabled = 1, archived = 1 WHERE id = ?1",
        [&conv.id],
    )
    .unwrap();
    let adjusted = repo::move_conversation(&conn, &conv.id, Some(&p.id)).unwrap();
    assert_eq!(adjusted.context_budget_tokens, None);
    assert!(adjusted.web_search_enabled);
    assert!(adjusted.archived);
}

#[test]
fn project_detail_lists_artifacts_assets_and_surfaces_corrupt_bindings() {
    use crate::contract::AssetSliceSelector;

    let data_dir = temp_dir("detail");
    let conn = test_conn();
    let p = repo::create(&conn, "详情项目", Some("描述"), Some("规则一")).unwrap();
    let conv = conversation::create(&conn, "详情会话").unwrap();
    repo::move_conversation(&conn, &conv.id, Some(&p.id)).unwrap();

    let msg = message::insert(
        &conn,
        &conv.id,
        MessageRole::User,
        "生成报告",
        MessageStatus::Done,
        None,
    )
    .unwrap();
    let art = artifact::create(
        &conn,
        &data_dir,
        &conv.id,
        crate::contract::ArtifactType::Markdown,
        "详情报告",
        "# hello",
        None,
        "user",
        Some(&msg.id),
        None,
        None,
        None,
    )
    .unwrap();
    let asset_id = insert_asset(&conn, "sha-detail", "detail.csv", true);
    let selector = AssetSliceSelector {
        line_start: Some(1),
        line_end: Some(2),
        ..Default::default()
    };
    let binding =
        repo::attach_asset(&conn, &p.id, &asset_id, Some("   "), Some(&selector), true).unwrap();
    assert_eq!(binding.display_name, "detail.csv");
    assert_eq!(binding.selected_slice, Some(selector.clone()));
    assert!(binding.selected_for_context);

    // Re-attaching with None COALESCE preserves display name and slice while updating selection.
    let rebound =
        repo::attach_asset(&conn, &p.id, &asset_id, Some("报表"), None, false).unwrap();
    assert_eq!(rebound.display_name, "报表");
    assert_eq!(rebound.selected_slice, Some(selector.clone()));
    assert!(!rebound.selected_for_context);

    let detail = repo::get_detail(&conn, &p.id).unwrap();
    assert_eq!(detail.project.id, p.id);
    assert_eq!(detail.current_instructions.as_ref().unwrap().content, "规则一");
    assert_eq!(detail.instruction_history.len(), 1);
    assert_eq!(detail.conversations.len(), 1);
    assert_eq!(detail.artifacts.len(), 1);
    assert_eq!(detail.artifacts[0].artifact_id, art.id);
    assert_eq!(detail.artifacts[0].version_count, 1);
    assert_eq!(detail.artifacts[0].conversation_title, "详情会话");
    assert_eq!(detail.assets.len(), 1);
    assert_eq!(detail.assets[0].asset.id, asset_id);
    assert_eq!(detail.assets[0].display_name, "报表");

    // Missing conversations/assets fail loudly for attach/detach/select.
    let missing_project =
        repo::attach_asset(&conn, "missing-project", &asset_id, None, None, false).unwrap_err();
    assert_eq!(missing_project.kind, ErrorKind::NotFound);
    let missing_asset = repo::attach_asset(&conn, &p.id, "missing-asset", None, None, false)
        .unwrap_err();
    assert_eq!(missing_asset.kind, ErrorKind::NotFound);

    let unconfirmed = insert_asset(&conn, "sha-unconf-detail", "draft.csv", false);
    repo::attach_asset(&conn, &p.id, &unconfirmed, None, None, false).unwrap();
    let select_unconf =
        repo::set_asset_selected(&conn, &p.id, &unconfirmed, true, None).unwrap_err();
    assert_eq!(select_unconf.kind, ErrorKind::Invalid);
    let missing_binding =
        repo::set_asset_selected(&conn, &p.id, "missing-asset", true, None).unwrap_err();
    assert_eq!(missing_binding.kind, ErrorKind::NotFound);

    // Selection without a slice updates only the flag; selection with a slice persists it.
    let selected_no_slice =
        repo::set_asset_selected(&conn, &p.id, &asset_id, true, None).unwrap();
    assert!(selected_no_slice.selected_for_context);
    assert_eq!(selected_no_slice.selected_slice, Some(selector));
    let selector2 = AssetSliceSelector {
        sheet_name: Some("Sheet1".to_owned()),
        ..Default::default()
    };
    let selected_slice =
        repo::set_asset_selected(&conn, &p.id, &asset_id, true, Some(&selector2)).unwrap();
    assert_eq!(selected_slice.selected_slice, Some(selector2));

    // Detach removes binding, keeps asset row, and rejects missing bindings.
    let remaining = repo::detach_asset(&conn, &p.id, &asset_id).unwrap();
    assert_eq!(remaining, 0);
    let asset_row_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM assets WHERE id = ?1", [&asset_id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(asset_row_count, 1);
    let missing_detach = repo::detach_asset(&conn, &p.id, &asset_id).unwrap_err();
    assert_eq!(missing_detach.kind, ErrorKind::NotFound);

    // Corrupt enum/JSON columns surface conversion failures from list_assets.
    repo::attach_asset(&conn, &p.id, &asset_id, None, None, false).unwrap();
    conn.execute_batch("PRAGMA ignore_check_constraints = ON;").unwrap();
    conn.execute("UPDATE assets SET kind = 'bogus' WHERE id = ?1", [&asset_id])
        .unwrap();
    assert_eq!(repo::list_assets(&conn, &p.id).unwrap_err().kind, ErrorKind::Internal);
    conn.execute("UPDATE assets SET kind = 'csv' WHERE id = ?1", [&asset_id])
        .unwrap();
    conn.execute("UPDATE assets SET parse_status = 'bogus' WHERE id = ?1", [&asset_id])
        .unwrap();
    assert_eq!(repo::list_assets(&conn, &p.id).unwrap_err().kind, ErrorKind::Internal);
    conn.execute(
        "UPDATE assets SET parse_status = 'parsed' WHERE id = ?1",
        [&asset_id],
    )
    .unwrap();
    conn.execute("UPDATE assets SET meta_json = '{bad' WHERE id = ?1", [&asset_id])
        .unwrap();
    assert_eq!(repo::list_assets(&conn, &p.id).unwrap_err().kind, ErrorKind::Internal);
    conn.execute("UPDATE assets SET meta_json = NULL WHERE id = ?1", [&asset_id])
        .unwrap();
    conn.execute(
        "UPDATE project_assets SET selected_slice_json = '{bad' WHERE project_id = ?1 AND asset_id = ?2",
        params![p.id, asset_id],
    )
    .unwrap();
    assert_eq!(repo::list_assets(&conn, &p.id).unwrap_err().kind, ErrorKind::Internal);
    conn.execute_batch("PRAGMA ignore_check_constraints = OFF;").unwrap();

    let _ = std::fs::remove_dir_all(&data_dir);
}
