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

const MAX_CREDENTIAL_CHARS: usize = 16_384;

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
    let config = {
        let conn = lock_db(state)?;
        repo::mcp::list(&conn)?
            .into_iter()
            .find(|record| record.config.id == server_id)
            .map(|record| record.config)
            .ok_or_else(|| AppError::not_found("MCP server not found"))?
    };
    let discovery = state.mcp.connect(&config).await?;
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

    #[tokio::test]
    async fn mcp_command_error_paths_and_streamable_http_credentials() {
        let (state, creds) = state();

        // Updating an unknown id returns NotFound; blank optional fields are trimmed away.
        let mut unknown = input();
        unknown.id = Some("missing".into());
        assert_eq!(
            save(&state, unknown).await.unwrap_err().kind,
            crate::contract::ErrorKind::NotFound
        );
        let mut trimmed = input();
        trimmed.working_directory = Some("   ".into());
        trimmed.url = Some("   ".into());
        trimmed.enabled = false;
        let trimmed_info = save(&state, trimmed).await.unwrap();
        assert!(trimmed_info.config.working_directory.is_none());
        assert!(trimmed_info.config.url.is_none());
        assert!(!trimmed_info.connected);
        assert_eq!(
            trimmed_info.status_message.as_deref(),
            Some("Server is disabled; it will not be started")
        );

        // Credential validation errors.
        assert_eq!(
            set_credential(&state, &trimmed_info.config.id, "FIXTURE_TOKEN", "   ")
                .await
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );
        let too_long = "x".repeat(MAX_CREDENTIAL_CHARS + 1);
        assert_eq!(
            set_credential(&state, &trimmed_info.config.id, "FIXTURE_TOKEN", &too_long)
                .await
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );
        assert_eq!(
            clear_credential(&state, &trimmed_info.config.id, "UNLISTED")
                .await
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::Invalid
        );
        assert_eq!(
            set_credential(&state, "missing", "FIXTURE_TOKEN", "secret")
                .await
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::NotFound
        );
        assert_eq!(
            clear_credential(&state, "missing", "FIXTURE_TOKEN")
                .await
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::NotFound
        );

        // Streamable HTTP server uses the single HTTP credential slot.
        let mut http = input();
        http.name = "HTTP fixture".into();
        http.transport = McpTransport::StreamableHttp;
        http.command = None;
        http.args.clear();
        http.environment_variables.clear();
        http.url = Some("https://mcp.example.com/mcp".into());
        let http_info = save(&state, http).await.unwrap();
        set_credential(
            &state,
            &http_info.config.id,
            MCP_HTTP_CREDENTIAL_NAME,
            " bearer-secret ",
        )
        .await
        .unwrap();
        let listed = list(&state).unwrap();
        let http_listed = listed
            .iter()
            .find(|item| item.config.id == http_info.config.id)
            .unwrap();
        assert!(http_listed
            .configured_credentials
            .contains(&MCP_HTTP_CREDENTIAL_NAME.to_string()));
        assert_eq!(
            creds
                .get(&credential_id(
                    &http_info.config.id,
                    MCP_HTTP_CREDENTIAL_NAME
                ))
                .unwrap()
                .as_deref(),
            Some("bearer-secret")
        );
        clear_credential(&state, &http_info.config.id, MCP_HTTP_CREDENTIAL_NAME)
            .await
            .unwrap();
        assert!(list(&state)
            .unwrap()
            .iter()
            .find(|item| item.config.id == http_info.config.id)
            .unwrap()
            .configured_credentials
            .is_empty());

        // Missing server paths for remove/connect/disconnect.
        assert_eq!(
            remove(&state, "missing").await.unwrap_err().kind,
            crate::contract::ErrorKind::NotFound
        );
        assert_eq!(
            connect(&state, "missing").await.unwrap_err().kind,
            crate::contract::ErrorKind::NotFound
        );
        assert_eq!(
            disconnect(&state, "missing").await.unwrap_err().kind,
            crate::contract::ErrorKind::NotFound
        );

        // Connecting a stdio fixture with a non-existent binary fails locally.
        assert!(connect(&state, &trimmed_info.config.id).await.is_err());
        let dis = disconnect(&state, &http_info.config.id).await.unwrap();
        assert!(!dis.connected);
        assert!(dis.status_message.unwrap().contains("Disconnected"));
    }
}
