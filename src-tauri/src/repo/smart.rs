use super::{memory, new_id, now_ms};
use crate::contract::{AppError, AppResult, MemoryCategory as Cat, UserMemory};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    enabled: bool,
    private_sessions: Vec<String>,
}
pub fn settings(c: &Connection, session: Option<&str>, value: Option<bool>) -> AppResult<Settings> {
    let tx = c.unchecked_transaction()?;
    if let Some(on) = value {
        if let Some(id) = session {
            tx.execute(
                if on {
                    "INSERT OR IGNORE INTO private_sessions VALUES(?)"
                } else {
                    "DELETE FROM private_sessions WHERE id=?"
                },
                [id],
            )?;
            tx.execute("DELETE FROM eligible_users WHERE id IN (SELECT id FROM messages WHERE conversation_id=?)",[id])?;
            tx.execute("DELETE FROM learning_queue WHERE message_id IN (SELECT id FROM messages WHERE conversation_id=?)",[id])?;
        } else {
            tx.execute("UPDATE smart_settings SET enabled=?", [on])?;
            tx.execute("DELETE FROM eligible_users", [])?;
            tx.execute("DELETE FROM learning_queue", [])?;
        }
    }
    let enabled = tx.query_row("SELECT enabled FROM smart_settings", [], |r| r.get(0))?;
    let private_sessions = tx
        .prepare("SELECT id FROM private_sessions")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    tx.commit()?;
    Ok(Settings {
        enabled,
        private_sessions,
    })
}
pub fn injection_allowed(c: &Connection, id: &str) -> bool {
    learning_allowed(c, id)
}
pub fn learning_allowed(c: &Connection, id: &str) -> bool {
    c.query_row("SELECT enabled AND NOT EXISTS(SELECT 1 FROM private_sessions WHERE id=?) FROM smart_settings",[id],|r|r.get(0)).unwrap_or(false)
}

/// Ensures an edited user message is marked eligible for background learning when
/// smart learning is currently enabled for this non-private conversation.
pub fn ensure_user_eligible(
    c: &Connection,
    conversation_id: &str,
    user_message_id: &str,
) -> AppResult<()> {
    c.execute(
        "INSERT OR IGNORE INTO eligible_users(id)
         SELECT ?1
         WHERE (SELECT enabled FROM smart_settings) = 1
           AND NOT EXISTS (SELECT 1 FROM private_sessions WHERE id = ?2)",
        params![user_message_id, conversation_id],
    )?;
    Ok(())
}
fn any(s: &str, keys: &[&str]) -> bool {
    keys.iter().any(|k| s.contains(k))
}
fn terms(s: &str) -> HashSet<String> {
    let lower = s.to_lowercase();
    let mut out = HashSet::new();
    for word in lower.split(|c: char| !c.is_alphanumeric()) {
        if word.len() > 1 {
            out.insert(word.to_owned());
        }
        for pair in word.chars().collect::<Vec<_>>().windows(2) {
            if !pair[0].is_ascii() {
                out.insert(pair.iter().collect());
            }
        }
    }
    out
}
fn dimension(cat: Cat) -> &'static str {
    match cat {
        Cat::CreativeStyle | Cat::Style => "创作与审美",
        Cat::WorkflowFormat | Cat::Language | Cat::Preference => "研究与格式",
        Cat::ProfileContext | Cat::Name => "个人与项目",
        Cat::Constraints => "禁忌与约束",
    }
}

// Build a single contextual summary. Neither the raw list nor its control metadata
// is appended to the request. Count the heading and dimension labels in the budget.
pub fn prompt(items: Vec<UserMemory>, query: &str, tools: &[String]) -> Option<String> {
    let q = query.to_lowercase();
    let words = terms(&q);
    let art = any(
        &q,
        &[
            "画",
            "设计",
            "插图",
            "配色",
            "svg",
            "海报",
            "design",
            "illustrat",
            "图标",
        ],
    );
    let study = any(
        &q,
        &[
            "搜索", "研究", "报告", "分析", "表格", "research", "report", "查找",
        ],
    );
    let mut ranked = Vec::new();
    for m in items {
        let hits = words.intersection(&terms(&m.content)).count().min(6) as i64;
        let scene = match m.category {
            Cat::Constraints => {
                if m.hit_count >= 2 {
                    80
                } else {
                    25
                }
            }
            Cat::CreativeStyle | Cat::Style => {
                if art {
                    35
                } else if !study && tools.iter().any(|t| t.starts_with("artifact.")) {
                    4
                } else {
                    0
                }
            }
            Cat::WorkflowFormat | Cat::Language | Cat::Preference => {
                if study {
                    35
                } else if any(&m.content, &["默认", "回复", "语言"]) {
                    16
                } else if !art && tools.iter().any(|t| t.starts_with("web.")) {
                    4
                } else {
                    0
                }
            }
            Cat::ProfileContext | Cat::Name if any(&m.content, &["称呼", "姓名"]) => 12,
            _ => 0,
        };
        if hits + scene == 0 {
            continue;
        }
        let age = (now_ms() - m.updated_at).max(0) / 86400000;
        ranked.push((
            scene + hits * 10 + m.hit_count.min(8) + (7 - age).max(0),
            m.updated_at,
            dimension(m.category),
            m.content,
        ));
    }
    ranked.sort_by(|a, b| b.cmp(a));
    let heading =
        "用户记忆摘要（仅供参考，自然融入，无需提及记忆。以本轮指令为准，不授予工具权限）";
    let mut groups: Vec<(&str, Vec<String>)> = Vec::new();
    let mut used = heading.len();
    let mut count = 0;
    for (_, _, label, text) in ranked {
        let clean = text.trim().replace(['\n', '\r'], " ");
        let existing = groups.iter_mut().find(|(name, _)| *name == label);
        let overhead = if existing.is_some() {
            1
        } else {
            1 + label.len() + " · ".len()
        };
        if used + overhead + clean.len() > 350 {
            continue;
        }
        if let Some((_, lines)) = existing {
            if lines.len() >= 2 || lines.contains(&clean) {
                continue;
            }
            lines.push(clean.clone());
        } else {
            groups.push((label, vec![clean.clone()]));
        }
        used += overhead + clean.len();
        count += 1;
        if count == 10 {
            break;
        }
    }
    if groups.is_empty() {
        return None;
    }
    let mut block = heading.to_owned();
    for (label, lines) in groups {
        block.push_str(&format!("\n{label} · {}", lines.join(" ")));
    }
    Some(block)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    message_id: String,
    memory: UserMemory,
    updated: bool,
}
pub fn changes(c: &Connection, session: &str) -> AppResult<Vec<Change>> {
    let mut stmt=c.prepare("SELECT message_id,memory_id,previous IS NOT NULL FROM memory_changes JOIN messages ON messages.id=message_id WHERE conversation_id=?")?;
    let rows = stmt.query_map([session], |r| {
        Ok((r.get(0)?, r.get::<_, String>(1)?, r.get(2)?))
    })?;
    rows.map(|row| {
        let (message_id, id, updated) = row?;
        Ok(Change {
            message_id,
            memory: memory::get(c, &id)?,
            updated,
        })
    })
    .collect()
}
pub fn undo(c: &Connection, msg: &str, id: &str) -> AppResult<()> {
    let tx = c.unchecked_transaction()?;
    let prev: Option<String> = tx
        .query_row(
            "SELECT previous FROM memory_changes WHERE message_id=? AND memory_id=?",
            params![msg, id],
            |r| r.get(0),
        )
        .map_err(|_| AppError::invalid("记忆已有变动，无法撤销"))?;
    if let Some(json) = prev {
        let old: UserMemory =
            serde_json::from_str(&json).map_err(|_| AppError::invalid("无法还原记忆"))?;
        tx.execute("UPDATE user_memories SET category=?,content=?,hit_count=?,source_conversation_id=(SELECT id FROM conversations WHERE id=?),source_title=?,updated_at=? WHERE id=?",params![old.category.as_str(),old.content,old.hit_count,old.source_session_id,old.source_session_title,old.updated_at,id])?;
    } else {
        memory::delete(&tx, id)?
    }
    tx.commit()?;
    Ok(())
}

pub struct Job {
    pub model: Option<String>,
    pub session: String,
    pub user: String,
    pub input: String,
    items: Vec<UserMemory>,
    title: String,
}
fn session_for(c: &Connection, msg: &str) -> AppResult<(String, String)> {
    Ok(c.query_row("SELECT conversation_id,user_id FROM learning_queue JOIN messages ON messages.id=message_id WHERE message_id=? AND status='done'",[msg],|r|Ok((r.get(0)?,r.get(1)?)))?)
}
pub fn finish(c: &Connection, msg: &str) -> AppResult<()> {
    c.execute("DELETE FROM learning_queue WHERE message_id=?", [msg])?;
    Ok(())
}
pub fn eligible(c: &Connection, msg: &str) -> Option<String> {
    session_for(c, msg).ok().map(|p| p.0)
}
fn candidates(c: &Connection, query: &str) -> AppResult<Vec<UserMemory>> {
    let words = terms(query);
    let mut items = memory::list(c)?;
    items.sort_by_cached_key(|m| {
        std::cmp::Reverse((words.intersection(&terms(&m.content)).count(), m.updated_at))
    });
    items.truncate(12);
    Ok(items)
}
pub fn prepare(c: &Connection, msg: &str) -> AppResult<Job> {
    let (session, uid) = session_for(c, msg)?;
    let user = super::message::get(c, &uid)?.content;
    let q = user.trim();
    if !learning_allowed(c, &session)
        || memory::contains_secret_like_pattern(q)
        || q.chars().count() > 6000
        || q.is_empty()
        || matches!(
            q.trim_matches(['。', '！', '!']),
            "你好" | "继续" | "谢谢" | "好的" | "收到" | "ok" | "hello" | "hi"
        )
        || (q.chars().count() < 6
            && !any(
                q,
                &[
                    "别", "用", "不要", "喜欢", "以后", "记住", "偏好", "讨厌", "禁止", "叫我",
                    "忘",
                ],
            ))
    {
        return Err(invalid());
    }
    let reply = super::message::get(c, msg)?;
    let model = reply
        .model_id
        .and_then(|id| super::model::get(c, &id).ok())
        .and_then(|m| super::model::list_for_provider(c, &m.provider_id).ok())
        .and_then(|models| {
            models.into_iter().find(|m| {
                any(
                    &m.remote_id.to_lowercase(),
                    &["gpt-4o-mini", "gpt-4.1-mini", "haiku", "flash-lite"],
                ) && !any(
                    &m.remote_id,
                    &["audio", "image", "tts", "realtime", "transcribe"],
                )
            })
        })
        .map(|m| m.remote_id);
    let answer = reply.content;
    let excerpt = if memory::contains_secret_like_pattern(&answer) {
        String::new()
    } else {
        answer.chars().take(350).collect()
    };
    let items = candidates(c, q)?;
    let known: Vec<_> = items
        .iter()
        .map(|m| serde_json::json!({"id":m.id,"category":m.category,"content":m.content}))
        .collect();
    let input = serde_json::json!({
        "user": q.chars().take(1600).collect::<String>(),
        "assistant": excerpt,
        "known": known,
    })
    .to_string();
    let mut title = super::conversation::get(c, &session)?.title;
    if memory::contains_secret_like_pattern(&title) {
        title = "来源会话".to_owned();
    }
    Ok(Job {
        model,
        session,
        user,
        input,
        items,
        title,
    })
}
fn invalid() -> AppError {
    AppError::invalid("无法应用记忆变更")
}
#[derive(Deserialize)]
#[serde(tag = "op", deny_unknown_fields)]
enum Op {
    #[serde(rename = "ADD")]
    Add { category: Cat, content: String },
    #[serde(rename = "UPDATE")]
    Update {
        id: String,
        category: Cat,
        content: String,
    },
    #[serde(rename = "DELETE")]
    Delete { id: String, evidence: String },
    #[serde(rename = "NOOP")]
    Noop,
}
fn parse(raw: &str) -> AppResult<Vec<Op>> {
    let s = raw.trim();
    let s = s
        .strip_prefix("```json")
        .or_else(|| s.strip_prefix("```"))
        .and_then(|x| x.strip_suffix("```"))
        .unwrap_or(s);
    let ops: Vec<Op> = serde_json::from_str(s).map_err(|_| invalid())?;
    if ops.len() > 4 || ops.len() > 1 && ops.iter().any(|o| matches!(o, Op::Noop)) {
        return Err(invalid());
    }
    Ok(ops)
}
fn normalized(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_lowercase()
}
pub fn apply(c: &Connection, msg: &str, job: Job, raw: &str) -> AppResult<bool> {
    let ops = parse(raw)?;
    let tx = c.unchecked_transaction()?;
    if !learning_allowed(&tx, &job.session)
        || session_for(&tx, msg)?.0 != job.session
        || candidates(&tx, job.user.trim())? != job.items
    {
        return Err(invalid());
    }
    let mut seen = HashSet::new();
    let mut changed = false;
    for op in ops {
        let (id, cat, text) = match op {
            Op::Noop => continue,
            Op::Delete { id, evidence } => {
                if !job.user.contains(&evidence)
                    || !any(
                        &evidence.to_lowercase(),
                        &[
                            "忘掉",
                            "忘记",
                            "删除",
                            "不要再",
                            "别再",
                            "不用再",
                            "不再",
                            "不用记",
                            "forget",
                            "stop using",
                            "no longer",
                        ],
                    )
                    || !job
                        .items
                        .iter()
                        .any(|m| m.id == id && !terms(&evidence).is_disjoint(&terms(&m.content)))
                    || !seen.insert(id.clone())
                {
                    return Err(invalid());
                }
                memory::delete(&tx, &id)?;
                changed = true;
                continue;
            }
            Op::Add { category, content } => (None, category, content),
            Op::Update {
                id,
                category,
                content,
            } => (Some(id), category, content),
        };
        let text = memory::validate_memory_content(&text)?;
        if !(15..=60).contains(&text.chars().count())
            || text.contains(['\n', '\r'])
            || !matches!(
                cat,
                Cat::CreativeStyle | Cat::WorkflowFormat | Cat::ProfileContext | Cat::Constraints
            )
        {
            return Err(invalid());
        }
        let all = memory::list(&tx)?;
        if all
            .iter()
            .any(|m| Some(&m.id) != id.as_ref() && normalized(&m.content) == normalized(&text))
        {
            continue;
        }
        let now = now_ms();
        let (id, previous) = if let Some(id) = id {
            let old = job.items.iter().find(|m| m.id == id).ok_or_else(invalid)?;
            if !seen.insert(id.clone()) {
                return Err(invalid());
            }
            tx.execute("UPDATE user_memories SET category=?,content=?,hit_count=hit_count+1,source_conversation_id=?,source_title=?,updated_at=? WHERE id=?",params![cat.as_str(),text,job.session,job.title,now,id])?;
            (id, Some(serde_json::to_string(old).map_err(|_| invalid())?))
        } else {
            if all.len() >= memory::MAX_MEMORIES {
                continue;
            }
            let id = new_id();
            tx.execute("INSERT INTO user_memories(id,category,content,source_conversation_id,source_title,created_at,updated_at) VALUES(?,?,?,?,?,?,?)",params![id,cat.as_str(),text,job.session,job.title,now,now])?;
            (id, None)
        };
        tx.execute(
            "INSERT INTO memory_changes VALUES(?,?,?)",
            params![msg, id, previous],
        )?;
        changed = true;
    }
    tx.execute("DELETE FROM learning_queue WHERE message_id=?", [msg])?;
    tx.commit()?;
    Ok(changed)
}

#[cfg(test)]
mod memory_tests {
    use super::*;
    fn turn(c: &Connection, msg: &str) {
        c.execute("INSERT INTO messages(id,conversation_id,role,content,created_at) VALUES(?,'s','user','以后不要再使用渐变了，请记住我喜欢纯色插画',1)",[format!("u{msg}")]).unwrap();
        c.execute("INSERT INTO messages(id,conversation_id,role,content,created_at) VALUES(?,'s','assistant','好的',2)",[msg]).unwrap();
    }
    fn db() -> Connection {
        let c = super::super::test_conn();
        c.execute(
            "INSERT INTO conversations(id,title,created_at,updated_at) VALUES('s','session',1,2)",
            [],
        )
        .unwrap();
        assert!(!injection_allowed(&c, "s"));
        assert!(!learning_allowed(&c, "s"));
        settings(&c, None, Some(true)).unwrap();
        assert!(injection_allowed(&c, "s"));
        assert!(learning_allowed(&c, "s"));
        turn(&c, "a");
        c
    }
    const ADD: &str = r#"[{"op":"ADD","category":"creative_style","content":"用户偏好纯色粗描边插画，避免复杂渐变。"}]"#;
    #[test]
    fn evolve_undo_and_idempotency() {
        let c = db();
        assert!(parse("bad").is_err());
        assert!(parse("[{\"op\":\"UPDATE\"}]").is_err());
        assert!(apply(&c, "a", prepare(&c, "a").unwrap(), ADD).unwrap());
        assert!(prepare(&c, "a").is_err());
        let original = memory::list(&c).unwrap().remove(0);
        turn(&c, "b");
        let update = ADD
            .replace("\"ADD\"", &format!("\"UPDATE\",\"id\":\"{}\"", original.id))
            .replace("粗描边", "细描边");
        assert!(apply(&c, "b", prepare(&c, "b").unwrap(), &update).unwrap());
        assert_eq!(memory::get(&c, &original.id).unwrap().hit_count, 2);
        assert!(undo(&c, "a", &original.id).is_err());
        undo(&c, "b", &original.id).unwrap();
        assert_eq!(memory::get(&c, &original.id).unwrap(), original);
        turn(&c, "c");
        let delete =
            serde_json::json!([{"op":"DELETE","id":original.id,"evidence":"以后不要再使用渐变了"}]);
        assert!(apply(&c, "c", prepare(&c, "c").unwrap(), &delete.to_string()).unwrap());
        assert!(memory::list(&c).unwrap().is_empty());
    }
    #[test]
    fn scrub_backup_and_undo_add() {
        let c = db();
        apply(&c, "a", prepare(&c, "a").unwrap(), ADD).unwrap();
        let added = changes(&c, "s").unwrap().remove(0);
        undo(&c, "a", &added.memory.id).unwrap();
        assert!(memory::list(&c).unwrap().is_empty());
        turn(&c, "b");
        apply(&c, "b", prepare(&c, "b").unwrap(), ADD).unwrap();
        crate::backup::snapshot::scrub_snapshot_db(&c).unwrap();
        assert!(changes(&c, "s").unwrap().is_empty());
        assert!(!injection_allowed(&c, "s"));
        assert!(!learning_allowed(&c, "s"));
        assert!(memory::list(&c).unwrap().is_empty());
    }
    #[test]
    fn privacy_and_clear() {
        let c = db();
        let job = prepare(&c, "a").unwrap();
        settings(&c, Some("s"), Some(true)).unwrap();
        turn(&c, "b");
        settings(&c, Some("s"), Some(false)).unwrap();
        assert!(prepare(&c, "b").is_err());
        assert!(apply(&c, "a", job, ADD).is_err());
        turn(&c, "c");
        let job = prepare(&c, "c").unwrap();
        memory::clear_all(&c).unwrap();
        assert!(apply(&c, "c", job, ADD).is_err());
    }
    #[test]
    fn gates_short_messages_and_stale_writes() {
        let c = db();
        c.execute("UPDATE messages SET content='继续' WHERE role='user'", [])
            .unwrap();
        assert!(prepare(&c, "a").is_err());
        turn(&c, "b");
        apply(&c, "b", prepare(&c, "b").unwrap(), ADD).unwrap();
        turn(&c, "c");
        let job = prepare(&c, "c").unwrap();
        let id = job.items[0].id.clone();
        c.execute(
            "UPDATE user_memories SET content='用户偏好极简线稿插画，避免复杂渐变。'",
            [],
        )
        .unwrap();
        assert!(apply(&c, "c", job, ADD).is_err());
        assert!(undo(&c, "b", &id).is_err());
        assert_eq!(prepare(&c, "c").unwrap().items.len(), 1);
        settings(&c, None, Some(false)).unwrap();
        assert!(!learning_allowed(&c, "s"));
        assert!(!injection_allowed(&c, "s"));
        assert!(prepare(&c, "c").is_err());
        settings(&c, None, Some(true)).unwrap();
        assert!(injection_allowed(&c, "s"));
        assert!(learning_allowed(&c, "s"));
        settings(&c, Some("s"), Some(true)).unwrap();
        assert!(!injection_allowed(&c, "s"));
        assert!(!learning_allowed(&c, "s"));
    }

    #[test]
    fn budget_and_atomicity() {
        let c = db();
        let invalid = ADD.replace(
            "}]",
            "},{\"op\":\"DELETE\",\"id\":\"unknown\",\"evidence\":\"x\"}]",
        );
        assert!(apply(&c, "a", prepare(&c, "a").unwrap(), &invalid).is_err());
        assert!(memory::list(&c).unwrap().is_empty());
        apply(&c, "a", prepare(&c, "a").unwrap(), ADD).unwrap();
        let m = memory::list(&c).unwrap().remove(0);
        assert!(prompt(vec![m.clone()], "研究报告", &[]).is_none());
        let mut legacy = m.clone();
        legacy.enabled = false;
        legacy.send_to_model = false;
        legacy.category = Cat::Style;
        let legacy_block = prompt(vec![legacy], "画图", &[]).unwrap();
        assert!(legacy_block.contains("创作与审美"));
        assert!(legacy_block.contains("纯色"));
        let block = prompt(vec![m; 30], "画图", &[]).unwrap();
        assert!(block.starts_with("用户记忆摘要"));
        assert_eq!(block.matches("创作与审美").count(), 1);
        assert_eq!(block.matches("纯色").count(), 1);
        assert!(!block.contains("hitCount") && !block.contains("enabled"));
        assert!(block.len() <= 350 && block.lines().count() <= 11);
    }

    fn memory(cat: Cat, content: &str, hit_count: i64, updated_at: i64) -> UserMemory {
        UserMemory {
            hit_count,
            source_session_title: None,
            source_session_id: None,
            id: new_id(),
            category: cat,
            content: content.into(),
            enabled: true,
            send_to_model: true,
            source_conversation_id: None,
            created_at: updated_at,
            updated_at,
        }
    }

    #[test]
    fn prompt_scores_every_category_dimension_and_budget_edges() {
        let now = now_ms();
        let block = prompt(
            vec![
                memory(Cat::Constraints, "不要使用表情符号", 2, now),
                memory(Cat::Constraints, "回复必须简洁", 0, now),
            ],
            "hi",
            &[],
        )
        .unwrap();
        assert!(block.contains("禁忌与约束"));
        assert!(block.contains("不要使用表情符号"));
        assert!(block.contains("回复必须简洁"));

        let article = prompt(
            vec![memory(Cat::CreativeStyle, "喜欢纯色插画", 0, now)],
            "hello",
            &["artifact.create".into()],
        )
        .unwrap();
        assert!(article.contains("创作与审美"));

        let study = prompt(
            vec![memory(Cat::WorkflowFormat, "先给结论再列步骤", 0, now)],
            "写研究报告",
            &[],
        )
        .unwrap();
        assert!(study.contains("研究与格式"));
        let default_words = prompt(
            vec![memory(Cat::WorkflowFormat, "默认分点回复", 0, now)],
            "hello",
            &[],
        )
        .unwrap();
        assert!(default_words.contains("默认分点回复"));
        let web_tool = prompt(
            vec![memory(Cat::Preference, "喜欢用表格", 0, now)],
            "hello",
            &["web.search".into()],
        )
        .unwrap();
        assert!(web_tool.contains("喜欢用表格"));
        assert!(prompt(
            vec![memory(Cat::Preference, "纯色背景", 0, now)],
            "hello",
            &[]
        )
        .is_none());
        assert!(prompt(vec![memory(Cat::Name, "普通名字", 0, now)], "hello", &[]).is_none());

        let profile = prompt(
            vec![memory(Cat::ProfileContext, "称呼我为 Jude", 0, now)],
            "hello",
            &[],
        )
        .unwrap();
        assert!(profile.contains("个人与项目"));

        assert!(prompt(
            vec![memory(Cat::Constraints, &"a".repeat(400), 0, now)],
            "hi",
            &[]
        )
        .is_none());

        let capped = prompt(
            vec![
                memory(Cat::Constraints, "约束甲", 2, now),
                memory(Cat::Constraints, "约束乙", 2, now - 1),
                memory(Cat::Constraints, "约束丙", 2, now - 2),
            ],
            "hi",
            &[],
        )
        .unwrap();
        assert!(capped.contains("约束甲") && capped.contains("约束乙") && !capped.contains("约束丙"));

        let dup = memory(Cat::Constraints, "重复约束", 2, now);
        let deduped = prompt(vec![dup.clone(), dup], "hi", &[]).unwrap();
        assert_eq!(deduped.matches("重复约束").count(), 1);
    }

    #[test]
    fn prepare_covers_model_choice_secret_scrub_candidates_and_gates() {
        use crate::contract::UserMemoryInput;
        use crate::repo::{model, provider};

        let c = db();
        let prov = provider::create(&c, &provider::sample("p")).unwrap();
        let _audio = model::add(&c, &prov.id, "gpt-4o-mini-audio", "A audio").unwrap();
        let mini = model::add(&c, &prov.id, "gpt-4o-mini", "B mini").unwrap();
        c.execute("UPDATE messages SET model_id = ?1 WHERE id = 'a'", [&mini.id])
            .unwrap();

        let job = prepare(&c, "a").unwrap();
        assert_eq!(job.model.as_deref(), Some("gpt-4o-mini"));

        // Populate enough memories to exercise candidate sorting and truncation.
        for i in 0..14 {
            memory::create(
                &c,
                &UserMemoryInput {
                    category: Cat::Preference,
                    content: format!("偏好条目 {i}"),
                    enabled: None,
                    send_to_model: None,
                },
                None,
            )
            .unwrap();
        }
        let job = prepare(&c, "a").unwrap();
        assert_eq!(job.items.len(), 12);

        // Secret-bearing conversation title and assistant answer are scrubbed.
        turn(&c, "b");
        c.execute(
            "UPDATE conversations SET title = 'Bearer abcdef123456' WHERE id = 's'",
            [],
        )
        .unwrap();
        c.execute(
            "UPDATE messages SET content = 'Bearer abcdef123456' WHERE id = 'b'",
            [],
        )
        .unwrap();
        let secret_job = prepare(&c, "b").unwrap();
        assert_eq!(secret_job.title, "来源会话");
        let input: serde_json::Value = serde_json::from_str(&secret_job.input).unwrap();
        assert_eq!(input["assistant"], "");

        // Short message gate: plain short text is rejected, keyword-bearing short text allowed.
        turn(&c, "d");
        c.execute("UPDATE messages SET content = '天气' WHERE id = 'ud'", [])
            .unwrap();
        assert!(prepare(&c, "d").is_err());
        c.execute("UPDATE messages SET content = '叫我A' WHERE id = 'ud'", [])
            .unwrap();
        let allowed = prepare(&c, "d").unwrap();
        assert!(allowed.input.contains("叫我A"));

        // Missing model row falls back to None instead of failing prepare.
        turn(&c, "e");
        c.execute(
            "UPDATE messages SET model_id = 'missing-model' WHERE id = 'e'",
            [],
        )
        .unwrap();
        let missing_model = prepare(&c, "e").unwrap();
        assert_eq!(missing_model.model, None);
    }

    #[test]
    fn apply_parse_fences_noop_validation_dedup_and_capacity() {
        use crate::contract::UserMemoryInput;

        assert!(parse("```json\n[{\"op\":\"NOOP\"}]\n```").is_ok());
        assert!(parse("```\n[{\"op\":\"NOOP\"}]\n```").is_ok());
        assert!(parse("[{\"op\":\"NOOP\"},{\"op\":\"NOOP\"}]").is_err());
        let five = format!(
            "[{}]",
            (0..5)
                .map(|_| r#"{"op":"NOOP"}"#)
                .collect::<Vec<_>>()
                .join(",")
        );
        assert!(parse(&five).is_err());

        let c = db();
        let job = prepare(&c, "a").unwrap();
        assert!(!apply(&c, "a", job, r#"[{"op":"NOOP"}]"#).unwrap());

        turn(&c, "b");
        let job = prepare(&c, "b").unwrap();
        assert!(apply(
            &c,
            "b",
            job,
            r#"[{"op":"ADD","category":"creative_style","content":"太短"}]"#
        )
        .is_err());

        turn(&c, "c");
        let job = prepare(&c, "c").unwrap();
        let fenced = format!("```json\n{}\n```", ADD);
        assert!(apply(&c, "c", job, &fenced).unwrap());

        // Existing memory with the same alphanumeric-normalized content skips ADD.
        let c = db();
        memory::create(
            &c,
            &UserMemoryInput {
                category: Cat::Preference,
                content: "用户偏好纯色粗描边插画避免复杂渐变".into(),
                enabled: None,
                send_to_model: None,
            },
            None,
        )
        .unwrap();
        let job = prepare(&c, "a").unwrap();
        assert!(!apply(&c, "a", job, ADD).unwrap());

        // Two UPDATE operations for the same memory id are rejected on the second one.
        let c = db();
        let mem = memory::create(
            &c,
            &UserMemoryInput {
                category: Cat::CreativeStyle,
                content: "用户偏好极简线稿插画，避免复杂渐变。".into(),
                enabled: None,
                send_to_model: None,
            },
            None,
        )
        .unwrap();
        let job = prepare(&c, "a").unwrap();
        let id = job
            .items
            .iter()
            .find(|m| m.id == mem.id)
            .unwrap()
            .id
            .clone();
        let op = serde_json::json!({
            "op": "UPDATE",
            "id": id,
            "category": "creative_style",
            "content": "用户偏好纯色粗描边插画，避免复杂渐变。"
        });
        let ops = format!("[{},{}]", op, op);
        assert!(apply(&c, "a", job, &ops).is_err());

        // At MAX_MEMORIES, valid new ADD operations are skipped without error.
        let c = db();
        for i in 0..memory::MAX_MEMORIES {
            memory::create(
                &c,
                &UserMemoryInput {
                    category: Cat::Preference,
                    content: format!("偏好条目 {i}"),
                    enabled: None,
                    send_to_model: None,
                },
                None,
            )
            .unwrap();
        }
        let job = prepare(&c, "a").unwrap();
        let add_new =
            r#"[{"op":"ADD","category":"creative_style","content":"用户喜欢在周末进行户外徒步旅行活动。"}]"#;
        assert!(!apply(&c, "a", job, add_new).unwrap());
    }

    #[test]
    fn learning_queue_eligibility_and_finish() {
        let c = db();
        assert_eq!(eligible(&c, "a").as_deref(), Some("s"));
        assert_eq!(eligible(&c, "missing"), None);
        finish(&c, "a").unwrap();
        assert_eq!(eligible(&c, "a"), None);
    }
}
