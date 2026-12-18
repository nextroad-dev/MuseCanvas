//! Tauri commands. Every command returns `AppResult<T>`; the frontend receives
//! `AppError { kind, message }` as the rejection value. Arguments arrive camelCase
//! from JS (`conversationId`) and are snake_case here.

pub mod chat;
pub mod codex;
pub mod conversation;
pub mod provider;
pub mod settings;
