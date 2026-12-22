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
        ],
        "$",
    )?;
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
mod extra_tests {
    use super::*;
    use serde_json::json;

    const UUID_A: &str = "01950000-0000-7000-8000-000000000001";
    const UUID_B: &str = "01950000-0000-7000-8000-000000000002";

    fn leaf_comp(kind: &str, props: Value) -> Value {
        json!({"name": "N", "type": kind, "props": props})
    }

    fn base_v2() -> Value {
        json!({
            "schemaVersion": 2,
            "components": {
                UUID_A: leaf_comp("Markdown", json!({"content": "First"}))
            },
            "layout": {"id": "page", "type": "Page", "children": [{"ref": UUID_A}]},
            "tray": []
        })
    }

    #[test]
    fn leaf_and_expand_validation_edges() {
        assert!(leaf(&json!({"components": {}}), "missing")
            .unwrap_err()
            .message
            .contains("missing component"));
        assert!(leaf(&json!({"components": {"c": {"name": "N", "type": "Text", "props": []}}}), "c")
            .unwrap_err()
            .message
            .contains("props must be an object"));
        for bad_prop in ["id", "type", "children"] {
            let mut props = json!({"text": "ok"});
            props[bad_prop] = json!("x");
            let v = json!({"components": {"c": {"name": "N", "type": "Text", "props": props}}});
            assert!(leaf(&v, "c").is_err(), "prop {bad_prop}");
        }

        // Depth > 8 in expand.
        let mut nested = json!({"ref": UUID_A});
        for _ in 0..9 {
            nested = json!({"id": "s", "type": "Section", "children": [nested]});
        }
        let deep = json!({
            "schemaVersion": 2,
            "components": {UUID_A: leaf_comp("Markdown", json!({"content": "x"}))},
            "layout": {"id": "page", "type": "Page", "children": [nested]},
            "tray": []
        });
        assert!(validate(&deep).unwrap_err().message.contains("nesting depth exceeds 8"));

        let bad_ref = json!({
            "schemaVersion": 2,
            "components": {UUID_A: leaf_comp("Markdown", json!({"content": "x"}))},
            "layout": {"id": "page", "type": "Page", "children": [{"ref": 5}]},
            "tray": []
        });
        assert!(validate(&bad_ref).unwrap_err().message.contains("ref must be a string"));
        let extra_ref = json!({
            "schemaVersion": 2,
            "components": {UUID_A: leaf_comp("Markdown", json!({"content": "x"}))},
            "layout": {"id": "page", "type": "Page", "children": [{"ref": UUID_A, "extra": 1}]},
            "tray": []
        });
        assert!(validate(&extra_ref).unwrap_err().message.contains("only contain ref"));
        let duplicated = json!({
            "schemaVersion": 2,
            "components": {UUID_A: leaf_comp("Markdown", json!({"content": "x"}))},
            "layout": {"id": "page", "type": "Page", "children": [{"ref": UUID_A}]},
            "tray": [UUID_A]
        });
        assert!(validate(&duplicated).unwrap_err().message.contains("placed more than once"));
        let bad_container = json!({
            "schemaVersion": 2,
            "components": {},
            "layout": {"id": "page", "type": "Page", "children": [{"type": "Text"}]},
            "tray": []
        });
        assert!(validate(&bad_container).unwrap_err().message.contains("unsupported container type"));
    }

    #[test]
    fn validate_inner_variants_theme_keys_and_placement_rules() {
        let mut variants = serde_json::Map::new();
        for i in 0..7 {
            variants.insert(format!("v{i}"), json!({"layout": {"id":"page","type":"Page","children":[]}, "tray": [], "theme": {}}));
        }
        let mut v = base_v2();
        v["variants"] = Value::Object(variants);
        assert!(validate(&v).unwrap_err().message.contains("at most 6 variants"));

        let bad_names = vec!["".to_owned(), "bad name too long".repeat(10), "__proto__".to_owned(), "constructor".into(), "prototype".into()];
        for name in bad_names {
            let mut v = base_v2();
            let mut variants = serde_json::Map::new();
            variants.insert(
                name.clone(),
                json!({"layout": {"id":"page","type":"Page","children":[]}, "tray": [], "theme": {}}),
            );
            v["variants"] = Value::Object(variants);
            assert!(validate(&v).unwrap_err().message.contains("variant names"), "name {name:?}");
        }
        let mut bad_variant_keys = base_v2();
        bad_variant_keys["variants"] = json!({"v1": {"layout": {"id":"page","type":"Page","children":[]}, "tray": [], "theme": {}, "extra": 1}});
        assert!(validate(&bad_variant_keys).unwrap_err().message.contains("unknown property"));
        let mut bad_variant_obj = base_v2();
        bad_variant_obj["variants"] = json!({"v1": []});
        assert!(validate(&bad_variant_obj).unwrap_err().message.contains("expected JSON object"));

        let mut too_many_components = serde_json::Map::new();
        for i in 0..201 {
            too_many_components.insert(format!("c{i}"), leaf_comp("Markdown", json!({"content": "x"})));
        }
        let too_many = json!({
            "schemaVersion": 2,
            "components": Value::Object(too_many_components),
            "layout": {"id": "page", "type": "Page", "children": []},
            "tray": []
        });
        assert!(validate(&too_many).unwrap_err().message.contains("at most 200 components"));

        let bad_root = json!({
            "schemaVersion": 2,
            "components": {},
            "layout": {"id": "page", "type": "Section", "children": []},
            "tray": []
        });
        assert!(validate(&bad_root).unwrap_err().message.contains("layout root must have type"));

        for bad_key in ["alias", "01950000-0000-7000-8000-00000000000A", "01950000-0000-4000-8000-000000000001", "01950000-0000-7000-0000-000000000001"] {
            let v = json!({
                "schemaVersion": 2,
                "components": {bad_key: leaf_comp("Markdown", json!({"content": "x"}))},
                "layout": {"id": "page", "type": "Page", "children": []},
                "tray": []
            });
            assert!(validate(&v).is_err(), "bad key {bad_key}");
        }

        // Alias key rules when require_uuid = false (normalize).
        let long_alias = "a".repeat(65);
        for bad_alias in ["", long_alias.as_str(), "bad key"] {
            let raw = json!({
                "schemaVersion": 2,
                "components": {bad_alias: leaf_comp("Markdown", json!({"content": "x"}))},
                "layout": {"id": "page", "type": "Page", "children": []},
                "tray": []
            });
            assert!(normalize(&raw.to_string()).is_err(), "alias {bad_alias:?}");
        }

        // Theme key/value validation.
        let mut bad_theme = base_v2();
        bad_theme["theme"] = json!([]);
        assert!(validate(&bad_theme).is_err());
        for theme in [
            json!({"accent": 5}),
            json!({"accent": "C8553D"}),
            json!({"accent": "#12345"}),
            json!({"accent": "#GGGGGG"}),
            json!({"unknown": "x"}),
            json!({"mode": "purple"}),
            json!({"mode": 5}),
        ] {
            let mut v = base_v2();
            v["theme"] = theme;
            assert!(validate(&v).is_err());
        }
        let mut good_theme = base_v2();
        good_theme["theme"] = json!({
            "accent": "#C8553D",
            "mode": "auto",
            "font": "serif",
            "width": "narrow",
            "spacing": "relaxed",
            "radius": "round"
        });
        validate(&good_theme).unwrap();

        // Tray and placement coverage.
        let mut bad_tray = base_v2();
        bad_tray["tray"] = json!([5]);
        assert!(validate(&bad_tray).unwrap_err().message.contains("tray entries must be component id strings"));
        let mut tray_placed = base_v2();
        tray_placed["layout"]["children"] = json!([]);
        tray_placed["tray"] = json!([UUID_A]);
        validate(&tray_placed).unwrap();
        let mut unplaced = base_v2();
        unplaced["layout"]["children"] = json!([]);
        assert!(validate(&unplaced).unwrap_err().message.contains("placed neither in layout nor tray"));
        let missing_comp = json!({
            "schemaVersion": 2,
            "components": {},
            "layout": {"id": "page", "type": "Page", "children": [{"ref": UUID_A}]},
            "tray": []
        });
        assert!(validate(&missing_comp).unwrap_err().message.contains("has no matching key"));
        let mut not_array_tray = base_v2();
        not_array_tray["tray"] = json!("bad");
        assert!(validate(&not_array_tray).is_err());
    }

    #[test]
    fn visible_normalize_and_rendered_cover_aliases_v1_and_errors() {
        let v1 = r#"{"schemaVersion":1,"root":{"id":"p","type":"Page","children":[{"id":"a","type":"Markdown","content":"hi"}]}}"#;
        assert_eq!(visible(v1).unwrap(), v1);
        assert_eq!(normalize(v1).unwrap(), v1);
        let rendered_v2 = rendered(&base_v2()).unwrap();
        assert_eq!(rendered_v2["children"][0]["content"], "First");
        assert!(s(&json!(1)).unwrap_err().message.contains("tray entries must be component id strings"));

        let raw = json!({
            "schemaVersion": 2,
            "components": {"intro": leaf_comp("Markdown", json!({"content": "Hi"}))},
            "layout": {"id": "page", "type": "Page", "children": [{"type": "Section", "id": "sec", "children": [{"ref": "intro"}]}]},
            "tray": []
        });
        let normalized = normalize(&raw.to_string()).unwrap();
        let parsed: Value = serde_json::from_str(&normalized).unwrap();
        assert!(parsed["components"].as_object().unwrap().keys().all(|k| k != "intro"));
        assert!(parsed["layout"]["children"][0]["children"][0]["ref"].as_str().unwrap().len() > 10);

        // Canonical UUID key stays unchanged.
        let normalized_uuid = normalize(&base_v2().to_string()).unwrap();
        assert!(normalized_uuid.contains(UUID_A));

        // Alias in tray is remapped.
        let tray_alias = json!({
            "schemaVersion": 2,
            "components": {"intro": leaf_comp("Markdown", json!({"content": "Hi"}))},
            "layout": {"id": "page", "type": "Page", "children": []},
            "tray": ["intro"]
        });
        let parsed_alias: Value = serde_json::from_str(&normalize(&tray_alias.to_string()).unwrap()).unwrap();
        let mapped_id = parsed_alias["tray"][0].as_str().unwrap();
        assert!(parsed_alias["components"].get(mapped_id).is_some());

        // Duplicate placement maps duplicate key error as expected.
        assert!(normalize(&json!({
            "schemaVersion": 2,
            "components": {"intro": leaf_comp("Markdown", json!({"content": "Hi"}))},
            "layout": {"id": "page", "type": "Page", "children": [{"ref": "intro"}]},
            "tray": ["intro"]
        }).to_string()).is_err());
    }

    #[test]
    fn patch_operation_validation_and_aliases() {
        let base = normalize(&base_v2().to_string()).unwrap();
        assert!(patch(&base, &[]).unwrap_err().message.contains("between 1 and 200"));
        let too_many: Vec<Value> = (0..201).map(|_| json!({"op": "move", "id": UUID_A})).collect();
        assert!(patch(&base, &too_many).unwrap_err().message.contains("between 1 and 200"));
        assert!(patch(&base, &[json!({"op": "explode"})])
            .unwrap_err()
            .message
            .contains("unsupported op"));
        assert!(patch(&base, &[json!({"op": "put"})])
            .unwrap_err()
            .message
            .contains("put requires id"));
        assert!(patch(&base, &[json!({"op": "put", "id": ""})])
            .unwrap_err()
            .message
            .contains("put requires id"));
        assert!(patch(&base, &[json!({"op": "put", "id": "x", "type": "Text", "name": 1, "props": {}})])
            .unwrap_err()
            .message
            .contains("requires type (string), name (string) and props (object)"));
        assert!(patch(&base, &[json!({"op": "put", "id": "x", "type": "Text", "name": "N", "props": []})])
            .is_err());
        assert!(patch(&base, &[json!({"op": "setLayout", "layout": [], "tray": []})])
            .unwrap_err()
            .message
            .contains("requires a layout object"));
        assert!(patch(&base, &[json!({"op": "setTheme", "theme": "dark"})])
            .unwrap_err()
            .message
            .contains("requires a theme object"));

        // Reusing an alias within the same batch.
        let reused = patch(
            &base,
            &[
                json!({"op": "put", "id": "x", "type": "Text", "name": "N", "props": {"text": "one"}}),
                json!({"op": "put", "id": "x", "type": "Heading", "name": "N", "props": {"text": "two", "level": 1}}),
            ],
        )
        .unwrap();
        assert!(reused.contains("Heading"));

        // setLayout remaps layout refs and tray aliases.
        let empty_base = r#"{"schemaVersion":2,"components":{},"layout":{"id":"page","type":"Page","children":[]},"tray":[]}"#;
        let layout_remap = patch(
            empty_base,
            &[
                json!({"op": "put", "id": "x", "type": "Heading", "name": "N", "props": {"text": "H", "level": 1}}),
                json!({"op": "put", "id": "y", "type": "Text", "name": "N", "props": {"text": "T"}}),
                json!({"op": "setLayout", "layout": {"id": "page", "type": "Page", "children": [{"ref": "x"}]}, "tray": ["y"]}),
            ],
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&layout_remap).unwrap();
        assert_ne!(parsed["layout"]["children"][0]["ref"].as_str().unwrap(), "x");
        assert_ne!(parsed["tray"][0].as_str().unwrap(), "y");

        // Invalid initial tray shapes surface errors from put variants.
        let bad_tray = json!({
            "schemaVersion": 2,
            "components": {},
            "layout": {"id": "page", "type": "Page", "children": []},
            "tray": {}
        });
        assert!(patch(&bad_tray.to_string(), &[json!({"op": "put", "id": "x", "type": "Text", "name": "N", "props": {"text": "t"}})])
            .unwrap_err()
            .message
            .contains("expected JSON array"));

        let bad_variant_tray = json!({
            "schemaVersion": 2,
            "components": {},
            "layout": {"id": "page", "type": "Page", "children": []},
            "tray": [],
            "variants": {"v1": {"layout": {"id": "page", "type": "Page", "children": []}, "tray": "bad", "theme": {}}}
        });
        assert!(patch(&bad_variant_tray.to_string(), &[json!({"op": "put", "id": "x", "type": "Text", "name": "N", "props": {"text": "t"}})])
            .unwrap_err()
            .message
            .contains("expected tray array"));

        // Component present in pool but placed nowhere cannot receive inline placement.
        let ghost = json!({
            "schemaVersion": 2,
            "components": {UUID_A: leaf_comp("Markdown", json!({"content": "x"}))},
            "layout": {"id": "page", "type": "Page", "children": []},
            "tray": []
        });
        assert!(patch(
            &ghost.to_string(),
            &[json!({"op": "put", "id": UUID_A, "type": "Markdown", "name": "N", "props": {"content": "y"}, "position": "last"})]
        )
        .unwrap_err()
        .message
        .contains("neither tray nor layout"));

        // v1 with only move keeps v1 root.
        let v1 = r#"{"schemaVersion":1,"root":{"id":"p","type":"Page","children":[{"id":"a","type":"Markdown","content":"a"},{"id":"b","type":"Markdown","content":"b"}]}}"#;
        let moved_v1 = patch(v1, &[json!({"op": "move", "id": "b", "position": "first"})]).unwrap();
        let parsed_v1: Value = serde_json::from_str(&moved_v1).unwrap();
        assert_eq!(parsed_v1["root"]["children"][0]["id"], "b");

        // Non-upgrading schema version rejects non-move operations.
        let place_v3 = json!({"schemaVersion": 3, "root": {"id": "p", "type": "Page", "children": []}});
        assert!(patch(&place_v3.to_string(), &[json!({"op": "place", "id": "a"})])
            .unwrap_err()
            .message
            .contains("place is only available for v2 compositions"));
        let other_v3 = json!({"schemaVersion": 3, "root": {"id": "p", "type": "Page", "children": []}});
        assert!(patch(&other_v3.to_string(), &[json!({"op": "setLayout", "layout": {"id": "p", "type": "Page", "children": []}, "tray": []})])
            .unwrap_err()
            .message
            .contains("only available for v2 compositions"));
    }

    #[test]
    fn patch_variants_shelve_swap_place_move_and_upgrade_errors() {
        let base = normalize(&base_v2().to_string()).unwrap();
        let layout_bad_placement = patch(&base, &[
            json!({"op": "put", "id": "x", "type": "Text", "name": "N", "props": {"text": "t"}}),
            json!({"op": "place", "id": "x", "parentId": "missing"}),
        ]).unwrap_err().message;
        assert!(layout_bad_placement.contains("is not a container in the layout"));

        let before_missing = patch(&base, &[json!({"op": "move", "id": UUID_A, "beforeId": "ghost"})])
            .unwrap_err()
            .message;
        assert!(before_missing.contains("beforeId \"ghost\""));
        let after_missing = patch(&base, &[json!({"op": "move", "id": UUID_A, "afterId": "ghost"})])
            .unwrap_err()
            .message;
        assert!(after_missing.contains("afterId \"ghost\""));

        // Movement into a nested container exercises recursive rows lookup.
        let nested = json!({
            "schemaVersion": 2,
            "components": {
                UUID_A: leaf_comp("Markdown", json!({"content": "a"})),
                UUID_B: leaf_comp("Markdown", json!({"content": "b"}))
            },
            "layout": {"id": "page", "type": "Page", "children": [
                {"id": "sec", "type": "Section", "children": [{"ref": UUID_A}]},
                {"ref": UUID_B}
            ]},
            "tray": []
        });
        let nested_base = normalize(&nested.to_string()).unwrap();
        let moved_nested = patch(&nested_base, &[json!({"op": "move", "id": UUID_B, "parentId": "sec", "position": "first"})]).unwrap();
        let parsed_nested: Value = serde_json::from_str(&moved_nested).unwrap();
        assert_eq!(parsed_nested["layout"]["children"][0]["children"][0]["ref"], UUID_B);

        assert!(patch(&base, &[json!({"op": "saveVariant"})])
            .unwrap_err()
            .message
            .contains("requires name"));
        assert!(patch(&base, &[json!({"op": "useVariant"})])
            .unwrap_err()
            .message
            .contains("requires name"));
        let saved = patch(&base, &[json!({"op": "saveVariant", "name": "A"})]).unwrap();
        let use_missing = patch(&saved, &[json!({"op": "useVariant", "name": "B"})])
            .unwrap_err()
            .message;
        assert!(use_missing.contains("saved variants: A"));

        assert!(patch(&base, &[json!({"op": "swap", "id": UUID_A})])
            .unwrap_err()
            .message
            .contains("requires with"));
        assert!(patch(&base, &[json!({"op": "shelve", "id": "ghost"})])
            .unwrap_err()
            .message
            .contains("was not found"));
        assert!(patch(&base, &[json!({"op": "swap", "id": UUID_A, "with": "ghost"})])
            .unwrap_err()
            .message
            .contains("swap target \"ghost\" is not in tray"));

        let container_layout = normalize(&json!({
            "schemaVersion": 2,
            "components": {UUID_A: leaf_comp("Markdown", json!({"content": "x"}))},
            "layout": {"id": "page", "type": "Page", "children": [
                {"id": "sec", "type": "Section", "children": [{"ref": UUID_A}]}
            ]},
            "tray": []
        }).to_string()).unwrap();
        assert!(patch(&container_layout, &[json!({"op": "shelve", "id": "sec"})])
            .unwrap_err()
            .message
            .contains("only leaf components can be shelved"));
        assert!(patch(&container_layout, &[json!({"op": "swap", "id": "sec", "with": "x"})])
            .is_err());

        let bad_tray = json!({
            "schemaVersion": 2,
            "components": {UUID_A: leaf_comp("Markdown", json!({"content": "x"}))},
            "layout": {"id": "page", "type": "Page", "children": [{"ref": UUID_A}]},
            "tray": {}
        });
        assert!(patch(&bad_tray.to_string(), &[json!({"op": "shelve", "id": UUID_A})])
            .unwrap_err()
            .message
            .contains("expected JSON array"));

        let place_missing = patch(&base, &[json!({"op": "place", "id": UUID_B})])
            .unwrap_err()
            .message;
        assert!(place_missing.contains("is in tray or was just put"));
        let move_missing = patch(&base, &[json!({"op": "move", "id": "ghost"})])
            .unwrap_err()
            .message;
        assert!(move_missing.contains("was not found"));
        assert!(patch(&base, &[json!({"op": "move", "id": UUID_A, "parentId": "ghost"})])
            .unwrap_err()
            .message
            .contains("is not a container in the layout"));

        // Legacy v1 upgrade rejects a node missing its id.
        let v1_missing_id = r#"{"schemaVersion":1,"root":{"id":"p","type":"Page","children":[{"type":"Markdown","content":"x"}]}}"#;
        assert!(patch(v1_missing_id, &[json!({"op": "put", "id": "b", "type": "Markdown", "name": "N", "props": {"content": "y"}})])
            .unwrap_err()
            .message
            .contains("legacy v1 node is missing id"));
    }
}
