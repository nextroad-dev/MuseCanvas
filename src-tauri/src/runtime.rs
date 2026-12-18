//! Chat runtime: builds the provider request from conversation history, drives the
//! adapter stream, forwards `ChatEvent`s to an event sink, writes the assistant
//! message (throttled ~500ms, final write on end).
//!
//! The core is Tauri-free so it can be tested with a fake adapter:
//! 1. [`resolve_target`] validates model → provider → API key (no writes).
//! 2. [`begin_send`] / [`begin_retry`] write the user/assistant rows and build the
//!    [`ChatRequest`] (one SQLite transaction, synchronous).
//! 3. [`run_stream`] drives the adapter and persists the reply through a
//!    [`ReplyStore`] (implemented for `Mutex<Connection>`); it never holds the lock
//!    across an `.await`.
//!
//! `commands::chat` glues these to `AppState` (inflight cancel tokens) and the
//! per-request `Channel<ChatEvent>`.

use crate::auth::codex::codex_access_key;
use crate::contract::{
    AppError, AppResult, AuthMode, ChatEvent, ChatSendResult, CredentialStore, ErrorKind, Message,
    MessageRole, MessageStatus, Model, Usage,
};
use crate::provider::{ChatMessage, ChatRequest, ProviderAdapter, ProviderConfig, StreamChunk};
use crate::repo;
use futures_util::StreamExt;
use rusqlite::Connection;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// Title given to conversations created without one (see `conversation_create`).
pub const DEFAULT_TITLE: &str = "New chat";
/// Localized default title used by the Chinese UI.
pub const DEFAULT_TITLE_ZH: &str = "新会话";

fn is_default_title(title: &str) -> bool {
    matches!(title, DEFAULT_TITLE | DEFAULT_TITLE_ZH)
}
/// Maximum length (in chars) of a title derived from the first user message.
pub const AUTO_TITLE_MAX_CHARS: usize = 30;
/// Minimum interval between streaming writes of the assistant message.
pub const PERSIST_INTERVAL: Duration = Duration::from_millis(500);

/// A validated model ready to be called.
#[derive(Debug, Clone)]
pub struct ChatTarget {
    pub model: Model,
    pub config: ProviderConfig,
}

/// Rows written for a request plus the request to send to the provider.
#[derive(Debug, Clone)]
pub struct PreparedChat {
    pub user_message_id: String,
    pub assistant_message_id: String,
    pub request: ChatRequest,
}

impl PreparedChat {
    pub fn into_result(self, request_id: String) -> (ChatSendResult, ChatRequest) {
        let result = ChatSendResult {
            request_id,
            user_message_id: self.user_message_id,
            assistant_message_id: self.assistant_message_id,
        };
        (result, self.request)
    }
}

/// Validates `model_id` → its provider (must be enabled) → the provider's API key.
pub fn resolve_target(conn: &Connection, creds: &dyn CredentialStore, model_id: &str) -> AppResult<ChatTarget> {
    let model = repo::model::get(conn, model_id).map_err(|e| not_found_as(e, "model not found"))?;
    let provider =
        repo::provider::get(conn, &model.provider_id).map_err(|e| not_found_as(e, "provider not found"))?;
    if !provider.enabled {
        return Err(AppError::invalid(format!("provider \"{}\" is disabled", provider.name)));
    }
    let cred_key = match provider.auth_mode {
        AuthMode::ApiKey => provider.id.clone(),
        AuthMode::CodexOAuth => codex_access_key(&provider.id),
    };
    let api_key = creds
        .get(&cred_key)?
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| AppError::new(ErrorKind::Auth, format!("no API key set for provider \"{}\"", provider.name)))?;
    let account_id = provider.account_meta.and_then(|m| m.account_id);
    let config = ProviderConfig {
        protocol: provider.protocol,
        base_url: provider.base_url,
        api_key,
        auth_mode: provider.auth_mode,
        account_id,
    };
    Ok(ChatTarget { model, config })
}

fn not_found_as(e: AppError, message: &str) -> AppError {
    if e.kind == ErrorKind::NotFound {
        AppError::not_found(message)
    } else {
        e
    }
}

/// Inserts the user message (`done`) and an empty assistant message (`streaming`),
/// touches the conversation, auto-titles it on the first exchange and returns the
/// request built from the history.
pub fn begin_send(
    conn: &Connection,
    conversation_id: &str,
    target: &ChatTarget,
    content: &str,
) -> AppResult<PreparedChat> {
    if content.trim().is_empty() {
        return Err(AppError::invalid("message is empty"));
    }
    let tx = conn.unchecked_transaction()?;
    let conversation =
        repo::conversation::get(&tx, conversation_id).map_err(|e| not_found_as(e, "conversation not found"))?;
    let mut history = repo::message::list(&tx, conversation_id)?;
    let first_exchange = !history.iter().any(|m| m.role == MessageRole::User);

    let user = repo::message::insert(&tx, conversation_id, MessageRole::User, content, MessageStatus::Done, None)?;
    let assistant = repo::message::insert(
        &tx,
        conversation_id,
        MessageRole::Assistant,
        "",
        MessageStatus::Streaming,
        Some(&target.model.id),
    )?;
    repo::conversation::touch(&tx, conversation_id)?;
    if first_exchange && is_default_title(&conversation.title) {
        if let Some(title) = auto_title(content) {
            repo::conversation::rename(&tx, conversation_id, &title)?;
        }
    }
    tx.commit()?;

    let user_message_id = user.id.clone();
    history.push(user);
    Ok(PreparedChat {
        user_message_id,
        assistant_message_id: assistant.id,
        request: build_request(&target.model.remote_id, &history),
    })
}

/// Deletes a failed/cancelled assistant message (which must be the latest message of
/// its conversation) and inserts a fresh `streaming` one answering the preceding user
/// message. No user message is duplicated.
pub fn begin_retry(conn: &Connection, assistant_message_id: &str, target: &ChatTarget) -> AppResult<PreparedChat> {
    let tx = conn.unchecked_transaction()?;
    let failed = repo::message::get(&tx, assistant_message_id).map_err(|e| not_found_as(e, "message not found"))?;
    if failed.role != MessageRole::Assistant {
        return Err(AppError::invalid("only assistant messages can be retried"));
    }
    if !matches!(failed.status, MessageStatus::Error | MessageStatus::Cancelled) {
        return Err(AppError::invalid("only failed or cancelled replies can be retried"));
    }
    let mut history = repo::message::list(&tx, &failed.conversation_id)?;
    let pos = history
        .iter()
        .position(|m| m.id == failed.id)
        .ok_or_else(|| AppError::not_found("message not found"))?;
    if pos + 1 != history.len() {
        return Err(AppError::invalid("only the latest reply can be retried"));
    }
    history.truncate(pos);
    let user = history
        .iter()
        .rev()
        .find(|m| m.role == MessageRole::User)
        .ok_or_else(|| AppError::invalid("no user message to answer"))?;
    let user_message_id = user.id.clone();

    repo::message::delete(&tx, &failed.id)?;
    let assistant = repo::message::insert(
        &tx,
        &failed.conversation_id,
        MessageRole::Assistant,
        "",
        MessageStatus::Streaming,
        Some(&target.model.id),
    )?;
    repo::conversation::touch(&tx, &failed.conversation_id)?;
    tx.commit()?;

    Ok(PreparedChat {
        user_message_id,
        assistant_message_id: assistant.id,
        request: build_request(&target.model.remote_id, &history),
    })
}

/// Builds the provider request from chronological history. Keeps user messages and
/// completed (`done`, non-empty) assistant replies; skips failed/cancelled/in-progress
/// replies and other roles.
pub fn build_request(remote_model_id: &str, history: &[Message]) -> ChatRequest {
    let messages = history
        .iter()
        .filter(|m| match m.role {
            MessageRole::User => true,
            MessageRole::Assistant => m.status == MessageStatus::Done && !m.content.is_empty(),
            MessageRole::System | MessageRole::Tool => false,
        })
        .map(|m| ChatMessage { role: m.role, content: m.content.clone() })
        .collect();
    ChatRequest { model: remote_model_id.to_owned(), system: None, messages, temperature: None, max_tokens: None }
}

/// Title from the first user message: whitespace collapsed, at most
/// [`AUTO_TITLE_MAX_CHARS`] chars (with `…` when cut). `None` for blank input.
pub fn auto_title(content: &str) -> Option<String> {
    let collapsed = content.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    if collapsed.chars().count() <= AUTO_TITLE_MAX_CHARS {
        return Some(collapsed);
    }
    let mut title: String = collapsed.chars().take(AUTO_TITLE_MAX_CHARS).collect();
    title.truncate(title.trim_end().len());
    title.push('…');
    Some(title)
}

/// Where [`run_stream`] persists the assistant reply.
pub trait ReplyStore: Send + Sync {
    /// Throttled intermediate write while streaming.
    fn save_progress(&self, message_id: &str, content: &str) -> AppResult<()>;
    /// Final write: content, terminal status, usage and error.
    fn save_final(
        &self,
        message_id: &str,
        content: &str,
        status: MessageStatus,
        usage: Option<&Usage>,
        error: Option<&AppError>,
    ) -> AppResult<()>;
}

fn lock(db: &Mutex<Connection>) -> AppResult<std::sync::MutexGuard<'_, Connection>> {
    db.lock().map_err(|_| AppError::internal("database lock poisoned"))
}

impl ReplyStore for Mutex<Connection> {
    fn save_progress(&self, message_id: &str, content: &str) -> AppResult<()> {
        repo::message::update_content(&*lock(self)?, message_id, content, MessageStatus::Streaming)
    }

    fn save_final(
        &self,
        message_id: &str,
        content: &str,
        status: MessageStatus,
        usage: Option<&Usage>,
        error: Option<&AppError>,
    ) -> AppResult<()> {
        let conn = lock(self)?;
        let tx = conn.unchecked_transaction()?;
        repo::message::update_content(&tx, message_id, content, status)?;
        repo::message::finish(&tx, message_id, status, usage, error)?;
        tx.commit()?;
        Ok(())
    }
}

/// How a stream ended.
#[derive(Debug, Clone, PartialEq)]
pub struct StreamOutcome {
    pub status: MessageStatus,
    pub content: String,
    pub usage: Option<Usage>,
    pub error: Option<AppError>,
}

/// Drives `adapter` for `request`, forwarding every chunk to `emit` and persisting the
/// reply in `store` under `assistant_message_id`. Always ends by emitting exactly one
/// terminal event: `Done` (completed or cancelled) or `Error`.
pub async fn run_stream(
    store: &dyn ReplyStore,
    adapter: &dyn ProviderAdapter,
    assistant_message_id: &str,
    request: ChatRequest,
    cancel: CancellationToken,
    emit: impl FnMut(ChatEvent) + Send,
) -> StreamOutcome {
    run_stream_with_retry(
        store,
        adapter,
        assistant_message_id,
        request,
        cancel,
        None::<fn() -> std::future::Ready<AppResult<Box<dyn ProviderAdapter>>>>,
        emit,
    )
    .await
}

/// Like [`run_stream`], but if `retry_on_auth` is `Some` and the initial `adapter.stream(...)`
/// fails with [`ErrorKind::Auth`] (401/403) before any delta is emitted, invokes
/// `retry_on_auth` to obtain a refreshed adapter and retries once.
pub async fn run_stream_with_retry<F, Fut>(
    store: &dyn ReplyStore,
    adapter: &dyn ProviderAdapter,
    assistant_message_id: &str,
    request: ChatRequest,
    cancel: CancellationToken,
    retry_on_auth: Option<F>,
    mut emit: impl FnMut(ChatEvent) + Send,
) -> StreamOutcome
where
    F: FnOnce() -> Fut + Send,
    Fut: std::future::Future<Output = AppResult<Box<dyn ProviderAdapter>>> + Send,
{
    let mut content = String::new();
    let mut usage = None;
    let mut last_persist = Instant::now();

    let result: AppResult<()> = async {
        let initial = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Ok(()),
            s = adapter.stream(request.clone(), cancel.clone()) => s,
        };
        let mut _refreshed_adapter: Option<Box<dyn ProviderAdapter>> = None;
        let mut stream = match initial {
            Ok(s) => s,
            Err(e) if e.kind == ErrorKind::Auth => {
                if let Some(refresh_fn) = retry_on_auth {
                    let new_adapter = refresh_fn().await?;
                    _refreshed_adapter = Some(new_adapter);
                    let ref_adapter = _refreshed_adapter.as_deref().expect("just set");
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => return Ok(()),
                        s = ref_adapter.stream(request, cancel.clone()) => s?,
                    }
                } else {
                    return Err(e);
                }
            }
            Err(e) => return Err(e),
        };
        loop {
            let next = tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                n = stream.next() => n,
            };
            match next {
                None => break,
                Some(Ok(StreamChunk::Delta(text))) => {
                    if text.is_empty() {
                        continue;
                    }
                    content.push_str(&text);
                    emit(ChatEvent::Delta { text });
                    if last_persist.elapsed() >= PERSIST_INTERVAL {
                        // Best effort: the final write below is authoritative.
                        let _ = store.save_progress(assistant_message_id, &content);
                        last_persist = Instant::now();
                    }
                }
                Some(Ok(StreamChunk::Usage(u))) => {
                    usage = Some(u);
                    emit(ChatEvent::Usage(u));
                }
                Some(Err(e)) => return Err(e),
            }
        }
        Ok(())
    }
    .await;

    let (status, error) = match result {
        Err(e) => (MessageStatus::Error, Some(e)),
        Ok(()) if cancel.is_cancelled() => (MessageStatus::Cancelled, None),
        Ok(()) => (MessageStatus::Done, None),
    };
    let saved = store.save_final(assistant_message_id, &content, status, usage.as_ref(), error.as_ref());
    match (&error, saved) {
        (Some(e), _) => emit(ChatEvent::Error { error: e.clone() }),
        (None, Err(e)) => emit(ChatEvent::Error { error: e }),
        (None, Ok(())) => emit(ChatEvent::Done),
    }
    StreamOutcome { status, content, usage, error }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{InMemoryCredentialStore, NewProvider, Protocol, RemoteModel};
    use async_trait::async_trait;
    use futures_util::stream::{self, BoxStream};
    use std::sync::Arc;

    // ------------------------------------------------------------ fakes

    #[derive(Clone)]
    enum Step {
        Chunk(StreamChunk),
        Fail(AppError),
        Sleep(Duration),
    }

    /// Fake adapter replaying a script. Like real adapters, the stream ends quietly
    /// when `cancel` fires.
    struct FakeAdapter {
        script: Vec<Step>,
        start_error: Option<AppError>,
        seen: Arc<Mutex<Vec<ChatRequest>>>,
    }

    impl FakeAdapter {
        fn new(script: Vec<Step>) -> Self {
            Self { script, start_error: None, seen: Arc::default() }
        }
    }

    #[async_trait]
    impl ProviderAdapter for FakeAdapter {
        async fn stream(
            &self,
            req: ChatRequest,
            cancel: CancellationToken,
        ) -> AppResult<BoxStream<'static, AppResult<StreamChunk>>> {
            self.seen.lock().unwrap().push(req);
            if let Some(e) = &self.start_error {
                return Err(e.clone());
            }
            let script = self.script.clone();
            let s = stream::unfold((script.into_iter(), cancel), |(mut it, cancel)| async move {
                loop {
                    if cancel.is_cancelled() {
                        return None;
                    }
                    match it.next()? {
                        Step::Sleep(d) => {
                            tokio::select! {
                                _ = cancel.cancelled() => return None,
                                _ = tokio::time::sleep(d) => {}
                            }
                        }
                        Step::Chunk(c) => return Some((Ok(c), (it, cancel))),
                        Step::Fail(e) => return Some((Err(e), (it, cancel))),
                    }
                }
            });
            Ok(s.boxed())
        }

        async fn list_models(&self) -> AppResult<Vec<RemoteModel>> {
            Ok(vec![])
        }
    }

    #[derive(Debug, Clone, PartialEq)]
    enum Write {
        Progress(String),
        Final(String, MessageStatus, Option<Usage>, Option<AppError>),
    }

    #[derive(Default)]
    struct RecordingStore {
        writes: Mutex<Vec<Write>>,
        fail_final: bool,
    }

    impl ReplyStore for RecordingStore {
        fn save_progress(&self, _id: &str, content: &str) -> AppResult<()> {
            self.writes.lock().unwrap().push(Write::Progress(content.to_owned()));
            Ok(())
        }
        fn save_final(
            &self,
            _id: &str,
            content: &str,
            status: MessageStatus,
            usage: Option<&Usage>,
            error: Option<&AppError>,
        ) -> AppResult<()> {
            if self.fail_final {
                return Err(AppError::internal("disk full"));
            }
            self.writes.lock().unwrap().push(Write::Final(content.to_owned(), status, usage.copied(), error.cloned()));
            Ok(())
        }
    }

    fn delta(s: &str) -> Step {
        Step::Chunk(StreamChunk::Delta(s.to_owned()))
    }

    fn usage(i: u64, o: u64) -> Usage {
        Usage { input_tokens: i, output_tokens: o }
    }

    fn req() -> ChatRequest {
        build_request("m", &[])
    }

    async fn run(
        store: &dyn ReplyStore,
        adapter: &FakeAdapter,
        cancel: CancellationToken,
    ) -> (StreamOutcome, Vec<ChatEvent>) {
        let mut events = Vec::new();
        let outcome = run_stream(store, adapter, "a1", req(), cancel, |e| events.push(e)).await;
        (outcome, events)
    }

    // ------------------------------------------------------------ pure tests (no repo)

    #[test]
    fn auto_title_trims_and_truncates() {
        assert_eq!(auto_title("  hello \n world  ").as_deref(), Some("hello world"));
        assert_eq!(auto_title(" \n ").as_deref(), None);
        let long = "一".repeat(40);
        let t = auto_title(&long).unwrap();
        assert_eq!(t.chars().count(), AUTO_TITLE_MAX_CHARS + 1);
        assert!(t.ends_with('…'));
        let exact = "a".repeat(AUTO_TITLE_MAX_CHARS);
        assert_eq!(auto_title(&exact).unwrap(), exact);
    }

    #[test]
    fn build_request_skips_unfinished_replies() {
        let msg = |role, content: &str, status| Message {
            id: repo::new_id(),
            conversation_id: "c".into(),
            role,
            content: content.into(),
            status,
            model_id: None,
            usage: None,
            error: None,
            created_at: 0,
        };
        let history = vec![
            msg(MessageRole::System, "sys", MessageStatus::Done),
            msg(MessageRole::User, "q1", MessageStatus::Done),
            msg(MessageRole::Assistant, "a1", MessageStatus::Done),
            msg(MessageRole::User, "q2", MessageStatus::Done),
            msg(MessageRole::Assistant, "partial", MessageStatus::Cancelled),
            msg(MessageRole::Assistant, "", MessageStatus::Error),
            msg(MessageRole::User, "q3", MessageStatus::Done),
            msg(MessageRole::Assistant, "", MessageStatus::Streaming),
        ];
        let r = build_request("gpt-x", &history);
        assert_eq!(r.model, "gpt-x");
        let got: Vec<_> = r.messages.iter().map(|m| (m.role, m.content.as_str())).collect();
        assert_eq!(
            got,
            vec![
                (MessageRole::User, "q1"),
                (MessageRole::Assistant, "a1"),
                (MessageRole::User, "q2"),
                (MessageRole::User, "q3"),
            ]
        );
    }

    #[tokio::test]
    async fn stream_forwards_deltas_and_usage_then_done() {
        let store = RecordingStore::default();
        let adapter = FakeAdapter::new(vec![
            delta("Hel"),
            delta(""),
            delta("lo"),
            Step::Chunk(StreamChunk::Usage(usage(3, 2))),
        ]);
        let (outcome, events) = run(&store, &adapter, CancellationToken::new()).await;
        assert_eq!(
            events,
            vec![
                ChatEvent::Delta { text: "Hel".into() },
                ChatEvent::Delta { text: "lo".into() },
                ChatEvent::Usage(usage(3, 2)),
                ChatEvent::Done,
            ]
        );
        assert_eq!(outcome.status, MessageStatus::Done);
        assert_eq!(
            store.writes.lock().unwrap().last().cloned(),
            Some(Write::Final("Hello".into(), MessageStatus::Done, Some(usage(3, 2)), None))
        );
    }

    #[tokio::test]
    async fn stream_error_mid_way_keeps_partial_text() {
        let store = RecordingStore::default();
        let err = AppError::new(ErrorKind::RateLimit, "slow down");
        let adapter = FakeAdapter::new(vec![delta("part"), Step::Fail(err.clone()), delta("never")]);
        let (outcome, events) = run(&store, &adapter, CancellationToken::new()).await;
        assert_eq!(
            events,
            vec![ChatEvent::Delta { text: "part".into() }, ChatEvent::Error { error: err.clone() }]
        );
        assert_eq!(outcome.status, MessageStatus::Error);
        assert_eq!(
            *store.writes.lock().unwrap(),
            vec![Write::Final("part".into(), MessageStatus::Error, None, Some(err))]
        );
    }

    #[tokio::test]
    async fn stream_start_error_is_reported() {
        let store = RecordingStore::default();
        let mut adapter = FakeAdapter::new(vec![]);
        let err = AppError::new(ErrorKind::Auth, "bad key");
        adapter.start_error = Some(err.clone());
        let (outcome, events) = run(&store, &adapter, CancellationToken::new()).await;
        assert_eq!(events, vec![ChatEvent::Error { error: err.clone() }]);
        assert_eq!(outcome.status, MessageStatus::Error);
        assert_eq!(outcome.error, Some(err));
    }

    #[tokio::test]
    async fn cancel_mid_stream_persists_partial_and_sends_done() {
        let store = RecordingStore::default();
        let adapter = FakeAdapter::new(vec![delta("a"), delta("b"), Step::Sleep(Duration::from_secs(30)), delta("c")]);
        let cancel = CancellationToken::new();
        let canceller = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            canceller.cancel();
        });
        let started = Instant::now();
        let (outcome, events) = run(&store, &adapter, cancel).await;
        assert!(started.elapsed() < Duration::from_secs(5), "cancel must stop the stream promptly");
        assert_eq!(
            events,
            vec![ChatEvent::Delta { text: "a".into() }, ChatEvent::Delta { text: "b".into() }, ChatEvent::Done]
        );
        assert_eq!(outcome.status, MessageStatus::Cancelled);
        assert_eq!(
            store.writes.lock().unwrap().last().cloned(),
            Some(Write::Final("ab".into(), MessageStatus::Cancelled, None, None))
        );
    }

    #[tokio::test]
    async fn cancel_before_start_sends_done() {
        let store = RecordingStore::default();
        let adapter = FakeAdapter::new(vec![delta("x")]);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let (outcome, events) = run(&store, &adapter, cancel).await;
        assert_eq!(events, vec![ChatEvent::Done]);
        assert_eq!(outcome.status, MessageStatus::Cancelled);
        assert_eq!(outcome.content, "");
    }

    #[tokio::test]
    async fn slow_stream_persists_progress_throttled() {
        let store = RecordingStore::default();
        let pause = Step::Sleep(PERSIST_INTERVAL / 2 + Duration::from_millis(20));
        let mut script = Vec::new();
        for i in 0..6 {
            script.push(delta(&i.to_string()));
            script.push(pause.clone());
        }
        let adapter = FakeAdapter::new(script);
        let (outcome, _) = run(&store, &adapter, CancellationToken::new()).await;
        assert_eq!(outcome.content, "012345");
        let writes = store.writes.lock().unwrap();
        let progress = writes.iter().filter(|w| matches!(w, Write::Progress(_))).count();
        // ~1.6s of streaming at a 500ms throttle: some writes, far fewer than deltas.
        assert!((1..=3).contains(&progress), "progress writes: {progress}");
        assert!(matches!(writes.last(), Some(Write::Final(c, MessageStatus::Done, None, None)) if c == "012345"));
    }

    #[tokio::test]
    async fn final_write_failure_reports_error() {
        let store = RecordingStore { fail_final: true, ..Default::default() };
        let adapter = FakeAdapter::new(vec![delta("hi")]);
        let (_, events) = run(&store, &adapter, CancellationToken::new()).await;
        assert_eq!(events.last(), Some(&ChatEvent::Error { error: AppError::internal("disk full") }));
    }

    // ------------------------------------------------------------ DB tests
    // These use the real repo layer (storage workstream); they pass once repo/* is
    // implemented. Names start with `db_`.

    struct Fixture {
        db: Mutex<Connection>,
        creds: InMemoryCredentialStore,
        model_id: String,
        provider_id: String,
    }

    fn fixture() -> Fixture {
        let conn = crate::db::open(std::path::Path::new(":memory:")).unwrap();
        let provider = repo::provider::create(
            &conn,
            &NewProvider {
                name: "Test".into(),
                protocol: Protocol::OpenAiChat,
                base_url: "http://localhost".into(),
                preset_id: None,
                api_key: None,
                auth_mode: None,
            },
        )
        .unwrap();
        let model = repo::model::add(&conn, &provider.id, "remote-1", "Remote 1").unwrap();
        let creds = InMemoryCredentialStore::new();
        creds.set(&provider.id, "sk-test").unwrap();
        Fixture { db: Mutex::new(conn), creds, model_id: model.id, provider_id: provider.id }
    }

    impl Fixture {
        fn target(&self) -> AppResult<ChatTarget> {
            resolve_target(&self.db.lock().unwrap(), &self.creds, &self.model_id)
        }
        fn new_conversation(&self) -> String {
            repo::conversation::create(&self.db.lock().unwrap(), DEFAULT_TITLE).unwrap().id
        }
        fn send(&self, conv: &str, content: &str) -> PreparedChat {
            let target = self.target().unwrap();
            begin_send(&self.db.lock().unwrap(), conv, &target, content).unwrap()
        }
        fn messages(&self, conv: &str) -> Vec<Message> {
            repo::message::list(&self.db.lock().unwrap(), conv).unwrap()
        }
    }

    #[test]
    fn db_resolve_target_validates_model_provider_and_key() {
        let f = fixture();
        let t = f.target().unwrap();
        assert_eq!(t.config.api_key, "sk-test");
        assert_eq!(t.model.remote_id, "remote-1");

        let conn = f.db.lock().unwrap();
        assert_eq!(resolve_target(&conn, &f.creds, "missing").unwrap_err().kind, ErrorKind::NotFound);
        f.creds.delete(&f.provider_id).unwrap();
        assert_eq!(resolve_target(&conn, &f.creds, &f.model_id).unwrap_err().kind, ErrorKind::Auth);
        f.creds.set(&f.provider_id, "sk-test").unwrap();
        let patch = crate::contract::ProviderPatch { enabled: Some(false), ..Default::default() };
        repo::provider::update(&conn, &f.provider_id, &patch).unwrap();
        assert_eq!(resolve_target(&conn, &f.creds, &f.model_id).unwrap_err().kind, ErrorKind::Invalid);
    }

    #[tokio::test]
    async fn db_send_streams_and_persists_reply() {
        let f = fixture();
        let conv = f.new_conversation();
        let p = f.send(&conv, "  What is Rust, the programming language everyone mentions?  ");

        let msgs = f.messages(&conv);
        assert_eq!(msgs.len(), 2);
        assert_eq!((msgs[0].role, msgs[0].status), (MessageRole::User, MessageStatus::Done));
        assert_eq!((msgs[1].role, msgs[1].status), (MessageRole::Assistant, MessageStatus::Streaming));
        assert_eq!(msgs[1].model_id.as_deref(), Some(f.model_id.as_str()));
        assert_eq!(p.request.messages.len(), 1);
        assert_eq!(p.request.model, "remote-1");

        let title = repo::conversation::get(&f.db.lock().unwrap(), &conv).unwrap().title;
        assert_eq!(title, auto_title("What is Rust, the programming language everyone mentions?").unwrap());

        let adapter = FakeAdapter::new(vec![delta("A "), delta("language."), Step::Chunk(StreamChunk::Usage(usage(5, 2)))]);
        let mut events = Vec::new();
        run_stream(&f.db, &adapter, &p.assistant_message_id, p.request, CancellationToken::new(), |e| events.push(e))
            .await;
        assert_eq!(events.last(), Some(&ChatEvent::Done));

        let reply = repo::message::get(&f.db.lock().unwrap(), &p.assistant_message_id).unwrap();
        assert_eq!(reply.content, "A language.");
        assert_eq!(reply.status, MessageStatus::Done);
        assert_eq!(reply.usage, Some(usage(5, 2)));

        // Second exchange: history includes the reply, title unchanged.
        let p2 = f.send(&conv, "And Go?");
        let roles: Vec<_> = p2.request.messages.iter().map(|m| m.role).collect();
        assert_eq!(roles, vec![MessageRole::User, MessageRole::Assistant, MessageRole::User]);
        assert_eq!(repo::conversation::get(&f.db.lock().unwrap(), &conv).unwrap().title, title);
    }

    #[test]
    fn db_custom_title_is_kept() {
        let f = fixture();
        let conv = repo::conversation::create(&f.db.lock().unwrap(), "My title").unwrap().id;
        f.send(&conv, "hello");
        assert_eq!(repo::conversation::get(&f.db.lock().unwrap(), &conv).unwrap().title, "My title");
    }

    #[test]
    fn db_zh_default_title_is_auto_titled() {
        let f = fixture();
        let conv = repo::conversation::create(&f.db.lock().unwrap(), DEFAULT_TITLE_ZH).unwrap().id;
        f.send(&conv, "  你好，MuseCanvas  ");
        assert_eq!(repo::conversation::get(&f.db.lock().unwrap(), &conv).unwrap().title, "你好，MuseCanvas");
    }

    #[test]
    fn db_send_rejects_empty_and_unknown_conversation() {
        let f = fixture();
        let target = f.target().unwrap();
        let conn = f.db.lock().unwrap();
        assert_eq!(begin_send(&conn, "nope", &target, "hi").unwrap_err().kind, ErrorKind::NotFound);
        let conv = repo::conversation::create(&conn, DEFAULT_TITLE).unwrap().id;
        assert_eq!(begin_send(&conn, &conv, &target, "  ").unwrap_err().kind, ErrorKind::Invalid);
        assert!(repo::message::list(&conn, &conv).unwrap().is_empty());
    }

    #[tokio::test]
    async fn db_error_then_retry_replaces_reply_without_duplicate_user_message() {
        let f = fixture();
        let conv = f.new_conversation();
        let p = f.send(&conv, "hi");
        let failing = FakeAdapter::new(vec![delta("par"), Step::Fail(AppError::new(ErrorKind::Network, "reset"))]);
        run_stream(&f.db, &failing, &p.assistant_message_id, p.request, CancellationToken::new(), |_| {}).await;
        let failed = repo::message::get(&f.db.lock().unwrap(), &p.assistant_message_id).unwrap();
        assert_eq!(failed.status, MessageStatus::Error);
        assert_eq!(failed.error.map(|e| e.kind), Some(ErrorKind::Network));

        let target = f.target().unwrap();
        let r = begin_retry(&f.db.lock().unwrap(), &p.assistant_message_id, &target).unwrap();
        assert_eq!(r.user_message_id, p.user_message_id);
        let msgs = f.messages(&conv);
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].id, p.user_message_id);
        assert_eq!((msgs[1].id.as_str(), msgs[1].status), (r.assistant_message_id.as_str(), MessageStatus::Streaming));
        let contents: Vec<_> = r.request.messages.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(contents, vec!["hi"]);

        let ok = FakeAdapter::new(vec![delta("hello")]);
        run_stream(&f.db, &ok, &r.assistant_message_id, r.request, CancellationToken::new(), |_| {}).await;
        assert_eq!(repo::message::get(&f.db.lock().unwrap(), &r.assistant_message_id).unwrap().status, MessageStatus::Done);
    }

    #[tokio::test]
    async fn db_cancel_marks_cancelled_and_retry_rules() {
        let f = fixture();
        let conv = f.new_conversation();
        let p = f.send(&conv, "hi");
        let slow = FakeAdapter::new(vec![delta("so far"), Step::Sleep(Duration::from_secs(30))]);
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            c2.cancel();
        });
        let mut events = Vec::new();
        run_stream(&f.db, &slow, &p.assistant_message_id, p.request, cancel, |e| events.push(e)).await;
        assert_eq!(events.last(), Some(&ChatEvent::Done));
        let msg = repo::message::get(&f.db.lock().unwrap(), &p.assistant_message_id).unwrap();
        assert_eq!((msg.content.as_str(), msg.status), ("so far", MessageStatus::Cancelled));

        let target = f.target().unwrap();
        let conn = f.db.lock().unwrap();
        // A user message cannot be retried.
        assert_eq!(begin_retry(&conn, &p.user_message_id, &target).unwrap_err().kind, ErrorKind::Invalid);
        let r = begin_retry(&conn, &p.assistant_message_id, &target).unwrap();
        // A streaming (not failed) reply cannot be retried.
        assert_eq!(begin_retry(&conn, &r.assistant_message_id, &target).unwrap_err().kind, ErrorKind::Invalid);
        assert_eq!(begin_retry(&conn, "missing", &target).unwrap_err().kind, ErrorKind::NotFound);
    }
}
