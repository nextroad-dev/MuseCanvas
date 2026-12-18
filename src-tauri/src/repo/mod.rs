//! Repository layer: plain functions over a borrowed `rusqlite::Connection`.
//!
//! Every function returns [`AppResult`](crate::contract::AppResult); missing rows map to
//! `NotFound` (via `From<rusqlite::Error>`). Ids come from [`new_id`], timestamps from [`now_ms`].

pub mod conversation;
pub mod message;
pub mod model;
pub mod provider;

/// New UUID v7 string id.
pub fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// Current time as unix milliseconds.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
