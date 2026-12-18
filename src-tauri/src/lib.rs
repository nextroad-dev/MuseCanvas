pub mod auth;
pub mod commands;
pub mod contract;
pub mod credential;
pub mod db;
pub mod provider;
pub mod repo;
pub mod runtime;

use contract::CredentialStore;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tauri::Manager;
use tokio_util::sync::CancellationToken;

/// Service name of the Windows Credential Manager entries holding API keys.
pub const CREDENTIAL_SERVICE: &str = "MuseCanvas";

pub struct AppState {
    pub db: Mutex<rusqlite::Connection>,
    pub creds: Arc<dyn CredentialStore>,
    pub http: reqwest::Client,
    /// In-flight chat requests: `request_id -> cancel token`.
    pub inflight: Mutex<HashMap<String, CancellationToken>>,
    /// In-flight Codex OAuth login flows: `login_id -> pending state`.
    pub codex_logins: Mutex<HashMap<String, auth::codex::PendingLogin>>,
    /// Per-provider async mutexes serializing OAuth token refreshes.
    pub refresh_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl AppState {
    pub fn new(conn: rusqlite::Connection, creds: Arc<dyn CredentialStore>) -> Self {
        Self {
            db: Mutex::new(conn),
            creds,
            http: reqwest::Client::new(),
            inflight: Mutex::new(HashMap::new()),
            codex_logins: Mutex::new(HashMap::new()),
            refresh_locks: Mutex::new(HashMap::new()),
        }
    }
}

/// Reports the schema version so the frontend can confirm the database is ready.
#[tauri::command]
fn db_status(state: tauri::State<'_, AppState>) -> Result<i64, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    db::schema_version(&conn).map_err(|e| e.to_string())
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let conn = db::open(&dir.join("musecanvas.db"))?;
            let creds = Arc::new(credential::KeyringCredentialStore::new(CREDENTIAL_SERVICE));
            app.manage(AppState::new(conn, creds));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            db_status,
            commands::conversation::conversation_list,
            commands::conversation::conversation_create,
            commands::conversation::conversation_rename,
            commands::conversation::conversation_delete,
            commands::conversation::message_list,
            commands::provider::provider_list,
            commands::provider::provider_create,
            commands::provider::provider_update,
            commands::provider::provider_delete,
            commands::provider::provider_set_key,
            commands::provider::provider_clear_key,
            commands::provider::provider_fetch_models,
            commands::provider::model_list,
            commands::provider::model_add,
            commands::provider::model_delete,
            commands::chat::chat_send,
            commands::chat::chat_retry,
            commands::chat::chat_cancel,
            commands::settings::settings_get,
            commands::settings::settings_set,
            commands::settings::settings_get_all,
            commands::codex::open_external_url,
            commands::codex::codex_login_start,
            commands::codex::codex_login_status,
            commands::codex::codex_login_complete_url,
            commands::codex::codex_login_cancel,
            commands::codex::codex_logout,
        ])
        .run(tauri::generate_context!())
        .expect("error while running MuseCanvas");
}
