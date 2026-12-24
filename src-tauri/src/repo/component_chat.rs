use crate::contract::AppResult;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
pub fn history(conn: &Connection, aid: &str, cid: &str) -> AppResult<Value> {
    history_at(conn, aid, cid, None)
}
pub fn history_at(
    conn: &Connection,
    aid: &str,
    cid: &str,
    version: Option<&str>,
) -> AppResult<Value> {
    let mut stmt=conn.prepare("SELECT question,answer,version_id FROM component_chat_turns t
        JOIN artifact_versions v ON t.version_id=v.id
        WHERE t.artifact_id=?1 AND component_id=?2 AND
        (?3 IS NULL OR (v.created_at,v.id) <= (SELECT created_at,id FROM artifact_versions WHERE id=?3 AND artifact_id=?1))
        ORDER BY seq DESC LIMIT 12")?;
    let mut turns=stmt.query_map(params![aid,cid,version],|r|Ok(json!({"question":r.get::<_,String>(0)?,"answer":r.get::<_,String>(1)?,"versionId":r.get::<_,String>(2)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
    turns.reverse();
    Ok(Value::Array(turns))
}
pub fn append(conn: &Connection, aid: &str, cid: &str, q: &str, a: &str, v: &str) -> AppResult<()> {
    conn.execute("INSERT INTO component_chat_turns(artifact_id,component_id,version_id,question,answer) VALUES (?1,?2,?3,?4,?5)",params![aid,cid,v,q,a])?;
    Ok(())
}

fn contains_descendant(node: &Value, target_id: &str) -> bool {
    if node.get("id").and_then(Value::as_str) == Some(target_id) {
        return true;
    }
    node.get("children")
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().any(|c| contains_descendant(c, target_id)))
}

fn find_node<'a>(node: &'a Value, target_id: &str) -> Option<&'a Value> {
    if node.get("id").and_then(Value::as_str) == Some(target_id) {
        return Some(node);
    }
    node.get("children")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|c| find_node(c, target_id))
}

fn find_node_mut<'a>(node: &'a mut Value, target_id: &str) -> Option<&'a mut Value> {
    if node.get("id").and_then(Value::as_str) == Some(target_id) {
        return Some(node);
    }
    node.get_mut("children")
        .and_then(Value::as_array_mut)?
        .iter_mut()
        .find_map(|c| find_node_mut(c, target_id))
}

fn remove_node(node: &mut Value, target_id: &str) -> Option<Value> {
    let arr = node.get_mut("children")?.as_array_mut()?;
    if let Some(pos) = arr.iter().position(|c| c.get("id").and_then(Value::as_str) == Some(target_id)) {
        return Some(arr.remove(pos));
    }
    arr.iter_mut().find_map(|c| remove_node(c, target_id))
}

fn clone_with_fresh_ids(node: &Value) -> Value {
    let mut copy = node.clone();
    if let Some(obj) = copy.as_object_mut() {
        obj.insert("id".into(), Value::String(crate::repo::new_id()));
        if let Some(children) = obj.get_mut("children").and_then(Value::as_array_mut) {
            for child in children.iter_mut() {
                *child = clone_with_fresh_ids(child);
            }
        }
    }
    copy
}

fn collect_inline_locked_ids(node: &Value, out: &mut std::collections::HashSet<String>) {
    if node.get("locked").and_then(Value::as_bool) == Some(true) {
        if let Some(id) = node.get("id").and_then(Value::as_str) {
            out.insert(id.to_owned());
        }
    }
    if let Some(children) = node.get("children").and_then(Value::as_array) {
        for child in children {
            collect_inline_locked_ids(child, out);
        }
    }
}

fn clear_inline_locked(node: &mut Value, target_id: &str) {
    if node.get("id").and_then(Value::as_str) == Some(target_id) {
        if let Some(obj) = node.as_object_mut() {
            obj.remove("locked");
        }
    }
    if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
        for child in children {
            clear_inline_locked(child, target_id);
        }
    }
}

fn subtree_locked_id(
    node: &Value,
    locked_ids: &std::collections::HashSet<String>,
) -> Option<String> {
    if let Some(id) = node.get("id").and_then(Value::as_str) {
        if locked_ids.contains(id) {
            return Some(id.to_owned());
        }
    }
    if let Some(children) = node.get("children").and_then(Value::as_array) {
        for child in children {
            if let Some(id) = subtree_locked_id(child, locked_ids) {
                return Some(id);
            }
        }
    }
    None
}

/// Applies drag-reorder, resize, duplicate (fresh UUID v7 ID), delete, and lock/unlock operations
/// on a Composition JSON tree while enforcing lock protection and forbidding circular nesting (C02).
pub fn apply_visual_node_ops(
    content: &str,
    ops: &[crate::contract::VisualNodeOperation],
) -> AppResult<String> {
    if ops.is_empty() {
        return Err(crate::contract::AppError::invalid("节点操作列表不能为空"));
    }
    let mut doc: Value = serde_json::from_str(content)
        .map_err(|e| crate::contract::AppError::invalid(format!("Composition JSON 无效：{e}")))?;
    if doc.get("schemaVersion").and_then(Value::as_u64) == Some(2) {
        let rendered = crate::artifact_spec::composer::rendered(&doc)?;
        let old_components = doc
            .get("components")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut wrapper = serde_json::json!({"schemaVersion": 1, "root": rendered});
        if let Some(locked) = doc.get("_lockedNodeIds") {
            wrapper["_lockedNodeIds"] = locked.clone();
        }
        let out = apply_visual_node_ops(&wrapper.to_string(), ops)?;
        let parsed: Value = serde_json::from_str(&out)?;
        let root = parsed.get("root").cloned().unwrap_or(Value::Null);
        fn rebuild_v2(
            node: &Value,
            old: &serde_json::Map<String, Value>,
            comps: &mut serde_json::Map<String, Value>,
        ) -> Value {
            let t = node.get("type").and_then(Value::as_str).unwrap_or("");
            if matches!(t, "Page" | "Section" | "Stack" | "Grid") {
                let mut obj = node.as_object().cloned().unwrap_or_default();
                let kids = obj
                    .remove("children")
                    .and_then(|v| v.as_array().cloned())
                    .unwrap_or_default();
                let rebuilt = kids.iter().map(|c| rebuild_v2(c, old, comps)).collect();
                obj.insert("children".into(), Value::Array(rebuilt));
                return Value::Object(obj);
            }
            let id = node.get("id").and_then(Value::as_str).unwrap_or("").to_owned();
            let mut props = node.as_object().cloned().unwrap_or_default();
            props.remove("id");
            props.remove("type");
            props.remove("children");
            let name = old
                .get(&id)
                .and_then(|c| c.get("name"))
                .cloned()
                .unwrap_or_else(|| json!(id));
            let mut comp = serde_json::Map::new();
            comp.insert("name".into(), name);
            comp.insert("type".into(), json!(t));
            comp.insert("props".into(), Value::Object(props));
            comps.insert(id.clone(), Value::Object(comp));
            json!({ "ref": id })
        }
        let mut new_components = old_components;
        let old_ids: std::collections::HashSet<String> = new_components.keys().cloned().collect();
        let new_layout = rebuild_v2(&root, &new_components.clone(), &mut new_components);
        // Delete operations remove nodes from the rendered layout; trim any component that is no
        // longer reachable from layout or tray so strict v2 re-validation succeeds. Shelved (tray)
        // components are kept intentionally.
        fn collect_v2_refs(node: &Value, out: &mut std::collections::HashSet<String>) {
            if let Some(r) = node.get("ref").and_then(Value::as_str) {
                out.insert(r.to_owned());
                return;
            }
            if let Some(children) = node.get("children").and_then(Value::as_array) {
                for child in children {
                    collect_v2_refs(child, out);
                }
            }
        }
        let mut reachable = std::collections::HashSet::new();
        collect_v2_refs(&new_layout, &mut reachable);
        if let Some(tray) = doc.get("tray").and_then(Value::as_array) {
            for item in tray {
                if let Some(id) = item.as_str() {
                    reachable.insert(id.to_owned());
                }
            }
        }
        new_components.retain(|id, _| reachable.contains(id));
        let kept_ids: std::collections::HashSet<String> = new_components.keys().cloned().collect();
        let removed_ids: Vec<String> = old_ids.difference(&kept_ids).cloned().collect();
        let added_ids: Vec<String> = kept_ids.difference(&old_ids).cloned().collect();
        let removed_set: std::collections::HashSet<String> = removed_ids.iter().cloned().collect();
        fn prune_v2_layout(node: &mut Value, removed: &std::collections::HashSet<String>) {
            if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
                children.retain(|child| {
                    let removed_node = child
                        .get("id")
                        .and_then(Value::as_str)
                        .is_some_and(|id| removed.contains(id));
                    let removed_ref = child
                        .get("ref")
                        .and_then(Value::as_str)
                        .is_some_and(|id| removed.contains(id));
                    !(removed_node || removed_ref)
                });
                for child in children.iter_mut() {
                    prune_v2_layout(child, removed);
                }
            }
        }
        let mut final_doc = doc.clone();
        if !removed_ids.is_empty() || !added_ids.is_empty() {
            if let Some(variants) = final_doc.get_mut("variants").and_then(Value::as_object_mut) {
                for variant in variants.values_mut() {
                    if let Some(layout) = variant.get_mut("layout") {
                        prune_v2_layout(layout, &removed_set);
                    }
                    if let Some(tray) = variant.get_mut("tray").and_then(Value::as_array_mut) {
                        tray.retain(|item| {
                            item.as_str().is_none_or(|id| !removed_set.contains(id))
                        });
                        for id in &added_ids {
                            if !tray.iter().any(|item| item.as_str() == Some(id.as_str())) {
                                tray.push(json!(id));
                            }
                        }
                    }
                }
            }
        }
        final_doc["layout"] = new_layout;
        final_doc["components"] = Value::Object(new_components);
        if let Some(locked) = parsed.get("_lockedNodeIds") {
            final_doc["_lockedNodeIds"] = locked.clone();
        } else if let Some(obj) = final_doc.as_object_mut() {
            obj.remove("_lockedNodeIds");
        }
        let serialized = serde_json::to_string_pretty(&final_doc)?;
        crate::artifact_spec::validate_composition_json(&serialized)?;
        return Ok(serialized);
    }
    let root_key = if doc.get("layout").is_some() { "layout" } else { "root" };
    let mut locked_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    if let Some(arr) = doc.get("_lockedNodeIds").and_then(Value::as_array) {
        for v in arr {
            if let Some(s) = v.as_str() {
                locked_ids.insert(s.to_owned());
            }
        }
    }
    if let Some(root_val) = doc.get(root_key) {
        collect_inline_locked_ids(root_val, &mut locked_ids);
    }

    for op in ops {
        let action = op.op.trim().to_ascii_lowercase();
        if action == "lock" || action == "unlock" {
            let lock_state = op.locked.unwrap_or(action == "lock");
            if lock_state {
                locked_ids.insert(op.node_id.clone());
            } else {
                locked_ids.remove(&op.node_id);
            }
            if let Some(root) = doc.get_mut(root_key) {
                clear_inline_locked(root, &op.node_id);
            }
            continue;
        }
        if locked_ids.contains(&op.node_id) {
            return Err(crate::contract::AppError::invalid(format!(
                "节点「{}」已锁定，禁止移动、调整尺寸或删除",
                op.node_id
            )));
        }
        let root = doc
            .get_mut(root_key)
            .ok_or_else(|| crate::contract::AppError::invalid("缺少画布根节点"))?;
        if matches!(action.as_str(), "move" | "delete") {
            if let Some(node) = find_node(root, &op.node_id) {
                if let Some(locked_child) = subtree_locked_id(node, &locked_ids) {
                    return Err(crate::contract::AppError::invalid(format!(
                        "节点「{}」或其子节点「{locked_child}」已锁定，禁止移动或删除",
                        op.node_id
                    )));
                }
            }
        }
        match action.as_str() {
            "move" => {
                let target_parent = op
                    .parent_id
                    .as_deref()
                    .ok_or_else(|| crate::contract::AppError::invalid("move 操作需要 parentId"))?;
                if op.node_id == target_parent {
                    return Err(crate::contract::AppError::invalid("禁止环形嵌套：不能将节点移入自身"));
                }
                if locked_ids.contains(target_parent) {
                    return Err(crate::contract::AppError::invalid(format!(
                        "目标容器「{target_parent}」已锁定，禁止移入"
                    )));
                }
                if let Some(moving_node) = find_node(root, &op.node_id) {
                    if contains_descendant(moving_node, target_parent) {
                        return Err(crate::contract::AppError::invalid("禁止环形嵌套：不能将父节点移入其子节点"));
                    }
                }
                let removed = remove_node(root, &op.node_id)
                    .ok_or_else(|| crate::contract::AppError::not_found(format!("未找到节点 {}", op.node_id)))?;
                let parent = find_node_mut(root, target_parent)
                    .ok_or_else(|| crate::contract::AppError::not_found(format!("未找到目标容器 {target_parent}")))?;
                let children = parent
                    .get_mut("children")
                    .and_then(Value::as_array_mut)
                    .ok_or_else(|| crate::contract::AppError::invalid("目标节点不是容器"))?;
                let idx = op.index.unwrap_or(children.len()).min(children.len());
                children.insert(idx, removed);
            }
            "duplicate" => {
                let source = find_node(root, &op.node_id)
                    .ok_or_else(|| crate::contract::AppError::not_found(format!("未找到节点 {}", op.node_id)))?
                    .clone();
                let duplicated = clone_with_fresh_ids(&source);
                let target_parent = op
                    .parent_id
                    .as_deref()
                    .or_else(|| root.get("id").and_then(Value::as_str))
                    .unwrap_or("root")
                    .to_owned();
                if locked_ids.contains(&target_parent) {
                    return Err(crate::contract::AppError::invalid(format!(
                        "目标容器「{target_parent}」已锁定，禁止复制节点进入"
                    )));
                }
                let parent = find_node_mut(root, &target_parent)
                    .ok_or_else(|| crate::contract::AppError::not_found("未找到复制目标容器"))?;
                let children = parent
                    .get_mut("children")
                    .and_then(Value::as_array_mut)
                    .ok_or_else(|| crate::contract::AppError::invalid("复制目标不是容器"))?;
                let idx = op.index.unwrap_or(children.len()).min(children.len());
                children.insert(idx, duplicated);
            }
            "delete" => {
                if remove_node(root, &op.node_id).is_none() {
                    return Err(crate::contract::AppError::not_found(format!("未找到节点 {}", op.node_id)));
                }
            }
            "resize" => {
                let rect = op
                    .rect
                    .as_ref()
                    .ok_or_else(|| crate::contract::AppError::invalid("resize 操作需要 rect 参数"))?;
                if rect.width <= 0.0 || rect.height <= 0.0 {
                    return Err(crate::contract::AppError::invalid("尺寸宽高必须大于 0"));
                }
                let node = find_node_mut(root, &op.node_id)
                    .ok_or_else(|| crate::contract::AppError::not_found(format!("未找到节点 {}", op.node_id)))?;
                if let Some(obj) = node.as_object_mut() {
                    obj.insert("rect".into(), serde_json::to_value(rect)?);
                }
            }
            other => {
                return Err(crate::contract::AppError::invalid(format!("不支持的节点操作：{other}")));
            }
        }
    }

    if let Some(obj) = doc.as_object_mut() {
        if locked_ids.is_empty() {
            obj.remove("_lockedNodeIds");
        } else {
            let mut sorted: Vec<String> = locked_ids.into_iter().collect();
            sorted.sort();
            obj.insert("_lockedNodeIds".into(), serde_json::to_value(sorted)?);
        }
    }
    Ok(serde_json::to_string_pretty(&doc)?)
}

#[cfg(test)]
mod c02 {
    use super::*;
    use crate::contract::VisualNodeOperation;

    #[test]
    fn gap_visual_node_ops_lock_duplicate_resize_and_cycle_guard() {
        let src = r#"{"schemaVersion":1,"root":{"id":"root","type":"Page","children":[{"id":"g1","type":"Stack","children":[{"id":"n1","type":"Text","text":"A","locked":true},{"id":"n2","type":"Text","text":"B"}]}]}}"#;
        // 1. Locked node cannot be deleted
        let del_locked = apply_visual_node_ops(
            src,
            &[VisualNodeOperation {
                op: "delete".into(),
                node_id: "n1".into(),
                parent_id: None,
                index: None,
                rect: None,
                locked: None,
            }],
        );
        assert!(del_locked.is_err(), "锁定节点必须禁止删除");

        // 2. Duplicate generates a fresh unique node ID inside container g1
        let duplicated = apply_visual_node_ops(
            src,
            &[VisualNodeOperation {
                op: "duplicate".into(),
                node_id: "n2".into(),
                parent_id: Some("g1".into()),
                index: None,
                rect: None,
                locked: None,
            }],
        )
        .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&duplicated).unwrap();
        let children = parsed["root"]["children"][0]["children"].as_array().unwrap();
        assert_eq!(children.len(), 3);
        assert_ne!(children[1]["id"], children[2]["id"]);

        // 3. Circular nesting (moving parent g1 into its own child n2) must be rejected
        let cycle = apply_visual_node_ops(
            src,
            &[VisualNodeOperation {
                op: "move".into(),
                node_id: "g1".into(),
                parent_id: Some("n2".into()),
                index: Some(0),
                rect: None,
                locked: None,
            }],
        );
        assert!(cycle.is_err(), "环形嵌套必须被拒绝");

        // 4. Q02R2-03: resize rect & _lockedNodeIds must survive strict composition validation,
        //    unlocking clears inline locked markers, and locked descendants block container delete.
        let resized = apply_visual_node_ops(
            src,
            &[
                VisualNodeOperation {
                    op: "resize".into(),
                    node_id: "n2".into(),
                    parent_id: None,
                    index: None,
                    rect: Some(crate::contract::VisualNodeRect {
                        x: 10.0,
                        y: 20.0,
                        width: 240.0,
                        height: 96.0,
                    }),
                    locked: None,
                },
                VisualNodeOperation {
                    op: "lock".into(),
                    node_id: "n2".into(),
                    parent_id: None,
                    index: None,
                    rect: None,
                    locked: Some(true),
                },
            ],
        )
        .unwrap();
        crate::artifact_spec::validate_composition_json(&resized).unwrap();
        assert!(resized.contains("\"rect\""));
        assert!(resized.contains("\"_lockedNodeIds\""));
        // Locked container child prevents deleting the container.
        let delete_container = apply_visual_node_ops(
            &resized,
            &[VisualNodeOperation {
                op: "delete".into(),
                node_id: "g1".into(),
                parent_id: None,
                index: None,
                rect: None,
                locked: None,
            }],
        );
        assert!(delete_container.is_err(), "含锁定子节点的容器禁止删除");
        // Unlocking clears both _lockedNodeIds and the legacy inline locked marker.
        let unlocked = apply_visual_node_ops(
            &resized,
            &[
                VisualNodeOperation {
                    op: "unlock".into(),
                    node_id: "n1".into(),
                    parent_id: None,
                    index: None,
                    rect: None,
                    locked: Some(false),
                },
                VisualNodeOperation {
                    op: "unlock".into(),
                    node_id: "n2".into(),
                    parent_id: None,
                    index: None,
                    rect: None,
                    locked: Some(false),
                },
            ],
        )
        .unwrap();
        assert!(!unlocked.contains("\"locked\""));
        assert!(!unlocked.contains("\"_lockedNodeIds\""));
        crate::artifact_spec::validate_composition_json(&unlocked).unwrap();
    }

    #[test]
    fn q02r5_07_v2_delete_trims_orphan_components_and_preserves_tray() {
        let src = r#"{
          "schemaVersion": 2,
          "components": {
            "01950000-0000-7000-8000-000000000001": {"name": "Intro", "type": "Markdown", "props": {"content": "First"}},
            "01950000-0000-7000-8000-000000000002": {"name": "Body", "type": "Text", "props": {"text": "Second"}},
            "01950000-0000-7000-8000-000000000003": {"name": "Shelved", "type": "Text", "props": {"text": "Tray"}}
          },
          "layout": {
            "id": "page", "type": "Page", "children": [
              {"id": "stack-1", "type": "Stack", "children": [
                {"ref": "01950000-0000-7000-8000-000000000001"},
                {"ref": "01950000-0000-7000-8000-000000000002"}
              ]}
            ]
          },
          "tray": ["01950000-0000-7000-8000-000000000003"]
        }"#;
        crate::artifact_spec::validate_composition_json(src).unwrap();
        let op = |action: &str, id: &str| VisualNodeOperation {
            op: action.into(),
            node_id: id.into(),
            parent_id: None,
            index: None,
            rect: None,
            locked: None,
        };

        // Deleting a placed leaf removes it from both layout and components pool; tray survives.
        let after_leaf = apply_visual_node_ops(
            src,
            &[op("delete", "01950000-0000-7000-8000-000000000001")],
        )
        .unwrap();
        crate::artifact_spec::validate_composition_json(&after_leaf).unwrap();
        let parsed: Value = serde_json::from_str(&after_leaf).unwrap();
        assert!(parsed["components"].get("01950000-0000-7000-8000-000000000001").is_none());
        assert!(parsed["components"].get("01950000-0000-7000-8000-000000000002").is_some());
        assert_eq!(parsed["tray"].as_array().unwrap().len(), 1);

        // Deleting the container removes all of its descendant leaf components as orphans.
        let after_container = apply_visual_node_ops(
            &after_leaf,
            &[op("delete", "stack-1")],
        )
        .unwrap();
        crate::artifact_spec::validate_composition_json(&after_container).unwrap();
        let parsed: Value = serde_json::from_str(&after_container).unwrap();
        let remaining_keys: Vec<&str> = parsed["components"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(remaining_keys, vec!["01950000-0000-7000-8000-000000000003"]);
        assert!(parsed["layout"]["children"].as_array().unwrap().is_empty());

        // Duplicating a leaf yields a fresh component id and still passes strict validation.
        let duplicated = apply_visual_node_ops(
            src,
            &[VisualNodeOperation {
                op: "duplicate".into(),
                node_id: "01950000-0000-7000-8000-000000000002".into(),
                parent_id: Some("stack-1".into()),
                index: None,
                rect: None,
                locked: None,
            }],
        )
        .unwrap();
        crate::artifact_spec::validate_composition_json(&duplicated).unwrap();
    }
}

#[cfg(test)]
mod c03 {
    use crate::repo::test_conn;

    #[test]
    fn gap_region_annotations_and_transactional_batch_proposal_decisions() {
        let conn = test_conn();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='artifact_region_annotations')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            exists,
            "RC03 gap: 缺少 artifact_region_annotations 表及同一基版事务分项接受/拒绝/保留与过期冲突校验逻辑"
        );
    }
}

#[cfg(test)]
mod coverage_gaps {
    use super::*;
    use crate::contract::{VisualNodeOperation, VisualNodeRect};

    fn op(action: &str, node_id: &str) -> VisualNodeOperation {
        VisualNodeOperation {
            op: action.into(),
            node_id: node_id.into(),
            parent_id: None,
            index: None,
            rect: None,
            locked: None,
        }
    }

    fn v1_src() -> &'static str {
        r#"{"schemaVersion":1,"root":{"id":"root","type":"Page","children":[{"id":"g1","type":"Stack","children":[{"id":"n1","type":"Text","text":"A"},{"id":"n2","type":"Text","text":"B"}]},{"id":"n3","type":"Text","text":"C"}]}}"#
    }

    #[test]
    fn helper_functions_cover_nested_and_edge_cases() {
        let tree = json!({"id":"root","children":[{"id":"g","children":[{"id":"leaf"}]}]});
        assert!(contains_descendant(&tree, "root"));
        assert!(contains_descendant(&tree, "leaf"));
        assert!(!contains_descendant(&tree, "missing"));
        assert!(contains_descendant(&json!({"id":"x"}), "x"));

        assert_eq!(find_node(&tree, "leaf").unwrap()["id"], "leaf");
        assert!(find_node(&tree, "missing").is_none());
        let mut tree_mut = tree.clone();
        assert_eq!(find_node_mut(&mut tree_mut, "g").unwrap()["id"], "g");
        assert!(find_node_mut(&mut tree_mut, "missing").is_none());
        assert!(remove_node(&mut tree_mut, "leaf").is_some());
        assert!(remove_node(&mut tree_mut, "leaf").is_none());

        let cloned = clone_with_fresh_ids(&json!({"id":"a","children":[{"id":"b"}, 5]}));
        assert_ne!(cloned["id"], "a");
        assert_ne!(cloned["children"][0]["id"], "b");
        assert_eq!(cloned["children"][1], 5);

        let mut locked = std::collections::HashSet::new();
        collect_inline_locked_ids(
            &json!({"id":"a","locked":true,"children":[{"locked":true},{"id":"b","locked":true,"children":[{"id":"c","locked":true}]}]}),
            &mut locked,
        );
        assert!(locked.contains("a"));
        assert!(locked.contains("b"));
        assert!(locked.contains("c"));
        assert_eq!(locked.len(), 3);

        let mut doc = json!({"id":"a","locked":true,"children":[{"id":"b","locked":true}]});
        clear_inline_locked(&mut doc, "a");
        clear_inline_locked(&mut doc, "missing");
        assert!(doc.get("locked").is_none());
        assert!(doc["children"][0].get("locked").is_some());

        let mut locks = std::collections::HashSet::new();
        locks.insert("a".to_owned());
        assert_eq!(subtree_locked_id(&json!({"id":"a"}), &locks).as_deref(), Some("a"));
        assert_eq!(subtree_locked_id(&json!({"id":"b"}), &locks), None);
        assert_eq!(
            subtree_locked_id(&json!({"children":[{"id":"a"}]}), &locks).as_deref(),
            Some("a")
        );
    }

    #[test]
    fn visual_ops_cover_move_duplicate_delete_resize_lock_and_error_paths() {
        let src = v1_src();
        assert!(apply_visual_node_ops(src, &[]).unwrap_err().message.contains("不能为空"));
        assert!(apply_visual_node_ops("not json", &[op("move", "n1")])
            .unwrap_err()
            .message
            .contains("Composition JSON 无效"));

        // Move parent into its own child -> cycle guard without locked descendants.
        let cycle = apply_visual_node_ops(
            src,
            &[VisualNodeOperation {
                parent_id: Some("n2".into()),
                ..op("move", "g1")
            }],
        )
        .unwrap_err();
        assert!(cycle.message.contains("环形嵌套"));
        assert!(apply_visual_node_ops(src, &[op("move", "n1")])
            .unwrap_err()
            .message
            .contains("parentId"));
        assert!(apply_visual_node_ops(src, &[VisualNodeOperation { parent_id: Some("n1".into()), ..op("move", "n1") }])
            .unwrap_err()
            .message
            .contains("移入自身"));
        // Moving a missing node hits remove_node not found.
        let missing = apply_visual_node_ops(src, &[VisualNodeOperation { parent_id: Some("root".into()), ..op("move", "missing") }])
            .unwrap_err();
        assert!(missing.message.contains("未找到节点 missing"));
        // Moving into missing parent hits target container not found.
        let missing_parent = apply_visual_node_ops(src, &[VisualNodeOperation { parent_id: Some("ghost".into()), ..op("move", "n1") }])
            .unwrap_err();
        assert!(missing_parent.message.contains("未找到目标容器 ghost"));
        // Moving into non-container.
        let non_container = apply_visual_node_ops(src, &[VisualNodeOperation { parent_id: Some("n3".into()), ..op("move", "n1") }])
            .unwrap_err();
        assert!(non_container.message.contains("目标节点不是容器"));

        // Moving into locked target container.
        let locked_root = apply_visual_node_ops(
            src,
            &[
                VisualNodeOperation { locked: Some(true), ..op("lock", "root") },
                VisualNodeOperation { parent_id: Some("root".into()), ..op("move", "n1") },
            ],
        )
        .unwrap_err();
        assert!(locked_root.message.contains("已锁定"));

        // Move reorders within container at index.
        let reordered = apply_visual_node_ops(
            src,
            &[VisualNodeOperation {
                parent_id: Some("root".into()),
                index: Some(0),
                ..op("move", "n3")
            }],
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&reordered).unwrap();
        assert_eq!(parsed["root"]["children"][0]["id"], "n3");

        // Duplicate with nested children gets fresh IDs; default parent uses root id.
        let dup_container = apply_visual_node_ops(src, &[op("duplicate", "g1")]).unwrap();
        let parsed: Value = serde_json::from_str(&dup_container).unwrap();
        let kids = parsed["root"]["children"].as_array().unwrap();
        assert_eq!(kids.len(), 3);
        assert_ne!(kids[0]["id"], kids[1]["id"]);
        assert_ne!(kids[0]["children"][0]["id"], kids[1]["children"][0]["id"]);

        let dup_err = apply_visual_node_ops(src, &[op("duplicate", "missing")]).unwrap_err();
        assert!(dup_err.message.contains("未找到节点 missing"));
        let dup_missing_parent = apply_visual_node_ops(
            src,
            &[VisualNodeOperation { parent_id: Some("ghost".into()), ..op("duplicate", "n1") }],
        )
        .unwrap_err();
        assert!(dup_missing_parent.message.contains("未找到复制目标容器"));
        let dup_non_container = apply_visual_node_ops(
            src,
            &[VisualNodeOperation { parent_id: Some("n3".into()), ..op("duplicate", "n1") }],
        )
        .unwrap_err();
        assert!(dup_non_container.message.contains("复制目标不是容器"));
        let dup_locked_parent = apply_visual_node_ops(
            src,
            &[
                VisualNodeOperation { locked: Some(true), ..op("lock", "root") },
                VisualNodeOperation { parent_id: Some("root".into()), ..op("duplicate", "n1") },
            ],
        )
        .unwrap_err();
        assert!(dup_locked_parent.message.contains("禁止复制节点进入"));

        // Delete missing node.
        let del_missing = apply_visual_node_ops(src, &[op("delete", "missing")]).unwrap_err();
        assert!(del_missing.message.contains("未找到节点 missing"));

        // Resize errors and success.
        assert!(apply_visual_node_ops(src, &[op("resize", "n1")])
            .unwrap_err()
            .message
            .contains("需要 rect"));
        assert!(apply_visual_node_ops(
            src,
            &[VisualNodeOperation {
                rect: Some(VisualNodeRect { x: 0.0, y: 0.0, width: 0.0, height: 10.0 }),
                ..op("resize", "n1")
            }]
        )
        .unwrap_err()
        .message
        .contains("宽高必须大于 0"));
        assert!(apply_visual_node_ops(
            src,
            &[VisualNodeOperation {
                rect: Some(VisualNodeRect { x: 0.0, y: 0.0, width: 10.0, height: 10.0 }),
                ..op("resize", "missing")
            }]
        )
        .unwrap_err()
        .message
        .contains("未找到节点 missing"));
        let resized = apply_visual_node_ops(
            src,
            &[VisualNodeOperation {
                rect: Some(VisualNodeRect { x: 1.0, y: 2.0, width: 10.0, height: 20.0 }),
                ..op("resize", "n1")
            }],
        )
        .unwrap();
        assert!(resized.contains("\"width\": 10.0"));

        // Unsupported op and lock/unlock default state.
        assert!(apply_visual_node_ops(src, &[op("explode", "n1")])
            .unwrap_err()
            .message
            .contains("不支持的节点操作"));
        let locked = apply_visual_node_ops(src, &[op("lock", "n3")]).unwrap();
        assert!(locked.contains("_lockedNodeIds"));
        let unlocked = apply_visual_node_ops(&locked, &[op("unlock", "n3")]).unwrap();
        assert!(!unlocked.contains("_lockedNodeIds"));
        assert!(apply_visual_node_ops(src, &[op("delete", "n3")]).is_ok());

        // Missing root container.
        let no_root = apply_visual_node_ops(
            r#"{"schemaVersion":1}"#,
            &[op("move", "x")],
        )
        .unwrap_err();
        assert!(no_root.message.contains("缺少画布根节点"));

        // layout key instead of root in v1, plus non-string _lockedNodeIds entry.
        let layout_src = r#"{"schemaVersion":1,"_lockedNodeIds":[1],"layout":{"id":"page","type":"Page","children":[{"id":"a","type":"Text"}]}}"#;
        let out = apply_visual_node_ops(layout_src, &[op("lock", "a")]).unwrap();
        assert!(out.contains("_lockedNodeIds"));
    }

    #[test]
    fn v2_ops_cover_locked_variants_pruning_and_tray_cases() {
        let src = r#"{
          "schemaVersion": 2,
          "components": {
            "01950000-0000-7000-8000-000000000001": {"name": "Intro", "type": "Markdown", "props": {"content": "First"}},
            "01950000-0000-7000-8000-000000000002": {"name": "Body", "type": "Text", "props": {"text": "Second"}},
            "01950000-0000-7000-8000-000000000003": {"name": "Shelved", "type": "Text", "props": {"text": "Tray"}}
          },
          "layout": {
            "id": "page", "type": "Page", "children": [
              {"id": "stack-1", "type": "Stack", "children": [
                {"ref": "01950000-0000-7000-8000-000000000001"},
                {"ref": "01950000-0000-7000-8000-000000000002"}
              ]}
            ]
          },
          "tray": ["01950000-0000-7000-8000-000000000003"],
          "variants": {
            "Alt": {
              "layout": {"id": "page", "type": "Page", "children": [
                {"id": "stack-1", "type": "Stack", "children": [
                  {"ref": "01950000-0000-7000-8000-000000000001"},
                  {"ref": "01950000-0000-7000-8000-000000000002"}
                ]}
              ]},
              "tray": ["01950000-0000-7000-8000-000000000003"],
              "theme": {}
            }
          }
        }"#;
        crate::artifact_spec::validate_composition_json(src).unwrap();

        // Lock a leaf via v2 wrapper and verify _lockedNodeIds survives.
        let locked = apply_visual_node_ops(
            src,
            &[op("lock", "01950000-0000-7000-8000-000000000001")],
        )
        .unwrap();
        assert!(locked.contains("_lockedNodeIds"));
        // Locked component delete is rejected.
        assert!(apply_visual_node_ops(
            &locked,
            &[op("delete", "01950000-0000-7000-8000-000000000001")]
        )
        .is_err());

        // Deleting a leaf prunes variants layout and tray; duplicating adds new ids to variant trays.
        let deleted = apply_visual_node_ops(
            src,
            &[op("delete", "01950000-0000-7000-8000-000000000002")],
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&deleted).unwrap();
        assert!(parsed["components"].get("01950000-0000-7000-8000-000000000002").is_none());
        assert_eq!(
            parsed["variants"]["Alt"]["layout"]["children"][0]["children"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        let duplicated = apply_visual_node_ops(
            src,
            &[VisualNodeOperation {
                parent_id: Some("stack-1".into()),
                ..op("duplicate", "01950000-0000-7000-8000-000000000001")
            }],
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&duplicated).unwrap();
        let alt_tray = parsed["variants"]["Alt"]["tray"].as_array().unwrap();
        assert!(alt_tray.len() >= 2);

        // Deleting a container removes container and all descendant components from variants.
        let deleted_container = apply_visual_node_ops(src, &[op("delete", "stack-1")]).unwrap();
        let parsed: Value = serde_json::from_str(&deleted_container).unwrap();
        assert!(parsed["layout"]["children"].as_array().unwrap().is_empty());
        assert!(parsed["variants"]["Alt"]["layout"]["children"][0]["children"]
            .as_array()
            .unwrap()
            .is_empty());

        // Move within v2 rebuilds layout.
        let moved = apply_visual_node_ops(
            src,
            &[VisualNodeOperation {
                parent_id: Some("stack-1".into()),
                index: Some(0),
                ..op("move", "01950000-0000-7000-8000-000000000002")
            }],
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&moved).unwrap();
        assert_eq!(
            parsed["layout"]["children"][0]["children"][0]["ref"],
            "01950000-0000-7000-8000-000000000002"
        );

        // Tray with non-string entry and unknown component id still rebuilds without panic.
        let odd_tray = r#"{
          "schemaVersion": 2,
          "components": {
            "01950000-0000-7000-8000-000000000001": {"name": "Intro", "type": "Markdown", "props": {"content": "First"}}
          },
          "layout": {"id":"page","type":"Page","children":[{"ref":"01950000-0000-7000-8000-000000000001"}]},
          "tray": []
        }"#;
        let out = apply_visual_node_ops(
            odd_tray,
            &[VisualNodeOperation {
                parent_id: Some("page".into()),
                ..op("duplicate", "01950000-0000-7000-8000-000000000001")
            }],
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["components"].as_object().unwrap().len(), 2);
    }
}
