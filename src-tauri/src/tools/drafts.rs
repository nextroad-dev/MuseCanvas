use super::*;
use crate::contract::{ArtifactDocument, ChatEvent};

#[derive(Default, Clone)]
pub struct Drafts(Arc<Mutex<Vec<Draft>>>);
struct Draft {
    db: Arc<Mutex<Connection>>,
    dir: PathBuf,
    context: ToolContext,
    key: String,
    base: Option<String>,
    title: String,
    content: String,
    summary: Option<String>,
    rev: u32,
}
tokio::task_local! {pub static ACTIVE:Drafts;}
impl Drafts {
    fn lock(&self) -> AppResult<std::sync::MutexGuard<'_, Vec<Draft>>> {
        self.0
            .lock()
            .map_err(|_| AppError::internal("draft lock failed"))
    }
    pub fn snapshot(&self, id: &str) -> AppResult<Option<(String, String, String, u32)>> {
        Ok(self.lock()?.iter().find(|d| d.key == id).map(|d| {
            (
                d.title.clone(),
                d.content.clone(),
                d.base.clone().unwrap_or_else(|| "draft".into()),
                d.rev,
            )
        }))
    }
    pub fn check_revision(&self, id: &str, revision: u32) -> AppResult<()> {
        if self
            .lock()?
            .iter()
            .find(|d| d.key == id)
            .map_or(0, |d| d.rev)
            != revision
        {
            return Err(AppError::invalid("草稿已更新，请重新读取"));
        }
        Ok(())
    }
    pub fn read(&self, id: &str) -> AppResult<Option<String>> {
        Ok(self
            .lock()?
            .iter()
            .find(|d| d.key == id)
            .map(|x| x.content.clone()))
    }
    pub fn stage(
        &self,
        db: Arc<Mutex<Connection>>,
        dir: PathBuf,
        context: ToolContext,
        base: Option<(&str, &str)>,
        title: String,
        content: String,
        summary: Option<String>,
    ) -> AppResult<ToolOutput> {
        crate::artifact_spec::validate_composition_json(&content)?;
        let mut drafts = self.lock()?;
        let key = base
            .map(|b| b.0.to_owned())
            .unwrap_or_else(|| uuid::Uuid::now_v7().to_string());
        let rev = if let Some(d) = drafts.iter_mut().find(|d| d.key == key) {
            if d.base.as_deref().unwrap_or("draft") != base.unwrap().1 {
                return Err(AppError::invalid("draft base mismatch"));
            }
            d.content = content;
            d.summary = summary;
            d.context = context;
            d.rev += 1;
            d.rev
        } else {
            drafts.push(Draft {
                db,
                dir,
                context,
                key: key.clone(),
                base: base.map(|b| b.1.into()),
                title: title.clone(),
                content,
                summary,
                rev: 1,
            });
            1
        };
        let staged = drafts
            .iter()
            .find(|d| d.key == key)
            .ok_or_else(|| AppError::internal("draft unavailable"))?;
        let title = staged.title.clone();
        let doc: Value =
            serde_json::from_str(&crate::artifact_spec::composer::visible(&staged.content)?)?;
        let ids: Vec<_> = doc["components"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(id, c)| json!([id, c["name"]]))
            .collect();
        Ok(ToolOutput{content:json!({"components":ids,"artifactId":key,"baseVersionId":base.map(|x|x.1).unwrap_or("draft"),"draftRevision":rev,"status":"staged until turn completes"}).to_string(),
 summary:format!("已编排「{title}」草稿 · {rev}"),side_effect_committed:false,artifact_id:Some(key),artifact_title:Some(title),artifact_version_id:None,artifact_type:Some(ArtifactType::Composition),artifact_operation:Some("draft".into()),compute_result:None})
    }
    pub fn event(&self, id: &str) -> AppResult<ChatEvent> {
        let a = self.lock()?;
        let d = a
            .iter()
            .find(|x| x.key == id)
            .ok_or_else(|| AppError::invalid("missing draft"))?;
        Ok(ChatEvent::ArtifactDraft {
            request_id: d.context.request_id.clone(),
            artifact_id: id.into(),
            seq: d.rev,
            title: d.title.clone(),
            content: crate::artifact_spec::composer::visible(&d.content)?,
        })
    }
    /// Titles of the staged drafts, for the single save confirmation shown before commit.
    pub fn titles(&self) -> AppResult<Vec<String>> {
        Ok(self.lock()?.iter().map(|d| d.title.clone()).collect())
    }
    pub fn first_context(&self) -> AppResult<ToolContext> {
        self.lock()?
            .first()
            .map(|d| d.context.clone())
            .ok_or_else(|| AppError::invalid("missing draft"))
    }
    pub fn discard(&self) -> AppResult<()> {
        self.lock()?.clear();
        Ok(())
    }
    /// Commits every staged draft on its own. One draft failing (for example a stale base
    /// version) must not discard the others; each outcome is reported separately.
    pub fn commit(&self, cancel: &CancellationToken) -> AppResult<Vec<CommitOutcome>> {
        let mut out = vec![];
        for d in self.lock()?.drain(..) {
            if cancel.is_cancelled() {
                break;
            }
            let title = d.title.clone();
            let context = d.context.clone();
            out.push(CommitOutcome {
                context,
                title,
                result: commit_one(d, cancel),
            });
        }
        Ok(out)
    }
}

/// One draft after commit: the saved document, whether it was newly created, and whether
/// the content was identical to the base (no new version).
pub struct Committed {
    pub document: ArtifactDocument,
    pub created: bool,
    pub unchanged: bool,
}

pub struct CommitOutcome {
    pub context: ToolContext,
    pub title: String,
    /// The saved document on success; the reason nothing was saved on failure.
    pub result: AppResult<Committed>,
}

fn commit_one(d: Draft, cancel: &CancellationToken) -> AppResult<Committed> {
    let conn = d
        .db
        .lock()
        .map_err(|_| AppError::internal("database lock failed"))?;
    if cancel.is_cancelled() {
        return Err(AppError::invalid("saved cancelled"));
    }
    let c = &d.context;
    let prefs = repo::settings::get_runtime_preferences(&conn)?;
    if !prefs.artifact_enabled || !prefs.tools_enabled {
        return Err(AppError::invalid("artifact disabled"));
    }
    let hash = input_hash(&json!([d.key, d.content, d.base]))?;
    let doc = if let Some(base) = &d.base {
        let before = repo::artifact::read(&conn, &d.dir, &d.key, None)?;
        ensure_conversation(&before.conversation_id, &c.conversation_id)?;
        if before.version_id != *base {
            return Err(AppError::invalid("作品已变化，请重新读取后再试"));
        }
        if serde_json::from_str::<Value>(&before.content)? == serde_json::from_str::<Value>(&d.content)?
        {
            return Ok(Committed { document: before, created: false, unchanged: true });
        }
        repo::artifact::update_with_options(
            &conn,
            &d.dir,
            &d.key,
            base,
            &d.content,
            None,
            "agent",
            d.summary.as_deref(),
            None,
            Some(&c.assistant_message_id),
            Some(&c.request_id),
            Some(&c.call_id),
            Some(&hash),
        )?
    } else {
        repo::artifact::create_with_summary(
            &conn,
            &d.dir,
            &c.conversation_id,
            ArtifactType::Composition,
            &d.title,
            &d.content,
            None,
            "agent",
            d.summary.as_deref(),
            Some(&c.assistant_message_id),
            Some(&c.request_id),
            Some(&c.call_id),
            Some(&hash),
        )?
    };
    let _ = crate::local_search::index::upsert_artifact(&conn, &d.dir, &doc.id);
    Ok(Committed { document: doc, created: d.base.is_none(), unchanged: false })
}

#[test]
fn artifact_draft_commits_once_and_cancels() {
    use crate::contract::{MessageRole, MessageStatus};
    let conn = repo::test_conn();
    let conv = repo::conversation::create(&conn, "composer").unwrap();
    let msg = repo::message::insert(
        &conn,
        &conv.id,
        MessageRole::Assistant,
        "working",
        MessageStatus::Done,
        None,
    )
    .unwrap();
    let db = Arc::new(Mutex::new(conn));
    let dir = std::env::temp_dir().join(repo::new_id());
    let drafts = Drafts::default();
    let mut ctx = ToolContext {
        conversation_id: conv.id,
        assistant_message_id: msg.id,
        call_id: repo::new_id(),
        request_id: repo::new_id(),
    };
    let raw = include_str!("../../../tests/composer.json");
    let output = drafts
        .stage(
            db.clone(),
            dir.clone(),
            ctx.clone(),
            None,
            "Title".into(),
            raw.into(),
            None,
        )
        .unwrap();
    let key = output.artifact_id.unwrap();
    let updated = crate::artifact_spec::composer::patch(
        raw,
        &[json!({"op":"setTheme","theme":{"mode":"light"}})],
    )
    .unwrap();
    ctx.call_id = repo::new_id();
    drafts
        .stage(
            db.clone(),
            dir.clone(),
            ctx.clone(),
            Some((&key, "draft")),
            "Title".into(),
            updated,
            None,
        )
        .unwrap();
    let results = drafts.commit(&CancellationToken::new()).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].context.call_id, ctx.call_id);
    let doc = &results[0].result.as_ref().unwrap().document;
    assert_eq!(doc.version_number, 1);
    assert!(doc.content.contains("light"));
    let token = CancellationToken::new();
    token.cancel();
    drafts
        .stage(
            db.clone(),
            dir,
            ctx,
            Some((&doc.id, &doc.version_id)),
            "Title".into(),
            raw.into(),
            None,
        )
        .unwrap();
    assert!(drafts.commit(&token).unwrap().is_empty());
    assert_eq!(
        repo::artifact::history(&db.lock().unwrap(), &doc.id)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn one_stale_draft_does_not_block_the_others_from_committing() {
    use crate::contract::{MessageRole, MessageStatus};
    let conn = repo::test_conn();
    let conv = repo::conversation::create(&conn, "partial").unwrap();
    let msg = repo::message::insert(&conn, &conv.id, MessageRole::Assistant, "working", MessageStatus::Done, None).unwrap();
    let db = Arc::new(Mutex::new(conn));
    let dir = std::env::temp_dir().join(repo::new_id());
    let drafts = Drafts::default();
    let ctx = ToolContext {
        conversation_id: conv.id.clone(),
        assistant_message_id: msg.id.clone(),
        call_id: repo::new_id(),
        request_id: repo::new_id(),
    };
    let raw = include_str!("../../../tests/composer.json");
    let first = drafts.stage(db.clone(), dir.clone(), ctx.clone(), None, "First".into(), raw.into(), None).unwrap();
    let saved = drafts.commit(&CancellationToken::new()).unwrap().remove(0).result.unwrap().document;
    let _ = first;
    let mut stale_ctx = ctx.clone();
    stale_ctx.call_id = repo::new_id();
    let edited = crate::artifact_spec::composer::patch(raw, &[json!({"op":"setTheme","theme":{"mode":"light"}})]).unwrap();
    drafts.stage(db.clone(), dir.clone(), stale_ctx.clone(), Some((&saved.id, &saved.version_id)), "First".into(), edited, None).unwrap();
    let mut fresh_ctx = ctx;
    fresh_ctx.call_id = repo::new_id();
    drafts.stage(db.clone(), dir.clone(), fresh_ctx.clone(), None, "Second".into(), raw.into(), None).unwrap();
    let newer = crate::artifact_spec::composer::patch(raw, &[json!({"op":"setTheme","theme":{"mode":"dark"}})]).unwrap();
    // Someone else saves a newer version of the first work while the draft is staged.
    {
        let guard = db.lock().unwrap();
        repo::artifact::update_with_options(&guard, &dir, &saved.id, &saved.version_id, &newer, None, "user", None, None, None, None, None, None).unwrap();
    }
    let results = drafts.commit(&CancellationToken::new()).unwrap();
    assert_eq!(results.len(), 2);
    let by_call = |call: &str| results.iter().find(|r| r.context.call_id == call).unwrap();
    assert!(by_call(&stale_ctx.call_id).result.is_err());
    assert!(by_call(&fresh_ctx.call_id).result.is_ok());
    assert_eq!(repo::artifact::list(&db.lock().unwrap(), &conv.id).unwrap().len(), 2);
}
