//! Tauri commands. Every command returns `AppResult<T>`; the frontend receives
//! `AppError { kind, message }` as the rejection value. Arguments arrive camelCase
//! from JS (`conversationId`) and are snake_case here.

pub mod artifact;
pub mod artifact_preview;
pub mod webapp;
pub mod attachment;
pub mod backup;
pub mod chat;
pub mod component_chat;
pub mod codex;
pub mod conversation;
pub mod library;
pub mod mcp;
pub mod memory;
pub mod project;
pub mod provider;
pub mod research;
pub mod settings;
pub mod style;
pub mod task_progress;
pub mod tools;
pub mod web_fetch;
pub mod web_search;
pub mod window;
pub mod workspace_b;
pub mod workspace_c;
pub mod workspace_d;
pub mod workspace_f;
pub mod image;
pub mod sheet;
pub mod slides;
pub mod sync;
