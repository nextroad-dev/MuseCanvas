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
        assert!(state
            .inflight
            .lock()
            .unwrap()
            .keys()
            .all(|k| !k.starts_with("mcp-connect:")));
        {
            let conn = lock_db(&state).unwrap();
            let logs = repo::settings::list_outbound_audit(&conn, Some(10)).unwrap();
            let row = logs.iter().find(|l| l.category == "mcp").unwrap();
            assert_eq!(row.destination, format!("127.0.0.1:{}", addr.port()));
            assert_eq!(row.outcome, "blocked_offline");
            assert_eq!(row.bytes, 0);
            repo::settings::set_strict_offline(&conn, false).unwrap();
        }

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
