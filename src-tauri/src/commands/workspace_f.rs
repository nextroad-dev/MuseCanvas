//! Commands for F01-F05 & F07: project freeform boards, artifact dependency graph impact
//! & selective updates, parameterized workflows, storage usage/cleanup/retention, single-project
//! portable transfer bundles, and declarative custom artifact types.

use super::conversation::lock_db;
use crate::contract::{
    AppError, AppResult, BackupRetentionPolicy, BoardNode, BoardTransform,
    CustomArtifactTypeDefinition, DependencyImpactPreview, DependencyUpdateInput,
    DependencyUpdateResult, ProjectBoardSelectionPayload, ProjectBoardState,
    ProjectTransferImportResult, ProjectTransferManifest, ProjectWorkflow, StorageBlobEntry,
    StorageCleanupPreview, WorkflowParamDef, WorkflowRunInput, WorkflowRunState, WorkflowStepDef,
};
use crate::repo;
use crate::AppState;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::Path;
use tauri::State;

// ---------------------------------------------------------------- F01: Project Freeform Board

#[tauri::command]
pub fn project_board_get(
    state: State<'_, AppState>,
    project_id: String,
) -> AppResult<ProjectBoardState> {
    let conn = lock_db(&state)?;
    let row: Option<(String, String, String, i64)> = conn
        .query_row(
            "SELECT nodes_json, edges_json, transform_json, updated_at
             FROM project_boards WHERE project_id = ?1",
            [&project_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    if let Some((nodes_raw, edges_raw, transform_raw, updated_at)) = row {
        Ok(ProjectBoardState {
            project_id,
            nodes: serde_json::from_str(&nodes_raw).unwrap_or_default(),
            edges: serde_json::from_str(&edges_raw).unwrap_or_default(),
            transform: serde_json::from_str(&transform_raw).unwrap_or(BoardTransform {
                x: 0.0,
                y: 0.0,
                scale: 1.0,
            }),
            updated_at,
        })
    } else {
        Ok(ProjectBoardState {
            project_id,
            nodes: Vec::new(),
            edges: Vec::new(),
            transform: BoardTransform {
                x: 0.0,
                y: 0.0,
                scale: 1.0,
            },
            updated_at: 0,
        })
    }
}

#[tauri::command]
pub fn project_board_save(
    state: State<'_, AppState>,
    board: ProjectBoardState,
) -> AppResult<ProjectBoardState> {
    let conn = lock_db(&state)?;
    let now = repo::now_ms();
    conn.execute(
        "INSERT INTO project_boards (project_id, nodes_json, edges_json, transform_json, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(project_id) DO UPDATE SET
           nodes_json = excluded.nodes_json,
           edges_json = excluded.edges_json,
           transform_json = excluded.transform_json,
           updated_at = excluded.updated_at",
        params![
            board.project_id,
            serde_json::to_string(&board.nodes)?,
            serde_json::to_string(&board.edges)?,
            serde_json::to_string(&board.transform)?,
            now,
        ],
    )?;
    Ok(ProjectBoardState {
        updated_at: now,
        ..board
    })
}

#[tauri::command]
pub fn project_board_build_ai_preview(
    state: State<'_, AppState>,
    project_id: String,
    selection: Vec<String>,
) -> AppResult<ProjectBoardSelectionPayload> {
    if selection.is_empty() {
        return Err(AppError::invalid("请先在画布中框选至少一个元素"));
    }
    let conn = lock_db(&state)?;
    let nodes_raw: Option<String> = conn
        .query_row(
            "SELECT nodes_json FROM project_boards WHERE project_id = ?1",
            [&project_id],
            |r| r.get(0),
        )
        .optional()?;
    let nodes: Vec<BoardNode> = nodes_raw
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let wanted: HashSet<&str> = selection.iter().map(|s| s.as_str()).collect();
    let preview_items: Vec<BoardNode> = nodes
        .into_iter()
        .filter(|n| wanted.contains(n.id.as_str()))
        .collect();
    Ok(ProjectBoardSelectionPayload {
        project_id,
        selection,
        preview_items,
        consent_required: true,
    })
}

// ---------------------------------------------------------------- F02: Dependency Graph & Selective Update

pub fn analyze_dependency_impact_inner(
    conn: &Connection,
    source_artifact_id: &str,
    from_version: &str,
    to_version: &str,
) -> AppResult<DependencyImpactPreview> {
    let mut stmt =
        conn.prepare("SELECT source_artifact_id, target_artifact_id FROM artifact_dependencies")?;
    let edges: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;

    let mut adj: HashMap<String, Vec<String>> = HashMap::new();
    for (src, dst) in edges {
        adj.entry(src).or_default().push(dst);
    }

    // Cycle detection via 3-color DFS starting at source_artifact_id
    fn has_cycle(
        node: &str,
        adj: &HashMap<String, Vec<String>>,
        state: &mut HashMap<String, u8>,
    ) -> bool {
        state.insert(node.to_owned(), 1);
        if let Some(neighbors) = adj.get(node) {
            for next in neighbors {
                match state.get(next).copied().unwrap_or(0) {
                    1 => return true,
                    0 => {
                        if has_cycle(next, adj, state) {
                            return true;
                        }
                    }
                    _ => {}
                }
            }
        }
        state.insert(node.to_owned(), 2);
        false
    }

    let mut visit_state = HashMap::new();
    if has_cycle(source_artifact_id, &adj, &mut visit_state) {
        return Err(AppError::invalid("检测到作品依赖环路，已拒绝更新"));
    }

    // Diamond-deduplicated topological BFS
    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    let mut affected_ids = Vec::new();
    visited.insert(source_artifact_id.to_owned());
    queue.push_back(source_artifact_id.to_owned());

    while let Some(curr) = queue.pop_front() {
        if let Some(children) = adj.get(&curr) {
            for child in children {
                if visited.insert(child.clone()) {
                    affected_ids.push(child.clone());
                    queue.push_back(child.clone());
                }
            }
        }
    }

    Ok(DependencyImpactPreview {
        from_version: from_version.to_owned(),
        to_version: to_version.to_owned(),
        affected_ids,
        cycle_detected: false,
        warnings: Vec::new(),
    })
}

#[tauri::command]
pub fn artifact_dependency_link(
    state: State<'_, AppState>,
    source_artifact_id: String,
    target_artifact_id: String,
    pinned_version_id: Option<String>,
) -> AppResult<bool> {
    if source_artifact_id == target_artifact_id {
        return Err(AppError::invalid("作品不能依赖自身（禁止自环）"));
    }
    let conn = lock_db(&state)?;
    let now = repo::now_ms();
    conn.execute(
        "INSERT OR REPLACE INTO artifact_dependencies
         (id, source_artifact_id, target_artifact_id, pinned_version_id, stale, created_at)
         VALUES (?1, ?2, ?3, ?4, 0, ?5)",
        params![
            repo::new_id(),
            source_artifact_id,
            target_artifact_id,
            pinned_version_id,
            now
        ],
    )?;
    // Reject if the new edge introduces a cycle
    if analyze_dependency_impact_inner(&conn, &source_artifact_id, "", "").is_err() {
        let _ = conn.execute(
            "DELETE FROM artifact_dependencies WHERE source_artifact_id = ?1 AND target_artifact_id = ?2",
            params![source_artifact_id, target_artifact_id],
        );
        return Err(AppError::invalid("新增依赖会形成环路，已拒绝"));
    }
    Ok(true)
}

#[tauri::command]
pub fn artifact_dependency_impact(
    state: State<'_, AppState>,
    source_artifact_id: String,
    from_version: String,
    to_version: String,
) -> AppResult<DependencyImpactPreview> {
    let conn = lock_db(&state)?;
    analyze_dependency_impact_inner(&conn, &source_artifact_id, &from_version, &to_version)
}

fn append_dependency_provenance(
    conn: &Connection,
    data_dir: &Path,
    target_id: &str,
    source_id: &str,
    to_version: &str,
    created_files: &mut Vec<std::path::PathBuf>,
) -> AppResult<String> {
    let doc = repo::artifact::read(conn, data_dir, target_id, None)?;
    let key = format!("dependency-update:{}@{}", source_id, to_version);
    let html_marker = format!("<!-- {key} -->");
    let code_marker = format!("// {key}");
    let updated_doc = match doc.r#type {
        crate::contract::ArtifactType::Markdown => {
            if doc.content.contains(&html_marker) {
                return Ok(doc.version_id);
            }
            let next = format!("{}\n{}\n", doc.content, html_marker);
            repo::artifact::update_with_options_in_tx(
                conn,
                data_dir,
                target_id,
                &doc.version_id,
                &next,
                None,
                "agent",
                None,
                None,
                None,
                None,
                None,
                None,
                created_files,
            )?
        }
        crate::contract::ArtifactType::Html => {
            if doc.content.contains(&html_marker) {
                return Ok(doc.version_id);
            }
            let next = format!("{}\n{}\n", doc.content, html_marker);
            repo::artifact::update_with_options_in_tx(
                conn,
                data_dir,
                target_id,
                &doc.version_id,
                &next,
                None,
                "agent",
                None,
                None,
                None,
                None,
                None,
                None,
                created_files,
            )?
        }
        crate::contract::ArtifactType::Code => {
            if doc.content.contains(&code_marker) {
                return Ok(doc.version_id);
            }
            let next = format!("{}\n{}\n", doc.content, code_marker);
            repo::artifact::update_with_options_in_tx(
                conn,
                data_dir,
                target_id,
                &doc.version_id,
                &next,
                None,
                "agent",
                None,
                None,
                None,
                None,
                None,
                None,
                created_files,
            )?
        }
        crate::contract::ArtifactType::Svg => {
            if doc.content.contains(&html_marker) {
                return Ok(doc.version_id);
            }
            let next = doc
                .content
                .replacen("</svg>", &format!("{html_marker}</svg>"), 1);
            repo::artifact::update_with_options_in_tx(
                conn,
                data_dir,
                target_id,
                &doc.version_id,
                &next,
                None,
                "agent",
                None,
                None,
                None,
                None,
                None,
                None,
                created_files,
            )?
        }
        crate::contract::ArtifactType::Chart
        | crate::contract::ArtifactType::Composition
        | crate::contract::ArtifactType::Custom(_) => {
            // Strict specs reject unknown keys; provenance lives in the title as a complete
            // `sourceId@version` marker with consistent full-width parentheses. Only the exact
            // key is idempotent, so later dependency updates are never short-circuited.
            let title_marker = format!("（依赖更新 {source_id}@{to_version}）");
            if doc.title.contains(&title_marker) {
                return Ok(doc.version_id);
            }
            let max_base_chars = 250usize.saturating_sub(title_marker.chars().count());
            let base: String = doc.title.chars().take(max_base_chars).collect();
            let next_title = format!("{}{}", base.trim_end(), title_marker);
            repo::artifact::update_with_options_in_tx(
                conn,
                data_dir,
                target_id,
                &doc.version_id,
                &doc.content,
                Some(&next_title),
                "agent",
                Some("依赖来源更新后的按需刷新"),
                None,
                None,
                None,
                None,
                None,
                created_files,
            )?
        }
        _ => {
            let source_version = format!("{source_id}@{to_version}");
            let mut val: Value = serde_json::from_str(&doc.content).unwrap_or(Value::Null);
            if let Some(obj) = val.as_object_mut() {
                if obj.get("dependencySourceVersion").and_then(Value::as_str) == Some(source_version.as_str()) {
                    return Ok(doc.version_id);
                }
                obj.insert(
                    "dependencySourceVersion".into(),
                    json!(source_version),
                );
                let next = serde_json::to_string_pretty(&val)?;
                repo::artifact::update_with_options_in_tx(
                    conn,
                    data_dir,
                    target_id,
                    &doc.version_id,
                    &next,
                    None,
                    "agent",
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    created_files,
                )?
            } else {
                if doc.content.contains(&html_marker) {
                    return Ok(doc.version_id);
                }
                let next = format!("{}\n{}\n", doc.content, html_marker);
                repo::artifact::update_with_options_in_tx(
                    conn,
                    data_dir,
                    target_id,
                    &doc.version_id,
                    &next,
                    None,
                    "agent",
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    created_files,
                )?
            }
        }
    };
    Ok(updated_doc.version_id)
}

fn cleanup_created_artifact_files(paths: &[std::path::PathBuf]) {
    for path in paths {
        let _ = std::fs::remove_file(path);
    }
}

pub fn update_selected_dependencies_inner(
    conn: &Connection,
    data_dir: &Path,
    input: &DependencyUpdateInput,
) -> AppResult<DependencyUpdateResult> {
    // Verify the requested target version is a real version belonging to the source artifact.
    let to_owner: Option<String> = conn
        .query_row(
            "SELECT artifact_id FROM artifact_versions WHERE id = ?1",
            [&input.to_version],
            |r| r.get(0),
        )
        .optional()?;
    match to_owner.as_deref() {
        Some(owner) if owner == input.artifact_id => {}
        Some(_) => {
            return Err(AppError::invalid(
                "目标版本不属于指定源作品，已拒绝更新依赖",
            ))
        }
        None => {
            return Err(AppError::invalid(
                "目标版本不存在，请先保存源作品的真实版本后再更新依赖",
            ))
        }
    }
    let impact = analyze_dependency_impact_inner(
        conn,
        &input.artifact_id,
        &input.from_version,
        &input.to_version,
    )?;
    let selected: HashSet<&str> = input.update_set.iter().map(|s| s.as_str()).collect();
    let affected_set: HashSet<String> = impact.affected_ids.iter().cloned().collect();
    let tx = conn.unchecked_transaction()?;
    let mut created_files: Vec<std::path::PathBuf> = Vec::new();
    let result = (|| -> AppResult<DependencyUpdateResult> {
        let mut updated_ids = Vec::new();
        let mut stale_ids = Vec::new();
        let mut preserved_old_pointers = Vec::new();
        // Track the actual newly-created version for each updated upstream node so
        // multi-hop edges pin to their immediate upstream's new version.
        let mut new_versions: HashMap<String, String> = HashMap::new();
        new_versions.insert(input.artifact_id.clone(), input.to_version.clone());

        for target_id in &impact.affected_ids {
            if !selected.contains(target_id.as_str()) {
                // Mark every incoming edge of the unselected affected node stale (diamond-safe).
                tx.execute(
                    "UPDATE artifact_dependencies SET stale = 1 WHERE target_artifact_id = ?1",
                    [target_id],
                )?;
                stale_ids.push(target_id.clone());
                continue;
            }
            // Validate the target artifact exists in an active (non-trashed) conversation and has a valid current version.
            let target_ok: bool = tx
                .query_row(
                    "SELECT EXISTS(
                        SELECT 1 FROM artifacts a
                        JOIN conversations c ON c.id = a.conversation_id
                        WHERE a.id = ?1 AND a.current_version_id IS NOT NULL AND c.deleted_at IS NULL
                    )",
                    [target_id],
                    |r| r.get(0),
                )
                .unwrap_or(false);
            if !target_ok {
                // Target artifact missing or unwriteable: preserve old pinned_version_id and mark stale.
                tx.execute(
                    "UPDATE artifact_dependencies SET stale = 1 WHERE target_artifact_id = ?1",
                    [target_id],
                )?;
                preserved_old_pointers.push(target_id.clone());
                continue;
            }
            // Determine incoming edges from the affected ancestor set (covers diamond B->D and C->D).
            let mut stmt = tx.prepare(
                "SELECT id, source_artifact_id FROM artifact_dependencies WHERE target_artifact_id = ?1",
            )?;
            let incoming: Vec<(String, String)> = stmt
                .query_map([target_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            drop(stmt);
            let matched_edges: Vec<(String, String)> = incoming
                .into_iter()
                .filter(|(_, src)| {
                    src == &input.artifact_id || affected_set.contains(src.as_str())
                })
                .collect();
            if matched_edges.is_empty() {
                tx.execute(
                    "UPDATE artifact_dependencies SET stale = 1 WHERE target_artifact_id = ?1",
                    [target_id],
                )?;
                preserved_old_pointers.push(target_id.clone());
                continue;
            }
            // Write the new downstream version first (inside the same transaction) and record its real ID.
            let new_version_id = append_dependency_provenance(
                &tx,
                data_dir,
                target_id,
                &input.artifact_id,
                &input.to_version,
                &mut created_files,
            )?;
            new_versions.insert(target_id.clone(), new_version_id);
            for (edge_id, src) in &matched_edges {
                if let Some(pinned) = new_versions.get(src) {
                    tx.execute(
                        "UPDATE artifact_dependencies SET pinned_version_id = ?1, stale = 0 WHERE id = ?2",
                        params![pinned, edge_id],
                    )?;
                } else {
                    // Upstream was affected but not updated in this run: keep its old pinned pointer and mark stale.
                    tx.execute(
                        "UPDATE artifact_dependencies SET stale = 1 WHERE id = ?1",
                        [edge_id],
                    )?;
                }
            }
            updated_ids.push(target_id.clone());
        }

        Ok(DependencyUpdateResult {
            updated_ids,
            stale_ids,
            preserved_old_pointers,
        })
    })();

    match result {
        Ok(res) => match tx.commit() {
            Ok(()) => Ok(res),
            Err(err) => {
                cleanup_created_artifact_files(&created_files);
                Err(err.into())
            }
        },
        Err(err) => {
            drop(tx);
            cleanup_created_artifact_files(&created_files);
            Err(err)
        }
    }
}

#[tauri::command]
pub fn artifact_dependency_update_selected(
    state: State<'_, AppState>,
    input: DependencyUpdateInput,
) -> AppResult<DependencyUpdateResult> {
    let conn = lock_db(&state)?;
    update_selected_dependencies_inner(&conn, &state.data_dir, &input)
}

// ---------------------------------------------------------------- F03: Parameterized Reusable Workflows

const SUPPORTED_WORKFLOW_TOOLS: &[&str] = &["artifact.create", "artifact.write"];

/// Validates step ids and parameter keys are non-empty and unique and normalizes whitespace so
/// persisted `steps_json`/`params_json` match what execution will actually run.
fn normalize_and_validate_workflow(
    steps: Vec<WorkflowStepDef>,
    params_def: Vec<WorkflowParamDef>,
) -> AppResult<(Vec<WorkflowStepDef>, Vec<WorkflowParamDef>)> {
    if steps.is_empty() {
        return Err(AppError::invalid("流程至少需要一个步骤"));
    }
    let mut step_ids = HashSet::new();
    let mut normalized_steps = Vec::with_capacity(steps.len());
    for (index, step) in steps.into_iter().enumerate() {
        let id = step.id.trim().to_owned();
        if id.is_empty() {
            return Err(AppError::invalid(format!(
                "第 {} 个步骤缺少非空的步骤 ID",
                index + 1
            )));
        }
        if id.chars().count() > 64 {
            return Err(AppError::invalid(format!("步骤 ID 超过 64 个字符：{id}")));
        }
        if !step_ids.insert(id.clone()) {
            return Err(AppError::invalid(format!("流程步骤 ID 重复：{id}")));
        }
        let title = step.title.trim().to_owned();
        if title.is_empty() {
            return Err(AppError::invalid(format!("步骤「{id}」标题不能为空")));
        }
        let tool_name = step
            .tool_name
            .map(|tool| tool.trim().to_owned())
            .filter(|tool| !tool.is_empty());
        if let Some(tool) = tool_name.as_deref() {
            if !SUPPORTED_WORKFLOW_TOOLS.contains(&tool) {
                return Err(AppError::invalid(format!(
                    "步骤「{id}」引用了未受支持或未授权的工具：{tool}"
                )));
            }
        }
        normalized_steps.push(WorkflowStepDef {
            id,
            title,
            tool_name,
        });
    }
    let mut param_keys = HashSet::new();
    let mut normalized_params = Vec::with_capacity(params_def.len());
    for (index, param) in params_def.into_iter().enumerate() {
        let key = param.key.trim().to_owned();
        if key.is_empty() {
            return Err(AppError::invalid(format!(
                "第 {} 个参数缺少非空的参数键名",
                index + 1
            )));
        }
        if key.chars().count() > 64 {
            return Err(AppError::invalid(format!("参数键名超过 64 个字符：{key}")));
        }
        if key
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '{' || c == '}')
        {
            return Err(AppError::invalid(format!(
                "参数键名「{key}」不能包含空白、控制字符或花括号"
            )));
        }
        if !param_keys.insert(key.clone()) {
            return Err(AppError::invalid(format!("流程参数键名重复：{key}")));
        }
        normalized_params.push(WorkflowParamDef {
            key,
            label: param.label,
            required: param.required,
            default_value: param.default_value,
        });
    }
    Ok((normalized_steps, normalized_params))
}

pub fn workflow_save_from_session_inner(
    conn: &Connection,
    project_id: Option<String>,
    name: String,
    steps: Vec<WorkflowStepDef>,
    params_def: Vec<WorkflowParamDef>,
) -> AppResult<ProjectWorkflow> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid("流程名称不能为空"));
    }
    if trimmed.chars().count() > 160 {
        return Err(AppError::invalid("流程名称超过 160 个字符"));
    }
    let (steps, params_def) = normalize_and_validate_workflow(steps, params_def)?;
    let project_id = match project_id {
        Some(raw) => {
            let pid = raw.trim().to_owned();
            if pid.is_empty() {
                return Err(AppError::invalid("流程所属项目 ID 不能为空"));
            }
            // Ownership: a workflow may only be saved into a real existing project.
            crate::projects::repo::get_project(conn, &pid)?;
            Some(pid)
        }
        None => None,
    };
    let id = repo::new_id();
    let now = repo::now_ms();
    conn.execute(
        "INSERT INTO project_workflows (id, project_id, name, steps_json, params_json, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
        params![
            id,
            project_id,
            trimmed,
            serde_json::to_string(&steps)?,
            serde_json::to_string(&params_def)?,
            now,
        ],
    )?;
    Ok(ProjectWorkflow {
        id,
        project_id,
        name: trimmed.to_owned(),
        steps,
        params: params_def,
        created_at: now,
        updated_at: now,
    })
}

#[tauri::command]
pub fn workflow_save_from_session(
    state: State<'_, AppState>,
    project_id: Option<String>,
    name: String,
    steps: Vec<WorkflowStepDef>,
    params_def: Vec<WorkflowParamDef>,
) -> AppResult<ProjectWorkflow> {
    let conn = lock_db(&state)?;
    workflow_save_from_session_inner(&conn, project_id, name, steps, params_def)
}

#[tauri::command]
pub fn workflow_list(
    state: State<'_, AppState>,
    project_id: Option<String>,
) -> AppResult<Vec<ProjectWorkflow>> {
    let conn = lock_db(&state)?;
    let mut out = Vec::new();
    let mut stmt = if project_id.is_some() {
        conn.prepare(
            "SELECT id, project_id, name, steps_json, params_json, created_at, updated_at
             FROM project_workflows WHERE project_id = ?1 ORDER BY updated_at DESC",
        )?
    } else {
        conn.prepare(
            "SELECT id, project_id, name, steps_json, params_json, created_at, updated_at
             FROM project_workflows ORDER BY updated_at DESC",
        )?
    };
    let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<ProjectWorkflow> {
        let s_raw: String = r.get(3)?;
        let p_raw: String = r.get(4)?;
        Ok(ProjectWorkflow {
            id: r.get(0)?,
            project_id: r.get(1)?,
            name: r.get(2)?,
            steps: serde_json::from_str(&s_raw).unwrap_or_default(),
            params: serde_json::from_str(&p_raw).unwrap_or_default(),
            created_at: r.get(5)?,
            updated_at: r.get(6)?,
        })
    };
    if let Some(pid) = project_id {
        for r in stmt.query_map([pid], map_row)? {
            out.push(r?);
        }
    } else {
        for r in stmt.query_map([], map_row)? {
            out.push(r?);
        }
    }
    Ok(out)
}

fn render_workflow_step_prompt(
    template: &str,
    params_map: &BTreeMap<String, String>,
    defaults: &[WorkflowParamDef],
) -> String {
    let mut rendered = template.to_owned();
    for p in defaults {
        let val = params_map
            .get(&p.key)
            .map(|s| s.as_str())
            .or(p.default_value.as_deref())
            .unwrap_or("");
        rendered = rendered.replace(&format!("{{{{{}}}}}", p.key), val);
    }
    for (k, v) in params_map {
        rendered = rendered.replace(&format!("{{{{{k}}}}}"), v);
    }
    rendered
}

fn resolve_workflow_conversation(
    conn: &Connection,
    project_id: Option<&str>,
    input_refs: &[String],
    param_values: &BTreeMap<String, String>,
) -> AppResult<Option<String>> {
    if let Some(pid) = project_id {
        crate::projects::repo::get_project(conn, pid)?;
    }
    let mut resolved: Option<String> = None;
    if let Some(cid) = param_values
        .get("conversationId")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        match repo::conversation::get(conn, cid) {
            Ok(conv) => {
                if let Some(pid) = project_id {
                    if conv.project_id.as_deref() != Some(pid) {
                        return Err(AppError::invalid(
                            "目标会话不属于该工作流所属项目，已拒绝执行工作流",
                        ));
                    }
                }
                resolved = Some(conv.id);
            }
            Err(err) => {
                if project_id.is_some() {
                    return Err(AppError::invalid(format!(
                        "工作流的目标会话不存在或不可访问：{}",
                        err.message
                    )));
                }
            }
        }
    }
    for raw in input_refs {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let has_conversation_prefix = trimmed.starts_with("conversation:");
        let candidate = trimmed.strip_prefix("conversation:").unwrap_or(trimmed);
        if let Ok(conv) = repo::conversation::get(conn, candidate) {
            if let Some(pid) = project_id {
                if conv.project_id.as_deref() != Some(pid) {
                    return Err(AppError::invalid(
                        "目标会话不属于该工作流所属项目，已拒绝执行工作流",
                    ));
                }
            }
            if resolved.is_none() {
                resolved = Some(conv.id);
            }
            continue;
        }
        if let Ok(Some((conv_id, conv_project))) = conn
            .query_row(
                "SELECT a.conversation_id, c.project_id
                 FROM artifacts a JOIN conversations c ON c.id = a.conversation_id
                 WHERE a.id = ?1",
                [candidate],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()
        {
            if let Some(pid) = project_id {
                if conv_project.as_deref() != Some(pid) {
                    return Err(AppError::invalid(
                        "输入引用所属作品不属于该工作流所属项目，已拒绝执行工作流",
                    ));
                }
            }
            if resolved.is_none() {
                resolved = Some(conv_id);
            }
            continue;
        }
        if project_id.is_some() && has_conversation_prefix {
            return Err(AppError::invalid(
                "输入引用指向不存在的会话，无法验证工作流项目归属",
            ));
        }
    }
    Ok(resolved)
}

fn create_workflow_artifact_in_tx(
    conn: &Connection,
    conversation_id: &str,
    title_raw: &str,
    content: &str,
) -> AppResult<(String, String)> {
    use sha2::Digest as _;
    let title = title_raw.trim();
    if title.is_empty() {
        return Err(AppError::invalid("artifact title must not be empty"));
    }
    if title.chars().count() > 256 {
        return Err(AppError::invalid("artifact title exceeds 256 characters"));
    }
    if content.len() > 2 * 1024 * 1024 {
        return Err(AppError::invalid("artifact content exceeds 2 MiB"));
    }
    repo::conversation::get(conn, conversation_id)?;
    let artifact_id = repo::new_id();
    let version_id = repo::new_id();
    let now = repo::now_ms();
    let sha256 = format!("{:x}", sha2::Sha256::digest(content.as_bytes()));
    conn.execute(
        "INSERT INTO artifacts (id, conversation_id, type, title, current_version_id, created_at, updated_at)
         VALUES (?1, ?2, 'markdown', ?3, NULL, ?4, ?4)",
        params![artifact_id, conversation_id, title, now],
    )?;
    conn.execute(
        "INSERT INTO artifact_versions
         (id, artifact_id, parent_id, source, message_id, language, content, file_path, sha256, created_at, title, change_summary, milestone)
         VALUES (?1, ?2, NULL, 'agent', NULL, NULL, ?3, NULL, ?4, ?5, ?6, ?7, 0)",
        params![
            version_id,
            artifact_id,
            content,
            sha256,
            now,
            title,
            "参数化工作流执行",
        ],
    )?;
    conn.execute(
        "UPDATE artifacts SET current_version_id = ?1 WHERE id = ?2",
        params![version_id, artifact_id],
    )?;
    Ok((artifact_id, version_id))
}

fn execute_workflow_step(
    conn: &Connection,
    conversation_id: &str,
    step: &WorkflowStepDef,
    resolved_prompt: &str,
    param_values: &BTreeMap<String, String>,
    previous_outputs: &[Value],
) -> AppResult<(Option<String>, Option<String>)> {
    let Some(tool) = step.tool_name.as_deref().map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok((None, None));
    };
    match tool {
        "artifact.create" | "artifact.write" => {
            let title: String = resolved_prompt.chars().take(80).collect();
            let params_json = serde_json::to_string(param_values).unwrap_or_default();
            let upstream = previous_outputs
                .iter()
                .rev()
                .find_map(|v| v.get("outputArtifactId").and_then(|x| x.as_str()))
                .unwrap_or("无");
            let content = format!(
                "# {resolved_prompt}\n\n- 工作流步骤：{}（{}）\n- 参数：`{}`\n- 上游产物：{}\n\n本作品由参数化工作流真实执行并版本化保存，可追溯到运行记录与检查点。\n",
                step.id, step.title, params_json, upstream
            );
            let (artifact_id, version_id) =
                create_workflow_artifact_in_tx(conn, conversation_id, &title, &content)?;
            Ok((Some(artifact_id), Some(version_id)))
        }
        other => Err(AppError::invalid(format!(
            "工作流步骤引用了未受支持或未授权的工具：{other}"
        ))),
    }
}

/// Server-side authorization: verifies the workflow's tools against persisted runtime
/// preferences/conversation policy instead of trusting the client boolean alone, and enforces
/// that the target conversation belongs to the workflow's project.
/// The explicit per-call consent boolean is required fresh on every start/resume invocation
/// and is never persisted as a standing grant.
fn authorize_workflow_execution(
    conn: &Connection,
    project_id: Option<&str>,
    steps: &[WorkflowStepDef],
    target_conv_id: Option<&str>,
    tool_authorized: bool,
) -> AppResult<()> {
    let mut target_conv = None;
    if let Some(conversation_id) = target_conv_id {
        let conv = repo::conversation::get(conn, conversation_id)?;
        if let Some(pid) = project_id {
            if conv.project_id.as_deref() != Some(pid) {
                return Err(AppError::invalid(
                    "目标会话不属于该工作流所属项目，已拒绝执行工作流",
                ));
            }
        }
        if conv.deleted_at.is_some() {
            return Err(AppError::invalid("目标会话位于回收站，无法执行工作流"));
        }
        target_conv = Some(conv);
    }
    let required_tools: Vec<&str> = steps
        .iter()
        .filter_map(|s| {
            s.tool_name
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
        })
        .collect();
    if required_tools.is_empty() {
        return Ok(());
    }
    if !tool_authorized {
        return Err(AppError::invalid("每次运行流程都需要重新确认工具授权"));
    }
    let conv = target_conv.ok_or_else(|| {
        AppError::invalid("工作流步骤需要可写的目标会话（请传入 conversationId 或 inputRefs）")
    })?;
    if conv.tool_approval_policy == crate::contract::ToolApprovalPolicy::Deny {
        return Err(AppError::invalid("目标会话已拒绝工具授权，无法执行工作流"));
    }
    let prefs = repo::settings::get_runtime_preferences(conn)?;
    if !prefs.tools_enabled {
        return Err(AppError::invalid("工具功能已关闭，无法执行需要工具的工作流"));
    }
    for tool in required_tools {
        // Authorization must match what `execute_workflow_step` can actually perform.
        if !SUPPORTED_WORKFLOW_TOOLS.contains(&tool) {
            return Err(AppError::invalid(format!(
                "工作流步骤引用了未受支持或未授权的工具：{tool}"
            )));
        }
        let allowed = |name: &str| prefs.allowed_tools.iter().any(|t| t == name);
        let permitted = match tool {
            "artifact.create" => prefs.artifact_enabled && allowed("artifact.create"),
            "artifact.write" => {
                prefs.artifact_enabled
                    && (allowed("artifact.create") || allowed("artifact.write"))
            }
            _ => false,
        };
        if !permitted {
            return Err(AppError::invalid(format!(
                "工具 {tool} 未获得后端工具策略授权，已拒绝执行工作流"
            )));
        }
    }
    Ok(())
}

fn workflow_outputs_value(
    run_id: &str,
    param_values: &BTreeMap<String, String>,
    input_refs: &[String],
    steps: &[Value],
) -> Value {
    json!({
        "runId": run_id,
        "params": param_values,
        "inputRefs": input_refs,
        "steps": steps,
    })
}

pub fn workflow_run_start_inner(
    conn: &Connection,
    _data_dir: &Path,
    input: WorkflowRunInput,
    max_steps_before_checkpoint: Option<usize>,
) -> AppResult<WorkflowRunState> {
    let row: Option<(String, String, Option<String>)> = conn
        .query_row(
            "SELECT steps_json, params_json, project_id FROM project_workflows WHERE id = ?1",
            [&input.workflow_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let (steps_raw, params_raw, project_id) =
        row.ok_or_else(|| AppError::not_found("工作流定义不存在"))?;
    let steps: Vec<WorkflowStepDef> = serde_json::from_str(&steps_raw)
        .map_err(|err| AppError::invalid(format!("工作流步骤定义无效：{err}")))?;
    let params_def: Vec<WorkflowParamDef> = serde_json::from_str(&params_raw)
        .map_err(|err| AppError::invalid(format!("工作流参数定义无效：{err}")))?;
    let (steps, params_def) = normalize_and_validate_workflow(steps, params_def)?;

    for p in &params_def {
        if p.required {
            let val = input
                .param_values
                .get(&p.key)
                .map(|s| s.as_str())
                .or(p.default_value.as_deref())
                .unwrap_or("");
            if val.trim().is_empty() {
                return Err(AppError::invalid(format!(
                    "缺少必填参数「{}」，已在运行前停止",
                    p.key
                )));
            }
        }
    }
    let target_conv_id = resolve_workflow_conversation(
        conn,
        project_id.as_deref(),
        &input.input_refs,
        &input.param_values,
    )?;
    authorize_workflow_execution(
        conn,
        project_id.as_deref(),
        &steps,
        target_conv_id.as_deref(),
        input.tool_authorized,
    )?;

    let run_id = repo::new_id();
    let now = repo::now_ms();
    let batch_limit = max_steps_before_checkpoint
        .unwrap_or(steps.len().max(1))
        .clamp(1, steps.len().max(1));
    let mut completed: Vec<String> = Vec::new();
    let mut step_outputs: Vec<Value> = Vec::new();
    let initial_outputs = workflow_outputs_value(
        &run_id,
        &input.param_values,
        &input.input_refs,
        &step_outputs,
    );
    conn.execute(
        "INSERT INTO workflow_runs
         (run_id, workflow_id, input_refs_json, param_values_json, status, completed_step_ids_json, checkpoint, outputs_json, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 'running', '[]', NULL, ?5, ?6, ?6)",
        params![
            run_id,
            input.workflow_id,
            serde_json::to_string(&input.input_refs)?,
            serde_json::to_string(&input.param_values)?,
            serde_json::to_string(&initial_outputs)?,
            now,
        ],
    )?;

    for step in steps.iter().take(batch_limit) {
        let resolved_prompt = render_workflow_step_prompt(&step.title, &input.param_values, &params_def);
        let step_tx = conn.unchecked_transaction()?;
        let execution = (|| -> AppResult<(Option<String>, Option<String>)> {
            match target_conv_id.as_deref() {
                Some(cid) => execute_workflow_step(
                    &step_tx,
                    cid,
                    step,
                    &resolved_prompt,
                    &input.param_values,
                    &step_outputs,
                ),
                None => Ok((None, None)),
            }
        })();
        let (produced_artifact_id, produced_version_id) = match execution {
            Ok(produced) => produced,
            Err(err) => {
                drop(step_tx);
                let _ = conn.execute(
                    "UPDATE workflow_runs SET status = 'paused', updated_at = ?1 WHERE run_id = ?2",
                    params![repo::now_ms(), run_id],
                );
                return Err(err);
            }
        };
        let mut next_completed = completed.clone();
        next_completed.push(step.id.clone());
        let mut next_step_outputs = step_outputs.clone();
        next_step_outputs.push(json!({
            "stepId": step.id,
            "title": step.title,
            "toolName": step.tool_name,
            "resolvedPrompt": resolved_prompt,
            "outputArtifactId": produced_artifact_id,
            "outputVersionId": produced_version_id,
            "executedAt": repo::now_ms(),
        }));
        let next_outputs = workflow_outputs_value(
            &run_id,
            &input.param_values,
            &input.input_refs,
            &next_step_outputs,
        );
        let all_done = steps.iter().all(|s| next_completed.contains(&s.id));
        let status = if all_done { "completed" } else { "paused" };
        let checkpoint = next_completed.last().cloned();
        step_tx.execute(
            "UPDATE workflow_runs
             SET status = ?1, completed_step_ids_json = ?2, checkpoint = ?3, outputs_json = ?4, updated_at = ?5
             WHERE run_id = ?6",
            params![
                status,
                serde_json::to_string(&next_completed)?,
                checkpoint,
                serde_json::to_string(&next_outputs)?,
                repo::now_ms(),
                run_id,
            ],
        )?;
        step_tx.commit()?;
        completed = next_completed;
        step_outputs = next_step_outputs;
    }

    let status = if completed.len() < steps.len() {
        "paused".to_owned()
    } else {
        "completed".to_owned()
    };
    let checkpoint = completed.last().cloned();
    let outputs = workflow_outputs_value(
        &run_id,
        &input.param_values,
        &input.input_refs,
        &step_outputs,
    );
    Ok(WorkflowRunState {
        run_id,
        workflow_id: input.workflow_id,
        status,
        completed_step_ids: completed,
        checkpoint,
        outputs,
    })
}

#[tauri::command]
pub fn workflow_run_start(
    state: State<'_, AppState>,
    input: WorkflowRunInput,
) -> AppResult<WorkflowRunState> {
    let conn = lock_db(&state)?;
    let max_steps = input.max_steps_before_checkpoint.or(Some(1));
    workflow_run_start_inner(&conn, &state.data_dir, input, max_steps)
}

pub fn workflow_run_resume_inner(
    conn: &Connection,
    _data_dir: &Path,
    run_id: &str,
    tool_authorized: bool,
) -> AppResult<WorkflowRunState> {
    if !tool_authorized {
        return Err(AppError::invalid("续跑流程需要再次确认工具授权"));
    }
    let row: Option<(String, String, String, String)> = conn
        .query_row(
            "SELECT workflow_id, completed_step_ids_json, outputs_json, param_values_json FROM workflow_runs WHERE run_id = ?1",
            [run_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let (workflow_id, done_raw, outputs_raw, params_val_raw) =
        row.ok_or_else(|| AppError::not_found("未找到该工作流运行记录"))?;
    let mut completed: Vec<String> = serde_json::from_str(&done_raw).unwrap_or_default();
    let mut outputs: Value = serde_json::from_str(&outputs_raw).unwrap_or_else(|_| json!({}));
    let param_values: BTreeMap<String, String> =
        serde_json::from_str(&params_val_raw).unwrap_or_default();
    let wf_row: Option<(String, String, Option<String>)> = conn
        .query_row(
            "SELECT steps_json, params_json, project_id FROM project_workflows WHERE id = ?1",
            [&workflow_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let (steps_raw, params_def_raw, project_id) =
        wf_row.ok_or_else(|| AppError::not_found("工作流定义不存在或已被删除"))?;
    let steps: Vec<WorkflowStepDef> = serde_json::from_str(&steps_raw)
        .map_err(|err| AppError::invalid(format!("工作流步骤定义无效：{err}")))?;
    let params_def: Vec<WorkflowParamDef> = serde_json::from_str(&params_def_raw)
        .map_err(|err| AppError::invalid(format!("工作流参数定义无效：{err}")))?;
    let (steps, params_def) = normalize_and_validate_workflow(steps, params_def)?;

    let mut existing_step_outputs = outputs
        .get("steps")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let input_refs: Vec<String> = outputs
        .get("inputRefs")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let target_conv_id = resolve_workflow_conversation(
        conn,
        project_id.as_deref(),
        &input_refs,
        &param_values,
    )?;
    authorize_workflow_execution(
        conn,
        project_id.as_deref(),
        &steps,
        target_conv_id.as_deref(),
        tool_authorized,
    )?;

    // Execute ONLY remaining incomplete steps; each step's side effects and checkpoint
    // are committed in one transaction so a later failure never repeats committed steps.
    for s in &steps {
        if completed.contains(&s.id) {
            continue;
        }
        let resolved_prompt = render_workflow_step_prompt(&s.title, &param_values, &params_def);
        let step_tx = conn.unchecked_transaction()?;
        let (produced_artifact_id, produced_version_id) = match target_conv_id.as_deref() {
            Some(cid) => execute_workflow_step(
                &step_tx,
                cid,
                s,
                &resolved_prompt,
                &param_values,
                &existing_step_outputs,
            )?,
            None => (None, None),
        };
        let mut next_completed = completed.clone();
        next_completed.push(s.id.clone());
        let mut next_step_outputs = existing_step_outputs.clone();
        next_step_outputs.push(json!({
            "stepId": s.id,
            "title": s.title,
            "toolName": s.tool_name,
            "resolvedPrompt": resolved_prompt,
            "outputArtifactId": produced_artifact_id,
            "outputVersionId": produced_version_id,
            "resumedAt": repo::now_ms(),
        }));
        let next_outputs = workflow_outputs_value(
            run_id,
            &param_values,
            &input_refs,
            &next_step_outputs,
        );
        let all_done = steps.iter().all(|d| next_completed.contains(&d.id));
        let status = if all_done { "completed" } else { "paused" };
        let checkpoint = next_completed.last().cloned();
        step_tx.execute(
            "UPDATE workflow_runs
             SET status = ?1, completed_step_ids_json = ?2, checkpoint = ?3, outputs_json = ?4, updated_at = ?5
             WHERE run_id = ?6",
            params![
                status,
                serde_json::to_string(&next_completed)?,
                checkpoint,
                serde_json::to_string(&next_outputs)?,
                repo::now_ms(),
                run_id,
            ],
        )?;
        step_tx.commit()?;
        completed = next_completed;
        existing_step_outputs = next_step_outputs;
        outputs = next_outputs;
    }
    if let Some(obj) = outputs.as_object_mut() {
        obj.insert("steps".into(), Value::Array(existing_step_outputs));
    }
    let all_done = steps.iter().all(|s| completed.contains(&s.id));
    let status = if all_done { "completed" } else { "paused" };
    let checkpoint = completed.last().cloned();
    if all_done {
        conn.execute(
            "UPDATE workflow_runs
             SET status = 'completed', completed_step_ids_json = ?1, checkpoint = ?2, outputs_json = ?3, updated_at = ?4
             WHERE run_id = ?5",
            params![
                serde_json::to_string(&completed)?,
                checkpoint,
                serde_json::to_string(&outputs)?,
                repo::now_ms(),
                run_id,
            ],
        )?;
    }
    Ok(WorkflowRunState {
        run_id: run_id.to_owned(),
        workflow_id,
        status: status.into(),
        checkpoint,
        completed_step_ids: completed,
        outputs,
    })
}

#[tauri::command]
pub fn workflow_run_resume(
    state: State<'_, AppState>,
    run_id: String,
    tool_authorized: bool,
) -> AppResult<WorkflowRunState> {
    let conn = lock_db(&state)?;
    workflow_run_resume_inner(&conn, &state.data_dir, &run_id, tool_authorized)
}

// ---------------------------------------------------------------- F04: Storage Usage, Cleanup & Retention

#[tauri::command]
pub fn storage_usage_report(state: State<'_, AppState>) -> AppResult<Vec<StorageBlobEntry>> {
    let conn = lock_db(&state)?;
    crate::backup::storage::report_storage_usage(&conn)
}

#[tauri::command]
pub fn storage_cleanup_preview(state: State<'_, AppState>) -> AppResult<StorageCleanupPreview> {
    let conn = lock_db(&state)?;
    crate::backup::storage::preview_storage_cleanup(&conn)
}

#[tauri::command]
pub fn storage_cleanup_commit(
    state: State<'_, AppState>,
    preview_id: String,
) -> AppResult<StorageCleanupPreview> {
    let conn = lock_db(&state)?;
    crate::backup::storage::commit_storage_cleanup(&conn, &state.data_dir, &preview_id)
}

#[tauri::command]
pub fn backup_retention_apply(
    state: State<'_, AppState>,
    policy: BackupRetentionPolicy,
) -> AppResult<Vec<String>> {
    let backup_dir = state.data_dir.join("backups");
    crate::backup::storage::apply_backup_retention(&backup_dir, &policy)
}

// ---------------------------------------------------------------- F05: Single-Project Transfer

#[tauri::command]
pub fn project_transfer_export(
    state: State<'_, AppState>,
    project_id: String,
    target_path: String,
    allow_overwrite: Option<bool>,
) -> AppResult<ProjectTransferManifest> {
    let conn = lock_db(&state)?;
    crate::backup::project_transfer::export_project_transfer_with_data_dir(
        &conn,
        &state.data_dir,
        &project_id,
        &target_path,
        allow_overwrite.unwrap_or(false),
    )
}

#[tauri::command]
pub fn project_transfer_inspect(archive_path: String) -> AppResult<ProjectTransferManifest> {
    crate::backup::project_transfer::inspect_project_transfer(Path::new(&archive_path))
}

#[tauri::command]
pub fn project_transfer_import(
    state: State<'_, AppState>,
    archive_path: String,
) -> AppResult<ProjectTransferImportResult> {
    let conn = lock_db(&state)?;
    crate::backup::project_transfer::import_project_transfer_with_data_dir(
        &conn,
        &state.data_dir,
        Path::new(&archive_path),
    )
}

// ---------------------------------------------------------------- F07: Declarative Custom Artifact Types

pub fn validate_declarative_custom_type(def: &CustomArtifactTypeDefinition) -> AppResult<()> {
    let key = def.type_key.trim();
    if key.is_empty()
        || key.len() > 48
        || !key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err(AppError::invalid(
            "自定义作品类型键仅允许小写字母、数字、下划线或短横线",
        ));
    }
    // Strict whitelist declarative schema validation (F07 / Q02-10).
    // Only pure presentation metadata is accepted; any nested executable/DOM-bearing field
    // (event handlers, iframe/srcdoc, raw HTML, script URLs, inline CSS escapes) is rejected.
    let obj = def
        .renderer
        .as_object()
        .ok_or_else(|| AppError::invalid("自定义作品渲染声明必须为 JSON 对象"))?;
    const ALLOWED_KEYS: &[&str] = &[
        "layout",
        "fields",
        "theme",
        "cardStyle",
        "columns",
        "sections",
        "titleField",
        "subtitleField",
    ];
    fn safe_field_name(name: &str) -> bool {
        !name.is_empty()
            && name.len() <= 48
            && !name.chars().any(|c| {
                matches!(
                    c,
                    '<' | '>' | '(' | ')' | '{' | '}' | '[' | ']' | '"' | '\'' | ';' | '=' | '`' | '\\'
                )
            })
    }
    fn validate_field_list(value: &Value, path: &str) -> AppResult<()> {
        let arr = value
            .as_array()
            .ok_or_else(|| AppError::invalid(format!("{path} 必须为字段名称数组")))?;
        if arr.len() > 64 {
            return Err(AppError::invalid(format!("{path} 字段数量过多")));
        }
        for f in arr {
            let name = f
                .as_str()
                .ok_or_else(|| AppError::invalid(format!("{path} 元素必须为字符串")))?;
            if !safe_field_name(name) {
                return Err(AppError::invalid(format!("{path} 字段名「{name}」非法")));
            }
        }
        Ok(())
    }
    fn validate_safe_scalar(value: &Value, path: &str) -> AppResult<()> {
        match value {
            Value::String(s) => {
                if s.len() > 128 {
                    return Err(AppError::invalid(format!("{path} 字符串过长")));
                }
                let lower = s.to_ascii_lowercase();
                if s.chars().any(|c| matches!(c, '<' | '>' | '`' | '\\' | '{' | '}'))
                    || lower.contains("javascript:")
                    || lower.contains("vbscript:")
                    || lower.contains("data:")
                    || lower.contains("expression(")
                    || lower.contains("url(")
                    || lower.contains("srcdoc")
                    || lower.contains("iframe")
                    || lower.contains("script")
                {
                    return Err(AppError::invalid(format!("{path} 包含可执行或 DOM 注入内容")));
                }
                Ok(())
            }
            Value::Number(_) | Value::Bool(_) => Ok(()),
            _ => Err(AppError::invalid(format!("{path} 仅允许字符串、数字或布尔值"))),
        }
    }
    fn validate_style_object(value: &Value, path: &str, allowed: &[&str]) -> AppResult<()> {
        let map = value
            .as_object()
            .ok_or_else(|| AppError::invalid(format!("{path} 必须为对象")))?;
        if map.len() > 24 {
            return Err(AppError::invalid(format!("{path} 属性数量过多")));
        }
        for (k, v) in map {
            if k.to_ascii_lowercase().starts_with("on") || !allowed.contains(&k.as_str()) {
                return Err(AppError::invalid(format!(
                    "{path}.{k} 不在声明式样式白名单内"
                )));
            }
            validate_safe_scalar(v, &format!("{path}.{k}"))?;
        }
        Ok(())
    }
    for (k, v) in obj {
        if !ALLOWED_KEYS.contains(&k.as_str()) {
            return Err(AppError::invalid(format!(
                "自定义作品类型仅允许声明式白名单字段，已拒绝未知或可执行字段 ({k})"
            )));
        }
        if k.to_ascii_lowercase().starts_with("on") {
            return Err(AppError::invalid(format!("禁止事件处理器字段 ({k})")));
        }
        match k.as_str() {
            "layout" => {
                let layout = v
                    .as_str()
                    .ok_or_else(|| AppError::invalid("layout 必须为字符串"))?;
                if !matches!(layout, "card" | "list" | "table" | "grid" | "stack" | "kanban") {
                    return Err(AppError::invalid(format!("不支持的声明式布局类型：{layout}")));
                }
            }
            "fields" => validate_field_list(v, "fields")?,
            "titleField" | "subtitleField" => {
                let name = v
                    .as_str()
                    .ok_or_else(|| AppError::invalid(format!("{k} 必须为字段名字符串")))?;
                if !safe_field_name(name) {
                    return Err(AppError::invalid(format!("{k} 字段名非法")));
                }
            }
            "columns" => {
                let cols = v
                    .as_u64()
                    .ok_or_else(|| AppError::invalid("columns 必须为正整数"))?;
                if !(1..=12).contains(&cols) {
                    return Err(AppError::invalid("columns 超出 1..=12 范围"));
                }
            }
            "theme" => validate_style_object(
                v,
                "theme",
                &[
                    "background", "surface", "foreground", "muted", "accent", "border",
                    "font", "fontFamily", "radius", "mode", "primary", "secondary",
                ],
            )?,
            "cardStyle" => validate_style_object(
                v,
                "cardStyle",
                &["radius", "padding", "border", "background", "borderColor", "shadow", "density"],
            )?,
            "sections" => {
                let arr = v
                    .as_array()
                    .ok_or_else(|| AppError::invalid("sections 必须为数组"))?;
                if arr.len() > 48 {
                    return Err(AppError::invalid("sections 数量过多"));
                }
                for (idx, section) in arr.iter().enumerate() {
                    let map = section
                        .as_object()
                        .ok_or_else(|| AppError::invalid(format!("sections[{idx}] 必须为对象")))?;
                    for (sk, sv) in map {
                        match sk.as_str() {
                            "title" => {
                                let title = sv.as_str().ok_or_else(|| {
                                    AppError::invalid(format!("sections[{idx}].title 必须为字符串"))
                                })?;
                                validate_safe_scalar(&Value::String(title.to_owned()), &format!("sections[{idx}].title"))?;
                            }
                            "fields" => validate_field_list(sv, &format!("sections[{idx}].fields"))?,
                            other => {
                                return Err(AppError::invalid(format!(
                                    "sections[{idx}] 含未知字段 ({other})"
                                )));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let raw = serde_json::to_string(&def.renderer)?.to_ascii_lowercase();
    for forbidden in [
        "<script",
        "javascript:",
        "vbscript:",
        "data:text/html",
        "eval(",
        "function(",
        "new function",
        "onload=",
        "onerror=",
        "onclick=",
        "onmouseover=",
        "iframe",
        "srcdoc",
    ] {
        if raw.contains(forbidden) {
            return Err(AppError::invalid(format!(
                "自定义作品类型仅允许声明式渲染配置，已拒绝包含可执行代码的字段 ({forbidden})"
            )));
        }
    }
    Ok(())
}

#[tauri::command]
pub fn custom_artifact_type_register(
    state: State<'_, AppState>,
    definition: CustomArtifactTypeDefinition,
) -> AppResult<CustomArtifactTypeDefinition> {
    validate_declarative_custom_type(&definition)?;
    let conn = lock_db(&state)?;
    let now = repo::now_ms();
    conn.execute(
        "INSERT INTO custom_artifact_types (type_key, schema_version, renderer_json, export_modes_json, active, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, 1, ?5, ?5)
         ON CONFLICT(type_key) DO UPDATE SET
           schema_version = excluded.schema_version,
           renderer_json = excluded.renderer_json,
           export_modes_json = excluded.export_modes_json,
           active = 1,
           updated_at = excluded.updated_at",
        params![
            definition.type_key,
            definition.schema_version as i64,
            serde_json::to_string(&definition.renderer)?,
            serde_json::to_string(&definition.export_modes)?,
            now,
        ],
    )?;
    Ok(CustomArtifactTypeDefinition {
        active: true,
        ..definition
    })
}

#[tauri::command]
pub fn custom_artifact_type_list(
    state: State<'_, AppState>,
) -> AppResult<Vec<CustomArtifactTypeDefinition>> {
    let conn = lock_db(&state)?;
    let mut stmt = conn.prepare(
        "SELECT type_key, schema_version, renderer_json, export_modes_json, active
         FROM custom_artifact_types ORDER BY type_key ASC",
    )?;
    let rows = stmt
        .query_map([], |r| {
            let ren_raw: String = r.get(2)?;
            let modes_raw: String = r.get(3)?;
            let active_i: i64 = r.get(4)?;
            Ok(CustomArtifactTypeDefinition {
                type_key: r.get(0)?,
                schema_version: r.get::<_, i64>(1)?.max(1) as u32,
                renderer: serde_json::from_str(&ren_raw).unwrap_or(Value::Null),
                export_modes: serde_json::from_str(&modes_raw).unwrap_or_default(),
                active: active_i != 0,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

#[tauri::command]
pub fn custom_artifact_type_unregister(
    state: State<'_, AppState>,
    type_key: String,
) -> AppResult<bool> {
    let conn = lock_db(&state)?;
    // Marks inactive while preserving existing artifact rows as readable read-only raw JSON!
    let updated = conn.execute(
        "UPDATE custom_artifact_types SET active = 0, updated_at = ?1 WHERE type_key = ?2",
        params![repo::now_ms(), type_key],
    )?;
    Ok(updated > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::ArtifactType;
    use crate::repo::{conversation, test_conn};

    #[test]
    fn f02_diamond_dedup_and_cycle_rejection() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-f02-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conv = conversation::create(&conn, "dep").unwrap();
        let a = repo::artifact::create(&conn, &dir, &conv.id, ArtifactType::Markdown, "A", "a", None, "user", None, None, None, None).unwrap();
        let b = repo::artifact::create(&conn, &dir, &conv.id, ArtifactType::Markdown, "B", "b", None, "user", None, None, None, None).unwrap();
        let c = repo::artifact::create(&conn, &dir, &conv.id, ArtifactType::Markdown, "C", "c", None, "user", None, None, None, None).unwrap();
        let d = repo::artifact::create(&conn, &dir, &conv.id, ArtifactType::Markdown, "D", "d", None, "user", None, None, None, None).unwrap();
        // Diamond A -> B, A -> C, B -> D, C -> D
        for (s, t) in [(&a.id, &b.id), (&a.id, &c.id), (&b.id, &d.id), (&c.id, &d.id)] {
            conn.execute(
                "INSERT INTO artifact_dependencies (id, source_artifact_id, target_artifact_id, created_at) VALUES (?1, ?2, ?3, 1)",
                params![repo::new_id(), s, t],
            ).unwrap();
        }
        let preview = analyze_dependency_impact_inner(&conn, &a.id, "v1", "v2").unwrap();
        assert_eq!(preview.affected_ids.len(), 3); // D deduplicated!
        // Introduce cycle D -> A
        conn.execute(
            "INSERT INTO artifact_dependencies (id, source_artifact_id, target_artifact_id, created_at) VALUES (?1, ?2, ?3, 1)",
            params![repo::new_id(), &d.id, &a.id],
        ).unwrap();
        assert!(analyze_dependency_impact_inner(&conn, &a.id, "v1", "v2").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn f05_project_transfer_collision_remap_and_corrupt_archive_zero_writes() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-f05-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let proj = crate::projects::repo::create(&conn, "迁移测试项目", Some("desc"), None).unwrap();
        let conv = conversation::create(&conn, "项目内会话").unwrap();
        conn.execute("UPDATE conversations SET project_id = ?1 WHERE id = ?2", params![proj.id, conv.id]).unwrap();
        let bundle_path = dir.join("proj.zip");
        let manifest = crate::backup::project_transfer::export_project_transfer(
            &conn,
            &proj.id,
            bundle_path.to_str().unwrap(),
            true,
        )
        .unwrap();
        assert_eq!(manifest.project_id, proj.id);

        // Import into SAME DB -> triggers collision ID remap cleanly
        let imported = crate::backup::project_transfer::import_project_transfer(&conn, &bundle_path).unwrap();
        assert!(imported.remapped_for_collision);
        assert_ne!(imported.imported_project_id, proj.id);
        assert!(imported.id_map.contains_key(&proj.id));

        // Corrupt archive -> zero DB writes
        let bad_path = dir.join("corrupt.zip");
        std::fs::write(&bad_path, b"not-a-valid-zip").unwrap();
        let before_count: i64 = conn.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0)).unwrap();
        assert!(crate::backup::project_transfer::import_project_transfer(&conn, &bad_path).is_err());
        let after_count: i64 = conn.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0)).unwrap();
        assert_eq!(before_count, after_count);

        // Q02-07 RED: Verify boards, workflows, version label/milestone/branch_id, sources & assets survive export+import!
        let p_full = repo::new_id();
        conn.execute(
            "INSERT INTO projects (id, name, description, icon, archived, created_at, updated_at)
             VALUES (?1, '完整迁移项目', 'desc', 'folder', 0, 1, 1)",
            [&p_full],
        ).unwrap();
        let c_full = conversation::create(&conn, "full-conv").unwrap();
        conn.execute("UPDATE conversations SET project_id = ?1 WHERE id = ?2", params![&p_full, &c_full.id]).unwrap();
        let a_full = repo::artifact::create(&conn, &dir, &c_full.id, ArtifactType::Markdown, "文档", "# Full", None, "user", None, None, None, None).unwrap();
        conn.execute(
            "UPDATE artifact_versions SET label = '里程碑1', milestone = 1, branch_id = 'br-main' WHERE id = ?1",
            [&a_full.version_id],
        ).unwrap();
        conn.execute(
            "INSERT INTO project_boards (project_id, nodes_json, edges_json, transform_json, updated_at)
             VALUES (?1, '[{\"id\":\"n1\",\"kind\":\"note\",\"label\":\"便签1\"}]', '[{\"id\":\"e1\",\"from\":\"n1\",\"to\":\"n1\"}]', '{\"x\":10,\"y\":20,\"zoom\":1.5}', 1)",
            [&p_full],
        ).unwrap();
        conn.execute(
            "INSERT INTO project_workflows (id, project_id, name, steps_json, params_json, created_at, updated_at)
             VALUES (?1, ?2, '迁移流程', '[{\"id\":\"s1\",\"title\":\"步骤1\"}]', '[]', 1, 1)",
            params![repo::new_id(), &p_full],
        ).unwrap();
        let full_zip = dir.join("full_transfer.zip");
        crate::backup::project_transfer::export_project_transfer(&conn, &p_full, full_zip.to_str().unwrap(), true).unwrap();
        let fresh = test_conn();
        let imp = crate::backup::project_transfer::import_project_transfer(&fresh, &full_zip).unwrap();
        let board_count: i64 = fresh.query_row("SELECT COUNT(*) FROM project_boards WHERE project_id = ?1", [&imp.imported_project_id], |r| r.get(0)).unwrap();
        let wf_count: i64 = fresh.query_row("SELECT COUNT(*) FROM project_workflows WHERE project_id = ?1", [&imp.imported_project_id], |r| r.get(0)).unwrap();
        let label_opt: Option<String> = fresh.query_row("SELECT label FROM artifact_versions LIMIT 1", [], |r| r.get(0)).unwrap();
        assert_eq!(board_count, 1, "Q02-07 RED: 项目迁移导入后丢失 project_boards！");
        assert_eq!(wf_count, 1, "Q02-07 RED: 项目迁移导入后丢失 project_workflows！");
        assert_eq!(label_opt.as_deref(), Some("里程碑1"), "Q02-07 RED: 项目迁移导入后丢失版本 label/milestone/branch_id！");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn f07_declarative_custom_type_rejects_executable_code() {
        let bad = CustomArtifactTypeDefinition {
            type_key: "card".into(),
            schema_version: 1,
            renderer: json!({"layout": "stack", "html": "<script>alert(1)</script>"}),
            export_modes: vec!["raw".into()],
            active: true,
        };
        assert!(validate_declarative_custom_type(&bad).is_err());
        let good = CustomArtifactTypeDefinition {
            type_key: "storyboard_card".into(),
            schema_version: 1,
            renderer: json!({"layout": "card", "fields": ["title", "scene", "notes"]}),
            export_modes: vec!["raw".into()],
            active: true,
        };
        assert!(validate_declarative_custom_type(&good).is_ok());
        let bad_key = CustomArtifactTypeDefinition {
            type_key: "custom.bad_key".into(),
            ..good.clone()
        };
        assert!(validate_declarative_custom_type(&bad_key).is_err());

        // Nested declarative fields are strictly whitelisted (theme/cardStyle/sections).
        let mut bad_theme = good.clone();
        bad_theme.renderer = json!({"layout": "card", "fields": ["title"], "theme": {"onload": "alert(1)"}});
        assert!(validate_declarative_custom_type(&bad_theme).is_err());
        let mut bad_frame = good.clone();
        bad_frame.renderer = json!({"layout": "card", "sections": [{"title": "<iframe srcdoc=x>", "fields": ["a"]}]});
        assert!(validate_declarative_custom_type(&bad_frame).is_err());
        let mut bad_style = good.clone();
        bad_style.renderer = json!({"layout": "grid", "cardStyle": {"background": "url(javascript:alert(1))"}});
        assert!(validate_declarative_custom_type(&bad_style).is_err());
        let mut bad_section_key = good.clone();
        bad_section_key.renderer = json!({"layout": "card", "sections": [{"fields": ["a"], "dangerouslySetInnerHTML": "x"}]});
        assert!(validate_declarative_custom_type(&bad_section_key).is_err());
        let safe = CustomArtifactTypeDefinition {
            type_key: "safe_card".into(),
            schema_version: 1,
            renderer: json!({
                "layout": "grid",
                "fields": ["title", "notes"],
                "titleField": "title",
                "theme": {"accent": "#2563eb", "font": "Inter"},
                "cardStyle": {"radius": "8px", "border": true},
                "sections": [{"title": "Details", "fields": ["notes"]}]
            }),
            export_modes: vec!["raw".into()],
            active: true,
        };
        assert!(validate_declarative_custom_type(&safe).is_ok(), "safe declarative schema must be accepted");
    }

    #[test]
    fn q02r2_08_f07_custom_type_create_read_list_and_export_raw() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-f07-real-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conv = conversation::create(&conn, "F07").unwrap();
        let def = CustomArtifactTypeDefinition {
            type_key: "storyboard_card".into(),
            schema_version: 1,
            renderer: json!({"layout": "card", "fields": ["goal", "audience"], "titleField": "goal"}),
            export_modes: vec!["markdown".into(), "raw".into()],
            active: true,
        };
        validate_declarative_custom_type(&def).unwrap();
        conn.execute(
            "INSERT INTO custom_artifact_types (type_key, schema_version, renderer_json, export_modes_json, active, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 1, 1, 1)",
            params![
                def.type_key,
                def.schema_version as i64,
                serde_json::to_string(&def.renderer).unwrap(),
                serde_json::to_string(&def.export_modes).unwrap(),
            ],
        )
        .unwrap();
        let art_type: ArtifactType = "custom:storyboard_card".parse().unwrap();
        assert_eq!(art_type.as_str(), "custom:storyboard_card");
        assert_eq!(art_type.custom_type_key(), Some("storyboard_card"));
        assert!("custom:Bad.Key".parse::<ArtifactType>().is_err());
        let content = r#"{"goal":"Launch trailer","audience":"Players","beats":["intro","reveal"]}"#;
        let doc = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            art_type,
            "分镜卡",
            content,
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(doc.r#type, art_type);
        // Non-object JSON is rejected for custom artifacts.
        assert!(repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            art_type,
            "坏分镜卡",
            "[1,2,3]",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .is_err());
        let read = repo::artifact::read(&conn, &dir, &doc.id, None).unwrap();
        assert_eq!(read.content, content);
        let list = repo::artifact::list(&conn, &conv.id).unwrap();
        assert!(list.iter().any(|a| a.id == doc.id && a.r#type == art_type));
        let export_path = dir.join("custom-card.json");
        let exported = crate::export::export_artifact(
            &doc,
            &crate::export::ExportRequest {
                target_path: export_path.to_str().unwrap().to_owned(),
                mode: crate::export::ExportMode::Raw,
                allow_overwrite: false,
                include_sources_markdown: false,
                include_sources_json: false,
            },
            None,
            None,
            &[],
        )
        .unwrap();
        assert!(std::path::Path::new(&exported.written_path).exists());
        let exported_text = std::fs::read_to_string(&export_path).unwrap();
        assert!(exported_text.contains("custom:storyboard_card"));
        assert!(exported_text.contains("Launch trailer"));
        // Unregistering keeps the existing artifact readable as raw JSON.
        conn.execute(
            "UPDATE custom_artifact_types SET active = 0 WHERE type_key = 'storyboard_card'",
            [],
        )
        .unwrap();
        assert_eq!(repo::artifact::read(&conn, &dir, &doc.id, None).unwrap().content, content);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn f02_missing_target_preserves_old_pointer_naturally_without_simulate_flag() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-f02-real-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conv = conversation::create(&conn, "dep-real").unwrap();
        let trashed_conv = conversation::create(&conn, "dep-trashed").unwrap();
        let src = repo::artifact::create(&conn, &dir, &conv.id, ArtifactType::Markdown, "Src", "s", None, "user", None, None, None, None).unwrap();
        let src_v2 = repo::artifact::update(&conn, &dir, &src.id, &src.version_id, "s-v2", "user", None, None, None, None).unwrap();
        let ok_target = repo::artifact::create(&conn, &dir, &conv.id, ArtifactType::Markdown, "Ok", "o", None, "user", None, None, None, None).unwrap();
        let trashed_target = repo::artifact::create(&conn, &dir, &trashed_conv.id, ArtifactType::Markdown, "Trashed", "t", None, "user", None, None, None, None).unwrap();
        // Move second conversation to trash so its artifact is no longer writable/active
        conn.execute(
            "UPDATE conversations SET deleted_at = 1 WHERE id = ?1",
            [&trashed_conv.id],
        ).unwrap();
        conn.execute(
            "INSERT INTO artifact_dependencies (id, source_artifact_id, target_artifact_id, pinned_version_id, stale, created_at)
             VALUES (?1, ?2, ?3, 'v1', 0, 1)",
            params![repo::new_id(), &src.id, &ok_target.id],
        ).unwrap();
        conn.execute(
            "INSERT INTO artifact_dependencies (id, source_artifact_id, target_artifact_id, pinned_version_id, stale, created_at)
             VALUES (?1, ?2, ?3, 'v1-old', 0, 1)",
            params![repo::new_id(), &src.id, &trashed_target.id],
        ).unwrap();

        let res = update_selected_dependencies_inner(
            &conn,
            &dir,
            &DependencyUpdateInput {
                artifact_id: src.id.clone(),
                from_version: src.version_id.clone(),
                to_version: src_v2.version_id.clone(),
                update_set: vec![ok_target.id.clone(), trashed_target.id.clone()],
            },
        )
        .unwrap();
        assert_eq!(res.updated_ids, vec![ok_target.id]);
        assert_eq!(res.preserved_old_pointers, vec![trashed_target.id.clone()]);
        let preserved_pinned: String = conn
            .query_row(
                "SELECT pinned_version_id FROM artifact_dependencies WHERE target_artifact_id = ?1",
                [&trashed_target.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(preserved_pinned, "v1-old");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn f03_workflow_step_by_step_checkpoint_resume_and_distinct_param_outputs() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-f03-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conv = conversation::create(&conn, "wf-conv").unwrap();
        let wf_id = repo::new_id();
        let steps = vec![
            WorkflowStepDef {
                id: "s1".into(),
                title: "为主题 {{topic}} 写摘要".into(),
                tool_name: Some("artifact.write".into()),
            },
            WorkflowStepDef {
                id: "s2".into(),
                title: "按风格 {{tone}} 润色".into(),
                tool_name: Some("artifact.write".into()),
            },
        ];
        let params_def = vec![
            WorkflowParamDef { key: "topic".into(), label: "主题".into(), required: true, default_value: None },
            WorkflowParamDef { key: "tone".into(), label: "风格".into(), required: true, default_value: Some("专业".into()) },
        ];
        conn.execute(
            "INSERT INTO project_workflows (id, project_id, name, steps_json, params_json, created_at, updated_at)
             VALUES (?1, NULL, '双步写作', ?2, ?3, 1, 1)",
            params![wf_id, serde_json::to_string(&steps).unwrap(), serde_json::to_string(&params_def).unwrap()],
        ).unwrap();

        // Missing required param stops before execution
        let missing = workflow_run_start_inner(
            &conn,
            &dir,
            WorkflowRunInput {
                workflow_id: wf_id.clone(),
                param_values: BTreeMap::new(),
                input_refs: Vec::new(),
                tool_authorized: true,
                max_steps_before_checkpoint: None,
            },
            None,
        );
        assert!(missing.is_err());

        // Pause after step 1, then resume ONLY step 2 without duplicating step 1
        let paused = workflow_run_start_inner(
            &conn,
            &dir,
            WorkflowRunInput {
                workflow_id: wf_id.clone(),
                param_values: BTreeMap::from([
                    ("topic".into(), "AI画布".into()),
                    ("conversationId".into(), conv.id.clone()),
                ]),
                input_refs: vec![format!("conversation:{}", conv.id)],
                tool_authorized: true,
                max_steps_before_checkpoint: Some(1),
            },
            Some(1),
        )
        .unwrap();
        assert_eq!(paused.status, "paused");
        assert_eq!(paused.completed_step_ids, vec!["s1"]);

        // Resuming without re-authorizing tools is denied
        assert!(workflow_run_resume_inner(&conn, &dir, &paused.run_id, false).is_err());

        let resumed = workflow_run_resume_inner(&conn, &dir, &paused.run_id, true).unwrap();
        assert_eq!(resumed.status, "completed");
        assert_eq!(resumed.completed_step_ids, vec!["s1", "s2"]);
        let step_arr = resumed.outputs["steps"].as_array().unwrap();
        assert_eq!(step_arr.len(), 2);
        assert!(step_arr[0]["resolvedPrompt"].as_str().unwrap().contains("AI画布"));
        assert!(step_arr[1]["resolvedPrompt"].as_str().unwrap().contains("专业"));
        // Real versioned artifacts written to real data_dir (step1 once, step2 once on resume).
        let artifacts = repo::artifact::list(&conn, &conv.id).unwrap();
        assert_eq!(artifacts.len(), 2, "each tool step must produce a real artifact: {artifacts:?}");
        assert!(artifacts.iter().all(|a| a.current_version_id != ""));
        assert!(step_arr.iter().all(|s| s["outputArtifactId"].as_str().is_some()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn q02r2_08_f02_diamond_dependencies_update_all_downstream_versions_and_mark_unselected_stale() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-f02-diamond-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conv = conversation::create(&conn, "F02 Diamond").unwrap();
        let mk = |title: &str, body: &str| {
            repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Markdown,
                title,
                body,
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let a = mk("A", "# A");
        let b = mk("B", "# B");
        let c = mk("C", "# C");
        let d = mk("D", "# D");
        let e = mk("E", "# E");
        // Diamond A -> B, A -> C, B -> D, C -> D, plus unselected A -> E.
        for (s, t) in [
            (&a.id, &b.id),
            (&a.id, &c.id),
            (&b.id, &d.id),
            (&c.id, &d.id),
            (&a.id, &e.id),
        ] {
            conn.execute(
                "INSERT INTO artifact_dependencies (id, source_artifact_id, target_artifact_id, pinned_version_id, stale, created_at) VALUES (?1, ?2, ?3, ?4, 0, 1)",
                params![repo::new_id(), s, t, &a.version_id],
            )
            .unwrap();
        }
        let res = update_selected_dependencies_inner(
            &conn,
            &dir,
            &DependencyUpdateInput {
                artifact_id: a.id.clone(),
                from_version: a.version_id.clone(),
                to_version: a.version_id.clone(),
                update_set: vec![b.id.clone(), c.id.clone(), d.id.clone()],
            },
        )
        .unwrap();
        assert!(res.updated_ids.contains(&b.id));
        assert!(res.updated_ids.contains(&c.id));
        assert!(res.updated_ids.contains(&d.id));
        assert_eq!(res.stale_ids, vec![e.id.clone()]);
        assert!(!res.updated_ids.contains(&e.id));
        for (doc, title) in [(&b, "B"), (&c, "C"), (&d, "D")] {
            let latest = repo::artifact::read(&conn, &dir, &doc.id, None).unwrap();
            assert_eq!(latest.version_number, 2, "{title} must get a new version");
            assert!(
                latest.content.contains(&format!("dependency-update:{}@{}", a.id, a.version_id)),
                "{title} content should carry dependency provenance: {}",
                latest.content
            );
        }
        // Both incoming B->D and C->D edges are updated to each immediate upstream's real new version.
        let b_new_version = repo::artifact::read(&conn, &dir, &b.id, None).unwrap().version_id;
        let c_new_version = repo::artifact::read(&conn, &dir, &c.id, None).unwrap().version_id;
        let mut d_pinned: Vec<String> = conn
            .prepare("SELECT pinned_version_id FROM artifact_dependencies WHERE target_artifact_id = ?1")
            .unwrap()
            .query_map([&d.id], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        d_pinned.sort();
        let mut expected_pinned = vec![b_new_version, c_new_version];
        expected_pinned.sort();
        assert_eq!(d_pinned, expected_pinned);
        assert_ne!(expected_pinned[0], expected_pinned[1], "diamond edges must pin to distinct immediate upstream versions");
        let e_stale: i64 = conn
            .query_row(
                "SELECT stale FROM artifact_dependencies WHERE target_artifact_id = ?1",
                [&e.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(e_stale, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn q02r2_08_f05_transfer_roundtrips_mentions_brand_dependencies_instructions_tags_context_and_annotations() {
        use sha2::Digest as _;
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-f05-extra-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let proj = crate::projects::repo::create(&conn, "完整迁移", None, None).unwrap();
        let conv = conversation::create(&conn, "迁移会话").unwrap();
        conn.execute(
            "UPDATE conversations SET project_id = ?1 WHERE id = ?2",
            params![proj.id, conv.id],
        )
        .unwrap();
        let msg = repo::message::insert(
            &conn,
            &conv.id,
            crate::contract::MessageRole::User,
            "带收藏与引用的消息",
            crate::contract::MessageStatus::Done,
            None,
        )
        .unwrap();
        conn.execute("UPDATE messages SET favorite = 1 WHERE id = ?1", [&msg.id]).unwrap();
        let mk = |title: &str, body: &str| {
            repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Markdown,
                title,
                body,
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let art_a = mk("甲", "# 甲");
        let art_b = mk("乙", "# 乙");
        conn.execute(
            "INSERT INTO message_mentions (id, conversation_id, message_id, kind, target_id, version_id, scope, excerpt_hash, created_at)
             VALUES (?1, ?2, ?3, 'artifactVersion', ?4, ?5, 'conversation', ?6, 1)",
            params![repo::new_id(), conv.id, msg.id, art_a.id, art_a.version_id, "a".repeat(64)],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_brands (project_id, palette_json, font_refs_json, asset_ids_json, updated_at) VALUES (?1, '{\"primary\":\"#1E3A8A\"}', '[\"Inter\"]', '[]', 1)",
            [&proj.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact_dependencies (id, source_artifact_id, target_artifact_id, pinned_version_id, stale, created_at) VALUES (?1, ?2, ?3, ?4, 0, 1)",
            params![repo::new_id(), art_a.id, art_b.id, art_b.version_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_instruction_revisions (id, project_id, revision, content, created_at) VALUES (?1, ?2, 1, '项目指令', 1)",
            params![repo::new_id(), proj.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversation_tags (conversation_id, tag, created_at) VALUES (?1, '重点', 1)",
            [&conv.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversation_context_items (id, conversation_id, item_id, item_kind, pinned, excluded, token_estimate, updated_at)
             VALUES (?1, ?2, ?3, 'artifact', 1, 0, 120, 1)",
            params![repo::new_id(), conv.id, art_a.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO context_summaries (conversation_id, revision, summary_text, previous_summary_text, updated_at)
             VALUES (?1, 2, '压缩摘要', '旧摘要', 1)",
            [&conv.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact_region_annotations (id, conversation_id, artifact_id, base_version_id, region_json, note, proposal_id, status, created_at)
             VALUES (?1, ?2, ?3, ?4, '{\"x\":1,\"y\":2,\"width\":30,\"height\":40}', '区域批注', NULL, 'open', 1)",
            params![repo::new_id(), conv.id, art_a.id, art_a.version_id],
        )
        .unwrap();
        // Also attach a confirmed project asset so assets + brand survive transfer.
        let bytes = b"f05 asset bytes";
        let sha = format!("{:x}", sha2::Sha256::digest(bytes));
        let rel = format!("attachments/objects/bb/bb/{sha}.bin");
        std::fs::create_dir_all(dir.join(&rel).parent().unwrap()).unwrap();
        std::fs::write(dir.join(&rel), bytes).unwrap();
        let asset = repo::asset::upsert_by_sha256(
            &conn,
            repo::asset::UpsertAssetInput {
                sha256: &sha,
                original_name: "logo.bin",
                kind: crate::contract::AssetKind::Image,
                mime: "image/png",
                size_bytes: bytes.len() as u64,
                relative_path: &rel,
                parse_status: crate::contract::AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: true,
            },
        )
        .unwrap();
        repo::asset::attach_to_project(&conn, &proj.id, &asset.id, Some("Logo"), None, false).unwrap();
        conn.execute(
            "UPDATE project_brands SET asset_ids_json = ?1 WHERE project_id = ?2",
            params![serde_json::to_string(&vec![asset.id.clone()]).unwrap(), proj.id],
        )
        .unwrap();

        let zip = dir.join("full.museproject.zip");
        crate::backup::project_transfer::export_project_transfer_with_data_dir(
            &conn,
            &dir,
            &proj.id,
            zip.to_str().unwrap(),
            true,
        )
        .unwrap();
        let fresh = test_conn();
        let fresh_dir = std::env::temp_dir().join(format!("mc-f05-extra-target-{}", repo::new_id()));
        std::fs::create_dir_all(&fresh_dir).unwrap();
        let imp = crate::backup::project_transfer::import_project_transfer_with_data_dir(
            &fresh,
            &fresh_dir,
            &zip,
        )
        .unwrap();
        let new_proj = imp.imported_project_id.clone();
        let map = &imp.id_map;
        let new_conv = map.get(&conv.id).unwrap().clone();
        let new_art_a = map.get(&art_a.id).unwrap().clone();
        let new_art_b = map.get(&art_b.id).unwrap().clone();
        let new_msg = map.get(&msg.id).unwrap().clone();
        let new_asset = map.get(&asset.id).unwrap().clone();

        let (m_kind, m_target, m_msg): (String, String, Option<String>) = fresh
            .query_row(
                "SELECT kind, target_id, message_id FROM message_mentions WHERE conversation_id = ?1",
                [&new_conv],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(m_kind, "artifactVersion");
        assert_eq!(m_target, new_art_a);
        assert_eq!(m_msg.as_deref(), Some(new_msg.as_str()));
        let brand_rows: i64 = fresh
            .query_row(
                "SELECT COUNT(*) FROM project_brands WHERE project_id = ?1 AND instr(palette_json, '#1E3A8A') > 0 AND instr(asset_ids_json, ?2) > 0",
                params![new_proj, new_asset],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(brand_rows, 1);
        let dep: (String, String) = fresh
            .query_row(
                "SELECT source_artifact_id, target_artifact_id FROM artifact_dependencies",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(dep, (new_art_a.clone(), new_art_b));
        let inst: String = fresh
            .query_row(
                "SELECT content FROM project_instruction_revisions WHERE project_id = ?1",
                [&new_proj],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(inst, "项目指令");
        let tag: String = fresh
            .query_row("SELECT tag FROM conversation_tags WHERE conversation_id = ?1", [&new_conv], |r| r.get(0))
            .unwrap();
        assert_eq!(tag, "重点");
        let ctx_item: (String, i64) = fresh
            .query_row(
                "SELECT item_id, pinned FROM conversation_context_items WHERE conversation_id = ?1",
                [&new_conv],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(ctx_item, (new_art_a.clone(), 1));
        let summary: String = fresh
            .query_row(
                "SELECT summary_text FROM context_summaries WHERE conversation_id = ?1",
                [&new_conv],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(summary, "压缩摘要");
        let ann: (String, String) = fresh
            .query_row(
                "SELECT note, artifact_id FROM artifact_region_annotations WHERE conversation_id = ?1",
                [&new_conv],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(ann, ("区域批注".into(), new_art_a));
        let fav: i64 = fresh
            .query_row("SELECT favorite FROM messages WHERE id = ?1", [&new_msg], |r| r.get(0))
            .unwrap();
        assert_eq!(fav, 1);
        let (new_asset_rec, rel_path) = repo::asset::get_with_path(&fresh, &new_asset).unwrap();
        assert_eq!(new_asset_rec.sha256, sha);
        assert_eq!(std::fs::read(fresh_dir.join(&rel_path)).unwrap(), bytes.to_vec());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&fresh_dir);
    }

    #[test]
    fn q02r5_11_f02_provenance_uses_complete_source_version_key_and_reruns_are_idempotent() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-f02-prov-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conv = conversation::create(&conn, "dep-prov").unwrap();
        let src = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Markdown,
            "Source",
            "s1",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let src_v2 = repo::artifact::update(
            &conn,
            &dir,
            &src.id,
            &src.version_id,
            "s2",
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let src_v3 = repo::artifact::update(
            &conn,
            &dir,
            &src.id,
            &src_v2.version_id,
            "s3",
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let chart_json = r#"{"schemaVersion":1,"kind":"bar","categories":["A"],"series":[{"name":"S","values":[1]}]}"#;
        let chart = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Chart,
            "Chart",
            chart_json,
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        // Markdown content with prose containing the old provenance phrase must not short-circuit.
        let md = repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Markdown,
            "Notes",
            "正文提到（依赖更新）以及 dependency-update:someone@else 但未真正更新",
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        for target in [&chart.id, &md.id] {
            conn.execute(
                "INSERT INTO artifact_dependencies (id, source_artifact_id, target_artifact_id, pinned_version_id, stale, created_at)
                 VALUES (?1, ?2, ?3, ?4, 0, 1)",
                params![repo::new_id(), &src.id, target, &src.version_id],
            )
            .unwrap();
        }

        // First update writes the complete source@version marker (full-width consistent parens).
        let first = update_selected_dependencies_inner(
            &conn,
            &dir,
            &DependencyUpdateInput {
                artifact_id: src.id.clone(),
                from_version: src.version_id.clone(),
                to_version: src_v2.version_id.clone(),
                update_set: vec![chart.id.clone(), md.id.clone()],
            },
        )
        .unwrap();
        assert!(first.updated_ids.contains(&chart.id));
        assert!(first.updated_ids.contains(&md.id));
        let chart_after = repo::artifact::read(&conn, &dir, &chart.id, None).unwrap();
        let expected_marker_v2 = format!("（依赖更新 {}@{}）", src.id, src_v2.version_id);
        assert!(chart_after.title.contains(&expected_marker_v2), "title={}", chart_after.title);
        assert!(!chart_after.title.contains(&format!("{}）", src.id)), "old mixed paren format must not appear");
        let md_after = repo::artifact::read(&conn, &dir, &md.id, None).unwrap();
        assert!(md_after
            .content
            .contains(&format!("<!-- dependency-update:{}@{} -->", src.id, src_v2.version_id)));
        assert_eq!(repo::artifact::history(&conn, &chart.id).unwrap().len(), 2);
        assert_eq!(repo::artifact::history(&conn, &md.id).unwrap().len(), 2);

        // A subsequent upstream version must still update (never skipped just by marker phrase).
        let second = update_selected_dependencies_inner(
            &conn,
            &dir,
            &DependencyUpdateInput {
                artifact_id: src.id.clone(),
                from_version: src_v2.version_id.clone(),
                to_version: src_v3.version_id.clone(),
                update_set: vec![chart.id.clone(), md.id.clone()],
            },
        )
        .unwrap();
        assert!(second.updated_ids.contains(&chart.id));
        assert!(second.updated_ids.contains(&md.id));
        let chart_v3 = repo::artifact::read(&conn, &dir, &chart.id, None).unwrap();
        assert!(chart_v3
            .title
            .contains(&format!("（依赖更新 {}@{}）", src.id, src_v3.version_id)));
        assert_eq!(repo::artifact::history(&conn, &chart.id).unwrap().len(), 3);
        let md_v3 = repo::artifact::read(&conn, &dir, &md.id, None).unwrap();
        assert!(md_v3
            .content
            .contains(&format!("<!-- dependency-update:{}@{} -->", src.id, src_v3.version_id)));
        assert_eq!(repo::artifact::history(&conn, &md.id).unwrap().len(), 3);

        // Re-running the exact same source@version update is idempotent (no duplicate versions).
        let rerun = update_selected_dependencies_inner(
            &conn,
            &dir,
            &DependencyUpdateInput {
                artifact_id: src.id.clone(),
                from_version: src_v2.version_id.clone(),
                to_version: src_v3.version_id.clone(),
                update_set: vec![chart.id.clone(), md.id.clone()],
            },
        )
        .unwrap();
        assert!(rerun.updated_ids.contains(&chart.id));
        assert!(rerun.updated_ids.contains(&md.id));
        assert_eq!(repo::artifact::history(&conn, &chart.id).unwrap().len(), 3);
        assert_eq!(repo::artifact::history(&conn, &md.id).unwrap().len(), 3);
        let chart_still = repo::artifact::read(&conn, &dir, &chart.id, None).unwrap();
        assert_eq!(chart_still.version_id, chart_v3.version_id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn q02r5_11_f03_workflow_save_validates_and_serializes_real_steps_and_enforces_project_scope() {
        let conn = test_conn();
        let dir = std::env::temp_dir().join(format!("mc-f03-scope-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let project_a = crate::projects::repo::create(&conn, "项目 A", None, None).unwrap();
        let project_b = crate::projects::repo::create(&conn, "项目 B", None, None).unwrap();
        let conv_a = conversation::create(&conn, "wf-a").unwrap();
        let conv_b = conversation::create(&conn, "wf-b").unwrap();
        conn.execute(
            "UPDATE conversations SET project_id = ?1 WHERE id = ?2",
            params![project_a.id, conv_a.id],
        )
        .unwrap();
        conn.execute(
            "UPDATE conversations SET project_id = ?1 WHERE id = ?2",
            params![project_b.id, conv_b.id],
        )
        .unwrap();

        let real_steps = vec![
            WorkflowStepDef {
                id: "outline".into(),
                title: "为主题 {{topic}} 写大纲".into(),
                tool_name: Some("artifact.write".into()),
            },
            WorkflowStepDef {
                id: "draft".into(),
                title: "按 {{tone}} 扩写正文".into(),
                tool_name: Some("artifact.create".into()),
            },
            WorkflowStepDef {
                id: "review".into(),
                title: "只读审阅 {{topic}}".into(),
                tool_name: None,
            },
        ];
        let real_params = vec![
            WorkflowParamDef {
                key: "topic".into(),
                label: "主题".into(),
                required: true,
                default_value: None,
            },
            WorkflowParamDef {
                key: "tone".into(),
                label: "语气".into(),
                required: false,
                default_value: Some("专业".into()),
            },
        ];
        let wf = workflow_save_from_session_inner(
            &conn,
            Some(project_a.id.clone()),
            "真实会话流程".into(),
            real_steps.clone(),
            real_params.clone(),
        )
        .unwrap();
        // Persisted JSON must be the real multi-step/multi-param definition, not a template.
        let (steps_json, params_json): (String, String) = conn
            .query_row(
                "SELECT steps_json, params_json FROM project_workflows WHERE id = ?1",
                [&wf.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let stored_steps: Vec<WorkflowStepDef> = serde_json::from_str(&steps_json).unwrap();
        let stored_params: Vec<WorkflowParamDef> = serde_json::from_str(&params_json).unwrap();
        assert_eq!(stored_steps.len(), 3);
        assert_eq!(stored_steps[0].id, "outline");
        assert_eq!(stored_steps[1].tool_name.as_deref(), Some("artifact.create"));
        assert_eq!(stored_params.len(), 2);
        assert_eq!(stored_params[1].key, "tone");

        // Invalid definitions are rejected: empty/duplicate ids, empty/duplicate keys, unsupported tool.
        assert!(workflow_save_from_session_inner(
            &conn,
            Some(project_a.id.clone()),
            "bad".into(),
            vec![WorkflowStepDef { id: "  ".into(), title: "x".into(), tool_name: None }],
            vec![],
        )
        .is_err());
        assert!(workflow_save_from_session_inner(
            &conn,
            Some(project_a.id.clone()),
            "bad".into(),
            vec![
                WorkflowStepDef { id: "dup".into(), title: "x".into(), tool_name: None },
                WorkflowStepDef { id: " dup ".into(), title: "y".into(), tool_name: None },
            ],
            vec![],
        )
        .is_err());
        assert!(workflow_save_from_session_inner(
            &conn,
            Some(project_a.id.clone()),
            "bad".into(),
            vec![WorkflowStepDef { id: "s1".into(), title: "x".into(), tool_name: None }],
            vec![
                WorkflowParamDef { key: "k".into(), label: "a".into(), required: false, default_value: None },
                WorkflowParamDef { key: "k".into(), label: "b".into(), required: false, default_value: None },
            ],
        )
        .is_err());
        assert!(workflow_save_from_session_inner(
            &conn,
            Some(project_a.id.clone()),
            "bad".into(),
            vec![WorkflowStepDef { id: "s1".into(), title: "x".into(), tool_name: None }],
            vec![WorkflowParamDef { key: " ".into(), label: "a".into(), required: false, default_value: None }],
        )
        .is_err());
        assert!(workflow_save_from_session_inner(
            &conn,
            Some(project_a.id.clone()),
            "bad-tool".into(),
            vec![WorkflowStepDef {
                id: "s1".into(),
                title: "x".into(),
                tool_name: Some("artifact.update".into()),
            }],
            vec![],
        )
        .is_err());
        assert!(workflow_save_from_session_inner(
            &conn,
            Some("missing-project".into()),
            "bad-project".into(),
            real_steps.clone(),
            real_params.clone(),
        )
        .is_err());

        // Cross-project execution is rejected even with valid params and tool consent.
        let cross = workflow_run_start_inner(
            &conn,
            &dir,
            WorkflowRunInput {
                workflow_id: wf.id.clone(),
                input_refs: vec![format!("conversation:{}", conv_b.id)],
                param_values: BTreeMap::from([
                    ("topic".into(), "AI".into()),
                    ("conversationId".into(), conv_b.id.clone()),
                ]),
                tool_authorized: true,
                max_steps_before_checkpoint: None,
            },
            None,
        );
        assert!(cross.is_err(), "cross-project conversation must be rejected");
        let cross_by_ref = workflow_run_start_inner(
            &conn,
            &dir,
            WorkflowRunInput {
                workflow_id: wf.id.clone(),
                input_refs: vec![format!("conversation:{}", conv_b.id)],
                param_values: BTreeMap::from([("topic".into(), "AI".into())]),
                tool_authorized: true,
                max_steps_before_checkpoint: None,
            },
            None,
        );
        assert!(cross_by_ref.is_err(), "cross-project inputRef must be rejected");

        // Same-project execution succeeds with real steps/params output.
        let ok = workflow_run_start_inner(
            &conn,
            &dir,
            WorkflowRunInput {
                workflow_id: wf.id.clone(),
                input_refs: vec![format!("conversation:{}", conv_a.id)],
                param_values: BTreeMap::from([
                    ("topic".into(), "AI".into()),
                    ("tone".into(), "简洁".into()),
                    ("conversationId".into(), conv_a.id.clone()),
                ]),
                tool_authorized: true,
                max_steps_before_checkpoint: None,
            },
            None,
        )
        .unwrap();
        assert_eq!(ok.status, "completed");
        assert_eq!(ok.completed_step_ids, vec!["outline", "draft", "review"]);
        assert_eq!(ok.outputs["steps"].as_array().unwrap().len(), 3);

        // Unsupported artifact.update is rejected during execution even if inserted directly.
        let legacy_wf_id = repo::new_id();
        let legacy_steps = vec![WorkflowStepDef {
            id: "update".into(),
            title: "更新作品".into(),
            tool_name: Some("artifact.update".into()),
        }];
        conn.execute(
            "INSERT INTO project_workflows (id, project_id, name, steps_json, params_json, created_at, updated_at)
             VALUES (?1, ?2, 'legacy', ?3, '[]', 1, 1)",
            params![legacy_wf_id, project_a.id, serde_json::to_string(&legacy_steps).unwrap()],
        )
        .unwrap();
        let legacy_run = workflow_run_start_inner(
            &conn,
            &dir,
            WorkflowRunInput {
                workflow_id: legacy_wf_id,
                input_refs: vec![format!("conversation:{}", conv_a.id)],
                param_values: BTreeMap::from([("conversationId".into(), conv_a.id.clone())]),
                tool_authorized: true,
                max_steps_before_checkpoint: None,
            },
            None,
        );
        assert!(legacy_run.is_err(), "artifact.update must not be authorized without execution support");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
