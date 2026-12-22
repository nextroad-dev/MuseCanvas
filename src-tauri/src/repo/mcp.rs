//! Local MCP configuration and last-known tool metadata stored in settings.
//! Credentials are kept exclusively in the OS credential store.

use super::settings;
use crate::contract::{AppError, AppResult, McpServerConfig, McpToolInfo};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

const SETTINGS_KEY: &str = "mcp.servers.v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredMcpServer {
    pub config: McpServerConfig,
    pub tools: Vec<McpToolInfo>,
    pub protocol_version: Option<String>,
    pub status_message: Option<String>,
}

pub fn list(conn: &Connection) -> AppResult<Vec<StoredMcpServer>> {
    let Some(json) = settings::get(conn, SETTINGS_KEY)? else {
        return Ok(Vec::new());
    };
    let mut servers: Vec<StoredMcpServer> = serde_json::from_str(&json)
        .map_err(|_| AppError::internal("stored MCP server configuration is invalid"))?;
    servers.sort_by(|left, right| left.config.name.cmp(&right.config.name));
    Ok(servers)
}

pub fn save_config(conn: &Connection, config: McpServerConfig) -> AppResult<()> {
    let mut servers = read_unsorted(conn)?;
    if let Some(server) = servers
        .iter_mut()
        .find(|server| server.config.id == config.id)
    {
        if server.config != config {
            server.tools.clear();
            server.protocol_version = None;
            server.status_message = None;
        }
        server.config = config;
    } else {
        servers.push(StoredMcpServer {
            config,
            tools: Vec::new(),
            protocol_version: None,
            status_message: None,
        });
    }
    write(conn, &servers)
}

pub fn update_discovery(
    conn: &Connection,
    id: &str,
    tools: Vec<McpToolInfo>,
    protocol_version: Option<String>,
    status_message: Option<String>,
) -> AppResult<()> {
    let mut servers = read_unsorted(conn)?;
    let server = servers
        .iter_mut()
        .find(|server| server.config.id == id)
        .ok_or_else(|| AppError::not_found("MCP server not found"))?;
    server.tools = tools;
    server.protocol_version = protocol_version;
    server.status_message = status_message;
    write(conn, &servers)
}

pub fn remove(conn: &Connection, id: &str) -> AppResult<()> {
    let mut servers = read_unsorted(conn)?;
    let original_len = servers.len();
    servers.retain(|server| server.config.id != id);
    if servers.len() == original_len {
        return Err(AppError::not_found("MCP server not found"));
    }
    write(conn, &servers)
}

fn read_unsorted(conn: &Connection) -> AppResult<Vec<StoredMcpServer>> {
    let Some(json) = settings::get(conn, SETTINGS_KEY)? else {
        return Ok(Vec::new());
    };
    serde_json::from_str(&json)
        .map_err(|_| AppError::internal("stored MCP server configuration is invalid"))
}

fn write(conn: &Connection, servers: &[StoredMcpServer]) -> AppResult<()> {
    settings::set(conn, SETTINGS_KEY, &serde_json::to_string(servers)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{McpTransport, SettingEntry};
    use crate::repo::test_conn;

    fn config(id: &str, enabled: bool) -> McpServerConfig {
        McpServerConfig {
            id: id.into(),
            name: "Local fixture".into(),
            transport: McpTransport::Stdio,
            enabled,
            command: Some("C:\\tools\\fixture.exe".into()),
            args: Vec::new(),
            working_directory: None,
            environment_variables: vec!["FIXTURE_TOKEN".into()],
            url: None,
            allow_private_network: false,
        }
    }

    #[test]
    fn saves_config_and_discovery_metadata_without_secret_values() {
        let conn = test_conn();
        save_config(&conn, config("server-1", true)).unwrap();
        let tools = vec![McpToolInfo {
            name: "echo".into(),
            registry_name: Some("mcp.server.echo".into()),
            title: None,
            description: "Fixture tool".into(),
            input_schema: serde_json::json!({"type":"object"}),
            supported: true,
            unsupported_reason: None,
        }];
        update_discovery(
            &conn,
            "server-1",
            tools.clone(),
            Some("2025-11-25".into()),
            None,
        )
        .unwrap();
        assert_eq!(list(&conn).unwrap()[0].tools, tools);
        save_config(&conn, config("server-1", false)).unwrap();
        let stored = list(&conn).unwrap();
        assert!(!stored[0].config.enabled);
        assert!(stored[0].tools.is_empty());

        let entries = crate::repo::settings::list_all(&conn).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries
            .iter()
            .any(|entry: &SettingEntry| entry.key == SETTINGS_KEY));
        assert!(!entries
            .iter()
            .any(|entry| entry.value.contains("fixture-secret")));
    }

    #[test]
    fn remove_only_deletes_the_requested_server_record() {
        let conn = test_conn();
        save_config(&conn, config("server-1", true)).unwrap();
        save_config(&conn, config("server-2", true)).unwrap();
        remove(&conn, "server-1").unwrap();
        assert_eq!(list(&conn).unwrap().len(), 1);
        assert_eq!(list(&conn).unwrap()[0].config.id, "server-2");
        assert_eq!(
            remove(&conn, "missing").unwrap_err().kind,
            crate::contract::ErrorKind::NotFound
        );
    }

    #[test]
    fn corrupt_settings_and_update_edge_cases() {
        let conn = test_conn();
        settings::set(&conn, SETTINGS_KEY, "{not-json").unwrap();
        assert_eq!(
            list(&conn).unwrap_err().kind,
            crate::contract::ErrorKind::Internal
        );
        assert_eq!(
            save_config(&conn, config("x", true)).unwrap_err().kind,
            crate::contract::ErrorKind::Internal
        );
        assert_eq!(
            remove(&conn, "x").unwrap_err().kind,
            crate::contract::ErrorKind::Internal
        );

        settings::delete(&conn, SETTINGS_KEY).unwrap();
        // Saving an identical config keeps existing discovery metadata intact.
        save_config(&conn, config("server-1", true)).unwrap();
        let tools = vec![McpToolInfo {
            name: "echo".into(),
            registry_name: None,
            title: None,
            description: "Fixture tool".into(),
            input_schema: serde_json::json!({"type":"object"}),
            supported: true,
            unsupported_reason: None,
        }];
        update_discovery(&conn, "server-1", tools.clone(), Some("v1".into()), Some("ok".into())).unwrap();
        save_config(&conn, config("server-1", true)).unwrap();
        let stored = list(&conn).unwrap();
        assert_eq!(stored[0].tools, tools);
        assert_eq!(stored[0].protocol_version.as_deref(), Some("v1"));

        // Updating discovery for an unknown server is NotFound.
        assert_eq!(
            update_discovery(&conn, "missing", vec![], None, None)
                .unwrap_err()
                .kind,
            crate::contract::ErrorKind::NotFound
        );
    }
}
