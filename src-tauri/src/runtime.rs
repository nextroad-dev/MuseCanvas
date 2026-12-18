//! Chat runtime: builds the provider request from conversation history, drives the
//! adapter stream, forwards `ChatEvent`s over the request's channel, writes the
//! assistant message (throttled ~500ms, final write on end) and tracks
//! `request_id -> CancellationToken` in `AppState::inflight`.
//!
//! Phase-0 stub; owned by the runtime workstream.
