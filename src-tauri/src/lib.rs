pub mod artifact_preview;
pub mod artifact_spec;
pub mod attachments;
pub mod auth;
pub mod backup;
pub mod citations;
pub mod clock;
pub mod commands;
pub mod compute;
pub mod contract;
pub mod credential;
pub mod db;
pub mod export;
pub mod local_search;
pub mod projects;
pub mod provider;
pub mod repo;
pub mod research;
pub mod runtime;
pub mod style;
pub mod tools;
mod windows_launch;

use contract::CredentialStore;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::Manager;
use tokio_util::sync::CancellationToken;

/// Service name of the Windows Credential Manager entries holding API keys.
pub const CREDENTIAL_SERVICE: &str = "MuseCanvas";

pub struct AppState {
    pub db: Arc<Mutex<rusqlite::Connection>>,
    pub data_dir: PathBuf,
    pub creds: Arc<dyn CredentialStore>,
    pub http: reqwest::Client,
    /// In-flight chat requests: `request_id -> cancel token`.
    pub inflight: Mutex<HashMap<String, CancellationToken>>,
    /// In-flight Codex OAuth login flows: `login_id -> pending state`.
    pub codex_logins: Mutex<HashMap<String, auth::codex::PendingLogin>>,
    /// Per-provider async mutexes serializing OAuth token refreshes.
    pub refresh_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Connected MCP sessions; configuration is never auto-started at app launch.
    pub mcp: Arc<tools::mcp::McpManager>,
    pub tools: Arc<tools::ToolRegistry>,
    pub tool_approvals: Arc<tools::ToolApprovalManager>,
    /// Session-only fallback cache for Codex OAuth sessions without a stable `account_id`.
    pub model_meta_cache: Arc<provider::capabilities::ModelMetaCache>,
    /// Replaceable device clock supplying dynamic local date/time per chat request.
    pub clock: Arc<dyn clock::Clock>,
    /// Platform headless WebView backend powering `web.browse` and `web.fetch` fallback.
    pub browser: Option<Arc<dyn tools::web_browser::BrowserBackend>>,
}

impl AppState {
    /// Minimal state used by isolated command tests; production state uses
    /// `new_with_data_dir` so built-in tools are registered.
    pub fn new(conn: rusqlite::Connection, creds: Arc<dyn CredentialStore>) -> Self {
        Self::build(conn, creds, PathBuf::new(), false)
            .expect("empty test tool registry must be valid")
    }

    pub fn new_with_data_dir(
        conn: rusqlite::Connection,
        creds: Arc<dyn CredentialStore>,
        data_dir: PathBuf,
    ) -> crate::contract::AppResult<Self> {
        Self::build(conn, creds, data_dir, true)
    }

    pub fn with_clock(mut self, clock: Arc<dyn clock::Clock>) -> Self {
        self.clock = clock;
        self
    }

    pub fn with_browser(mut self, browser: Arc<dyn tools::web_browser::BrowserBackend>) -> Self {
        self.browser = Some(browser);
        self
    }

    fn build(
        conn: rusqlite::Connection,
        creds: Arc<dyn CredentialStore>,
        data_dir: PathBuf,
        register_builtins: bool,
    ) -> crate::contract::AppResult<Self> {
        repo::settings::ensure_artifact_migrated(&conn)?;
        repo::search::ensure_legacy_migrated(&conn, creds.as_ref())?;
        research::pause_active_runs_for_restart(&conn)?;
        repo::task_progress::mark_running_interrupted_on_restart(&conn)?;
        crate::runtime::recover_interrupted_messages(&conn)?;
        if register_builtins && !data_dir.as_os_str().is_empty() {
            let _ = attachments::store::sweep_orphan_temps(&data_dir);
            let cutoff = repo::now_ms().saturating_sub(24 * 60 * 60 * 1000);
            if let Ok(orphan_paths) = repo::asset::purge_unconfirmed_orphans(&conn, cutoff) {
                for rel in orphan_paths {
                    let _ = attachments::store::delete_object_if_present(&data_dir, &rel);
                }
            }
        }
        let db = Arc::new(Mutex::new(conn));
        let tools = Arc::new(tools::ToolRegistry::new());
        let mcp = Arc::new(tools::mcp::McpManager::new(tools.clone(), creds.clone()));
        if register_builtins {
            tools::artifact::register(&tools, db.clone(), data_dir.clone())?;
            tools::attachment::register(&tools, db.clone(), data_dir.clone())?;
            tools::conversation::register(&tools, db.clone(), data_dir.clone())?;
            tools::web_search::register_unpinned(&tools)?;
            tools::web_fetch::register(&tools)?;
            tools::web_browser::register_unpinned(&tools)?;
            tools::memory::register(&tools, db.clone())?;
            tools::task_progress::register(&tools, db.clone())?;
            if compute::platform_compute_status().available {
                tools::python::register(&tools)?;
            }
        }
        Ok(Self {
            db,
            data_dir,
            creds,
            http: reqwest::Client::new(),
            inflight: Mutex::new(HashMap::new()),
            codex_logins: Mutex::new(HashMap::new()),
            refresh_locks: Mutex::new(HashMap::new()),
            mcp,
            tools,
            tool_approvals: Arc::new(tools::ToolApprovalManager::new()),
            model_meta_cache: Arc::new(provider::capabilities::ModelMetaCache::new()),
            clock: Arc::new(clock::SystemClock),
            browser: None,
        })
    }
}

/// Reports the schema version so the frontend can confirm the database is ready.
#[tauri::command]
fn db_status(state: tauri::State<'_, AppState>) -> Result<i64, String> {
    db_status_impl(&state)
}

fn db_status_impl(state: &AppState) -> Result<i64, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    db::schema_version(&conn).map_err(|e| e.to_string())
}

pub fn run() {
    if let Err(message) = windows_launch::check_launch_environment() {
        windows_launch::report_fatal_startup_error("MuseCanvas 无法启动", &message);
        std::process::exit(1);
    }

    if let Err(err) = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .register_uri_scheme_protocol(artifact_preview::ARTIFACT_PREVIEW_SCHEME, |_ctx, request| {
            artifact_preview::respond(&request)
        })
        .setup(|app| {
            #[cfg(debug_assertions)]
            let dir = std::env::var_os("MUSECANVAS_DATA_DIR")
                .map(PathBuf::from)
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(app.path().app_data_dir()?);
            #[cfg(not(debug_assertions))]
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            if let Ok(resource_dir) = app.path().resource_dir() {
                compute::set_resource_dir(resource_dir);
            }
            compute::set_cache_dir(dir.join("wasm-cache"));
            let conn = db::open(&dir.join("musecanvas.db"))?;
            let creds = Arc::new(credential::KeyringCredentialStore::new(CREDENTIAL_SERVICE));
            let browser_backend = Arc::new(tools::web_browser::TauriWebviewBrowserBackend::new(
                app.handle().clone(),
                dir.join("browser_sandbox"),
            ));
            app.manage(
                AppState::new_with_data_dir(conn, creds, dir)?.with_browser(browser_backend),
            );
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            db_status,
            commands::conversation::conversation_list,
            commands::conversation::conversation_create,
            commands::conversation::conversation_configure,
            commands::conversation::conversation_set_tool_approval_policy,
            commands::conversation::conversation_set_web_search_enabled,
            commands::conversation::conversation_set_archived,
            commands::conversation::conversation_rename,
            commands::conversation::conversation_delete,
            commands::conversation::message_list,
            commands::conversation::message_list_page,
            commands::conversation::message_list_around,
            commands::project::project_list,
            commands::project::project_get,
            commands::project::project_create,
            commands::project::project_update_icon,
            commands::project::project_rename,
            commands::project::project_update_description,
            commands::project::project_set_archived,
            commands::project::project_update_style_override,
            commands::project::project_delete_impact,
            commands::project::project_delete,
            commands::project::project_update_instructions,
            commands::project::project_list_instruction_revisions,
            commands::project::project_move_conversation,
            commands::project::project_list_assets,
            commands::project::project_attach_asset,
            commands::project::project_detach_asset,
            commands::project::project_set_asset_selected,
            commands::library::library_search_capability,
            commands::library::library_search,
            commands::library::library_search_cancel,
            commands::library::library_search_rebuild,
            commands::library::library_list_artifacts,
            commands::library::library_copy_artifact,
            commands::artifact::artifact_list,
            commands::artifact::artifact_read,
            commands::artifact::artifact_history,
            commands::artifact::artifact_create,
            commands::artifact::artifact_update,
            commands::artifact::artifact_revert,
            commands::artifact::artifact_diff,
            commands::artifact::artifact_locate_target,
            commands::artifact::artifact_proposal_list,
            commands::artifact::artifact_proposal_create,
            commands::artifact::artifact_proposal_apply,
            commands::artifact::artifact_proposal_reject,
            commands::artifact::artifact_export,
            commands::artifact::artifact_export_png,
            commands::artifact::artifact_export_pdf,
            commands::artifact::artifact_pick_export_path,
            commands::attachment::attachment_import,
            commands::attachment::attachment_import_bytes,
            commands::attachment::attachment_cancel_parse,
            commands::attachment::attachment_preview,
            commands::attachment::attachment_extract_slice,
            commands::attachment::attachment_build_send_preview,
            commands::attachment::attachment_list_project,
            commands::attachment::attachment_attach_project,
            commands::attachment::attachment_detach_project,
            commands::attachment::attachment_reference_impact,
            commands::attachment::attachment_delete_if_unreferenced,
            commands::attachment::attachment_render_pdf_page_image,
            commands::attachment::attachment_build_citation,
            commands::provider::provider_list,
            commands::provider::provider_create,
            commands::provider::provider_update,
            commands::provider::provider_delete,
            commands::provider::provider_set_key,
            commands::provider::provider_clear_key,
            commands::provider::provider_fetch_models,
            commands::provider::provider_sync_status,
            commands::provider::model_list,
            commands::provider::model_add,
            commands::provider::model_delete,
            commands::provider::model_capabilities,
            commands::provider::model_probe,
            commands::research::research_run_create,
            commands::research::research_run_get,
            commands::research::research_run_list,
            commands::research::research_run_confirm,
            commands::research::research_run_advance,
            commands::research::research_run_update_budget,
            commands::research::research_run_resume_confirm,
            commands::research::research_run_cancel,
            commands::research::research_run_reject,
            commands::research::research_run_execute,
            commands::research::sources_for_message,
            commands::research::sources_for_messages,
            commands::research::sources_for_artifact_version,
            commands::research::sources_export_manifest,
            commands::research::manual_search_with_snapshot,
            commands::provider::capability_catalog_status,
            commands::provider::capability_catalog_sync,
            commands::backup::backup_pick_export_path,
            commands::backup::backup_pick_restore_path,
            commands::backup::backup_export,
            commands::backup::backup_inspect_archive,
            commands::backup::backup_restore_confirm,
            commands::chat::chat_send,
            commands::chat::chat_retry,
            commands::chat::chat_rollback,
            commands::chat::chat_edit_resend,
            commands::chat::chat_cancel,
            commands::component_chat::component_ask,
            commands::component_chat::component_history,
            commands::chat::chat_approve_tool,
            commands::chat::chat_tool_availability,
            commands::tools::agent_tool_list,
            commands::mcp::mcp_server_list,
            commands::mcp::mcp_server_save,
            commands::mcp::mcp_server_remove,
            commands::mcp::mcp_server_connect,
            commands::mcp::mcp_server_disconnect,
            commands::mcp::mcp_server_set_credential,
            commands::mcp::mcp_server_clear_credential,
            commands::web_search::search_provider_list,
            commands::web_search::search_provider_create,
            commands::web_search::search_provider_update,
            commands::web_search::search_provider_delete,
            commands::web_search::search_provider_set_key,
            commands::web_search::search_provider_clear_key,
            commands::web_search::search_provider_test_preview,
            commands::web_search::search_provider_test,
            commands::web_search::web_search_cancel,
            commands::web_search::web_search_execute,
            commands::web_fetch::fetch_overview_get,
            commands::web_fetch::fetch_pipeline_update,
            commands::web_fetch::fetch_provider_create,
            commands::web_fetch::fetch_provider_update,
            commands::web_fetch::fetch_provider_set_key,
            commands::web_fetch::fetch_provider_clear_key,
            commands::web_fetch::fetch_provider_delete,
            commands::web_fetch::fetch_provider_test_preview,
            commands::web_fetch::fetch_provider_test,
            commands::web_fetch::fetch_reused_test_preview,
            commands::web_fetch::fetch_reused_test,
            commands::settings::settings_get,
            commands::settings::settings_set,
            commands::settings::settings_get_all,
            commands::settings::runtime_preferences_get,
            commands::settings::runtime_preferences_update,
            commands::style::style_pack_list,
            commands::style::style_pack_create,
            commands::style::style_pack_update,
            commands::style::style_pack_delete_impact,
            commands::style::style_pack_delete,
            commands::codex::open_external_url,
            commands::codex::codex_login_start,
            commands::codex::codex_login_status,
            commands::codex::codex_login_complete_url,
            commands::codex::codex_login_cancel,
            commands::codex::codex_logout,
            commands::artifact_preview::artifact_preview_register,
            commands::artifact_preview::artifact_preview_release,
            commands::memory::smart_settings,
            commands::memory::memory_changes,
            commands::memory::memory_undo,
            commands::memory::memory_list,
            commands::memory::memory_create,
            commands::memory::memory_update,
            commands::memory::memory_delete,
            commands::memory::memory_clear_all,
            commands::memory::memory_proposal_list,
            commands::memory::memory_proposal_confirm,
            commands::memory::memory_proposal_reject,
            commands::task_progress::task_progress_list,
            commands::task_progress::task_progress_cancel,
            commands::task_progress::task_progress_prepare_resume,
            commands::task_progress::task_progress_dismiss,
            commands::attachment::attachment_list_conversation,
            commands::attachment::attachment_revoke_conversation,
            commands::attachment::attachment_pick_files,
            commands::tools::compute_platform_status,
        ])
        .run(tauri::generate_context!())
    {
        let message = windows_launch::format_startup_error_message(&err.to_string());
        windows_launch::report_fatal_startup_error("MuseCanvas 启动失败", &message);
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::InMemoryCredentialStore;
    use crate::tools::web_browser::{BrowserBackend, BrowserLoadRequest, BrowserRenderedPage};
    use crate::contract::AppResult;
    use async_trait::async_trait;

    struct StubBrowser;

    #[async_trait]
    impl BrowserBackend for StubBrowser {
        async fn load_page(
            &self,
            _request: BrowserLoadRequest,
            _cancel: CancellationToken,
        ) -> AppResult<BrowserRenderedPage> {
            unreachable!("test browser is never invoked")
        }
    }

    #[test]
    fn with_clock_and_with_browser_replace_state_dependencies() {
        let state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        assert!(state.browser.is_none());
        let fixed = Arc::new(clock::FixedClock::new(
            clock::LocalDateTimeSnapshot::from_parts(
                2026,
                12,
                22,
                9,
                30,
                0,
                8 * 3600,
                Some("Asia/Shanghai".into()),
            ),
        ));
        let state = state
            .with_clock(fixed.clone())
            .with_browser(Arc::new(StubBrowser));
        assert!(state.browser.is_some());
        assert_eq!(state.clock.now().time, "09:30:00");
        assert_eq!(state.clock.now().date, "2026-12-22");
    }

    #[test]
    fn db_status_impl_reports_schema_version_and_lock_poisoning() {
        let state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        let version = db_status_impl(&state).expect("schema version");
        assert!(version > 0);

        let db = state.db.clone();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = db.lock().unwrap();
            panic!("poison db lock");
        }));
        assert!(db_status_impl(&state).is_err());
    }

    #[test]
    fn new_with_data_dir_registers_builtins_and_purges_orphan_blobs() {
        let dir = std::env::temp_dir().join(format!(
            "musecanvas-lib-state-{}",
            repo::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = repo::test_conn();
        let stored = attachments::store::store_bytes(
            &dir,
            b"orphan-unconfirmed",
            attachments::sniff::AssetKind::Text,
        )
        .unwrap();
        let asset = repo::asset::upsert_by_sha256(
            &conn,
            repo::asset::UpsertAssetInput {
                sha256: &stored.sha256,
                original_name: "orphan.txt",
                kind: contract::AssetKind::Text,
                mime: "text/plain",
                size_bytes: 18,
                relative_path: &stored.relative_path,
                parse_status: contract::AssetParseStatus::Parsed,
                parse_error: None,
                meta: None,
                confirmed: false,
            },
        )
        .unwrap();
        conn.execute(
            "UPDATE assets SET updated_at = 0 WHERE id = ?1",
            [&asset.id],
        )
        .unwrap();
        let blob_path = dir.join(&stored.relative_path);
        assert!(blob_path.is_file());

        let state = AppState::new_with_data_dir(
            conn,
            Arc::new(InMemoryCredentialStore::new()),
            dir.clone(),
        )
        .unwrap();
        assert!(!blob_path.exists(), "orphan blob should be removed at startup");
        assert!(state
            .tools
            .list()
            .unwrap()
            .iter()
            .any(|tool| tool.name == "artifact.create"));
        assert!(state.tools.list().unwrap().iter().any(|tool| tool.name == "web.search"));
        assert!(db_status_impl(&state).unwrap() > 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
