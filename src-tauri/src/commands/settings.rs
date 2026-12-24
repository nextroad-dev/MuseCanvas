//! Settings commands backed by the SQLite `settings` table.

use super::conversation::lock_db;
use crate::contract::{
    AppError, AppResult, ErrorKind, OutboundAuditEntry, RuntimePreferences, RuntimePreferencesPatch,
    SettingEntry, ShortcutBinding,
};
use crate::repo;
use crate::AppState;
use std::sync::{Arc, Mutex as StdMutex, OnceLock, RwLock, Weak};
use std::cell::RefCell;
use tauri::State;

type OutboundDb = Arc<StdMutex<rusqlite::Connection>>;

#[cfg(test)]
pub(crate) fn outbound_test_lock() -> &'static StdMutex<()> {
    static LOCK: OnceLock<StdMutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| StdMutex::new(()))
}

static OUTBOUND_DB: OnceLock<RwLock<Option<Weak<StdMutex<rusqlite::Connection>>>>> = OnceLock::new();
fn outbound_db_slot() -> &'static RwLock<Option<Weak<StdMutex<rusqlite::Connection>>>> {
    OUTBOUND_DB.get_or_init(|| RwLock::new(None))
}
thread_local! {
    static TLS_OUTBOUND_DB: RefCell<Option<Weak<StdMutex<rusqlite::Connection>>>> =
        const { RefCell::new(None) };
}

/// Registers the live SQLite connection so tool layers that do not receive `AppState`
/// directly can still enforce DB-backed strict offline and write outbound audit rows.
/// Unit tests are isolated per-thread so parallel test databases never race.
pub(crate) fn register_outbound_db(db: &Arc<StdMutex<rusqlite::Connection>>) {
    if cfg!(test) {
        TLS_OUTBOUND_DB.with(|slot| {
            *slot.borrow_mut() = Some(Arc::downgrade(db));
        });
        return;
    }
    if let Ok(mut slot) = outbound_db_slot().write() {
        *slot = Some(Arc::downgrade(db));
    }
}

pub(crate) fn registered_outbound_db() -> Option<Arc<StdMutex<rusqlite::Connection>>> {
    if cfg!(test) {
        if let Some(db) = TLS_OUTBOUND_DB.with(|slot| {
            slot.borrow().as_ref().and_then(Weak::upgrade)
        }) {
            return Some(db);
        }
    }
    outbound_db_slot()
        .read()
        .ok()
        .and_then(|slot| slot.as_ref().and_then(Weak::upgrade))
}

fn resolve_outbound_db(db: Option<&OutboundDb>) -> Option<OutboundDb> {
    match db {
        Some(db) => Some(db.clone()),
        None => registered_outbound_db(),
    }
}

/// Shared DB + process-atomic strict offline gate. When blocked, `ensure_outbound_allowed`
/// writes a sanitized `blocked_offline` audit row into the DB if one is available.
pub(crate) fn ensure_outbound_allowed_shared(
    db: Option<&OutboundDb>,
    destination: &str,
    category: &str,
    conversation_id: Option<&str>,
    request_id: Option<&str>,
) -> AppResult<()> {
    if let Some(db) = resolve_outbound_db(db) {
        let conn = db
            .lock()
            .map_err(|_| AppError::internal("database lock poisoned"))?;
        return crate::runtime::ensure_outbound_allowed(
            &conn,
            destination,
            category,
            conversation_id,
            request_id,
        );
    }
    if crate::runtime::is_strict_offline_active() {
        return Err(AppError::new(
            ErrorKind::Network,
            "严格离线模式已开启，已阻止外部网络连接",
        ));
    }
    Ok(())
}

pub(crate) fn record_outbound_audit_shared(
    db: Option<&OutboundDb>,
    destination: &str,
    category: &str,
    bytes: u64,
    outcome: &str,
    conversation_id: Option<&str>,
    request_id: Option<&str>,
) {
    let Some(db) = resolve_outbound_db(db) else {
        return;
    };
    crate::runtime::record_outbound_audit_db(
        db.as_ref(),
        destination,
        category,
        bytes,
        outcome,
        conversation_id,
        request_id,
    );
}

#[tauri::command]
pub fn settings_get(state: State<'_, AppState>, key: String) -> AppResult<Option<String>> {
    register_outbound_db(&state.db);
    get(&state, &key)
}

fn get(state: &AppState, key: &str) -> AppResult<Option<String>> {
    repo::settings::get(&*lock_db(state)?, key)
}

#[tauri::command]
pub async fn settings_set(state: State<'_, AppState>, key: String, value: String) -> AppResult<()> {
    register_outbound_db(&state.db);
    set(&state, &key, &value).await
}

/// Writes a setting. `privacy.strict_offline` is normalized and routed through
/// `apply_strict_offline_runtime` so blockers, preview CSP and in-flight cancellation can never
/// be bypassed by writing the raw settings key.
async fn set(state: &AppState, key: &str, value: &str) -> AppResult<()> {
    register_outbound_db(&state.db);
    let trimmed_key = key.trim();
    if trimmed_key == repo::settings::KEY_STRICT_OFFLINE {
        let offline = match value.trim().to_ascii_lowercase().as_str() {
            "true" => true,
            "false" => false,
            _ => {
                return Err(AppError::invalid(
                    "privacy.strict_offline must be \"true\" or \"false\"",
                ))
            }
        };
        {
            let conn = lock_db(state)?;
            repo::settings::set_strict_offline(&conn, offline)?;
        }
        apply_strict_offline_runtime(state, offline).await;
        return Ok(());
    }
    repo::settings::set(&*lock_db(state)?, trimmed_key, value)
}

#[tauri::command]
pub fn settings_get_all(state: State<'_, AppState>) -> AppResult<Vec<SettingEntry>> {
    register_outbound_db(&state.db);
    get_all(&state)
}

#[tauri::command]
pub fn runtime_preferences_get(state: State<'_, AppState>) -> AppResult<RuntimePreferences> {
    register_outbound_db(&state.db);
    repo::settings::get_runtime_preferences(&*lock_db(&state)?)
}

#[tauri::command]
pub async fn runtime_preferences_update(
    state: State<'_, AppState>,
    patch: RuntimePreferencesPatch,
) -> AppResult<RuntimePreferences> {
    register_outbound_db(&state.db);
    let updated = {
        let conn = lock_db(&state)?;
        repo::settings::update_runtime_preferences(&conn, &patch)?
    };
    if let Some(strict_offline) = patch.strict_offline {
        apply_strict_offline_runtime(&state, strict_offline).await;
    }
    Ok(updated)
}

pub(crate) async fn apply_strict_offline_runtime(state: &AppState, strict_offline: bool) {
    register_outbound_db(&state.db);
    crate::runtime::set_strict_offline_active(strict_offline);
    crate::artifact_preview::set_strict_offline(strict_offline);
    if strict_offline {
        // Cancel all in-flight chat, research, sync, image, probe, fetch, MCP, OAuth, memory and
        // parallel compare tasks immediately.
        if let Ok(mut inflight) = state.inflight.lock() {
            for (_, token) in inflight.drain() {
                token.cancel();
            }
        }
        // Cancel all in-flight manual web searches.
        crate::commands::web_search::cancel_all_inflight_searches();
        // Pause any active research runs in DB so none resume automatically.
        if let Ok(conn) = lock_db(state) {
            let _ = crate::research::pause_active_runs_for_restart(&conn);
        }
        // Cancel pending OAuth flows & shut down loopback listeners before clearing!
        if let Ok(mut logins) = state.codex_logins.lock() {
            for (_, pending) in logins.drain() {
                pending.cancel.cancel();
            }
        }
        // Disconnect all MCP servers so no background transport remains active.
        let server_ids: Vec<String> = lock_db(state)
            .ok()
            .and_then(|conn| repo::mcp::list(&conn).ok())
            .map(|servers| servers.into_iter().map(|s| s.config.id).collect())
            .unwrap_or_default();
        for sid in server_ids {
            let _ = state.mcp.disconnect(&sid).await;
        }
    }
}

#[tauri::command]
pub async fn strict_offline_set(
    state: State<'_, AppState>,
    offline: bool,
) -> AppResult<RuntimePreferences> {
    register_outbound_db(&state.db);
    let updated = {
        let conn = lock_db(&state)?;
        repo::settings::set_strict_offline(&conn, offline)?
    };
    apply_strict_offline_runtime(&state, offline).await;
    Ok(updated)
}

#[tauri::command]
pub fn outbound_audit_list(
    state: State<'_, AppState>,
    limit: Option<u32>,
) -> AppResult<Vec<OutboundAuditEntry>> {
    register_outbound_db(&state.db);
    repo::settings::list_outbound_audit(&*lock_db(&state)?, limit)
}

#[tauri::command]
pub fn outbound_audit_clear(state: State<'_, AppState>) -> AppResult<u64> {
    register_outbound_db(&state.db);
    repo::settings::clear_outbound_audit(&*lock_db(&state)?)
}

const KEY_SHORTCUT_BINDINGS: &str = "shortcuts.bindings.v1";

#[tauri::command]
pub fn shortcut_bindings_get(state: State<'_, AppState>) -> AppResult<Vec<ShortcutBinding>> {
    register_outbound_db(&state.db);
    let conn = lock_db(&state)?;
    let raw = repo::settings::get(&conn, KEY_SHORTCUT_BINDINGS)?;
    Ok(raw
        .and_then(|s| serde_json::from_str::<Vec<ShortcutBinding>>(&s).ok())
        .unwrap_or_default())
}

#[tauri::command]
pub fn shortcut_bindings_set(
    state: State<'_, AppState>,
    bindings: Vec<ShortcutBinding>,
) -> AppResult<Vec<ShortcutBinding>> {
    register_outbound_db(&state.db);
    let mut normalized = bindings;
    // Detect chord conflicts within the same scope.
    for i in 0..normalized.len() {
        let mut conflict = None;
        for j in 0..normalized.len() {
            if i != j
                && normalized[i].scope == normalized[j].scope
                && normalized[i].chord.eq_ignore_ascii_case(&normalized[j].chord)
            {
                conflict = Some(normalized[j].command_id.clone());
                break;
            }
        }
        normalized[i].conflict_with = conflict;
    }
    let raw = serde_json::to_string(&normalized)?;
    repo::settings::set(&*lock_db(&state)?, KEY_SHORTCUT_BINDINGS, &raw)?;
    Ok(normalized)
}

fn get_all(state: &AppState) -> AppResult<Vec<SettingEntry>> {
    repo::settings::list_all(&*lock_db(state)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{ErrorKind, InMemoryCredentialStore};
    use std::sync::Arc;

    fn state() -> AppState {
        let conn = crate::db::open(std::path::Path::new(":memory:")).unwrap();
        AppState::new(conn, Arc::new(InMemoryCredentialStore::new()))
    }

    struct ResetStrictOffline;
    impl Drop for ResetStrictOffline {
        fn drop(&mut self) {
            crate::runtime::set_strict_offline_active(false);
            crate::artifact_preview::set_strict_offline(false);
        }
    }

    #[tokio::test]
    async fn settings_commands_roundtrip() {
        let state = state();
        assert_eq!(get(&state, "appearance").unwrap(), None);
        set(&state, "appearance", r#"{"palette":"warm"}"#).await.unwrap();
        assert_eq!(
            get(&state, "appearance").unwrap().as_deref(),
            Some(r#"{"palette":"warm"}"#)
        );
        let all = get_all(&state).unwrap();
        assert!(all.contains(&SettingEntry {
            key: "appearance".into(),
            value: r#"{"palette":"warm"}"#.into(),
        }));
        assert_eq!(set(&state, "  ", "x").await.unwrap_err().kind, ErrorKind::Invalid);
    }

    #[tokio::test]
    async fn settings_set_strict_offline_applies_runtime_side_effects_and_cancels_inflight() {
        let _serial = outbound_test_lock().lock().unwrap();
        let _guard = ResetStrictOffline;
        let state = state();
        crate::runtime::set_strict_offline_active(false);
        crate::artifact_preview::set_strict_offline(false);
        let token = tokio_util::sync::CancellationToken::new();
        state
            .inflight
            .lock()
            .unwrap()
            .insert("pending-op".into(), token.clone());

        set(&state, " privacy.strict_offline ", " TRUE ").await.unwrap();

        {
            let conn = lock_db(&state).unwrap();
            assert!(repo::settings::is_strict_offline(&conn));
            assert_eq!(
                repo::settings::get(&conn, repo::settings::KEY_STRICT_OFFLINE)
                    .unwrap()
                    .as_deref(),
                Some("true")
            );
        }
        assert!(crate::runtime::is_strict_offline_active());
        assert!(crate::artifact_preview::is_strict_offline());
        assert!(token.is_cancelled());
        assert!(state.inflight.lock().unwrap().is_empty());

        // Invalid raw values are rejected instead of corrupting the offline state.
        let err = set(&state, "privacy.strict_offline", "yes").await.unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);

        set(&state, "privacy.strict_offline", "false").await.unwrap();
        assert!(!crate::runtime::is_strict_offline_active());
        assert!(!crate::artifact_preview::is_strict_offline());
        let conn = lock_db(&state).unwrap();
        assert!(!repo::settings::is_strict_offline(&conn));
    }

    fn command_state(state: &AppState) -> State<'_, AppState> {
        assert_eq!(
            std::mem::size_of::<State<'_, AppState>>(),
            std::mem::size_of::<&AppState>()
        );
        // SAFETY: `tauri::State` is a single-field wrapper around `&T`; tests invoke commands
        // directly without a Tauri runtime.
        unsafe { std::mem::transmute::<&AppState, State<'_, AppState>>(state) }
    }

    #[tokio::test]
    async fn settings_command_wrappers_cover_preferences_audit_and_shortcuts() {
        let _serial = outbound_test_lock().lock().unwrap();
        let _guard = ResetStrictOffline;
        let state = state();
        crate::runtime::set_strict_offline_active(false);
        crate::artifact_preview::set_strict_offline(false);

        assert_eq!(settings_get(command_state(&state), "appearance".into()).unwrap(), None);
        settings_set(
            command_state(&state),
            " appearance ".into(),
            r#"{"palette":"cool"}"#.into(),
        )
        .await
        .unwrap();
        assert_eq!(
            settings_get(command_state(&state), "appearance".into())
                .unwrap()
                .as_deref(),
            Some(r#"{"palette":"cool"}"#)
        );
        assert!(settings_get_all(command_state(&state))
            .unwrap()
            .contains(&SettingEntry {
                key: "appearance".into(),
                value: r#"{"palette":"cool"}"#.into(),
            }));
        assert_eq!(
            settings_set(command_state(&state), " ".into(), "x".into())
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );

        let prefs = runtime_preferences_get(command_state(&state)).unwrap();
        assert!(!prefs.strict_offline);
        let updated = runtime_preferences_update(
            command_state(&state),
            RuntimePreferencesPatch {
                global_instructions: Some("Be concise".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(updated.global_instructions, "Be concise");
        assert!(!crate::runtime::is_strict_offline_active());

        let offline = runtime_preferences_update(
            command_state(&state),
            RuntimePreferencesPatch {
                strict_offline: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(offline.strict_offline);
        assert!(crate::runtime::is_strict_offline_active());
        assert!(crate::artifact_preview::is_strict_offline());

        let online = strict_offline_set(command_state(&state), false).await.unwrap();
        assert!(!online.strict_offline);
        assert!(!crate::runtime::is_strict_offline_active());
        assert!(!crate::artifact_preview::is_strict_offline());

        // Outbound audit list/clear command wrappers.
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::record_outbound_audit(
                &conn,
                "https://audit.example.com/x",
                "model",
                42,
                "allowed",
                Some("conv-1"),
                Some("req-1"),
            )
            .unwrap();
        }
        let audits = outbound_audit_list(command_state(&state), Some(10)).unwrap();
        assert_eq!(audits.len(), 1);
        assert_eq!(audits[0].destination, "audit.example.com");
        assert_eq!(outbound_audit_clear(command_state(&state)).unwrap(), 1);
        assert!(outbound_audit_list(command_state(&state), None)
            .unwrap()
            .is_empty());

        // Shortcut bindings: conflict detection is case-insensitive within the same scope only.
        assert!(shortcut_bindings_get(command_state(&state)).unwrap().is_empty());
        let normalized = shortcut_bindings_set(
            command_state(&state),
            vec![
                ShortcutBinding {
                    command_id: "open".into(),
                    scope: "global".into(),
                    chord: "Ctrl+K".into(),
                    conflict_with: Some("stale".into()),
                },
                ShortcutBinding {
                    command_id: "search".into(),
                    scope: "global".into(),
                    chord: "ctrl+k".into(),
                    conflict_with: None,
                },
                ShortcutBinding {
                    command_id: "editor-open".into(),
                    scope: "editor".into(),
                    chord: "Ctrl+K".into(),
                    conflict_with: Some("stale".into()),
                },
            ],
        )
        .unwrap();
        assert_eq!(normalized[0].conflict_with.as_deref(), Some("search"));
        assert_eq!(normalized[1].conflict_with.as_deref(), Some("open"));
        assert_eq!(normalized[2].conflict_with, None);
        assert_eq!(shortcut_bindings_get(command_state(&state)).unwrap(), normalized);

        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set(&conn, KEY_SHORTCUT_BINDINGS, "{not-json").unwrap();
        }
        assert!(shortcut_bindings_get(command_state(&state)).unwrap().is_empty());
    }

    #[tokio::test]
    async fn strict_offline_runtime_cancels_codex_logins_disconnects_mcp_and_shared_helpers() {
        let _serial = outbound_test_lock().lock().unwrap();
        let _guard = ResetStrictOffline;
        let state = state();
        crate::runtime::set_strict_offline_active(false);
        crate::artifact_preview::set_strict_offline(false);

        let server_id = "mcp-strict-offline-test".to_owned();
        {
            let conn = lock_db(&state).unwrap();
            repo::mcp::save_config(
                &conn,
                crate::contract::McpServerConfig {
                    id: server_id.clone(),
                    name: "Fixture".into(),
                    transport: crate::contract::McpTransport::Stdio,
                    enabled: true,
                    command: Some("fixture".into()),
                    args: Vec::new(),
                    working_directory: None,
                    environment_variables: Vec::new(),
                    url: None,
                    allow_private_network: false,
                },
            )
            .unwrap();
        }
        let login_token = tokio_util::sync::CancellationToken::new();
        state.codex_logins.lock().unwrap().insert(
            "login-1".into(),
            crate::auth::codex::PendingLogin {
                login_id: "login-1".into(),
                provider_id: None,
                state_param: "state".into(),
                code_verifier: "verifier".into(),
                redirect_uri: "http://localhost/callback".into(),
                status: crate::contract::CodexAuthState::Pending,
                provider: None,
                error: None,
                cancel: login_token.clone(),
                config: crate::auth::codex::CodexOAuthConfig::default(),
            },
        );

        apply_strict_offline_runtime(&state, true).await;
        assert!(crate::runtime::is_strict_offline_active());
        assert!(crate::artifact_preview::is_strict_offline());
        assert!(login_token.is_cancelled());
        assert!(state.codex_logins.lock().unwrap().is_empty());
        assert!(!state.mcp.is_connected(&server_id).unwrap());

        // Strict offline blocks shared outbound gate and writes a sanitized audit row.
        let err = ensure_outbound_allowed_shared(
            Some(&state.db),
            "https://secret.example.com/path?token=1",
            "model",
            Some("conv-a"),
            Some("req-a"),
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Network);
        let audits = {
            let conn = lock_db(&state).unwrap();
            repo::settings::list_outbound_audit(&conn, Some(10)).unwrap()
        };
        assert!(audits.iter().any(|a| {
            a.outcome == "blocked_offline"
                && a.destination == "secret.example.com"
                && a.conversation_id.as_deref() == Some("conv-a")
                && a.request_id.as_deref() == Some("req-a")
        }));

        record_outbound_audit_shared(
            Some(&state.db),
            "https://api.example.com:8443/path",
            "model",
            12,
            "allowed",
            None,
            None,
        );
        let audits = outbound_audit_list(command_state(&state), Some(10)).unwrap();
        assert!(audits
            .iter()
            .any(|a| a.destination == "api.example.com:8443" && a.bytes == 12));

        // A thread without a thread-local DB exercises the global slot fallback and no-DB gate.
        std::thread::scope(|scope| {
            scope.spawn(|| {
                assert!(registered_outbound_db().is_none());
                crate::runtime::set_strict_offline_active(false);
                ensure_outbound_allowed_shared(
                    None,
                    "https://offline.example.com",
                    "model",
                    None,
                    None,
                )
                .unwrap();
                crate::runtime::set_strict_offline_active(true);
                let err = ensure_outbound_allowed_shared(
                    None,
                    "https://offline.example.com",
                    "model",
                    None,
                    None,
                )
                .unwrap_err();
                assert_eq!(err.kind, ErrorKind::Network);
                record_outbound_audit_shared(
                    None,
                    "https://ignored.example.com",
                    "model",
                    0,
                    "allowed",
                    None,
                    None,
                );
                crate::runtime::set_strict_offline_active(false);
            });
        });

        // Poisoned DB lock surfaces as internal error in the shared outbound gate.
        let poisoned = self::state();
        std::thread::scope(|scope| {
            let handle = scope.spawn(|| {
                let _guard = poisoned.db.lock().unwrap();
                panic!("poison db lock");
            });
            let _ = handle.join();
        });
        let err = ensure_outbound_allowed_shared(Some(&poisoned.db), "https://x.test", "model", None, None)
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal);
        assert!(err.message.contains("database lock poisoned"));
        record_outbound_audit_shared(Some(&poisoned.db), "https://x.test", "model", 0, "allowed", None, None);

        apply_strict_offline_runtime(&state, false).await;
        assert!(!crate::runtime::is_strict_offline_active());
    }
}
