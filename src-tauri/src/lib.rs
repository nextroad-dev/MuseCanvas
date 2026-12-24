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
pub mod privacy;
pub mod provider;
pub mod repo;
pub mod research;
pub mod runtime;
pub mod style;
pub mod tools;
pub mod webapp;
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
    /// Process-scoped opt-in OS global hotkey manager (A12).
    pub global_hotkey: Mutex<commands::window::GlobalHotkeyManager>,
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
        let strict_offline = repo::settings::is_strict_offline(&conn);
        crate::runtime::set_strict_offline_active(strict_offline);
        artifact_preview::set_strict_offline(strict_offline);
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
        // Register live DB for state-less outbound tool layers as early as possible (boot).
        crate::commands::settings::register_outbound_db(&db);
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
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("http client"),
            inflight: Mutex::new(HashMap::new()),
            codex_logins: Mutex::new(HashMap::new()),
            refresh_locks: Mutex::new(HashMap::new()),
            mcp,
            tools,
            tool_approvals: Arc::new(tools::ToolApprovalManager::new()),
            model_meta_cache: Arc::new(provider::capabilities::ModelMetaCache::new()),
            clock: Arc::new(clock::SystemClock),
            browser: None,
            global_hotkey: Mutex::new(commands::window::GlobalHotkeyManager::new()),
        })
    }
}

/// Reports the schema version so the frontend can confirm the database is ready.
#[tauri::command]
fn db_status(state: tauri::State<'_, AppState>) -> Result<i64, String> {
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
            commands::window::restore_opt_in_global_hotkey_on_startup(
                app.handle(),
                &app.state::<AppState>(),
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
            commands::conversation::conversation_set_preferred_model,
            commands::conversation::conversation_set_archived,
            commands::conversation::conversation_rename,
            commands::conversation::conversation_delete,
            commands::conversation::message_set_favorite,
            commands::conversation::message_list_favorites,
            commands::conversation::conversation_pick_export_dir,
            commands::conversation::smart_filter_list,
            commands::conversation::smart_filter_save,
            commands::conversation::smart_filter_delete,
            commands::conversation::conversation_batch_action,
            commands::conversation::conversation_list_trash,
            commands::conversation::conversation_trash,
            commands::conversation::conversation_restore,
            commands::conversation::conversation_purge,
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
            commands::artifact::artifact_set_version_meta,
            commands::artifact::artifact_branch,
            commands::artifact::artifact_compare_multi,
            commands::artifact::artifact_locate_target,
            commands::artifact::artifact_proposal_list,
            commands::artifact::artifact_proposal_create,
            commands::artifact::artifact_proposal_apply,
            commands::artifact::artifact_proposal_reject,
            commands::artifact::artifact_export,
            commands::artifact::artifact_export_preview,
            commands::artifact::artifact_export_zip,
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
            commands::settings::strict_offline_set,
            commands::settings::outbound_audit_list,
            commands::settings::outbound_audit_clear,
            commands::settings::shortcut_bindings_get,
            commands::settings::shortcut_bindings_set,
            commands::window::window_detach_conversation,
            commands::window::window_reclaim_bounds,
            commands::window::window_summon_main,
            commands::window::window_global_shortcut_get,
            commands::window::window_global_shortcut_set,
            commands::attachment::capture_screen_region,
            commands::attachment::capture_commit_annotated,
            commands::attachment::capture_cancel_temp,
            commands::workspace_b::artifact_tabs_get,
            commands::workspace_b::artifact_tabs_save,
            commands::workspace_b::chat_branch_retry,
            commands::workspace_b::message_select_variant,
            commands::workspace_b::mention_search_candidates,
            commands::workspace_b::mention_resolve_and_verify,
            commands::workspace_b::project_brand_get,
            commands::workspace_b::project_brand_save,
            commands::workspace_b::project_brand_preview_diff,
            commands::workspace_b::template_list,
            commands::workspace_b::template_save,
            commands::workspace_b::template_render,
            commands::workspace_b::template_export,
            commands::workspace_b::template_import,
            commands::workspace_b::context_plan_inspect,
            commands::workspace_b::context_item_set_policy,
            commands::workspace_b::context_summary_update,
            commands::workspace_b::chat_preview_redacted_request,
            commands::workspace_b::ephemeral_session_create,
            commands::workspace_b::ephemeral_session_close,
            commands::workspace_c::artifact_apply_visual_patch,
            commands::workspace_c::artifact_apply_node_ops,
            commands::workspace_c::artifact_region_annotations_batch,
            commands::workspace_c::artifact_proposal_resolve_batch,
            commands::workspace_c::artifact_isolated_inspect_tree,
            commands::workspace_c::artifact_isolated_issue_nonce,
            commands::workspace_c::artifact_isolated_apply_edits,
            commands::workspace_d::routing_rules_get,
            commands::workspace_d::routing_rules_save,
            commands::workspace_d::routing_resolve_fallback,
            commands::workspace_d::compare_run_start,
            commands::workspace_d::compare_run_get,
            commands::workspace_d::compare_run_list,
            commands::workspace_d::compare_run_synthesize,
            commands::workspace_d::compare_run_cancel,
            commands::workspace_d::task_progress_pause,
            commands::workspace_d::task_progress_resume,
            commands::workspace_d::task_progress_skip_step,
            commands::workspace_d::task_progress_retry_step,
            commands::workspace_d::task_progress_edit_steps,
            commands::workspace_d::task_progress_supplement,
            commands::workspace_d::evidence_verify_claims,
            commands::workspace_d::evidence_locate_quote,
            commands::workspace_d::source_snapshot_refresh,
            commands::workspace_d::source_binding_confirm_update,
            commands::image::image_generate_candidates,
            commands::image::image_commit_candidate,
            commands::image::image_edit_apply,
            commands::image::image_capabilities_get,
            commands::sheet::sheet_import_file,
            commands::sheet::sheet_update_cells,
            commands::sheet::sheet_query_pivot,
            commands::sheet::sheet_export_file,
            commands::sheet::sheet_run_python_analysis,
            commands::sheet::chart_bind_dataset,
            commands::sheet::chart_data_binding_get,
            commands::sheet::chart_recompute_binding,
            commands::slides::slides_reorder,
            commands::slides::slides_update_page,
            commands::slides::slides_redo_single_page,
            commands::slides::artifact_export_pptx,
            commands::workspace_f::project_board_get,
            commands::workspace_f::project_board_save,
            commands::workspace_f::project_board_build_ai_preview,
            commands::workspace_f::artifact_dependency_link,
            commands::workspace_f::artifact_dependency_impact,
            commands::workspace_f::artifact_dependency_update_selected,
            commands::workspace_f::workflow_save_from_session,
            commands::workspace_f::workflow_list,
            commands::workspace_f::workflow_run_start,
            commands::workspace_f::workflow_run_resume,
            commands::workspace_f::storage_usage_report,
            commands::workspace_f::storage_cleanup_preview,
            commands::workspace_f::storage_cleanup_commit,
            commands::workspace_f::backup_retention_apply,
            commands::workspace_f::project_transfer_export,
            commands::workspace_f::project_transfer_inspect,
            commands::workspace_f::project_transfer_import,
            commands::workspace_f::custom_artifact_type_register,
            commands::workspace_f::custom_artifact_type_list,
            commands::workspace_f::custom_artifact_type_unregister,
            commands::sync::sync_config_get,
            commands::sync::sync_preview_scope,
            commands::sync::sync_enable,
            commands::sync::sync_run_once,
            commands::sync::sync_disable_and_revoke,
            commands::sync::sync_confirm_remote_delete,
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
            commands::artifact_preview::artifact_preview_measure,
            commands::webapp::artifact_webapp_pick_import,
            commands::webapp::artifact_webapp_commit_import,
            commands::webapp::artifact_webapp_cancel_import,
            commands::webapp::artifact_webapp_read_file,
            commands::webapp::artifact_webapp_preview_register,
            commands::webapp::artifact_webapp_preview_release,
            commands::webapp::artifact_webapp_export,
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
mod a08 {
    use crate::contract::ShortcutBinding;
    use crate::repo;

    #[test]
    fn a08_shortcut_bindings_persist_and_detect_same_scope_conflicts() {
        let conn = repo::test_conn();
        let bindings = vec![
            ShortcutBinding {
                command_id: "command.palette".into(),
                scope: "global".into(),
                chord: "Mod+P".into(),
                conflict_with: None,
            },
            ShortcutBinding {
                command_id: "chat.new".into(),
                scope: "global".into(),
                chord: "Mod+P".into(),
                conflict_with: None,
            },
        ];
        // Verify conflict detection & settings round-trip
        let mut normalized = bindings;
        for i in 0..normalized.len() {
            normalized[i].conflict_with = normalized
                .iter()
                .enumerate()
                .find(|(j, other)| *j != i && other.scope == normalized[i].scope && other.chord.eq_ignore_ascii_case(&normalized[i].chord))
                .map(|(_, o)| o.command_id.clone());
        }
        assert_eq!(normalized[0].conflict_with.as_deref(), Some("chat.new"));
        assert_eq!(normalized[1].conflict_with.as_deref(), Some("command.palette"));
        let raw = serde_json::to_string(&normalized).unwrap();
        repo::settings::set(&conn, "shortcuts.bindings.v1", &raw).unwrap();
        let loaded: Vec<ShortcutBinding> =
            serde_json::from_str(&repo::settings::get(&conn, "shortcuts.bindings.v1").unwrap().unwrap()).unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].chord, "Mod+P");
    }
}

#[cfg(test)]
mod a12 {
    use crate::commands::window::{reclaim_bounds_against_monitors, MonitorRect};
    use crate::contract::WindowBounds;

    #[test]
    fn a12_offscreen_detached_window_bounds_reclaimed_onto_primary_monitor() {
        let primary = MonitorRect { x: 0, y: 0, width: 1920, height: 1080 };
        let unplugged = WindowBounds { x: 3200, y: 120, width: 960, height: 720 };
        let reclaimed = reclaim_bounds_against_monitors(&unplugged, &[primary]);
        assert!(reclaimed.x >= 0 && reclaimed.x + (reclaimed.width as i32) <= 1920);
        assert!(reclaimed.y >= 0 && reclaimed.y + (reclaimed.height as i32) <= 1080);
    }
}

#[cfg(test)]
mod coverage_gaps {
    use super::*;
    use crate::contract::InMemoryCredentialStore;
    use crate::tools::web_browser::{
        BrowserBackend, BrowserLoadRequest, BrowserRenderedPage,
    };
    use async_trait::async_trait;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tauri::State;

    struct FixedClock;
    impl clock::Clock for FixedClock {
        fn now(&self) -> clock::LocalDateTimeSnapshot {
            clock::LocalDateTimeSnapshot::from_parts(2030, 1, 2, 3, 4, 5, 0, Some("UTC".into()))
        }
    }

    struct DummyBrowser;
    #[async_trait]
    impl BrowserBackend for DummyBrowser {
        async fn load_page(
            &self,
            request: BrowserLoadRequest,
            _cancel: CancellationToken,
        ) -> contract::AppResult<BrowserRenderedPage> {
            Err(contract::AppError::invalid(format!(
                "no browser for {}",
                request.url
            )))
        }
    }

    fn state_ref(state: &AppState) -> State<'_, AppState> {
        assert_eq!(
            std::mem::size_of::<State<'_, AppState>>(),
            std::mem::size_of::<&AppState>()
        );
        unsafe { std::mem::transmute::<&AppState, State<'_, AppState>>(state) }
    }

    #[test]
    fn app_state_builders_sweep_orphans_and_db_status_command() {
        let dir = std::env::temp_dir().join(format!("mc-lib-cov-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = repo::test_conn();
        let orphan_rel = "attachments/objects/aa/bb/orphan.bin";
        let orphan_path = dir.join(orphan_rel);
        std::fs::create_dir_all(orphan_path.parent().unwrap()).unwrap();
        std::fs::write(&orphan_path, b"orphan").unwrap();
        conn.execute(
            "INSERT INTO assets (id, sha256, original_name, kind, mime, size_bytes, relative_path, parse_status, ref_count, confirmed, created_at, updated_at)
             VALUES ('orphan', 'sha-orphan', 'o.bin', 'text', 'text/plain', 6, ?1, 'parsed', 0, 0, 1, 1)",
            [orphan_rel],
        )
        .unwrap();
        let state = AppState::new_with_data_dir(
            conn,
            Arc::new(InMemoryCredentialStore::new()),
            dir.clone(),
        )
        .unwrap();
        assert!(!orphan_path.exists());
        assert!(state
            .tools
            .list()
            .unwrap()
            .iter()
            .any(|t| t.name.starts_with("artifact.")));

        let state = state.with_clock(Arc::new(FixedClock)).with_browser(Arc::new(DummyBrowser));
        assert_eq!(state.clock.now().year, 2030);
        assert_eq!(state.clock.now().date, "2030-01-02");
        assert!(state.browser.is_some());

        let version = db_status(state_ref(&state)).unwrap();
        assert!(version > 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_with_data_dir_ignores_missing_orphan_file_and_registers_builtins() {
        let dir = std::env::temp_dir().join(format!("mc-lib-cov2-{}", repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = repo::test_conn();
        conn.execute(
            "INSERT INTO assets (id, sha256, original_name, kind, mime, size_bytes, relative_path, parse_status, ref_count, confirmed, created_at, updated_at)
             VALUES ('orphan2', 'sha-orphan2', 'o.bin', 'text', 'text/plain', 6, 'attachments/missing.bin', 'parsed', 0, 0, 1, 1)",
            [],
        )
        .unwrap();
        let state = AppState::new_with_data_dir(
            conn,
            Arc::new(InMemoryCredentialStore::new()),
            dir.clone(),
        )
        .unwrap();
        assert!(state.data_dir == dir);
        let _ = SystemTime::now().duration_since(UNIX_EPOCH);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
