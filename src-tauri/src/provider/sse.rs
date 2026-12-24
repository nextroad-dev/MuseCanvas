//! Minimal Server-Sent Events parser and the streaming loop shared by all adapters.
//!
//! The parser works on raw bytes so events (and multi-byte UTF-8 sequences) may be
//! split across network chunks arbitrarily. It accepts `\n`, `\r\n` and `\r` line
//! endings, joins multi-line `data:` fields with `\n`, and ignores comments.

use super::http::network_error;
use super::StreamChunk;
use crate::contract::{AppError, AppResult, ErrorKind};
use futures_util::stream::{self, BoxStream, Stream, StreamExt};
use std::collections::VecDeque;
use std::pin::Pin;
use std::time::Duration;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    /// Value of the `event:` field, if any.
    pub event: Option<String>,
    /// All `data:` lines joined with `\n`.
    pub data: String,
}

#[derive(Debug, Default)]
pub struct SseParser {
    line: Vec<u8>,
    /// The previous byte was `\r`; a directly following `\n` belongs to the same line ending.
    skip_lf: bool,
    event: Option<String>,
    data: Option<String>,
}

impl SseParser {
    /// Feeds bytes and returns every event completed by them.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        let mut out = Vec::new();
        for &b in bytes {
            if std::mem::take(&mut self.skip_lf) && b == b'\n' {
                continue;
            }
            match b {
                b'\n' => self.end_line(&mut out),
                b'\r' => {
                    self.skip_lf = true;
                    self.end_line(&mut out);
                }
                _ => self.line.push(b),
            }
        }
        out
    }

    /// Flushes a trailing event that was not terminated by a blank line (end of body).
    pub fn finish(&mut self) -> Option<SseEvent> {
        let mut out = Vec::new();
        if !self.line.is_empty() {
            self.end_line(&mut out);
        }
        out.pop().or_else(|| self.take_event())
    }

    fn end_line(&mut self, out: &mut Vec<SseEvent>) {
        let raw = std::mem::take(&mut self.line);
        let line = String::from_utf8_lossy(&raw);
        if line.is_empty() {
            if let Some(ev) = self.take_event() {
                out.push(ev);
            }
            return;
        }
        if line.starts_with(':') {
            return;
        }
        let (field, value) = match line.find(':') {
            Some(i) => {
                let v = &line[i + 1..];
                (&line[..i], v.strip_prefix(' ').unwrap_or(v))
            }
            None => (&line[..], ""),
        };
        match field {
            "event" => self.event = Some(value.to_owned()),
            "data" => match &mut self.data {
                Some(d) => {
                    d.push('\n');
                    d.push_str(value);
                }
                None => self.data = Some(value.to_owned()),
            },
            _ => {}
        }
    }

    fn take_event(&mut self) -> Option<SseEvent> {
        let event = self.event.take();
        // Per the SSE spec an event without data is not dispatched.
        let data = self.data.take()?;
        Some(SseEvent { event, data })
    }
}

/// Result of handling one SSE event.
#[derive(Debug, Default)]
pub struct Flow {
    pub chunks: Vec<StreamChunk>,
    /// The protocol signalled the end of the response (`[DONE]`, `message_stop`).
    pub done: bool,
}

impl Flow {
    pub fn chunk(chunk: StreamChunk) -> Self {
        Self {
            chunks: vec![chunk],
            done: false,
        }
    }
    pub fn done() -> Self {
        Self {
            chunks: Vec::new(),
            done: true,
        }
    }
}

/// Protocol-specific interpretation of SSE events.
pub trait SseHandler: Send + 'static {
    /// An `Err` is yielded as the stream's last item.
    fn on_event(&mut self, ev: SseEvent) -> AppResult<Flow>;
    /// Some protocols signal completion in a final data event rather than a
    /// standalone terminator. EOF is successful only after that explicit signal.
    fn completed_at_eof(&self) -> bool {
        false
    }
    /// Called once when the response ends normally after a completion signal; not on
    /// errors or cancellation. Typically yields the accumulated usage.
    fn on_end(&mut self) -> Vec<StreamChunk>;
}

type ByteStream = Pin<Box<dyn Stream<Item = reqwest::Result<Vec<u8>>> + Send>>;

struct State<H> {
    body: ByteStream,
    parser: SseParser,
    pending: VecDeque<AppResult<StreamChunk>>,
    handler: H,
    cancel: CancellationToken,
    finished: bool,
    idle_timeout: Duration,
    idle_deadline: Instant,
    total_deadline: Instant,
}

impl<H: SseHandler> State<H> {
    /// Returns `true` when no further events should be processed.
    fn dispatch(&mut self, ev: SseEvent) -> bool {
        if self.finished {
            return true;
        }
        match self.handler.on_event(ev) {
            Ok(flow) => {
                self.pending.extend(flow.chunks.into_iter().map(Ok));
                if flow.done {
                    self.end();
                }
                flow.done
            }
            Err(e) => {
                self.pending.push_back(Err(e));
                self.finished = true;
                true
            }
        }
    }

    fn end(&mut self) {
        if !self.finished {
            self.finished = true;
            self.pending
                .extend(self.handler.on_end().into_iter().map(Ok));
        }
    }
}

/// Turns an SSE HTTP response into a chunk stream. The stream ends without an error
/// item as soon as `cancel` fires; dropping it drops the connection.
pub fn sse_stream<H: SseHandler>(
    resp: reqwest::Response,
    cancel: CancellationToken,
    handler: H,
) -> BoxStream<'static, AppResult<StreamChunk>> {
    let body: ByteStream = Box::pin(resp.bytes_stream().map(|r| r.map(|b| b.to_vec())));
    stream_body(
        body,
        cancel,
        handler,
        super::STREAM_IDLE_TIMEOUT,
        super::STREAM_TOTAL_TIMEOUT,
    )
}

fn stream_body<H: SseHandler>(
    body: ByteStream,
    cancel: CancellationToken,
    handler: H,
    idle_timeout: Duration,
    total_timeout: Duration,
) -> BoxStream<'static, AppResult<StreamChunk>> {
    let now = Instant::now();
    let state = State {
        body,
        parser: SseParser::default(),
        pending: VecDeque::new(),
        handler,
        cancel,
        finished: false,
        idle_timeout,
        idle_deadline: now + idle_timeout,
        total_deadline: now + total_timeout,
    };
    stream::unfold(state, |mut st| async move {
        loop {
            if st.cancel.is_cancelled() {
                return None;
            }
            if let Some(item) = st.pending.pop_front() {
                return Some((item, st));
            }
            if st.finished {
                return None;
            }
            let next = tokio::select! {
                biased;
                _ = st.cancel.cancelled() => return None,
                _ = tokio::time::sleep_until(st.total_deadline) => {
                    st.pending.push_back(Err(AppError::new(ErrorKind::Network, "provider stream exceeded its total time budget")));
                    st.finished = true;
                    continue;
                },
                _ = tokio::time::sleep_until(st.idle_deadline) => {
                    st.pending.push_back(Err(AppError::new(ErrorKind::Network, "provider stream timed out waiting for data")));
                    st.finished = true;
                    continue;
                },
                next = st.body.next() => next,
            };
            match next {
                Some(Ok(bytes)) => {
                    if !bytes.is_empty() {
                        st.idle_deadline = Instant::now() + st.idle_timeout;
                    }
                    for ev in st.parser.push(&bytes) {
                        if st.dispatch(ev) {
                            break;
                        }
                    }
                }
                Some(Err(e)) => {
                    st.pending.push_back(Err(network_error(&e)));
                    st.finished = true;
                }
                None => {
                    if let Some(ev) = st.parser.finish() {
                        st.dispatch(ev);
                    }
                    if !st.finished {
                        if st.handler.completed_at_eof() {
                            st.end();
                        } else {
                            st.pending.push_back(Err(AppError::new(
                                ErrorKind::Provider,
                                "provider stream ended before its completion marker",
                            )));
                            st.finished = true;
                        }
                    }
                }
            }
        }
    })
    .boxed()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(event: Option<&str>, data: &str) -> SseEvent {
        SseEvent {
            event: event.map(str::to_owned),
            data: data.to_owned(),
        }
    }

    #[test]
    fn parses_basic_events_and_comments() {
        let mut p = SseParser::default();
        let out =
            p.push(b": comment\n\nevent: ping\ndata: {}\n\ndata:no-space\nid: 1\nretry: 5\n\n");
        assert_eq!(out, vec![ev(Some("ping"), "{}"), ev(None, "no-space")]);
    }

    #[test]
    fn joins_multiline_data() {
        let mut p = SseParser::default();
        let out = p.push(b"data: line1\ndata: line2\ndata\n\n");
        assert_eq!(out, vec![ev(None, "line1\nline2\n")]);
    }

    #[test]
    fn handles_crlf_and_cr_line_endings() {
        let mut p = SseParser::default();
        let out = p.push(b"event: a\r\ndata: 1\r\n\r\nevent: b\rdata: 2\r\r");
        assert_eq!(out, vec![ev(Some("a"), "1"), ev(Some("b"), "2")]);
    }

    #[test]
    fn byte_by_byte_feeding_matches_whole_input() {
        let input = "event: x\r\ndata: héllo 世界\r\n\r\ndata: [DONE]\n\n".as_bytes();
        let mut p = SseParser::default();
        let out: Vec<_> = input
            .iter()
            .flat_map(|b| p.push(std::slice::from_ref(b)))
            .collect();
        assert_eq!(out, vec![ev(Some("x"), "héllo 世界"), ev(None, "[DONE]")]);
    }

    #[test]
    fn crlf_split_across_chunks_is_one_line_ending() {
        let mut p = SseParser::default();
        let mut out = p.push(b"data: a\r");
        out.extend(p.push(b"\n\r"));
        out.extend(p.push(b"\ndata: b\n\n"));
        assert_eq!(out, vec![ev(None, "a"), ev(None, "b")]);
    }

    #[test]
    fn event_without_data_is_not_dispatched() {
        let mut p = SseParser::default();
        assert!(p.push(b"event: lonely\n\n").is_empty());
        // the event name does not leak into the next event
        assert_eq!(p.push(b"data: x\n\n"), vec![ev(None, "x")]);
    }

    #[test]
    fn finish_flushes_unterminated_event() {
        let mut p = SseParser::default();
        assert!(p.push(b"data: tail").is_empty());
        assert_eq!(p.finish(), Some(ev(None, "tail")));
        assert_eq!(p.finish(), None);
    }

    struct DoneHandler;

    impl SseHandler for DoneHandler {
        fn on_event(&mut self, _ev: SseEvent) -> AppResult<Flow> {
            Ok(Flow::done())
        }

        fn on_end(&mut self) -> Vec<StreamChunk> {
            Vec::new()
        }
    }

    struct RecordingHandler {
        seen: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl SseHandler for RecordingHandler {
        fn on_event(&mut self, ev: SseEvent) -> AppResult<Flow> {
            self.seen.lock().unwrap().push(ev.data);
            Ok(Flow::default())
        }

        fn on_end(&mut self) -> Vec<StreamChunk> {
            Vec::new()
        }
    }

    fn raw_sse_response(body: &[u8]) -> String {
        let mut response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        response.extend_from_slice(body);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(&response);
                let _ = stream.flush();
            }
        });
        format!("http://{addr}/")
    }

    #[test]
    fn dispatch_returns_true_after_finished_and_end_is_idempotent() {
        let body: ByteStream = Box::pin(stream::empty::<reqwest::Result<Vec<u8>>>());
        let mut state = State {
            body,
            parser: SseParser::default(),
            pending: VecDeque::new(),
            handler: DoneHandler,
            cancel: CancellationToken::new(),
            finished: false,
            idle_timeout: super::super::STREAM_IDLE_TIMEOUT,
            idle_deadline: Instant::now() + super::super::STREAM_IDLE_TIMEOUT,
            total_deadline: Instant::now() + super::super::STREAM_TOTAL_TIMEOUT,
        };
        assert!(state.dispatch(ev(None, "first")));
        assert!(state.finished);
        assert!(state.dispatch(ev(None, "second")));
        state.end();
        assert!(state.pending.is_empty());
    }

    #[tokio::test]
    async fn sse_stream_processes_trailing_event_at_eof() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let url = raw_sse_response(b"data: tail");
        let resp = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(url)
            .send()
            .await
            .unwrap();
        let chunks = sse_stream(
            resp,
            CancellationToken::new(),
            RecordingHandler { seen: seen.clone() },
        )
        .collect::<Vec<_>>()
        .await;
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].as_ref().unwrap_err().kind, ErrorKind::Provider);
        assert!(chunks[0].as_ref().unwrap_err().message.contains("completion marker"));
        assert_eq!(*seen.lock().unwrap(), vec!["tail".to_owned()]);
    }

    #[tokio::test]
    async fn sse_stream_returns_empty_when_cancelled_before_poll() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let url = raw_sse_response(b"data: ignored\n\n");
        let resp = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(url)
            .send()
            .await
            .unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();
        let chunks = sse_stream(resp, cancel, RecordingHandler { seen: seen.clone() })
            .collect::<Vec<_>>()
            .await;
        assert!(chunks.is_empty());
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn missing_completion_marker_never_flushes_end_chunks() {
        struct Handler;
        impl SseHandler for Handler {
            fn on_event(&mut self, event: SseEvent) -> AppResult<Flow> {
                Ok(Flow::chunk(StreamChunk::Delta(event.data)))
            }
            fn on_end(&mut self) -> Vec<StreamChunk> {
                vec![StreamChunk::TurnComplete(super::super::TurnFinishReason::ToolCalls)]
            }
        }
        let body: ByteStream = Box::pin(stream::iter(vec![Ok(b"data: partial\n\n".to_vec())]));
        let chunks = stream_body(body, CancellationToken::new(), Handler, Duration::from_secs(1), Duration::from_secs(2))
            .collect::<Vec<_>>().await;
        assert_eq!(chunks.len(), 2);
        assert!(matches!(&chunks[0], Ok(StreamChunk::Delta(text)) if text == "partial"));
        assert_eq!(chunks[1].as_ref().unwrap_err().kind, ErrorKind::Provider);
    }

    #[tokio::test]
    async fn trailing_explicit_marker_completes_successfully() {
        let body: ByteStream = Box::pin(stream::iter(vec![Ok(b"data: done".to_vec())]));
        let chunks = stream_body(body, CancellationToken::new(), DoneHandler, Duration::from_secs(1), Duration::from_secs(2))
            .collect::<Vec<_>>().await;
        assert!(chunks.is_empty());
    }

    #[tokio::test]
    async fn idle_stream_returns_one_timeout_and_ends() {
        let body: ByteStream = Box::pin(stream::pending());
        let chunks = stream_body(body, CancellationToken::new(), DoneHandler, Duration::from_millis(5), Duration::from_secs(1))
            .collect::<Vec<_>>().await;
        assert_eq!(chunks.len(), 1);
        let error = chunks[0].as_ref().unwrap_err();
        assert_eq!(error.kind, ErrorKind::Network);
        assert!(error.message.contains("waiting for data"));
    }

    #[tokio::test]
    async fn heartbeat_data_does_not_reset_total_budget() {
        let body: ByteStream = Box::pin(stream::unfold((), |_| async {
            tokio::time::sleep(Duration::from_millis(2)).await;
            Some((Ok(b": heartbeat\n\n".to_vec()), ()))
        }));
        let chunks = stream_body(body, CancellationToken::new(), DoneHandler, Duration::from_secs(1), Duration::from_millis(10))
            .collect::<Vec<_>>().await;
        assert_eq!(chunks.len(), 1);
        let error = chunks[0].as_ref().unwrap_err();
        assert_eq!(error.kind, ErrorKind::Network);
        assert!(error.message.contains("total time budget"));
    }

    #[tokio::test]
    async fn sse_stream_maps_body_transport_errors_to_network() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let partial = b"data: {\"ok\":true}\n\n";
        let mut response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 500\r\nConnection: close\r\n\r\n"
        )
        .into_bytes();
        response.extend_from_slice(partial);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(&response);
                let _ = stream.flush();
            }
        });
        let resp = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!("http://{addr}/"))
            .send()
            .await
            .unwrap();
        let chunks = sse_stream(
            resp,
            CancellationToken::new(),
            RecordingHandler { seen: seen.clone() },
        )
        .collect::<Vec<_>>()
        .await;
        let errors: Vec<_> = chunks.iter().filter_map(|c| c.as_ref().err()).collect();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].kind, crate::contract::ErrorKind::Network);
    }
}
