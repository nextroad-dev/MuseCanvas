use super::*;
use serde_json::json;

const CONTAINERS: &[&str] = &["Page", "Section", "Grid", "Stack"];
const OPS: &[&str] = &[
    "put",
    "place",
    "move",
    "shelve",
    "swap",
    "setLayout",
    "setTheme",
    "saveVariant",
    "useVariant",
];

/// Builds the leaf node (`props` + `id` + `type`) that `validate_node` checks.
/// Errors carry `components.<id>` paths so the caller can point at the exact component.
fn leaf(v: &Value, id: &str) -> AppResult<Value> {
    let path = format!("components.{id}");
    let c = v["components"]
        .get(id)
        .ok_or_else(|| err(&path, "missing component"))?;
    let m = expect_object(c, &path)?;
    check_keys(m, &["name", "type", "props"], &path)?;
    require_str(m, "name", &path, 160, false)?;
    require_str(m, "type", &path, 40, false)?;
    let mut p = c["props"].clone();
    if !p.is_object() || ["children", "id", "type"]
        .iter()
        .any(|k| p.get(*k).is_some())
    {
        return Err(err(
            &format!("{path}.props"),
            "props must be an object and must not contain id, type or children",
        ));
    }
    p["id"] = json!(id);
    p["type"] = c["type"].clone();
    Ok(p)
}

fn expand(v: &Value, n: &Value, seen: &mut HashSet<String>, depth: usize) -> AppResult<Value> {
    if depth > 8 {
        return Err(err("layout", "nesting depth exceeds 8"));
    }
    if let Some(r) = n.get("ref") {
        let id = r
            .as_str()
            .ok_or_else(|| err("layout", "ref must be a string component id"))?;
        if expect_object(n, "layout")?.len() != 1 {
            return Err(err("layout", "a reference must only contain ref"));
        }
        if !seen.insert(id.into()) {
            return Err(err(
                "layout",
                &format!(
                    "component \"{id}\" is placed more than once across layout and tray; each component must appear exactly once"
                ),
            ));
        }
        if v["components"].get(id).is_none() {
            return Err(err(
                "layout",
                &format!("ref \"{id}\" has no matching key in components"),
            ));
        }
        return leaf(v, id);
    }
    let node_type = n["type"].as_str().unwrap_or("");
    if !CONTAINERS.contains(&node_type) {
        return Err(err(
            "layout",
            &format!(
                "unsupported container type \"{node_type}\"; containers must be Page, Section, Grid or Stack, and leaves must be {{\"ref\":\"componentId\"}}"
            ),
        ));
    }
    let node_path = format!("layout.{}", n["id"].as_str().unwrap_or("<missing id>"));
    let mut out = n.clone();
    out["children"] = Value::Array(
        expect_array(&n["children"], &format!("{node_path}.children"))?
            .iter()
            .map(|x| expand(v, x, seen, depth + 1))
            .collect::<AppResult<_>>()?,
    );
    Ok(out)
}
pub fn validate(v: &Value) -> AppResult<()> {
    validate_inner(v, true)
}
/// `require_uuid = false` accepts short alias keys (pre-normalization input from the model).
fn validate_inner(v: &Value, require_uuid: bool) -> AppResult<()> {
    check_keys(
        expect_object(v, "$")?,
        &[
            "schemaVersion",
            "components",
            "layout",
            "tray",
            "theme",
            "variants",
            "_lockedNodeIds",
        ],
        "$",
    )?;
    if let Some(locked) = v.get("_lockedNodeIds") {
        validate_locked_node_ids_value(locked, "$._lockedNodeIds")?;
    }
    if let Some(variants) = v.get("variants") {
        let variants = expect_object(variants, "variants")?;
        if variants.len() > 6 {
            return Err(err("variants", "at most 6 variants are allowed"));
        }
        for (name, candidate) in variants {
            if name.trim().is_empty()
                || name.len() > 96
                || matches!(name.as_str(), "__proto__" | "constructor" | "prototype")
            {
                return Err(err(
                    "variants",
                    "variant names must be 1-96 characters and cannot be reserved words",
                ));
            }
            let path = format!("variants.{name}");
            check_keys(expect_object(candidate, &path)?, &["layout", "tray", "theme"], &path)?;
            validate_inner(
                &json!({"schemaVersion":2,"components":v["components"],"layout":candidate["layout"],"tray":candidate["tray"],"theme":candidate["theme"]}),
                require_uuid,
            )?;
        }
    }
    let pool = expect_object(&v["components"], "components")?;
    if pool.len() > 200 {
        return Err(err("components", "at most 200 components are allowed"));
    }
    if v["layout"]["type"] != "Page" {
        return Err(err("layout.type", "layout root must have type \"Page\""));
    }
    for k in pool.keys() {
        let path = format!("components.{k}");
        if require_uuid {
            let u = uuid::Uuid::parse_str(k).map_err(|_| {
                err(
                    &path,
                    "component keys must be the UUIDs assigned by the app; short aliases are only accepted in artifact.create or as put(id) inside artifact.patch",
                )
            })?;
            if u.to_string() != *k
                || u.get_version_num() != 7
                || u.get_variant() != uuid::Variant::RFC4122
            {
                return Err(err(&path, "component keys must be canonical UUID v7 values"));
            }
        } else if k.is_empty()
            || k.len() > 64
            || !k.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(err(
                &path,
                "alias keys may contain only ASCII letters, digits, \"_\" or \"-\" (max 64)",
            ));
        }
    }
    if let Some(t) = v.get("theme") {
        for (k, x) in expect_object(t, "theme")? {
            let path = format!("theme.{k}");
            let opts = match k.as_str() {
                "accent" => {
                    let a = x
                        .as_str()
                        .ok_or_else(|| err(&path, "accent must be a \"#RRGGBB\" string"))?;
                    if a.len() != 7
                        || !a.starts_with('#')
                        || !a[1..].bytes().all(|c| c.is_ascii_hexdigit())
                    {
                        return Err(err(&path, "accent must be \"#RRGGBB\", e.g. #C8553D"));
                    }
                    continue;
                }
                "mode" => "light dark auto",
                "font" => "sans serif",
                "width" => "wide narrow",
                "spacing" => "compact relaxed",
                "radius" => "round square",
                other => {
                    return Err(err(
                        "theme",
                        &format!(
                            "unknown theme key \"{other}\"; allowed keys: mode, font, width, spacing, radius, accent"
                        ),
                    ));
                }
            };
            if !x
                .as_str()
                .is_some_and(|value| opts.split_whitespace().any(|a| a == value))
            {
                return Err(err(
                    &path,
                    &format!("must be one of: {}", opts.replace(' ', ", ")),
                ));
            }
        }
    }
    // Check every leaf first so failures point at `components.<id>.props.<field>`
    // instead of a positional `layout.children[i]` path the model cannot map back.
    for key in pool.keys() {
        let p = leaf(v, key)?;
        validate_node(&p, &format!("components.{key}.props"), 1, &mut Context::new())?;
    }
    let mut ctx = Context::new();
    let mut seen = HashSet::new();
    validate_node(
        &expand(v, &v["layout"], &mut seen, 1)?,
        "layout",
        1,
        &mut ctx,
    )?;
    for id in expect_array(&v["tray"], "tray")? {
        let id = id
            .as_str()
            .ok_or_else(|| err("tray", "tray entries must be component id strings"))?;
        validate_node(
            &expand(v, &json!({"ref":id}), &mut seen, 1)?,
            "tray",
            1,
            &mut ctx,
        )?
    }
    if seen.len() != pool.len() {
        return Err(err(
            "layout",
            &format!(
                "{} component(s) are placed neither in layout nor tray; place each component exactly once",
                pool.len() - seen.len()
            ),
        ));
    }
    Ok(())
}
pub fn rendered(v: &Value) -> AppResult<Value> {
    expand(v, &v["layout"], &mut HashSet::new(), 1)
}
pub fn visible(content: &str) -> AppResult<String> {
    let mut v = parse_json(content)?;
    if v["schemaVersion"] != 2 {
        return Ok(content.into());
    }
    validate(&v)?;
    for id in expect_array(&v["tray"], "tray")?.clone() {
        v["components"]
            .as_object_mut()
            .ok_or_else(|| err("components", "expected JSON object"))?
            .remove(s(&id)?);
    }
    v.as_object_mut()
        .ok_or_else(|| err("$", "expected JSON object"))?
        .remove("variants");
    v["tray"] = json!([]);
    Ok(v.to_string())
}
fn s(v: &Value) -> AppResult<&str> {
    v.as_str()
        .ok_or_else(|| err("tray", "tray entries must be component id strings"))
}
fn key(n: &Value) -> &Value {
    n.get("ref").unwrap_or(&n["id"])
}
fn rows<'a>(n: &'a mut Value, parent: &str) -> Option<&'a mut Vec<Value>> {
    let hit = n["id"] == parent;
    let a = n.get_mut("children")?.as_array_mut()?;
    if hit {
        return Some(a);
    }
    a.iter_mut().find_map(|x| rows(x, parent))
}
fn take(n: &mut Value, id: &str, swap: Option<&str>) -> Option<Value> {
    let a = n.get_mut("children")?.as_array_mut()?;
    if let Some(i) = a.iter().position(|x| key(x) == id) {
        return Some(if let Some(new) = swap {
            std::mem::replace(&mut a[i], json!({"ref":new}))
        } else {
            a.remove(i)
        });
    }
    a.iter_mut().find_map(|x| take(x, id, swap))
}
fn remap(n: &mut Value, ids: &Map<String, Value>) {
    if let Some(rows) = n.get_mut("children").and_then(Value::as_array_mut) {
        for child in rows {
            remap(child, ids)
        }
    } else if let Some(id) = n.get_mut("ref") {
        if let Some(real) = id.as_str().and_then(|k| ids.get(k)) {
            *id = real.clone();
        }
    }
}
pub fn normalize(raw: &str) -> AppResult<String> {
    let mut v = parse_json(raw)?;
    if v["schemaVersion"] != 2 {
        return Ok(raw.into());
    }
    // Validate with the caller's alias keys so diagnostics name the aliases the model wrote.
    validate_inner(&v, false)?;
    let pool = v["components"]
        .as_object_mut()
        .ok_or_else(|| err("components", "expected JSON object"))?;
    let mut ids = Map::new();
    for (key, c) in std::mem::take(pool) {
        let id = if uuid::Uuid::parse_str(&key).is_ok() {
            key.clone()
        } else {
            uuid::Uuid::now_v7().to_string()
        };
        ids.insert(key, json!(id));
        pool.insert(id, c);
    }
    remap(&mut v["layout"], &ids);
    for item in v["tray"]
        .as_array_mut()
        .ok_or_else(|| err("tray", "expected JSON array"))?
    {
        if let Some(id) = item.as_str().and_then(|k| ids.get(k)) {
            *item = id.clone()
        }
    }
    let out = v.to_string();
    validate_composition_json(&out)?;
    Ok(out)
}
fn upgrade(
    n: &mut Value,
    pool: &mut Map<String, Value>,
    ids: &mut Map<String, Value>,
) -> AppResult<()> {
    if let Some(children) = n.get_mut("children").and_then(Value::as_array_mut) {
        for child in children {
            upgrade(child, pool, ids)?
        }
    } else {
        let mut props = n.take();
        let old = props["id"]
            .as_str()
            .ok_or_else(|| err("root", "legacy v1 node is missing id"))?
            .to_string();
        let k = props["type"].take();
        let p = props
            .as_object_mut()
            .ok_or_else(|| err("root", "legacy v1 node must be an object"))?;
        p.remove("type");
        p.remove("id");
        let id = uuid::Uuid::now_v7().to_string();
        pool.insert(id.clone(), json!({"name":old,"type":k,"props":props}));
        ids.insert(old, json!(id));
        *n = json!({"ref":id});
    }
    Ok(())
}
fn insert_into_layout(root: &mut Value, item: Value, op: &Value, label: &str) -> AppResult<()> {
    let parent = op
        .get("parentId")
        .unwrap_or(&root["id"])
        .as_str()
        .unwrap_or("")
        .to_owned();
    let a = rows(root, &parent).ok_or_else(|| {
        err(
            label,
            &format!("parentId \"{parent}\" is not a container in the layout"),
        )
    })?;
    let i = if let Some(anchor) = op.get("beforeId").or(op.get("afterId")) {
        let anchor = anchor.as_str().unwrap_or("");
        a.iter().position(|x| key(x) == anchor).ok_or_else(|| {
            err(
                label,
                &format!(
                    "{} \"{anchor}\" is not a child of container \"{parent}\"",
                    if op.get("afterId").is_some() {
                        "afterId"
                    } else {
                        "beforeId"
                    }
                ),
            )
        })? + usize::from(op.get("afterId").is_some())
    } else if op["position"]
        .as_str()
        .is_some_and(|p| p.eq_ignore_ascii_case("first"))
    {
        0
    } else {
        a.len()
    };
    a.insert(i, item);
    Ok(())
}

/// Rewrites UUIDs the model never wrote back to the aliases it did write in this batch.
fn restore_aliases(message: &str, ids: &Map<String, Value>) -> String {
    let mut out = message.to_owned();
    for (alias, id) in ids {
        if let Some(id) = id.as_str() {
            out = out.replace(id, alias);
        }
    }
    out
}
pub fn patch(content: &str, ops: &[Value]) -> AppResult<String> {
    let mut v = parse_json(content)?;
    if ops.is_empty() || ops.len() > 200 {
        return Err(err(
            "operations",
            "send between 1 and 200 operations in one call",
        ));
    }
    let mut ids = Map::new();
    if v["schemaVersion"] == 1 && ops.iter().any(|op| op["op"] != "move") {
        let mut layout = v["root"].take();
        let mut pool = Map::new();
        upgrade(&mut layout, &mut pool, &mut ids)?;
        v = json!({"schemaVersion":2,"layout":layout,"components":pool,"tray":[]});
    }
    let v2 = v["schemaVersion"] == 2;
    let root = if v2 { "layout" } else { "root" };
    for (index, original) in ops.iter().enumerate() {
        let op_path = format!("operations[{index}]");
        let mut op = original.clone();
        let action = op["op"].as_str().unwrap_or("").to_owned();
        if !OPS.contains(&action.as_str()) {
            return Err(err(
                &op_path,
                &format!(
                    "unsupported op \"{action}\"; allowed: {}",
                    OPS.join(", ")
                ),
            ));
        }
        if action == "put" {
            let k = op["id"]
                .as_str()
                .filter(|k| !k.is_empty())
                .ok_or_else(|| {
                    err(
                        &op_path,
                        "put requires id (a new alias, or the id of an existing component to replace it)",
                    )
                })?
                .to_owned();
            if !op["type"].is_string() || !op["name"].is_string() || !op["props"].is_object() {
                return Err(err(
                    &format!("{op_path} (put)"),
                    "requires type (string), name (string) and props (object)",
                ));
            }
            if uuid::Uuid::parse_str(&k).is_err() && !ids.contains_key(&k) {
                ids.insert(k, json!(uuid::Uuid::now_v7().to_string()));
            }
        }
        if action == "setLayout" {
            if !op["layout"].is_object() {
                return Err(err(
                    &format!("{op_path} (setLayout)"),
                    "requires a layout object whose root has type \"Page\"",
                ));
            }
            if !op["tray"].is_array() {
                return Err(err(
                    &format!("{op_path} (setLayout)"),
                    "requires tray: an array of shelved component ids (may be empty)",
                ));
            }
        }
        for field in ["id", "with", "beforeId", "afterId"] {
            if let Some(id) = op[field].as_str().and_then(|k| ids.get(k)) {
                op[field] = id.clone()
            }
        }
        if action == "setLayout" {
            remap(&mut op["layout"], &ids);
            for item in op["tray"].as_array_mut().expect("checked above") {
                if let Some(id) = item.as_str().and_then(|k| ids.get(k)) {
                    *item = id.clone()
                }
            }
        }
        let id = op["id"].as_str().unwrap_or("").to_owned();
        let label = format!("{op_path} ({action})");
        match action.as_str() {
            "put" if v2 => {
                if uuid::Uuid::parse_str(&id).is_err() {
                    return Err(err(&label, &format!("id \"{id}\" is not a valid component id")));
                }
                let is_new = v["components"].get(&id).is_none();
                if is_new {
                    v["tray"]
                        .as_array_mut()
                        .ok_or_else(|| err("tray", "expected JSON array"))?
                        .push(json!(id));
                    if let Some(variants) = v.get_mut("variants").and_then(Value::as_object_mut) {
                        for saved in variants.values_mut() {
                            saved["tray"]
                                .as_array_mut()
                                .ok_or_else(|| err("variants", "expected tray array"))?
                                .push(json!(id))
                        }
                    }
                }
                v["components"][&id] =
                    json!({"type":op["type"],"name":op["name"],"props":op["props"]});
                let has_placement = ["parentId", "beforeId", "afterId", "position"]
                    .iter()
                    .any(|k| op.get(*k).is_some_and(|val| !val.is_null()));
                if has_placement {
                    let tray_idx = v["tray"]
                        .as_array()
                        .and_then(|arr| arr.iter().position(|x| *x == id));
                    let item = if let Some(idx) = tray_idx {
                        v["tray"]
                            .as_array_mut()
                            .ok_or_else(|| err("tray", "expected JSON array"))?
                            .remove(idx);
                        json!({"ref": id})
                    } else {
                        take(&mut v[root], &id, None).ok_or_else(|| {
                            err(
                                &label,
                                &format!("component \"{id}\" was found in neither tray nor layout"),
                            )
                        })?
                    };
                    insert_into_layout(&mut v[root], item, &op, &label)?;
                }
            }
            "saveVariant" if v2 => {
                let name = op["name"]
                    .as_str()
                    .filter(|n| !n.trim().is_empty())
                    .ok_or_else(|| err(&label, "requires name"))?;
                let snapshot = json!({"layout":v["layout"],"tray":v["tray"],"theme":v.get("theme").cloned().unwrap_or_else(||json!({}))});
                if v.get("variants").is_none() {
                    v["variants"] = json!({})
                }
                v["variants"][name] = snapshot;
            }
            "useVariant" if v2 => {
                let name = op["name"]
                    .as_str()
                    .ok_or_else(|| err(&label, "requires name"))?;
                let saved: Vec<String> = v["variants"]
                    .as_object()
                    .map(|m| m.keys().cloned().collect())
                    .unwrap_or_default();
                let snapshot = v["variants"].get(name).ok_or_else(|| {
                    err(
                        &label,
                        &format!(
                            "no saved variant named \"{name}\"; saved variants: {}",
                            if saved.is_empty() {
                                "none".to_owned()
                            } else {
                                saved.join(", ")
                            }
                        ),
                    )
                })?
                    .clone();
                for k in ["layout", "tray", "theme"] {
                    v[k] = snapshot[k].clone()
                }
            }
            "setTheme" if v2 => {
                if !op["theme"].is_object() {
                    return Err(err(&label, "requires a theme object, e.g. {\"mode\":\"dark\"}"));
                }
                v["theme"] = op["theme"].clone()
            }
            "setLayout" if v2 => {
                v["layout"] = op["layout"].clone();
                v["tray"] = op["tray"].clone();
            }
            "shelve" | "swap" if v2 => {
                let new = if action == "swap" {
                    Some(
                        op["with"]
                            .as_str()
                            .ok_or_else(|| err(&label, "requires with: the id of a component currently in tray"))?,
                    )
                } else {
                    None
                };
                let old = take(&mut v[root], &id, new).ok_or_else(|| {
                    err(
                        &label,
                        &format!(
                            "requires a leaf component currently in the layout; \"{id}\" was not found (it may already be in tray)"
                        ),
                    )
                })?;
                if old.get("ref").is_none() {
                    return Err(err(
                        &label,
                        "only leaf components can be shelved or swapped; containers cannot",
                    ));
                }
                let a = v["tray"]
                    .as_array_mut()
                    .ok_or_else(|| err("tray", "expected JSON array"))?;
                if let Some(k) = new {
                    *a.iter_mut()
                        .find(|x| **x == k)
                        .ok_or_else(|| err(&label, &format!("swap target \"{k}\" is not in tray")))?
                        = json!(id)
                } else {
                    a.push(json!(id))
                }
            }
            "place" | "move" => {
                let item = if action == "place" && v2 {
                    let a = v["tray"]
                        .as_array_mut()
                        .ok_or_else(|| err("tray", "expected JSON array"))?;
                    let i = a.iter().position(|x| *x == id).ok_or_else(|| {
                        err(
                            &label,
                            &format!(
                                "requires an id that is in tray or was just put in this batch; \"{id}\" is not. To reposition a component already in the layout use move"
                            ),
                        )
                    })?;
                    a.remove(i);
                    json!({"ref":id})
                } else if action == "move" {
                    take(&mut v[root], &id, None).ok_or_else(|| {
                        err(
                            &label,
                            &format!(
                                "requires a component or container currently in the layout; \"{id}\" was not found. Use ids from artifact.read view outline"
                            ),
                        )
                    })?
                } else {
                    return Err(err(
                        &label,
                        "place is only available for v2 compositions",
                    ));
                };
                insert_into_layout(&mut v[root], item, &op, &label)?;
            }
            _ => return Err(err(&label, "this operation is only available for v2 compositions")),
        }
    }
    let out = v.to_string();
    validate_composition_json(&out)
        .map_err(|e| AppError::new(e.kind, restore_aliases(&e.message, &ids)))?;
    Ok(out)
}
#[test]
fn artifact_composer_round_trip() {
    let raw = include_str!("../../tests/composer.json");
    validate_composition_json(raw).unwrap();
    assert!(!visible(raw).unwrap().contains("PRIVATE_TRAY"));
    let v = parse_json(raw).unwrap();
    let out = patch(
        raw,
        &[json!({"op":"swap","id":v["layout"]["children"][0]["ref"],"with":v["tray"][0]})],
    )
    .unwrap();
    assert!(visible(&out).unwrap().contains("PRIVATE_TRAY"));
    assert!(patch(raw, &[json!({"op":"move","id":"missing"})]).is_err());
}

#[test]
fn artifact_upgrade_and_place() {
    let raw = r#"{"schemaVersion":1,"root":{"id":"p","type":"Page","children":[{"type":"Markdown","content":"unchanged","id":"a"}]}}"#;
    let out = patch(
        raw,
        &[
            json!({"op":"put","id":"b","type":"Chat","name":"AI","props":{"title":"Ask"}}),
            json!({"op":"place","id":"b","beforeId":"a"}),
        ],
    )
    .unwrap();
    let tree = rendered(&parse_json(&out).unwrap()).unwrap();
    assert_eq!(tree["children"][0]["type"], "Chat");
    assert_eq!(tree["children"][1]["content"], "unchanged");
    assert!(patch(
        raw,
        &[
            json!({"op":"setTheme","theme":{"mode":"dark"}}),
            json!({"op":"move","id":"a","afterId":"missing"})
        ]
    )
    .is_err());
}

#[test]
fn artifact_variants_share_content_and_do_not_export() {
    let raw = include_str!("../../tests/composer.json");
    let out = patch(
        raw,
        &[
            json!({"op":"saveVariant","name":"First"}),
            json!({"op":"setTheme","theme":{"mode":"light"}}),
            json!({"op":"saveVariant","name":"Second"}),
            json!({"op":"useVariant","name":"First"}),
            json!({"op":"put","id":"extra","name":"Extra","type":"Text","props":{"text":"more"}}),
        ],
    )
    .unwrap();
    let v = parse_json(&out).unwrap();
    assert_eq!(v["theme"]["mode"], "dark");
    assert_eq!(v["variants"]["Second"]["theme"]["mode"], "light");
    assert!(!visible(&out).unwrap().contains("Second"));
    assert!(!visible(&out).unwrap().contains("more"));
}

#[test]
fn composer_errors_name_the_field_and_the_next_step() {
    let base = normalize(r#"{"schemaVersion":2,"components":{"intro":{"name":"Intro","type":"Markdown","props":{"content":"Hi"}}},"layout":{"id":"page","type":"Page","children":[{"ref":"intro"}]},"tray":[]}"#).unwrap();
    let intro = parse_json(&base).unwrap()["layout"]["children"][0]["ref"].as_str().unwrap().to_string();
    // Leaf property errors point at the alias the model wrote.
    let bad_leaf = r#"{"schemaVersion":2,"components":{"intro":{"name":"Intro","type":"Callout","props":{"tone":"loud","text":"Hi"}}},"layout":{"id":"page","type":"Page","children":[{"ref":"intro"}]},"tray":[]}"#;
    let message = normalize(bad_leaf).unwrap_err().message;
    assert!(message.contains("components.intro.props.tone"), "{message}");
    assert!(message.contains("must be one of"), "{message}");
    // Dangling reference names the ref.
    let dangling = r#"{"schemaVersion":2,"components":{"intro":{"name":"Intro","type":"Markdown","props":{"content":"Hi"}}},"layout":{"id":"page","type":"Page","children":[{"ref":"itnro"}]},"tray":["intro"]}"#;
    let message = normalize(dangling).unwrap_err().message;
    assert!(message.contains("ref \"itnro\""), "{message}");
    // Theme values list the allowed options.
    let theme = r#"{"schemaVersion":2,"components":{"intro":{"name":"Intro","type":"Markdown","props":{"content":"Hi"}}},"layout":{"id":"page","type":"Page","children":[{"ref":"intro"}]},"tray":[],"theme":{"mode":"purple"}}"#;
    let message = normalize(theme).unwrap_err().message;
    assert!(message.contains("theme.mode: must be one of"), "{message}");
    // Patch operations explain what is missing.
    let message = patch(&base, &[json!({"op":"place","id":intro})])
        .unwrap_err()
        .message;
    assert!(message.starts_with("operations[0] (place)"), "{message}");
    let message = patch(&base, &[json!({"op":"setLayout","layout":{"id":"page","type":"Page","children":[]}})])
        .unwrap_err()
        .message;
    assert!(message.contains("requires tray"), "{message}");
    let message = patch(&base, &[json!({"op":"useVariant","name":"B"})])
        .unwrap_err()
        .message;
    assert!(message.contains("no saved variant named \"B\""), "{message}");
    let message = patch(&base, &[json!({"op":"move","id":intro,"afterId":"ghost"})])
        .unwrap_err()
        .message;
    assert!(message.contains("afterId \"ghost\""), "{message}");
    // Aliases inside a batch are restored in final validation errors.
    let message = patch(
        &base,
        &[
            json!({"op":"put","id":"new","type":"Heading","name":"H","props":{"text":"Title","level":9}}),
            json!({"op":"place","id":"new","position":"last"}),
        ],
    )
    .unwrap_err()
    .message;
    assert!(message.contains("components.new.props"), "{message}");
}

#[test]
fn composer_put_supports_inline_placement_and_preserves_two_step_compatibility() {
    let base = normalize(r#"{"schemaVersion":2,"components":{"intro":{"name":"Intro","type":"Markdown","props":{"content":"First"}}},"layout":{"id":"page","type":"Page","children":[{"ref":"intro"}]},"tray":[]}"#).unwrap();
    let intro_id = parse_json(&base).unwrap()["layout"]["children"][0]["ref"]
        .as_str()
        .unwrap()
        .to_owned();
    // Single-step put with inline `beforeId` places the component directly into layout.
    let out = patch(
        &base,
        &[json!({
            "op": "put",
            "id": "lead",
            "type": "Heading",
            "name": "Lead",
            "props": {"text": "Headline", "level": 1},
            "beforeId": intro_id
        })],
    )
    .unwrap();
    let tree = rendered(&parse_json(&out).unwrap()).unwrap();
    assert_eq!(tree["children"].as_array().unwrap().len(), 2);
    assert_eq!(tree["children"][0]["text"], "Headline");
    assert_eq!(tree["children"][1]["content"], "First");
    assert!(parse_json(&out).unwrap()["tray"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[cfg(test)]
mod b03 {
    use crate::repo::test_conn;

    #[test]
    fn gap_at_mention_references_table_and_seven_kind_resolver() {
        let conn = test_conn();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='message_mentions')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            exists,
            "RB03 gap: 缺少 message_mentions 表与 7 类 @ 引用 (artifactVersion/file/conversation/project/message/source/memory) 冻结摘要哈希与发送重验逻辑"
        );
    }
}

#[cfg(test)]
mod b06 {
    use crate::repo::test_conn;

    #[test]
    fn gap_context_pin_exclude_and_editable_summary_revision_table() {
        let conn = test_conn();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='conversation_context_items')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            exists,
            "RB06 gap: 缺少 conversation_context_items / context_summaries 表以支持固定、排除优先于固定、可撤回摘要修订及固定超限阻断"
        );
    }
}

#[cfg(test)]
mod coverage_gaps {
    use super::*;

    fn base_v2() -> String {
        normalize(
            r#"{"schemaVersion":2,"components":{"intro":{"name":"Intro","type":"Markdown","props":{"content":"First"}}},"layout":{"id":"page","type":"Page","children":[{"ref":"intro"}]},"tray":[]}"#,
        )
        .unwrap()
    }

    #[test]
    fn leaf_expand_and_validate_error_branches() {
        let empty = json!({"components": {}});
        assert!(leaf(&empty, "x").unwrap_err().message.contains("missing component"));
        for bad_props in [json!("not object"), json!({"id": "x"}), json!({"type": "x"}), json!({"children": []})] {
            let v = json!({"components": {"x": {"name": "X", "type": "Markdown", "props": bad_props}}});
            assert!(leaf(&v, "x").unwrap_err().message.contains("props must be an object"));
        }

        // expand errors
        let mut seen = HashSet::new();
        let v = json!({"components": {}});
        let deep = {
            let mut node = json!({"ref": "x"});
            for i in 0..9 {
                node = json!({"id": format!("n{i}"), "type": "Section", "children": [node]});
            }
            node
        };
        assert!(expand(&v, &deep, &mut seen, 1)
            .unwrap_err()
            .message
            .contains("nesting depth exceeds 8"));
        assert!(expand(&v, &json!({"ref": 1}), &mut seen, 1)
            .unwrap_err()
            .message
            .contains("ref must be a string"));
        assert!(expand(&v, &json!({"ref": "x", "extra": 1}), &mut seen, 1)
            .unwrap_err()
            .message
            .contains("only contain ref"));
        let v_with_x = json!({"components": {"x": {"name": "X", "type": "Markdown", "props": {"content": "a"}}}});
        let mut seen = HashSet::new();
        expand(&v_with_x, &json!({"ref": "x"}), &mut seen, 1).unwrap();
        assert!(expand(&v_with_x, &json!({"ref": "x"}), &mut seen, 1)
            .unwrap_err()
            .message
            .contains("more than once"));
        let mut seen = HashSet::new();
        assert!(expand(&v_with_x, &json!({"ref": "missing"}), &mut seen, 1)
            .unwrap_err()
            .message
            .contains("no matching key"));
        let mut seen = HashSet::new();
        assert!(expand(&v_with_x, &json!({"id": "c", "type": "Unknown", "children": []}), &mut seen, 1)
            .unwrap_err()
            .message
            .contains("unsupported container type"));
        let mut seen = HashSet::new();
        assert!(expand(&v_with_x, &json!({"id": "c", "type": "Page"}), &mut seen, 1)
            .unwrap_err()
            .message
            .contains("children"));
    }

    #[test]
    fn validate_inner_variants_components_theme_and_placement_errors() {
        let mut v = parse_json(&base_v2()).unwrap();
        // Too many variants
        let mut variants = Map::new();
        for i in 0..7 {
            variants.insert(
                format!("v{i}"),
                json!({"layout": v["layout"], "tray": v["tray"], "theme": {}}),
            );
        }
        v["variants"] = Value::Object(variants);
        assert!(validate(&v).unwrap_err().message.contains("at most 6 variants"));
        // Reserved / blank / long variant names
        for name in ["", "  ", "__proto__", "constructor", "prototype"] {
            let mut vv = parse_json(&base_v2()).unwrap();
            let mut variants = Map::new();
            variants.insert(
                name.to_owned(),
                json!({"layout": vv["layout"], "tray": vv["tray"], "theme": {}}),
            );
            vv["variants"] = Value::Object(variants);
            assert!(validate(&vv).unwrap_err().message.contains("variant names"), "name {name}");
        }
        let mut vv = parse_json(&base_v2()).unwrap();
        let mut variants = Map::new();
        variants.insert(
            "x".repeat(97),
            json!({"layout": vv["layout"], "tray": vv["tray"], "theme": {}}),
        );
        vv["variants"] = Value::Object(variants);
        assert!(validate(&vv).unwrap_err().message.contains("variant names"));
        // Variant candidate non-object and invalid nested layout
        let mut vv = parse_json(&base_v2()).unwrap();
        vv["variants"] = json!({"bad": 1});
        assert!(validate(&vv).unwrap_err().message.contains("variants.bad"));
        let mut vv = parse_json(&base_v2()).unwrap();
        let mut bad_layout = vv["layout"].clone();
        bad_layout["type"] = json!("Section");
        vv["variants"] = json!({"bad": {"layout": bad_layout, "tray": [], "theme": {}}});
        assert!(validate(&vv).unwrap_err().message.contains("layout root must have type"));

        // >200 components
        let mut vv = parse_json(&base_v2()).unwrap();
        let mut comps = Map::new();
        for i in 0..201 {
            comps.insert(
                format!("c{i}"),
                json!({"name": "X", "type": "Markdown", "props": {"content": "x"}}),
            );
        }
        vv["components"] = Value::Object(comps);
        assert!(validate_inner(&vv, false)
            .unwrap_err()
            .message
            .contains("at most 200 components"));

        // layout root not Page
        let mut vv = parse_json(&base_v2()).unwrap();
        vv["layout"]["type"] = json!("Section");
        assert!(validate(&vv).unwrap_err().message.contains("layout root must have type \"Page\""));

        // require_uuid rejections: alias, v4 UUID, uppercase UUID
        let alias = json!({
            "schemaVersion": 2,
            "components": {"intro": {"name":"Intro","type":"Markdown","props":{"content":"x"}}},
            "layout": {"id":"page","type":"Page","children":[{"ref":"intro"}]},
            "tray": []
        });
        assert!(validate(&alias).unwrap_err().message.contains("component keys must be the UUIDs"));
        let mut vv = parse_json(&base_v2()).unwrap();
        let intro_key = vv["components"].as_object().unwrap().keys().next().unwrap().clone();
        let intro_val = vv["components"][&intro_key].clone();
        let fresh = uuid::Uuid::now_v7().to_string();
        vv["components"] = json!({fresh.clone(): intro_val});
        vv["layout"]["children"] = json!([{"ref": fresh}]);
        validate(&vv).unwrap();
        let v4 = uuid::Uuid::parse_str("550e8400-e29b-41d4-a716-446655440000").unwrap().to_string();
        let mut vv = parse_json(&base_v2()).unwrap();
        let mut comps = vv["components"].as_object().unwrap().clone();
        let second_key = comps.keys().next().unwrap().clone();
        let val = comps.remove(&second_key).unwrap();
        comps.insert(v4.clone(), val);
        vv["components"] = Value::Object(comps);
        let mut layout = vv["layout"].clone();
        layout["children"] = json!([{"ref": v4}]);
        vv["layout"] = layout;
        assert!(validate(&vv).unwrap_err().message.contains("canonical UUID v7"));

        // alias key validation
        for bad_key in ["", &"a".repeat(65), "bad key", "中文"] {
            let mut comps = Map::new();
            comps.insert(
                bad_key.to_owned(),
                json!({"name":"X","type":"Markdown","props":{"content":"x"}}),
            );
            let raw = json!({
                "schemaVersion": 2,
                "components": comps,
                "layout": {"id":"p","type":"Page","children":[{"ref": bad_key}]},
                "tray": []
            });
            let error = validate_inner(&raw, false).unwrap_err();
            assert!(error.message.contains("alias keys may contain only"), "{bad_key:?}: {}", error.message);
        }

        // theme branches
        let mut vv = parse_json(&base_v2()).unwrap();
        vv["theme"] = json!({"accent": 1});
        assert!(validate(&vv).unwrap_err().message.contains("accent must be"));
        let mut vv = parse_json(&base_v2()).unwrap();
        vv["theme"] = json!({"accent": "#12345"});
        assert!(validate(&vv).unwrap_err().message.contains("#RRGGBB"));
        let mut vv = parse_json(&base_v2()).unwrap();
        vv["theme"] = json!({
            "accent": "#aBc123",
            "mode": "auto",
            "font": "serif",
            "width": "narrow",
            "spacing": "relaxed",
            "radius": "square"
        });
        validate(&vv).unwrap();
        let mut vv = parse_json(&base_v2()).unwrap();
        vv["theme"] = json!({"unknown": "x"});
        assert!(validate(&vv).unwrap_err().message.contains("unknown theme key"));
        let mut vv = parse_json(&base_v2()).unwrap();
        vv["theme"] = json!({"mode": "purple"});
        assert!(validate(&vv).unwrap_err().message.contains("must be one of"));

        // tray entry non-string, unplaced component, locked ids validation
        let mut vv = parse_json(&base_v2()).unwrap();
        vv["tray"] = json!([1]);
        assert!(validate(&vv).unwrap_err().message.contains("tray entries"));
        let mut vv = parse_json(&base_v2()).unwrap();
        let intro_key = vv["layout"]["children"][0]["ref"].as_str().unwrap().to_owned();
        vv["components"][uuid::Uuid::now_v7().to_string()] =
            json!({"name":"Extra","type":"Markdown","props":{"content":"x"}});
        vv["layout"]["children"] = json!([{"ref": intro_key}]);
        assert!(validate(&vv).unwrap_err().message.contains("placed neither in layout nor tray"));
        let mut vv = parse_json(&base_v2()).unwrap();
        vv["_lockedNodeIds"] = json!(["bad id"]);
        assert!(validate(&vv).is_err());
    }

    #[test]
    fn visible_normalize_and_nested_layout_helpers() {
        // visible passes through non-v2 unchanged.
        let v1 = r#"{"schemaVersion":1,"root":{"id":"p","type":"Page","children":[]}}"#;
        assert_eq!(visible(v1).unwrap(), v1);
        // normalize passes through non-v2 unchanged.
        assert_eq!(normalize(v1).unwrap(), v1);

        // Nested containers and alias remapping in both layout and tray.
        let raw = r#"{
            "schemaVersion": 2,
            "components": {
                "a": {"name":"A","type":"Markdown","props":{"content":"A"}},
                "b": {"name":"B","type":"Markdown","props":{"content":"B"}},
                "s": {"name":"S","type":"Section","props":{}}
            },
            "layout": {"id":"p","type":"Page","children":[
                {"id":"s1","type":"Section","children":[{"ref":"a"}]},
                {"ref":"b"}
            ]},
            "tray": ["s"]
        }"#;
        // Note: "s" is both a container component and in tray -> invalid composition; use valid tray alias below.
        let err = normalize(raw).unwrap_err();
        assert!(!err.message.is_empty());
        let raw = r#"{
            "schemaVersion": 2,
            "components": {
                "a": {"name":"A","type":"Markdown","props":{"content":"A"}},
                "b": {"name":"B","type":"Markdown","props":{"content":"B"}},
                "s": {"name":"S","type":"Markdown","props":{"content":"S"}}
            },
            "layout": {"id":"p","type":"Page","children":[
                {"id":"s1","type":"Section","children":[{"ref":"a"}]},
                {"ref":"b"}
            ]},
            "tray": ["s"]
        }"#;
        let out = normalize(raw).unwrap();
        let v = parse_json(&out).unwrap();
        assert_eq!(v["layout"]["children"][0]["children"][0]["ref"].as_str().unwrap().len(), 36);
        assert_eq!(v["tray"][0].as_str().unwrap().len(), 36);

        // Normalizing already-canonical UUID v7 keys preserves them.
        let base = base_v2();
        let v = parse_json(&base).unwrap();
        let id = v["layout"]["children"][0]["ref"].as_str().unwrap();
        assert!(base.contains(id));

        // rendered nested output.
        let tree = rendered(&v).unwrap();
        assert_eq!(tree["type"], "Page");
    }

    #[test]
    fn patch_error_branches_for_ops_and_legacy_upgrade() {
        let base = base_v2();
        assert!(patch(&base, &[]).unwrap_err().message.contains("between 1 and 200"));
        let too_many: Vec<Value> = (0..201).map(|_| json!({"op":"move","id":"x"})).collect();
        assert!(patch(&base, &too_many).unwrap_err().message.contains("between 1 and 200"));
        assert!(patch(&base, &[json!({"op":"nope"})])
            .unwrap_err()
            .message
            .contains("unsupported op"));
        assert!(patch(&base, &[json!({"op":"put"})])
            .unwrap_err()
            .message
            .contains("put requires id"));
        assert!(patch(&base, &[json!({"op":"put","id":"x","type":1,"name":"N","props":{}})])
            .unwrap_err()
            .message
            .contains("requires type"));
        assert!(patch(&base, &[json!({"op":"setLayout","layout":1,"tray":[]})])
            .unwrap_err()
            .message
            .contains("requires a layout object"));
        assert!(patch(&base, &[json!({"op":"setLayout","layout":{"id":"p","type":"Page","children":[]}})])
            .unwrap_err()
            .message
            .contains("requires tray"));

        // Legacy v1 upgrade missing id / non-object.
        let bad_v1 = r#"{"schemaVersion":1,"root":{"id":"p","type":"Page","children":[{"type":"Markdown","content":"x"}]}}"#;
        assert!(patch(bad_v1, &[json!({"op":"put","id":"b","type":"Chat","name":"AI","props":{}})])
            .unwrap_err()
            .message
            .contains("legacy v1 node is missing id"));
        let bad_v1_root = r#"{"schemaVersion":1,"root":"not object"}"#;
        assert!(patch(bad_v1_root, &[json!({"op":"put","id":"b","type":"Chat","name":"AI","props":{}})])
            .is_err());

        // Schema version other than 1/2 hits v2-disabled fallback arms.
        let odd = r#"{"schemaVersion":0,"root":{"id":"p","type":"Page","children":[]}}"#;
        assert!(patch(odd, &[json!({"op":"put","id":"x","type":"Chat","name":"AI","props":{}})])
            .unwrap_err()
            .message
            .contains("only available for v2"));
        assert!(patch(odd, &[json!({"op":"place","id":"x"})])
            .unwrap_err()
            .message
            .contains("only available for v2"));

        // parentId not container; beforeId missing; afterId missing
        let intro = parse_json(&base).unwrap()["layout"]["children"][0]["ref"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(patch(&base, &[json!({"op":"move","id":intro,"parentId":"ghost"})])
            .unwrap_err()
            .message
            .contains("not a container"));
        assert!(patch(&base, &[json!({"op":"move","id":intro,"beforeId":"ghost"})])
            .unwrap_err()
            .message
            .contains("beforeId \"ghost\""));
    }

    #[test]
    fn patch_put_variants_layout_shelve_swap_and_place_paths() {
        let base = base_v2();
        let intro = parse_json(&base).unwrap()["layout"]["children"][0]["ref"]
            .as_str()
            .unwrap()
            .to_owned();

        // Put alias twice in same batch + variant tray updates + nested placement + setLayout remap.
        let out = patch(
            &base,
            &[
                json!({"op":"saveVariant","name":"V1"}),
                json!({"op":"put","id":"new","type":"Markdown","name":"N","props":{"content":"x"}}),
                json!({"op":"put","id":"new","type":"Markdown","name":"N2","props":{"content":"y"}}),
                json!({"op":"put","id":"nested","type":"Markdown","name":"C","props":{"content":"z"},"position":"last"}),
            ],
        )
        .unwrap();
        let v = parse_json(&out).unwrap();
        assert_eq!(v["layout"]["children"].as_array().unwrap().len(), 2);
        assert_eq!(v["tray"].as_array().unwrap().len(), 1);
        // The saved variant tray received newly put ids.
        assert!(v["variants"]["V1"]["tray"].as_array().unwrap().len() >= 2);

        // setLayout remaps alias refs in both layout and tray.
        let out = patch(
            &base,
            &[
                json!({"op":"put","id":"new","type":"Markdown","name":"N","props":{"content":"x"}}),
                json!({"op":"setLayout","layout":{"id":"page","type":"Page","children":[{"ref":intro},{"ref":"new"}]},"tray":[]}),
            ],
        )
        .unwrap();
        let v = parse_json(&out).unwrap();
        assert_eq!(v["layout"]["children"].as_array().unwrap().len(), 2);
        assert!(v["tray"].as_array().unwrap().is_empty());

        // saveVariant missing name; useVariant missing name; useVariant lists saved variants.
        assert!(patch(&base, &[json!({"op":"saveVariant","name":"  "})])
            .unwrap_err()
            .message
            .contains("requires name"));
        assert!(patch(&base, &[json!({"op":"useVariant"})])
            .unwrap_err()
            .message
            .contains("requires name"));
        let with_variant = patch(&base, &[json!({"op":"saveVariant","name":"Alpha"})]).unwrap();
        let err = patch(&with_variant, &[json!({"op":"useVariant","name":"Missing"})])
            .unwrap_err();
        assert!(err.message.contains("saved variants: Alpha"));

        // setTheme non-object.
        assert!(patch(&base, &[json!({"op":"setTheme","theme":"dark"})])
            .unwrap_err()
            .message
            .contains("requires a theme object"));

        // Shelve/swap error branches.
        assert!(patch(&base, &[json!({"op":"swap","id":intro})])
            .unwrap_err()
            .message
            .contains("requires with"));
        assert!(patch(&base, &[json!({"op":"shelve","id":"missing"})])
            .unwrap_err()
            .message
            .contains("requires a leaf component"));
        // shelving a container fails (nested Section id)
        let with_container = patch(
            &base,
            &[json!({"op":"setLayout","layout":{"id":"page","type":"Page","children":[{"ref":intro},{"id":"sec","type":"Section","children":[]}]},"tray":[]})],
        )
        .unwrap();
        assert!(patch(&with_container, &[json!({"op":"shelve","id":"sec"})])
            .unwrap_err()
            .message
            .contains("only leaf components"));
        assert!(patch(&base, &[json!({"op":"swap","id":intro,"with":"ghost"})])
            .unwrap_err()
            .message
            .contains("swap target \"ghost\" is not in tray"));
        // shelve to tray then place back
        let shelved = patch(&base, &[json!({"op":"shelve","id":intro})]).unwrap();
        let err = patch(&shelved, &[json!({"op":"place","id":"missing"})])
            .unwrap_err();
        assert!(err.message.contains("requires an id that is in tray"));
        let placed = patch(&shelved, &[json!({"op":"place","id":intro,"position":"first"})]).unwrap();
        assert!(parse_json(&placed).unwrap()["tray"].as_array().unwrap().is_empty());

        // Move nested leaf inside a Section container.
        let nested_base = patch(
            &base,
            &[json!({"op":"put","id":"leaf","type":"Markdown","name":"L","props":{"content":"L"},"position":"last"})],
        )
        .unwrap();
        let v = parse_json(&nested_base).unwrap();
        let leaf_id = v["layout"]["children"].as_array().unwrap().last().unwrap()["ref"]
            .as_str()
            .unwrap()
            .to_owned();
        let with_section = patch(
            &nested_base,
            &[json!({"op":"setLayout","layout":{"id":"page","type":"Page","children":[{"ref":intro},{"ref":leaf_id},{"id":"sec","type":"Section","children":[]}]},"tray":[]})],
        )
        .unwrap();
        let v = parse_json(&with_section).unwrap();
        let sec_id = v["layout"]["children"].as_array().unwrap().last().unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let moved = patch(
            &with_section,
            &[json!({"op":"move","id":leaf_id,"parentId":sec_id,"afterId":leaf_id})],
        );
        // afterId references a child of the container; leaf isn't there yet -> error branch.
        assert!(moved.is_err());
        let moved = patch(
            &with_section,
            &[json!({"op":"move","id":leaf_id,"parentId":sec_id})],
        )
        .unwrap();
        let v = parse_json(&moved).unwrap();
        assert_eq!(v["layout"]["children"][1]["children"][0]["ref"], leaf_id);

        // Put an existing component with placement when it is missing from both tray and layout.
        let mut v = parse_json(&base).unwrap();
        let stray = uuid::Uuid::now_v7().to_string();
        v["components"][&stray] = json!({"name":"Stray","type":"Markdown","props":{"content":"s"}});
        let raw = v.to_string();
        let err = patch(
            &raw,
            &[json!({"op":"put","id":stray,"type":"Markdown","name":"Stray","props":{"content":"s"},"beforeId":intro})],
        )
        .unwrap_err();
        assert!(err.message.contains("found in neither tray nor layout"));
    }
}
