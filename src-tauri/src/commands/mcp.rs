//! MCP configuration, explicit connection lifecycle and credential commands.

use super::conversation::lock_db;
use crate::contract::{
    AppError, AppResult, McpServerConfig, McpServerInfo, McpServerInput, McpTransport,
    RuntimePreferencesPatch,
};
use crate::repo;
use crate::tools::mcp::{
    credential_id, registry_prefix, validate_server_config, McpDiscovery,
    MCP_HTTP_CREDENTIAL_NAME,
};
use crate::AppState;

use rusqlite::Connection;
use tauri::State;
use tokio_util::sync::CancellationToken;

const MAX_CREDENTIAL_CHARS: usize = 16_384;

struct McpInflightCleanup<'a> {
    state: &'a AppState,
    key: String,
}

impl Drop for McpInflightCleanup<'_> {
    fn drop(&mut self) {
        if let Ok(mut map) = self.state.inflight.lock() {
            map.remove(&self.key);
        }
    }
}

#[tauri::command]
pub fn mcp_server_list(state: State<'_, AppState>) -> AppResult<Vec<McpServerInfo>> {
    list(&state)
}

fn list(state: &AppState) -> AppResult<Vec<McpServerInfo>> {
    let records = repo::mcp::list(&*lock_db(state)?)?;
    records
        .into_iter()
        .map(|record| server_info(state, record))
        .collect()
}

#[tauri::command]
pub async fn mcp_server_save(
    state: State<'_, AppState>,
    input: McpServerInput,
) -> AppResult<McpServerInfo> {
    save(&state, input).await
}

async fn save(state: &AppState, input: McpServerInput) -> AppResult<McpServerInfo> {
    let _admission = crate::backup::maintenance::begin_operation(&state.db)?;
    let previous = {
        let conn = lock_db(state)?;
        repo::mcp::list(&conn)?
            .into_iter()
            .find(|record| Some(record.config.id.as_str()) == input.id.as_deref())
    };
    let id = match input.id.as_deref() {
        Some(id) if previous.is_some() => id.to_owned(),
        Some(_) => return Err(AppError::not_found("MCP server not found")),
        None => repo::new_id(),
    };
    let config = McpServerConfig {
        id,
        name: input.name.trim().to_owned(),
        transport: input.transport,
        enabled: input.enabled,
        command: input.command.map(|value| value.trim().to_owned()),
        args: input.args,
        working_directory: input
            .working_directory
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()),
        environment_variables: input.environment_variables,
        url: input
            .url
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()),
        allow_private_network: input.allow_private_network,
    };
    validate_server_config(&config)?;
    let changed = previous
        .as_ref()
        .is_some_and(|record| record.config != config);
    if changed || !config.enabled {
        state.mcp.disconnect(&config.id).await?;
    }
    if let Some(previous) = &previous {
        let next_credentials = credential_names(&config);
        for name in credential_names(&previous.config) {
            if !next_credentials.contains(&name) {
                state.creds.delete(&credential_id(&config.id, &name))?;
            }
        }
    }
    {
        let conn = lock_db(state)?;
        repo::mcp::save_config(&conn, config.clone())?;
    }
    let record = {
        let conn = lock_db(state)?;
        repo::mcp::list(&conn)?
            .into_iter()
            .find(|record| record.config.id == config.id)
            .ok_or_else(|| AppError::internal("saved MCP server could not be read"))?
    };
    server_info(state, record)
}

#[tauri::command]
pub async fn mcp_server_remove(state: State<'_, AppState>, server_id: String) -> AppResult<()> {
    remove(&state, &server_id).await
}

async fn remove(state: &AppState, server_id: &str) -> AppResult<()> {
    let _admission = crate::backup::maintenance::begin_operation(&state.db)?;
    let config = {
        let conn = lock_db(state)?;
        repo::mcp::list(&conn)?
            .into_iter()
            .find(|record| record.config.id == server_id)
            .map(|record| record.config)
            .ok_or_else(|| AppError::not_found("MCP server not found"))?
    };
    state.mcp.disconnect(server_id).await?;
    for name in credential_names(&config) {
        state.creds.delete(&credential_id(server_id, &name))?;
    }
    {
        let conn = lock_db(state)?;
        repo::mcp::remove(&conn, server_id)?;
        prune_allowed_mcp_tools(&conn, server_id)?;
    }
    Ok(())
}

/// Drops only the removed server's prefixed tool names from `allowedTools`. A disconnect
/// must not prune: tools may return on reconnect. The trailing dot in the prefix keeps
/// ids that are prefixes of each other from matching the wrong server's tools.
fn prune_allowed_mcp_tools(conn: &Connection, server_id: &str) -> AppResult<()> {
    let prefs = repo::settings::get_runtime_preferences(conn)?;
    let prefix = registry_prefix(server_id);
    let pruned: Vec<String> = prefs
        .allowed_tools
        .iter()
        .filter(|tool| !tool.starts_with(&prefix))
        .cloned()
        .collect();
    if pruned.len() == prefs.allowed_tools.len() {
        return Ok(());
    }
    repo::settings::update_runtime_preferences(
        conn,
        &RuntimePreferencesPatch {
            allowed_tools: Some(pruned),
            ..Default::default()
        },
    )?;
    Ok(())
}

#[tauri::command]
pub async fn mcp_server_connect(
    state: State<'_, AppState>,
    server_id: String,
) -> AppResult<McpServerInfo> {
    connect(&state, &server_id).await
}

async fn connect(state: &AppState, server_id: &str) -> AppResult<McpServerInfo> {
    let _admission = crate::backup::maintenance::begin_operation(&state.db)?;
    crate::commands::settings::register_outbound_db(&state.db);
    let config = {
        let conn = lock_db(state)?;
        repo::mcp::list(&conn)?
            .into_iter()
            .find(|record| record.config.id == server_id)
            .map(|record| record.config)
            .ok_or_else(|| AppError::not_found("MCP server not found"))?
    };
    let destination = config
        .url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| config.name.clone());
    let inflight_key = format!("mcp-connect:{server_id}:{}", repo::new_id());
    let cancel = CancellationToken::new();
    if let Ok(mut map) = state.inflight.lock() {
        map.insert(inflight_key.clone(), cancel.clone());
    }
    let _inflight = McpInflightCleanup {
        state,
        key: inflight_key.clone(),
    };
    {
        let conn = lock_db(state)?;
        crate::runtime::ensure_outbound_allowed(
            &conn,
            &destination,
            "mcp",
            None,
            Some(&inflight_key),
        )?;
    }
    let discovery = state
        .mcp
        .connect_with(
            &config,
            cancel,
            Some(state.db.clone()),
            Some(inflight_key),
        )
        .await?;
    let update = {
        let conn = lock_db(state)?;
        repo::mcp::update_discovery(
            &conn,
            server_id,
            discovery.tools.clone(),
            discovery.protocol_version.clone(),
            discovery.status_message.clone(),
        )
    };
    if let Err(error) = update {
        state.mcp.disconnect(server_id).await?;
        return Err(error);
    }
    let record = {
        let conn = lock_db(state)?;
        repo::mcp::list(&conn)?
            .into_iter()
            .find(|record| record.config.id == server_id)
            .ok_or_else(|| AppError::internal("connected MCP server could not be read"))?
    };
    server_info_with_discovery(state, record, Some(discovery))
}

#[tauri::command]
pub async fn mcp_server_disconnect(
    state: State<'_, AppState>,
    server_id: String,
) -> AppResult<McpServerInfo> {
    disconnect(&state, &server_id).await
}

async fn disconnect(state: &AppState, server_id: &str) -> AppResult<McpServerInfo> {
    state.mcp.disconnect(server_id).await?;
    let record = {
        let conn = lock_db(state)?;
        repo::mcp::list(&conn)?
            .into_iter()
            .find(|record| record.config.id == server_id)
            .ok_or_else(|| AppError::not_found("MCP server not found"))?
    };
    server_info(state, record)
}

#[tauri::command]
pub async fn mcp_server_set_credential(
    state: State<'_, AppState>,
    server_id: String,
    name: String,
    secret: String,
) -> AppResult<()> {
    set_credential(&state, &server_id, &name, &secret).await
}

async fn set_credential(
    state: &AppState,
    server_id: &str,
    name: &str,
    secret: &str,
) -> AppResult<()> {
    let _admission = crate::backup::maintenance::begin_operation(&state.db)?;
    let config = get_config(state, server_id)?;
    if !credential_names(&config)
        .iter()
        .any(|allowed| allowed == name)
    {
        return Err(AppError::invalid(
            "credential name is not allowed for this MCP server",
        ));
    }
    let secret = secret.trim();
    if secret.is_empty() || secret.chars().count() > MAX_CREDENTIAL_CHARS {
        return Err(AppError::invalid(
            "MCP credential must be between 1 and 16384 characters",
        ));
    }
    state.mcp.disconnect(server_id).await?;
    state.creds.set(&credential_id(server_id, name), secret)
}

#[tauri::command]
pub async fn mcp_server_clear_credential(
    state: State<'_, AppState>,
    server_id: String,
    name: String,
) -> AppResult<()> {
    clear_credential(&state, &server_id, &name).await
}

async fn clear_credential(state: &AppState, server_id: &str, name: &str) -> AppResult<()> {
    let _admission = crate::backup::maintenance::begin_operation(&state.db)?;
    let config = get_config(state, server_id)?;
    if !credential_names(&config)
        .iter()
        .any(|allowed| allowed == name)
    {
        return Err(AppError::invalid(
            "credential name is not allowed for this MCP server",
        ));
    }
    state.mcp.disconnect(server_id).await?;
    state.creds.delete(&credential_id(server_id, name))
}

fn get_config(state: &AppState, server_id: &str) -> AppResult<McpServerConfig> {
    let conn = lock_db(state)?;
    repo::mcp::list(&conn)?
        .into_iter()
        .find(|record| record.config.id == server_id)
        .map(|record| record.config)
        .ok_or_else(|| AppError::not_found("MCP server not found"))
}

fn credential_names(config: &McpServerConfig) -> Vec<String> {
    match config.transport {
        McpTransport::Stdio => config.environment_variables.clone(),
        McpTransport::StreamableHttp => vec![MCP_HTTP_CREDENTIAL_NAME.to_owned()],
    }
}

fn server_info(state: &AppState, record: repo::mcp::StoredMcpServer) -> AppResult<McpServerInfo> {
    server_info_with_discovery(state, record, None)
}

fn server_info_with_discovery(
    state: &AppState,
    record: repo::mcp::StoredMcpServer,
    discovery: Option<McpDiscovery>,
) -> AppResult<McpServerInfo> {
    let configured_credentials = credential_names(&record.config)
        .into_iter()
        .filter_map(
            |name| match state.creds.get(&credential_id(&record.config.id, &name)) {
                Ok(Some(secret)) if !secret.trim().is_empty() => Some(Ok(name)),
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            },
        )
        .collect::<AppResult<Vec<_>>>()?;
    let connected = state.mcp.is_connected(&record.config.id)?;
    let status_message = if !record.config.enabled {
        Some("Server is disabled; it will not be started".into())
    } else if !connected {
        Some("Disconnected; servers are only started after an explicit user action".into())
    } else {
        discovery
            .as_ref()
            .and_then(|value| value.status_message.clone())
            .or(record.status_message)
    };
    Ok(McpServerInfo {
        config: record.config,
        connected,
        protocol_version: discovery
            .as_ref()
            .and_then(|value| value.protocol_version.clone())
            .or(record.protocol_version),
        configured_credentials,
        tools: discovery.map(|value| value.tools).unwrap_or(record.tools),
        status_message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{CredentialStore, InMemoryCredentialStore};
    use crate::repo;
    use crate::AppState;
    use std::sync::Arc;

    fn state() -> (AppState, Arc<InMemoryCredentialStore>) {
        let credentials = Arc::new(InMemoryCredentialStore::new());
        (
            AppState::new(repo::test_conn(), credentials.clone()),
            credentials,
        )
    }

    fn input() -> McpServerInput {
        let command = if cfg!(windows) {
            "C:\\tools\\fixture.exe"
        } else {
            "/usr/local/bin/fixture"
        };
        McpServerInput {
            id: None,
            name: "Local fixture".into(),
            transport: McpTransport::Stdio,
            enabled: true,
            command: Some(command.into()),
            args: vec!["--stdio".into()],
            working_directory: None,
            environment_variables: vec!["FIXTURE_TOKEN".into()],
            url: None,
            allow_private_network: false,
        }
    }

    #[tokio::test]
    async fn maintenance_rejects_server_and_credential_mutations_before_side_effects() {
        let (state, credentials) = state();
        let info = save(&state, input()).await.unwrap();
        set_credential(&state, &info.config.id, "FIXTURE_TOKEN", "maintenance-original-secret")
            .await.unwrap();
        let maintenance = crate::backup::maintenance::begin_maintenance(&state.db).unwrap();
        let mut updated = input();
        updated.id = Some(info.config.id.clone());
        updated.name = "must-not-save".into();
        let errors = [
            save(&state, updated).await.unwrap_err(),
            remove(&state, &info.config.id).await.unwrap_err(),
            set_credential(&state, &info.config.id, "FIXTURE_TOKEN", "must-not-store")
                .await.unwrap_err(),
            clear_credential(&state, &info.config.id, "FIXTURE_TOKEN").await.unwrap_err(),
        ];
        assert!(errors.iter().all(|error| error.message.contains("维护")));
        let listed = list(&state).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].config.name, info.config.name);
        assert_eq!(credentials.get(&credential_id(&info.config.id, "FIXTURE_TOKEN"))
            .unwrap().as_deref(), Some("maintenance-original-secret"));
        drop(maintenance);
        clear_credential(&state, &info.config.id, "FIXTURE_TOKEN").await.unwrap();
        assert!(credentials.get(&credential_id(&info.config.id, "FIXTURE_TOKEN")).unwrap().is_none());
    }

    #[tokio::test]
    async fn server_configuration_is_local_and_secrets_never_return_to_the_frontend() {
        let (state, credentials) = state();
        let info = save(&state, input()).await.unwrap();
        assert!(!info.connected);
        assert_eq!(info.configured_credentials, Vec::<String>::new());
        set_credential(&state, &info.config.id, "FIXTURE_TOKEN", "fixture-secret")
            .await
            .unwrap();
        let listed = list(&state).unwrap();
        assert!(listed[0]
            .configured_credentials
            .contains(&"FIXTURE_TOKEN".into()));
        assert!(!serde_json::to_string(&listed)
            .unwrap()
            .contains("fixture-secret"));
        assert_eq!(
            credentials
                .get(&credential_id(&info.config.id, "FIXTURE_TOKEN"))
                .unwrap()
                .as_deref(),
            Some("fixture-secret")
        );
        assert!(
            set_credential(&state, &info.config.id, "UNLISTED", "secret")
                .await
                .is_err()
        );
        let mut updated = input();
        updated.id = Some(info.config.id.clone());
        updated.environment_variables.clear();
        clear_credential(&state, &info.config.id, "FIXTURE_TOKEN")
            .await
            .unwrap();
        set_credential(&state, &info.config.id, "FIXTURE_TOKEN", "fixture-secret")
            .await
            .unwrap();
        save(&state, updated).await.unwrap();
        assert!(credentials
            .get(&credential_id(&info.config.id, "FIXTURE_TOKEN"))
            .unwrap()
            .is_none());
        assert!(remove(&state, &info.config.id).await.is_ok());
        assert!(credentials
            .get(&credential_id(&info.config.id, "FIXTURE_TOKEN"))
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn remove_prunes_allowed_tools_for_only_that_server() {
        let (state, _) = state();
        let server_a = save(&state, input()).await.unwrap();
        let mut other = input();
        other.name = "Other server".to_string();
        let server_b = save(&state, other).await.unwrap();

        let tool_a = format!("{}echo", registry_prefix(&server_a.config.id));
        let tool_b = format!("{}read", registry_prefix(&server_b.config.id));
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::update_runtime_preferences(
                &conn,
                &RuntimePreferencesPatch {
                    allowed_tools: Some(vec![
                        "web.search".into(),
                        tool_a.clone(),
                        tool_b.clone(),
                    ]),
                    ..Default::default()
                },
            )
            .unwrap();
        }

        // Disconnect must keep the allowed tools intact so a reconnect can restore them.
        disconnect(&state, &server_a.config.id).await.unwrap();
        let conn = lock_db(&state).unwrap();
        let after_disconnect = repo::settings::get_runtime_preferences(&conn).unwrap();
        assert!(after_disconnect.allowed_tools.contains(&tool_a));
        assert!(after_disconnect.allowed_tools.contains(&tool_b));
        drop(conn);

        // Removing A prunes only A's prefixed tools; B's tools and built-ins survive.
        remove(&state, &server_a.config.id).await.unwrap();
        let conn = lock_db(&state).unwrap();
        let prefs = repo::settings::get_runtime_preferences(&conn).unwrap();
        assert!(!prefs.allowed_tools.contains(&tool_a));
        assert!(prefs.allowed_tools.contains(&tool_b));
        assert!(prefs.allowed_tools.contains(&"web.search".to_string()));
    }

    struct ResetOffline;
    impl Drop for ResetOffline {
        fn drop(&mut self) {
            crate::runtime::set_strict_offline_active(false);
        }
    }

    fn http_input(url: String) -> McpServerInput {
        McpServerInput {
            id: None,
            name: "Loopback MCP".into(),
            transport: McpTransport::StreamableHttp,
            enabled: true,
            command: None,
            args: Vec::new(),
            working_directory: None,
            environment_variables: Vec::new(),
            url: Some(url),
            allow_private_network: true,
        }
    }

    #[tokio::test]
    async fn mcp_connect_checks_db_offline_and_audits_blocked_and_cancelled() {
        let _serial = crate::commands::settings::outbound_test_lock().lock().unwrap();
        let _guard = ResetOffline;
        crate::runtime::set_strict_offline_active(false);
        let (state, _) = state();

        // 1. DB strict offline with stale atomic=false blocks before any network hit and audits host:port.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_clone = hits.clone();
        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                hits_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = tokio::io::AsyncWriteExt::write_all(
                    &mut stream,
                    b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\n\r\n",
                )
                .await;
            }
        });
        let info = save(&state, http_input(format!("http://{addr}/mcp"))).await.unwrap();
        {
            let conn = lock_db(&state).unwrap();
            repo::settings::set_strict_offline(&conn, true).unwrap();
        }
        let err = connect(&state, &info.config.id).await.unwrap_err();
        assert!(err.message.contains("离线"), "got: {}", err.message);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 0);
        // Keep another unrelated inflight entry so the assertion's filter visits keys.
        state
            .inflight
            .lock()
            .unwrap()
            .insert("unrelated".into(), CancellationToken::new());
        assert!(state
            .inflight
            .lock()
            .unwrap()
            .keys()
            .all(|k| !k.starts_with("mcp-connect:")));
        state.inflight.lock().unwrap().remove("unrelated");
        {
            let conn = lock_db(&state).unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
            let row = logs.iter().find(|l| l.category == "mcp").unwrap();
            assert_eq!(row.destination, format!("127.0.0.1:{}", addr.port()));
            assert_eq!(row.outcome, "blocked_offline");
            assert_eq!(row.bytes, 0);
            repo::settings::set_strict_offline(&conn, false).unwrap();
        }

        // 1b. Allowed outbound connect reaches the loopback server and surfaces its HTTP 500.
        let server_err = connect(&state, &info.config.id).await.unwrap_err();
        assert!(!server_err.message.is_empty());
        assert!(hits.load(std::sync::atomic::Ordering::SeqCst) >= 1);

        // 2. In-flight connect registers in state.inflight; cancelling aborts and audits cancelled.
        let hang_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hang_addr = hang_listener.local_addr().unwrap();
        let hang_server = tokio::spawn(async move {
            let mut sockets = Vec::new();
            loop {
                match hang_listener.accept().await {
                    Ok((stream, _)) => sockets.push(stream),
                    Err(_) => break,
                }
            }
        });
        let hang_info = save(&state, http_input(format!("http://{hang_addr}/mcp"))).await.unwrap();
        let state_arc = Arc::new(state);
        let st = state_arc.clone();
        let sid = hang_info.config.id.clone();
        let handle = tokio::spawn(async move { connect(&st, &sid).await });
        let key = {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
            loop {
                let found = state_arc
                    .inflight
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(k, _)| k.starts_with("mcp-connect:"))
                    .map(|(k, token)| (k.clone(), token.clone()));
                if let Some((key, token)) = found {
                    break (key, token);
                }
                if tokio::time::Instant::now() >= deadline {
                    panic!("mcp connect did not register an inflight cancellation token");
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        };
        key.1.cancel();
        let result = tokio::time::timeout(std::time::Duration::from_secs(3), handle)
            .await
            .expect("cancelled MCP connect must abort promptly")
            .unwrap();
        let err = result.unwrap_err();
        assert!(err.message.contains("取消"), "got: {}", err.message);
        assert!(!state_arc.inflight.lock().unwrap().contains_key(&key.0));
        {
            let conn = lock_db(&state_arc).unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
            let row = logs
                .iter()
                .find(|l| l.outcome == "cancelled" && l.category == "mcp")
                .expect("cancelled MCP audit row");
            assert_eq!(row.destination, format!("127.0.0.1:{}", hang_addr.port()));
            assert_eq!(row.bytes, 0);
        }
        server.abort();
        hang_server.abort();
    }
}

#[cfg(test)]
mod coverage_gaps {
    use super::*;
    use crate::contract::{CredentialStore, ErrorKind, InMemoryCredentialStore, McpToolInfo};
    use crate::repo;
    use crate::AppState;
    use futures_util::Future;
    use rmcp::model::{
        CallToolRequestParams, CallToolResult, ContentBlock, ErrorData, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerInfo, Tool,
    };
    use rmcp::service::{RequestContext, RoleServer};
    use rmcp::transport::streamable_http_server::{
        session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
    };
    use rmcp::ServerHandler;
    use serde_json::json;
    use std::sync::Arc;
    use tauri::State;

    fn state_ref(state: &AppState) -> State<'_, AppState> {
        assert_eq!(
            std::mem::size_of::<State<'_, AppState>>(),
            std::mem::size_of::<&AppState>()
        );
        unsafe { std::mem::transmute::<&AppState, State<'_, AppState>>(state) }
    }

    fn state() -> (AppState, Arc<InMemoryCredentialStore>) {
        let creds = Arc::new(InMemoryCredentialStore::new());
        (
            AppState::new(repo::test_conn(), creds.clone()),
            creds,
        )
    }

    fn stdio_input(command: &str) -> McpServerInput {
        McpServerInput {
            id: None,
            name: "Fixture".into(),
            transport: McpTransport::Stdio,
            enabled: true,
            command: Some(command.into()),
            args: Vec::new(),
            working_directory: None,
            environment_variables: vec!["TOKEN".into()],
            url: None,
            allow_private_network: false,
        }
    }

    fn http_input(url: &str) -> McpServerInput {
        McpServerInput {
            id: None,
            name: "HTTP fixture".into(),
            transport: McpTransport::StreamableHttp,
            enabled: true,
            command: None,
            args: Vec::new(),
            working_directory: None,
            environment_variables: Vec::new(),
            url: Some(url.into()),
            allow_private_network: true,
        }
    }

    struct FailingCredentialStore;

    impl CredentialStore for FailingCredentialStore {
        fn set(&self, _provider_id: &str, _secret: &str) -> crate::contract::AppResult<()> {
            Ok(())
        }
        fn get(&self, _provider_id: &str) -> crate::contract::AppResult<Option<String>> {
            Err(crate::contract::AppError::internal("credential read failed"))
        }
        fn delete(&self, _provider_id: &str) -> crate::contract::AppResult<()> {
            Ok(())
        }
    }

    #[derive(Clone)]
    struct FixtureServer {
        tools_enabled: bool,
        status_message: Option<String>,
    }

    impl ServerHandler for FixtureServer {
        fn get_info(&self) -> ServerInfo {
            let capabilities = if self.tools_enabled {
                ServerCapabilities::builder().enable_tools().build()
            } else {
                ServerCapabilities::default()
            };
            ServerInfo::new(capabilities)
        }

        fn list_tools(
            &self,
            _request: Option<PaginatedRequestParams>,
            _context: RequestContext<RoleServer>,
        ) -> impl Future<Output = Result<ListToolsResult, ErrorData>> + Send + '_ {
            std::future::ready(Ok(ListToolsResult::with_all_items(vec![Tool::new(
                "echo",
                "echo fixture",
                json!({"type":"object","properties":{"text":{"type":"string"}}})
                    .as_object()
                    .cloned()
                    .unwrap(),
            )])))
        }

        fn call_tool(
            &self,
            request: CallToolRequestParams,
            _context: RequestContext<RoleServer>,
        ) -> impl Future<Output = Result<CallToolResult, ErrorData>> + Send + '_ {
            let _ = self.status_message.clone();
            async move {
                Ok(CallToolResult::success(vec![ContentBlock::text(format!(
                    "echo:{}",
                    request.name
                ))]))
            }
        }
    }

    async fn start_server(tools_enabled: bool) -> (String, CancellationToken, tokio::task::JoinHandle<()>) {
        let shutdown = CancellationToken::new();
        let service_shutdown = shutdown.child_token();
        let fixture = FixtureServer {
            tools_enabled,
            status_message: None,
        };
        let service: StreamableHttpService<FixtureServer, LocalSessionManager> =
            StreamableHttpService::new(
                move || Ok(fixture.clone()),
                Default::default(),
                StreamableHttpServerConfig::default()
                    .with_sse_keep_alive(None)
                    .with_cancellation_token(service_shutdown),
            );
        let app = axum::Router::new().nest_service("/mcp", service);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task_shutdown = shutdown.clone();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(task_shutdown.cancelled_owned())
                .await;
        });
        (format!("http://{addr}/mcp"), shutdown, task)
    }

    #[tokio::test]
    async fn save_validation_credential_edges_and_wrappers() {
        let (state, creds) = state();
        let exe = std::env::current_exe().unwrap().to_string_lossy().into_owned();

        // Unknown id on save -> NotFound.
        let mut missing = stdio_input(&exe);
        missing.id = Some("missing".into());
        assert_eq!(save(&state, missing).await.unwrap_err().kind, ErrorKind::NotFound);

        // Whitespace working_directory / url are normalized to None; changed config disconnects.
        let mut input = stdio_input(&exe);
        input.working_directory = Some("   ".into());
        let saved = mcp_server_save(state_ref(&state), input.clone()).await.unwrap();
        assert_eq!(saved.config.working_directory, None);
        assert_eq!(saved.status_message.as_deref(), Some("Disconnected; servers are only started after an explicit user action"));
        assert_eq!(mcp_server_list(state_ref(&state)).unwrap().len(), 1);

        // Disabled server status message.
        let mut disabled = input.clone();
        disabled.id = Some(saved.config.id.clone());
        disabled.enabled = false;
        let disabled_info = save(&state, disabled).await.unwrap();
        assert_eq!(disabled_info.status_message.as_deref(), Some("Server is disabled; it will not be started"));

        // Changing stdio env vars deletes removed credential.
        set_credential(&state, &saved.config.id, "TOKEN", "secret")
            .await
            .unwrap();
        let mut changed = input.clone();
        changed.id = Some(saved.config.id.clone());
        changed.environment_variables = vec!["OTHER".into()];
        save(&state, changed).await.unwrap();
        assert!(creds.get(&credential_id(&saved.config.id, "TOKEN")).unwrap().is_none());

        // Secret validation errors.
        let mut http = http_input("http://127.0.0.1:9/mcp");
        http.id = Some(saved.config.id.clone());
        // Switching the existing server from stdio to HTTP validates the new config and disconnects.
        let http_saved = save(&state, http.clone()).await.unwrap();
        assert_eq!(http_saved.config.transport, McpTransport::StreamableHttp);
        let http_id = http_saved.config.id.clone();
        assert!(set_credential(&state, &http_id, "wrong", "x").await.unwrap_err().message.contains("not allowed"));
        assert!(set_credential(&state, &http_id, MCP_HTTP_CREDENTIAL_NAME, "   ")
            .await
            .unwrap_err()
            .message
            .contains("between 1 and 16384"));
        let too_long = "x".repeat(16_385);
        assert!(set_credential(&state, &http_id, MCP_HTTP_CREDENTIAL_NAME, &too_long)
            .await
            .unwrap_err()
            .message
            .contains("between 1 and 16384"));
        assert!(clear_credential(&state, &http_id, "wrong").await.unwrap_err().message.contains("not allowed"));
        assert!(clear_credential(&state, &http_id, MCP_HTTP_CREDENTIAL_NAME).await.is_ok());
        mcp_server_set_credential(
            state_ref(&state),
            http_id.clone(),
            MCP_HTTP_CREDENTIAL_NAME.to_string(),
            "token".into(),
        )
        .await
        .unwrap();
        assert_eq!(
            mcp_server_list(state_ref(&state))
                .unwrap()
                .into_iter()
                .find(|i| i.config.id == http_id)
                .unwrap()
                .configured_credentials,
            vec![MCP_HTTP_CREDENTIAL_NAME.to_string()]
        );
        mcp_server_clear_credential(
            state_ref(&state),
            http_id.clone(),
            MCP_HTTP_CREDENTIAL_NAME.to_string(),
        )
        .await
        .unwrap();
        assert!(creds
            .get(&credential_id(&http_id, MCP_HTTP_CREDENTIAL_NAME))
            .unwrap()
            .is_none());

        // Missing records for remove/disconnect/connect/get_config.
        assert_eq!(remove(&state, "missing").await.unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(disconnect(&state, "missing").await.unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(connect(&state, "missing").await.unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(get_config(&state, "missing").unwrap_err().kind, ErrorKind::NotFound);
        assert_eq!(
            set_credential(&state, "missing", "TOKEN", "x").await.unwrap_err().kind,
            ErrorKind::NotFound
        );
        assert_eq!(
            clear_credential(&state, "missing", "TOKEN").await.unwrap_err().kind,
            ErrorKind::NotFound
        );

        // Stdio connect fails cleanly with destination fallback to server name.
        let missing_bin = std::env::temp_dir()
            .join(format!("mc-missing-mcp-bin-{}", repo::new_id()))
            .to_string_lossy()
            .into_owned();
        let mut stdio = stdio_input(&missing_bin);
        stdio.environment_variables = Vec::new();
        let stdio_saved = save(&state, stdio).await.unwrap();
        let err = connect(&state, &stdio_saved.config.id).await.unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound);

        // Credential store read failure propagates through list/server_info.
        let mut failing_state = AppState::new(
            repo::test_conn(),
            Arc::new(InMemoryCredentialStore::new()),
        );
        failing_state.creds = Arc::new(FailingCredentialStore);
        failing_state.creds.set("noop", "secret").unwrap();
        failing_state.creds.delete("noop").unwrap();
        {
            let conn = lock_db(&failing_state).unwrap();
            repo::mcp::save_config(
                &conn,
                McpServerConfig {
                    id: "failing-server".into(),
                    name: "Failing".into(),
                    transport: McpTransport::Stdio,
                    enabled: true,
                    command: Some(exe),
                    args: Vec::new(),
                    working_directory: None,
                    environment_variables: vec!["TOKEN".into()],
                    url: None,
                    allow_private_network: false,
                },
            )
            .unwrap();
        }
        assert!(list(&failing_state)
            .unwrap_err()
            .message
            .contains("credential read failed"));

        // Wrapper remove/clear/list.
        mcp_server_remove(state_ref(&state), http_id.clone()).await.unwrap();
        assert!(get_config(&state, &http_id).is_err());
    }

    #[tokio::test]
    async fn connect_disconnect_and_list_against_real_loopback_mcp_server() {
        let (state, _) = state();
        let (url, shutdown, task) = start_server(true).await;
        let mut input = http_input(&url);
        input.url = Some(format!("  {url}  "));
        let saved = mcp_server_save(state_ref(&state), input).await.unwrap();
        assert_eq!(saved.config.url.as_deref(), Some(url.as_str()));
        assert!(!saved.connected);

        // Connect via wrapper: discovery metadata persisted and returned.
        let info = mcp_server_connect(state_ref(&state), saved.config.id.clone())
            .await
            .unwrap();
        assert!(info.connected);
        assert_eq!(info.tools.len(), 1);
        assert_eq!(info.tools[0].name, "echo");
        assert!(info.protocol_version.is_some());
        assert!(state.inflight.lock().unwrap().is_empty());

        // Listed info includes persisted discovery while connected.
        let listed = mcp_server_list(state_ref(&state)).unwrap();
        assert!(listed[0].connected);
        assert_eq!(listed[0].tools.len(), 1);

        // Call the registered tool so the fixture server's call_tool handler runs.
        let registry_name = info.tools[0].registry_name.clone().unwrap();
        let tool = state.tools.resolve_model_tool_name(&registry_name).unwrap();
        let output = tool
            .execute(
                crate::tools::ToolContext {
                    conversation_id: "conv".into(),
                    assistant_message_id: "msg".into(),
                    request_id: "req".into(),
                    call_id: "call".into(),
                },
                json!({"text": "hi"}),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(output.content.contains("echo:echo"));

        // server_info_with_discovery connected branch with explicit status message.
        let record = repo::mcp::list(&*lock_db(&state).unwrap())
            .unwrap()
            .into_iter()
            .find(|r| r.config.id == saved.config.id)
            .unwrap();
        let with_discovery = server_info_with_discovery(
            &state,
            record.clone(),
            Some(McpDiscovery {
                tools: vec![McpToolInfo {
                    name: "echo".into(),
                    registry_name: Some("mcp.echo".into()),
                    title: None,
                    description: "d".into(),
                    input_schema: json!({"type":"object"}),
                    supported: true,
                    unsupported_reason: None,
                }],
                protocol_version: Some("v-test".into()),
                status_message: Some("custom status".into()),
            }),
        )
        .unwrap();
        assert_eq!(with_discovery.status_message.as_deref(), Some("custom status"));
        assert_eq!(with_discovery.protocol_version.as_deref(), Some("v-test"));

        // Disconnect via wrapper.
        let disconnected = mcp_server_disconnect(state_ref(&state), saved.config.id.clone())
            .await
            .unwrap();
        assert!(!disconnected.connected);
        assert_eq!(
            disconnected.status_message.as_deref(),
            Some("Disconnected; servers are only started after an explicit user action")
        );

        // Connect a server that advertises no tools: status message from discovery.
        let (no_tool_url, shutdown2, task2) = start_server(false).await;
        let no_tool_saved = save(&state, http_input(&no_tool_url)).await.unwrap();
        let no_tool_info = connect(&state, &no_tool_saved.config.id).await.unwrap();
        assert!(no_tool_info.tools.is_empty());
        assert!(no_tool_info
            .status_message
            .as_deref()
            .unwrap()
            .contains("did not advertise"));

        shutdown.cancel();
        shutdown2.cancel();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), task).await;
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), task2).await;
    }
}
