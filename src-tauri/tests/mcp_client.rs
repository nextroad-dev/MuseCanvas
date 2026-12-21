use std::{
    future::Future,
    net::SocketAddr,
    path::PathBuf,
    process::Command,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use musecanvas_lib::{
    contract::{CredentialStore, InMemoryCredentialStore, McpServerConfig, McpTransport},
    tools::{mcp::McpManager, ToolContext, ToolRegistry},
};
use rmcp::{
    model::{
        CallToolRequestParams, CallToolResult, ContentBlock, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerInfo, Tool,
    },
    service::{RequestContext, RoleServer},
    transport::streamable_http_server::{
        session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
    },
    ServerHandler,
};
use serde_json::{json, Value};
use tokio::{net::TcpListener, task::JoinHandle};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Clone)]
struct FixtureServer {
    tools_enabled: bool,
    calls: Arc<AtomicUsize>,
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
        request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListToolsResult, rmcp::ErrorData>> + Send + '_ {
        let page = request.and_then(|params| params.cursor);
        std::future::ready(Ok(if page.as_deref() == Some("next") {
            ListToolsResult::with_all_items(vec![fixture_tool("large"), fixture_tool("wait")])
        } else {
            let mut result =
                ListToolsResult::with_all_items(vec![fixture_tool("echo"), fixture_tool("fail")]);
            result.next_cursor = Some("next".into());
            result
        }))
    }

    fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<CallToolResult, rmcp::ErrorData>> + Send + '_ {
        let calls = self.calls.clone();
        async move {
            calls.fetch_add(1, Ordering::SeqCst);
            let text = request
                .arguments
                .as_ref()
                .and_then(|arguments| arguments.get("text"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            match request.name.as_ref() {
                "echo" => Ok(CallToolResult::success(vec![ContentBlock::text(format!(
                    "fixture echoed: {text}"
                ))])),
                "fail" => Ok(CallToolResult::error(vec![ContentBlock::text(
                    "fixture tool error",
                )])),
                "large" => Ok(CallToolResult::success(vec![ContentBlock::text(
                    "x".repeat(33 * 1024),
                )])),
                "wait" => {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    Ok(CallToolResult::success(vec![ContentBlock::text(
                        "wait completed",
                    )]))
                }
                _ => Ok(CallToolResult::error(vec![ContentBlock::text(
                    "unknown fixture tool",
                )])),
            }
        }
    }
}

fn fixture_tool(name: &'static str) -> Tool {
    let schema = json!({
        "type": "object",
        "properties": { "text": { "type": "string" } },
        "required": ["text"],
        "additionalProperties": false
    })
    .as_object()
    .cloned()
    .expect("object schema");
    Tool::new(name, "Local MCP fixture tool", schema)
}

struct RunningHttpServer {
    url: String,
    shutdown: CancellationToken,
    task: JoinHandle<()>,
}

async fn start_http_server(tools_enabled: bool) -> RunningHttpServer {
    let shutdown = CancellationToken::new();
    let service_shutdown = shutdown.child_token();
    let fixture = FixtureServer {
        tools_enabled,
        calls: Arc::new(AtomicUsize::new(0)),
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
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address: SocketAddr = listener.local_addr().unwrap();
    let task_shutdown = shutdown.clone();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(task_shutdown.cancelled_owned())
            .await;
    });
    RunningHttpServer {
        url: format!("http://{address}/mcp"),
        shutdown,
        task,
    }
}

async fn start_unauthorized_http_server() -> RunningHttpServer {
    async fn unauthorized() -> impl axum::response::IntoResponse {
        (
            axum::http::StatusCode::UNAUTHORIZED,
            [(axum::http::header::WWW_AUTHENTICATE, "Bearer realm=\"mcp\"")],
            "authentication required",
        )
    }

    let shutdown = CancellationToken::new();
    let app = axum::Router::new().route("/mcp", axum::routing::post(unauthorized));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address: SocketAddr = listener.local_addr().unwrap();
    let task_shutdown = shutdown.clone();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(task_shutdown.cancelled_owned())
            .await;
    });
    RunningHttpServer {
        url: format!("http://{address}/mcp"),
        shutdown,
        task,
    }
}

fn server_config(id: &str, name: &str, url: &str, enabled: bool) -> McpServerConfig {
    McpServerConfig {
        id: id.to_owned(),
        name: name.to_owned(),
        transport: McpTransport::StreamableHttp,
        enabled,
        command: None,
        args: Vec::new(),
        working_directory: None,
        environment_variables: Vec::new(),
        url: Some(url.to_owned()),
        allow_private_network: true,
    }
}

fn tool_context() -> ToolContext {
    ToolContext {
        conversation_id: Uuid::now_v7().to_string(),
        assistant_message_id: Uuid::now_v7().to_string(),
        request_id: Uuid::now_v7().to_string(),
        call_id: Uuid::now_v7().to_string(),
    }
}

async fn execute_registered(
    registry: &ToolRegistry,
    name: &str,
    arguments: Value,
    cancel: CancellationToken,
) -> musecanvas_lib::contract::AppResult<String> {
    let definition = registry
        .definitions_for(&[name.to_owned()])?
        .into_iter()
        .next()
        .expect("registered definition");
    let tool = registry.resolve_wire_name(&definition.name)?;
    tool.execute(tool_context(), arguments, cancel)
        .await
        .map(|output| output.content)
}

#[tokio::test]
async fn streamable_http_lists_pages_isolates_servers_and_closes_dead_sessions() {
    let registry = Arc::new(ToolRegistry::new());
    let credentials = Arc::new(InMemoryCredentialStore::new());
    let manager = McpManager::new(registry.clone(), credentials);
    let first_server = start_http_server(true).await;
    let second_server = start_http_server(true).await;

    let first_id = Uuid::now_v7().to_string();
    let second_id = Uuid::now_v7().to_string();
    let first = manager
        .connect(&server_config(
            &first_id,
            "First fixture",
            &first_server.url,
            true,
        ))
        .await
        .unwrap();
    let second = manager
        .connect(&server_config(
            &second_id,
            "Second fixture",
            &second_server.url,
            true,
        ))
        .await
        .unwrap();

    assert_eq!(first.protocol_version.as_deref(), Some("2025-11-25"));
    assert_eq!(first.tools.len(), 4, "tools/list cursor must be followed");
    assert_eq!(second.tools.len(), 4);
    let first_echo = first.tools.iter().find(|tool| tool.name == "echo").unwrap();
    let second_echo = second
        .tools
        .iter()
        .find(|tool| tool.name == "echo")
        .unwrap();
    let first_name = first_echo.registry_name.as_deref().unwrap();
    let second_name = second_echo.registry_name.as_deref().unwrap();
    assert_ne!(
        first_name, second_name,
        "same remote names are service-scoped"
    );
    assert_eq!(registry.list().unwrap().len(), 8);
    // Persisted registry_name stays hash-scoped, while model-facing wire_name is human-readable.
    let first_def = registry
        .definitions_for(&[first_name.to_owned()])
        .unwrap()
        .remove(0);
    assert!(
        first_def.name.starts_with("mcp_echo_"),
        "expected readable wire_name, got {}",
        first_def.name
    );

    let echoed = execute_registered(
        &registry,
        first_name,
        json!({"text": "hello"}),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert!(echoed.contains("fixture echoed: hello"));

    let fail_name = first
        .tools
        .iter()
        .find(|tool| tool.name == "fail")
        .unwrap()
        .registry_name
        .as_deref()
        .unwrap();
    let failure = execute_registered(
        &registry,
        fail_name,
        json!({"text": "unused"}),
        CancellationToken::new(),
    )
    .await
    .unwrap_err();
    assert_eq!(failure.kind, musecanvas_lib::contract::ErrorKind::Provider);
    assert!(
        failure.message.contains("fixture tool error"),
        "remote MCP error detail should be preserved: {}",
        failure.message
    );

    let large_name = first
        .tools
        .iter()
        .find(|tool| tool.name == "large")
        .unwrap()
        .registry_name
        .as_deref()
        .unwrap();
    let large = execute_registered(
        &registry,
        large_name,
        json!({"text": "unused"}),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert!(large.contains("[MCP output truncated at 32 KiB]"));
    assert!(large.len() <= 32 * 1024);

    let wait_name = first
        .tools
        .iter()
        .find(|tool| tool.name == "wait")
        .unwrap()
        .registry_name
        .as_deref()
        .unwrap()
        .to_owned();
    let cancel = CancellationToken::new();
    let execution = tokio::spawn({
        let registry = registry.clone();
        let cancel = cancel.clone();
        async move { execute_registered(&registry, &wait_name, json!({"text": "unused"}), cancel).await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    cancel.cancel();
    assert!(execution.await.unwrap().is_err());
    assert!(!manager.is_connected(&first_id).unwrap());
    assert!(registry.list().unwrap().iter().all(|tool| !tool
        .name
        .starts_with(&format!("mcp.{}.", first_id.replace('-', "")))));
    assert!(registry.definitions_for(&[first_name.to_owned()]).is_err());

    let second_result = execute_registered(
        &registry,
        second_name,
        json!({"text": "still connected"}),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert!(second_result.contains("still connected"));

    let reconnected = manager
        .connect(&server_config(
            &first_id,
            "First fixture",
            &first_server.url,
            true,
        ))
        .await
        .unwrap();
    assert_eq!(reconnected.tools.len(), 4);
    manager.disconnect_all().await.unwrap();
    assert!(registry.list().unwrap().is_empty());

    first_server.shutdown.cancel();
    second_server.shutdown.cancel();
    let _ = first_server.task.await;
    let _ = second_server.task.await;
}

#[tokio::test]
async fn streamable_http_auth_challenges_are_classified_as_auth_errors() {
    let registry = Arc::new(ToolRegistry::new());
    let manager = McpManager::new(registry, Arc::new(InMemoryCredentialStore::new()));
    let server = start_unauthorized_http_server().await;
    let id = Uuid::now_v7().to_string();
    let error = manager
        .connect(&server_config(&id, "Auth fixture", &server.url, true))
        .await
        .unwrap_err();

    assert_eq!(error.kind, musecanvas_lib::contract::ErrorKind::Auth);
    assert!(error.message.contains("OAuth is not supported"));
    server.shutdown.cancel();
    let _ = server.task.await;
}

#[tokio::test]
async fn server_without_tool_capability_stays_connected_without_registering_tools() {
    let registry = Arc::new(ToolRegistry::new());
    let manager = McpManager::new(registry.clone(), Arc::new(InMemoryCredentialStore::new()));
    let server = start_http_server(false).await;
    let id = Uuid::now_v7().to_string();
    let discovery = manager
        .connect(&server_config(&id, "No tools", &server.url, true))
        .await
        .unwrap();

    assert!(discovery.tools.is_empty());
    assert!(discovery
        .status_message
        .as_deref()
        .is_some_and(|message| message.contains("did not advertise tool support")));
    assert!(registry.list().unwrap().is_empty());
    assert!(manager.is_connected(&id).unwrap());
    manager.disconnect(&id).await.unwrap();
    server.shutdown.cancel();
    let _ = server.task.await;
}

fn compile_stdio_fixture() -> (PathBuf, PathBuf) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("mcp-test-fixtures")
        .join(Uuid::now_v7().to_string());
    std::fs::create_dir_all(&root).unwrap();
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("mcp_stdio_fixture.rs");
    let executable = root.join(if cfg!(windows) {
        "mcp-stdio-fixture.exe"
    } else {
        "mcp-stdio-fixture"
    });
    let status = Command::new("rustc")
        .env("TMP", &root)
        .env("TEMP", &root)
        .arg("--edition=2021")
        .arg(&source)
        .arg("-o")
        .arg(&executable)
        .status()
        .expect("rustc is available alongside cargo");
    assert!(status.success(), "stdio MCP fixture must compile");
    (root, executable)
}

struct ParentEnvGuard(String);

impl Drop for ParentEnvGuard {
    fn drop(&mut self) {
        std::env::remove_var(&self.0);
    }
}

#[tokio::test]
async fn stdio_process_receives_only_whitelisted_credentials_and_is_reaped_on_disconnect() {
    let (temp_dir, executable) = compile_stdio_fixture();
    let canary_name = format!("MUSECANVAS_MCP_CANARY_{}", Uuid::now_v7().simple());
    std::env::set_var(&canary_name, "must not be inherited by the MCP child");
    let _parent_env_guard = ParentEnvGuard(canary_name.clone());
    let stop_marker = temp_dir.join("stopped.marker");
    let id = Uuid::now_v7().to_string();
    let credentials = Arc::new(InMemoryCredentialStore::new());
    credentials
        .set(
            &musecanvas_lib::tools::mcp::credential_id(&id, "MCP_FIXTURE_STOP_MARKER"),
            stop_marker.to_string_lossy().as_ref(),
        )
        .unwrap();
    let registry = Arc::new(ToolRegistry::new());
    let manager = McpManager::new(registry.clone(), credentials);
    let config = McpServerConfig {
        id: id.clone(),
        name: "stdio fixture".into(),
        transport: McpTransport::Stdio,
        enabled: true,
        command: Some(executable.to_string_lossy().into_owned()),
        args: vec![canary_name],
        working_directory: Some(temp_dir.to_string_lossy().into_owned()),
        environment_variables: vec!["MCP_FIXTURE_STOP_MARKER".into()],
        url: None,
        allow_private_network: false,
    };

    let discovery = manager.connect(&config).await.unwrap();
    assert_eq!(discovery.tools.len(), 1);
    let tool_name = discovery.tools[0].registry_name.as_deref().unwrap();
    let output = execute_registered(
        &registry,
        tool_name,
        json!({"text": "stdio"}),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert!(output.contains("stdio fixture result; inherited=false"));

    manager.disconnect(&id).await.unwrap();
    assert!(registry.list().unwrap().is_empty());
    let mut stopped = false;
    for _ in 0..40 {
        if stop_marker.exists() {
            stopped = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        stopped,
        "stdio child should observe EOF and exit on disconnect"
    );
    let _ = std::fs::remove_dir_all(temp_dir);
}
