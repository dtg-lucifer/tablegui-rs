use crate::backup::{self, BackupDirection, BackupRequest, PgBackupFormat};
use crate::codegen::{self, CodegenLang, SchemaHealthSeverity};
use crate::crypto::{self, EncryptedVaultFile, UnlockSecret};
use crate::db;
use crate::migrate::{self, MigrationOptions};
use crate::models::{
    CellValue, ConnectionConfig, DbDriver, DbObject, McpLogEntry, McpSettings, QueryResult,
    SavedTableFilter, SslMode, VaultData,
};
use crate::sql_intel;
use crate::ui::er_diagram::ErDiagramState;
use chrono::Utc;
use futures::channel::mpsc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use uuid::Uuid;

const MAX_LOGS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpUiTarget {
    Connections,
    Migration,
    Backup,
    Settings,
    OpenConnection {
        connection_id: String,
        object_name: Option<String>,
        mode: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub enum McpUiCommand {
    VaultUpdated(VaultData),
    FiltersUpdated(Vec<SavedTableFilter>),
    Navigate(McpUiTarget),
    Refresh,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct McpUiSnapshot {
    pub gui_attached: bool,
    pub active_page: String,
    pub open_tabs: Vec<McpOpenTabSummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct McpOpenTabSummary {
    pub tab_id: String,
    pub connection_id: String,
    pub connection_name: String,
    pub driver: String,
}

#[derive(Clone)]
pub struct McpSharedState {
    pub vault: Arc<Mutex<VaultData>>,
    pub settings: Arc<Mutex<McpSettings>>,
    pub logs: Arc<Mutex<VecDeque<McpLogEntry>>>,
    pub vault_auth: Arc<Mutex<Option<(EncryptedVaultFile, UnlockSecret)>>>,
    pub persist_disk: Arc<Mutex<bool>>,
    pub saved_filters: Arc<Mutex<Vec<SavedTableFilter>>>,
    pub ui_tx: Arc<Mutex<Option<mpsc::UnboundedSender<McpUiCommand>>>>,
    pub ui_snapshot: Arc<Mutex<McpUiSnapshot>>,
}

impl McpSharedState {
    pub fn new(vault: VaultData, settings: McpSettings) -> Self {
        Self {
            vault: Arc::new(Mutex::new(vault)),
            settings: Arc::new(Mutex::new(settings)),
            logs: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOGS))),
            vault_auth: Arc::new(Mutex::new(None)),
            persist_disk: Arc::new(Mutex::new(false)),
            saved_filters: Arc::new(Mutex::new(Vec::new())),
            ui_tx: Arc::new(Mutex::new(None)),
            ui_snapshot: Arc::new(Mutex::new(McpUiSnapshot::default())),
        }
    }

    pub fn enable_persistence(
        &self,
        vault_file: Option<(EncryptedVaultFile, UnlockSecret)>,
        saved_filters: Vec<SavedTableFilter>,
    ) {
        if let Ok(mut g) = self.persist_disk.lock() {
            *g = true;
        }
        if let Ok(mut g) = self.vault_auth.lock() {
            *g = vault_file;
        }
        if let Ok(mut g) = self.saved_filters.lock() {
            *g = saved_filters;
        }
    }

    pub fn set_ui_sender(&self, tx: mpsc::UnboundedSender<McpUiCommand>) {
        if let Ok(mut g) = self.ui_tx.lock() {
            *g = Some(tx);
        }
        if let Ok(mut g) = self.ui_snapshot.lock() {
            g.gui_attached = true;
        }
    }

    pub fn update_ui_snapshot(&self, active_page: String, open_tabs: Vec<McpOpenTabSummary>) {
        if let Ok(mut g) = self.ui_snapshot.lock() {
            g.gui_attached = true;
            g.active_page = active_page;
            g.open_tabs = open_tabs;
        }
    }

    pub fn update_vault(&self, vault: VaultData) {
        if let Ok(mut guard) = self.vault.lock() {
            *guard = vault;
        }
    }

    pub fn update_settings(&self, settings: McpSettings) {
        if let Ok(mut guard) = self.settings.lock() {
            *guard = settings;
        }
    }

    pub fn update_saved_filters(&self, filters: Vec<SavedTableFilter>) {
        if let Ok(mut guard) = self.saved_filters.lock() {
            *guard = filters;
        }
    }

    pub fn get_logs(&self) -> Vec<McpLogEntry> {
        self.logs
            .lock()
            .map(|g| g.iter().cloned().collect())
            .unwrap_or_default()
    }

    fn push_log(&self, method: &str, tool: Option<String>, status: &str, detail: String) {
        if let Ok(mut guard) = self.logs.lock() {
            if guard.len() >= MAX_LOGS {
                guard.pop_front();
            }
            guard.push_back(McpLogEntry {
                timestamp: Utc::now(),
                method: method.to_string(),
                tool,
                status: status.to_string(),
                detail,
            });
        }
    }

    fn persist_and_notify_vault(&self, new_vault: VaultData) -> anyhow::Result<()> {
        let should_persist = self.persist_disk.lock().map(|g| *g).unwrap_or(false);
        if should_persist {
            let auth_opt = self.vault_auth.lock().ok().and_then(|g| g.clone());
            if let Some((header, secret)) = auth_opt {
                let gpg_pass = match &secret {
                    UnlockSecret::GpgPassphrase(p) => Some(p.as_str()),
                    _ => None,
                };
                crypto::encrypt_and_save_vault(&header.method, &new_vault, gpg_pass)?;
                if let Ok(new_header) = crypto::read_vault_header() {
                    if let Ok(mut g) = self.vault_auth.lock() {
                        *g = Some((new_header, secret));
                    }
                }
            }
        }
        self.update_vault(new_vault.clone());
        self.send_ui_command(McpUiCommand::VaultUpdated(new_vault));
        Ok(())
    }

    fn persist_and_notify_filters(&self, filters: Vec<SavedTableFilter>) -> anyhow::Result<()> {
        let should_persist = self.persist_disk.lock().map(|g| *g).unwrap_or(false);
        if should_persist {
            let mut app_settings = crate::settings::load_settings();
            app_settings.saved_filters = filters.clone();
            crate::settings::save_settings(&app_settings)?;
        }
        self.update_saved_filters(filters.clone());
        self.send_ui_command(McpUiCommand::FiltersUpdated(filters));
        Ok(())
    }

    fn send_ui_command(&self, cmd: McpUiCommand) -> bool {
        if let Ok(guard) = self.ui_tx.lock() {
            if let Some(tx) = guard.as_ref() {
                return tx.unbounded_send(cmd).is_ok();
            }
        }
        false
    }
}

pub struct McpServerHandle {
    shutdown_tx: Option<oneshot::Sender<()>>,
    pub bound_addr: String,
}

impl McpServerHandle {
    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for McpServerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn start_mcp_server(shared: McpSharedState) -> anyhow::Result<McpServerHandle> {
    let settings = shared
        .settings
        .lock()
        .map_err(|_| anyhow::anyhow!("MCP settings lock poisoned"))?
        .clone();
    let addr = format!("{}:{}", settings.host, settings.port);
    let addr_for_task = addr.clone();

    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();

    db::rt().spawn(async move {
        let listener = match TcpListener::bind(&addr_for_task).await {
            Ok(l) => {
                let _ = ready_tx.send(Ok(()));
                l
            }
            Err(e) => {
                let _ = ready_tx.send(Err(format!("Failed to bind MCP server at {addr_for_task}: {e}")));
                return;
            }
        };

        tracing::info!("rstablegui MCP HTTP server listening on http://{addr_for_task}/mcp");
        shared.push_log(
            "server",
            None,
            "started",
            format!("Listening on http://{addr_for_task}/mcp"),
        );

        loop {
            tokio::select! {
                _ = &mut shutdown_rx => {
                    shared.push_log("server", None, "stopped", "MCP server stopped".into());
                    break;
                }
                accept_res = listener.accept() => {
                    match accept_res {
                        Ok((stream, _peer)) => {
                            let st = shared.clone();
                            tokio::spawn(async move {
                                let _ = handle_http_connection(stream, st).await;
                            });
                        }
                        Err(e) => {
                            tracing::warn!("MCP accept error: {e}");
                        }
                    }
                }
            }
        }
    });

    match ready_rx.recv() {
        Ok(Ok(())) => Ok(McpServerHandle {
            shutdown_tx: Some(shutdown_tx),
            bound_addr: addr,
        }),
        Ok(Err(e)) => anyhow::bail!("{e}"),
        Err(_) => anyhow::bail!("MCP server failed to start"),
    }
}

/// Processes newline-delimited JSON-RPC 2.0 MCP messages over an async stdio stream.
pub async fn process_stdio_stream<R, W>(
    reader: R,
    mut writer: W,
    shared: McpSharedState,
) -> anyhow::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut lines = BufReader::new(reader).lines();
    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(resp) = handle_json_rpc(trimmed, &shared).await {
            let mut encoded = serde_json::to_string(&resp)?;
            encoded.push('\n');
            writer.write_all(encoded.as_bytes()).await?;
            writer.flush().await?;
        }
    }
    Ok(())
}

/// Standalone `--mcp-stdio` entrypoint blocking until stdin EOF.
pub fn run_mcp_stdio_blocking(read_only_override: Option<bool>) -> anyhow::Result<()> {
    let mut settings = crate::settings::load_settings();
    if let Some(ro) = read_only_override {
        settings.mcp.read_only = ro;
    }

    let (vault, auth) = match crate::crypto::try_auto_unlock() {
        Some((header, data, secret)) => {
            tracing::info!(
                "rstablegui --mcp-stdio unlocked vault with {} connection(s)",
                data.connections.len()
            );
            (data, Some((header, secret)))
        }
        None => {
            tracing::warn!(
                "rstablegui --mcp-stdio could not auto-unlock vault (not created or passphrase required); starting with empty connection list"
            );
            (VaultData::default(), None)
        }
    };

    let shared = McpSharedState::new(vault, settings.mcp);
    shared.enable_persistence(auth, settings.saved_filters);
    db::rt().block_on(process_stdio_stream(
        tokio::io::stdin(),
        tokio::io::stdout(),
        shared,
    ))
}

async fn handle_http_connection(mut stream: TcpStream, shared: McpSharedState) -> anyhow::Result<()> {
    let mut reader = BufReader::new(&mut stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).await? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        return Ok(());
    }
    let method = parts[0];
    let path = parts[1];

    let mut content_length = 0usize;
    let mut auth_header: Option<String> = None;

    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "content-length" {
                content_length = val.parse().unwrap_or(0);
            } else if key == "authorization" {
                auth_header = Some(val.to_string());
            }
        }
    }

    let mut body_bytes = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body_bytes).await?;
    }

    let settings = shared
        .settings
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();

    if method == "OPTIONS" {
        write_http_response(stream, 204, "No Content", "text/plain", b"").await?;
        return Ok(());
    }

    if settings.require_auth {
        let expected = format!("Bearer {}", settings.auth_token);
        if auth_header.as_deref() != Some(expected.as_str()) {
            shared.push_log("auth", None, "401", "Rejected unauthorized MCP request".into());
            write_http_response(
                stream,
                401,
                "Unauthorized",
                "application/json",
                br#"{"error":"Unauthorized"}"#,
            )
            .await?;
            return Ok(());
        }
    }

    if method == "GET" && (path == "/health" || path == "/") {
        let info = json!({
            "name": "rstablegui-mcp",
            "status": "ok",
            "endpoint": "/mcp",
            "read_only": settings.read_only
        });
        let bytes = serde_json::to_vec(&info)?;
        write_http_response(stream, 200, "OK", "application/json", &bytes).await?;
        return Ok(());
    }

    if method == "POST" && (path == "/mcp" || path == "/rpc" || path == "/") {
        let body_str = String::from_utf8_lossy(&body_bytes);
        let resp = handle_json_rpc(&body_str, &shared).await;
        match resp {
            Some(val) => {
                let bytes = serde_json::to_vec(&val)?;
                write_http_response(stream, 200, "OK", "application/json", &bytes).await?;
            }
            None => {
                write_http_response(stream, 202, "Accepted", "application/json", b"").await?;
            }
        }
        return Ok(());
    }

    write_http_response(
        stream,
        404,
        "Not Found",
        "application/json",
        br#"{"error":"Use POST /mcp for JSON-RPC 2.0 MCP requests"}"#,
    )
    .await?;
    Ok(())
}

async fn write_http_response(
    mut stream: TcpStream,
    code: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
) -> anyhow::Result<()> {
    let header = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: Content-Type, Authorization\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await?;
    Ok(())
}

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i64,
    message: String,
}

async fn handle_json_rpc(raw: &str, shared: &McpSharedState) -> Option<Value> {
    let req: JsonRpcRequest = match serde_json::from_str(raw) {
        Ok(r) => r,
        Err(e) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": format!("Parse error: {e}") }
            }));
        }
    };

    let id = req.id.clone()?;

    let result = match req.method.as_str() {
        "initialize" => {
            shared.push_log("initialize", None, "ok", "Client initialized MCP session".into());
            Ok(json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "rstablegui-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(mcp_tools_list()),
        "resources/list" => Ok(mcp_resources_list(shared)),
        "resources/read" => mcp_resources_read(&req.params, shared).await,
        "tools/call" => mcp_tools_call(&req.params, shared).await,
        other => Err((-32601, format!("Method '{other}' not found"))),
    };

    let resp = match result {
        Ok(val) => JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: Some(val),
            error: None,
        },
        Err((code, msg)) => JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError { code, message: msg }),
        },
    };
    serde_json::to_value(resp).ok()
}

fn mcp_tools_list() -> Value {
    let tools = vec![
        json!({
            "name": "list_connections",
            "description": "List saved database connections (without credentials) exposed by rstablegui.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "name": "get_connection",
            "description": "Get detailed metadata for a saved connection (sanitized URL, CLI command, SSL mode, driver variant, bootstrap commands, read-only status).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "Connection ID or exact connection name" }
                },
                "required": ["connection_id"]
            }
        }),
        json!({
            "name": "create_connection",
            "description": "Create and save a new database connection in the encrypted vault (from a URL or explicit driver/host/port/database fields) and refresh the UI.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "Optional connection URL (e.g. postgres://user:pass@127.0.0.1:5432/dbname, sqlite:///path/to.db)" },
                    "name": { "type": "string" },
                    "driver": { "type": "string", "description": "postgres, sqlite, mysql, mariadb, cockroachdb, clickhouse, duckdb, sqlserver, oracle, cassandra, dynamodb, bigquery, snowflake, mongodb, redis" },
                    "driver_variant": { "type": "string" },
                    "host": { "type": "string" },
                    "port": { "type": "integer" },
                    "username": { "type": "string" },
                    "password": { "type": "string" },
                    "database": { "type": "string" },
                    "group": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "color": { "type": "string" },
                    "ssl_mode": { "type": "string", "enum": ["disable", "prefer", "require"] },
                    "read_only": { "type": "boolean" },
                    "bootstrap_commands": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "update_connection",
            "description": "Update an existing saved connection in the encrypted vault and refresh the UI.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "Connection ID or exact connection name" },
                    "name": { "type": "string" },
                    "driver": { "type": "string" },
                    "driver_variant": { "type": "string" },
                    "host": { "type": "string" },
                    "port": { "type": "integer" },
                    "username": { "type": "string" },
                    "password": { "type": "string" },
                    "database": { "type": "string" },
                    "group": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "color": { "type": "string" },
                    "ssl_mode": { "type": "string", "enum": ["disable", "prefer", "require"] },
                    "read_only": { "type": "boolean" },
                    "bootstrap_commands": { "type": "string" }
                },
                "required": ["connection_id"]
            }
        }),
        json!({
            "name": "delete_connection",
            "description": "Delete a saved connection from the encrypted vault (blocked while MCP read_only guard is enabled).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "Connection ID or exact connection name" }
                },
                "required": ["connection_id"]
            }
        }),
        json!({
            "name": "test_connection",
            "description": "Test live database connectivity for a saved connection_id OR an ad-hoc connection URL/config.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "url": { "type": "string" },
                    "driver": { "type": "string" },
                    "host": { "type": "string" },
                    "port": { "type": "integer" },
                    "username": { "type": "string" },
                    "password": { "type": "string" },
                    "database": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "manage_groups",
            "description": "List, create, rename, delete connection groups/folders, or move connections into a group.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "create", "rename", "delete", "move_connections"] },
                    "group_name": { "type": "string" },
                    "new_name": { "type": "string" },
                    "connection_ids": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["action"]
            }
        }),
        json!({
            "name": "list_objects",
            "description": "List tables, views, collections, or Redis keys in a connection (with optional kind/search filters).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string", "description": "Connection ID or exact connection name" },
                    "kind": { "type": "string", "description": "Optional filter (e.g. table, view, collection, string, hash, list, set)" },
                    "search": { "type": "string", "description": "Optional substring filter on object name" }
                },
                "required": ["connection_id"]
            }
        }),
        json!({
            "name": "describe_object",
            "description": "Describe columns, data types, primary keys, foreign keys, and indexes for a table/collection/key.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "object_name": { "type": "string" },
                    "schema": { "type": "string" },
                    "kind": { "type": "string" }
                },
                "required": ["connection_id", "object_name"]
            }
        }),
        json!({
            "name": "sample_data",
            "description": "Fetch paginated/filtered/sorted rows or documents from a table, collection, or Redis key (supports WHERE/JSON filter, ORDER BY, limit, offset, and PII masking).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "object_name": { "type": "string" },
                    "schema": { "type": "string" },
                    "where_clause": { "type": "string" },
                    "order_by": { "type": "string" },
                    "limit": { "type": "integer", "default": 25 },
                    "offset": { "type": "integer", "default": 0 },
                    "mask_pii": { "type": "boolean", "default": false }
                },
                "required": ["connection_id", "object_name"]
            }
        }),
        json!({
            "name": "fetch_linked_row",
            "description": "Follow a foreign key reference to inspect the target table structure and matching row.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "target_table": { "type": "string" },
                    "target_schema": { "type": "string" },
                    "target_column": { "type": "string" },
                    "value": {}
                },
                "required": ["connection_id", "target_table", "target_column", "value"]
            }
        }),
        json!({
            "name": "query",
            "description": "Execute a SQL query, MongoDB query/command, Redis command, CQL, or PartiQL statement (respects read_only guard & max_rows).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "query": { "type": "string" },
                    "max_rows": { "type": "integer" }
                },
                "required": ["connection_id", "query"]
            }
        }),
        json!({
            "name": "explain_query",
            "description": "Inspect the database query execution plan (EXPLAIN / EXPLAIN QUERY PLAN) for a read-only SQL query.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "query": { "type": "string" }
                },
                "required": ["connection_id", "query"]
            }
        }),
        json!({
            "name": "validate_sql",
            "description": "Validate SQL syntax for a connection's dialect without executing it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "driver": { "type": "string" },
                    "query": { "type": "string" }
                },
                "required": ["query"]
            }
        }),
        json!({
            "name": "format_sql",
            "description": "Format SQL text into clean multi-line clauses.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string" }
                },
                "required": ["query"]
            }
        }),
        json!({
            "name": "update_cell",
            "description": "Update a single column value on a row identified by primary key (blocked in read_only mode).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "object_name": { "type": "string" },
                    "schema": { "type": "string" },
                    "pk_column": { "type": "string" },
                    "pk_value": {},
                    "target_column": { "type": "string" },
                    "new_value": { "description": "New value as string/number/bool, or null for SQL NULL" }
                },
                "required": ["connection_id", "object_name", "pk_column", "pk_value", "target_column"]
            }
        }),
        json!({
            "name": "delete_row",
            "description": "Delete a row/document identified by primary key (blocked in read_only mode).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "object_name": { "type": "string" },
                    "schema": { "type": "string" },
                    "pk_column": { "type": "string" },
                    "pk_value": {}
                },
                "required": ["connection_id", "object_name", "pk_column", "pk_value"]
            }
        }),
        json!({
            "name": "truncate_object",
            "description": "Truncate a table/collection or delete a Redis key (blocked in read_only mode).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "object_name": { "type": "string" },
                    "schema": { "type": "string" },
                    "kind": { "type": "string" }
                },
                "required": ["connection_id", "object_name"]
            }
        }),
        json!({
            "name": "drop_object",
            "description": "Drop a table, view, collection, or Redis key (blocked in read_only mode).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "object_name": { "type": "string" },
                    "schema": { "type": "string" },
                    "kind": { "type": "string" }
                },
                "required": ["connection_id", "object_name"]
            }
        }),
        json!({
            "name": "er_diagram",
            "description": "Generate an Entity-Relationship diagram (nodes, foreign-key edges, Mermaid erDiagram, Markdown code block, SVG, or PNG file export) for a database connection.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "max_tables": { "type": "integer", "default": 40 },
                    "format": { "type": "string", "enum": ["json", "mermaid", "markdown", "png", "svg"], "default": "json" },
                    "expand_all": { "type": "boolean", "default": false },
                    "output_path": { "type": "string", "description": "Optional file path to save the exported Markdown (.md), Mermaid (.mmd), SVG (.svg), or PNG (.png) diagram" }
                },
                "required": ["connection_id"]
            }
        }),
        json!({
            "name": "schema_health",
            "description": "Audit table schemas for missing primary keys, unindexed foreign keys, and nullable booleans, returning fix SQL.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "object_name": { "type": "string" },
                    "schema": { "type": "string" },
                    "max_tables": { "type": "integer", "default": 40 }
                },
                "required": ["connection_id"]
            }
        }),
        json!({
            "name": "generate_code",
            "description": "Generate Rust structs, TypeScript interfaces, Go structs, or SQL DDL from a table schema.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "object_name": { "type": "string" },
                    "schema": { "type": "string" },
                    "language": { "type": "string", "enum": ["rust", "typescript", "go", "sql_ddl"] }
                },
                "required": ["connection_id", "object_name", "language"]
            }
        }),
        json!({
            "name": "generate_seed_sql",
            "description": "Generate constraint-aware sample INSERT seed SQL (respecting FKs, CHECK enums, pg_enum, lengths, and defaults).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "object_name": { "type": "string" },
                    "schema": { "type": "string" },
                    "row_count": { "type": "integer", "default": 5 }
                },
                "required": ["connection_id", "object_name"]
            }
        }),
        json!({
            "name": "export_data",
            "description": "Export rows from a table or read-only query as CSV, JSON, or SQL INSERT statements (optionally saving to output_path).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "format": { "type": "string", "enum": ["csv", "json", "sql_inserts"] },
                    "object_name": { "type": "string" },
                    "schema": { "type": "string" },
                    "query": { "type": "string" },
                    "where_clause": { "type": "string" },
                    "order_by": { "type": "string" },
                    "limit": { "type": "integer", "default": 200 },
                    "offset": { "type": "integer", "default": 0 },
                    "table_name": { "type": "string" },
                    "mask_pii": { "type": "boolean", "default": false },
                    "output_path": { "type": "string" }
                },
                "required": ["connection_id", "format"]
            }
        }),
        json!({
            "name": "list_saved_filters",
            "description": "List saved table filter bookmarks.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "save_filter",
            "description": "Save a table filter/sort bookmark and sync with the UI.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "connection_id": { "type": "string" },
                    "object_name": { "type": "string" },
                    "where_clause": { "type": "string" },
                    "sort_columns": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "column": { "type": "string" },
                                "ascending": { "type": "boolean" }
                            },
                            "required": ["column"]
                        }
                    }
                },
                "required": ["name", "where_clause"]
            }
        }),
        json!({
            "name": "delete_filter",
            "description": "Delete a saved filter bookmark by ID or name.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "name": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "migrate_database",
            "description": "Migrate schema, data, indexes, and foreign keys between two saved connections (wipes target DB first by default; blocked if MCP or target is read_only).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source_connection_id": { "type": "string" },
                    "target_connection_id": { "type": "string" },
                    "objects": { "type": "array", "items": { "type": "string" }, "description": "Optional object names to migrate; defaults to all non-view objects in source" },
                    "create_tables": { "type": "boolean", "default": true },
                    "wipe_target": { "type": "boolean", "default": true },
                    "truncate_target": { "type": "boolean", "default": false },
                    "migrate_data": { "type": "boolean", "default": true },
                    "batch_size": { "type": "integer", "default": 250 }
                },
                "required": ["source_connection_id", "target_connection_id"]
            }
        }),
        json!({
            "name": "backup_database",
            "description": "Run or preview (dry_run) a database backup using pg_dump, mongodump, or SQLite online .backup.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "path": { "type": "string" },
                    "pg_format": { "type": "string", "enum": ["custom", "plain_sql", "tar", "directory"], "default": "custom" },
                    "schema_only": { "type": "boolean", "default": false },
                    "data_only": { "type": "boolean", "default": false },
                    "clean_drop": { "type": "boolean", "default": false },
                    "no_owner": { "type": "boolean", "default": true },
                    "mongo_gzip": { "type": "boolean", "default": true },
                    "custom_binary": { "type": "string" },
                    "dry_run": { "type": "boolean", "default": false }
                },
                "required": ["connection_id", "path"]
            }
        }),
        json!({
            "name": "restore_database",
            "description": "Run or preview (dry_run) a database restore using pg_restore/psql, mongorestore, or SQLite online restore (blocked in read_only mode unless dry_run=true).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "path": { "type": "string" },
                    "pg_format": { "type": "string", "enum": ["custom", "plain_sql", "tar", "directory"], "default": "custom" },
                    "clean_drop": { "type": "boolean", "default": false },
                    "no_owner": { "type": "boolean", "default": true },
                    "mongo_gzip": { "type": "boolean", "default": true },
                    "custom_binary": { "type": "string" },
                    "dry_run": { "type": "boolean", "default": false }
                },
                "required": ["connection_id", "path"]
            }
        }),
        json!({
            "name": "get_mcp_logs",
            "description": "Return current MCP guardrails/settings and recent agent request logs.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "default": 50 }
                }
            }
        }),
        json!({
            "name": "ui_action",
            "description": "Inspect or control the running rstablegui desktop UI (get status, navigate views, open a connection/table tab, or refresh) without OS cursor automation.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["status", "navigate", "open_connection", "refresh"] },
                    "view": { "type": "string", "enum": ["connections", "migration", "backup", "settings"] },
                    "connection_id": { "type": "string" },
                    "object_name": { "type": "string" },
                    "mode": { "type": "string", "enum": ["data", "structure", "er", "sql"] }
                },
                "required": ["action"]
            }
        }),
    ];
    json!({ "tools": tools })
}

fn allowed_connections(shared: &McpSharedState) -> (Vec<ConnectionConfig>, McpSettings) {
    let settings = shared
        .settings
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    let vault = shared.vault.lock().map(|g| g.clone()).unwrap_or_default();
    let conns = vault
        .connections
        .into_iter()
        .filter(|c| {
            settings.allowed_connection_ids.is_empty()
                || settings.allowed_connection_ids.contains(&c.id)
        })
        .collect();
    (conns, settings)
}

fn resolve_connection(shared: &McpSharedState, id_or_name: &str) -> Result<(ConnectionConfig, McpSettings), (i64, String)> {
    let (conns, settings) = allowed_connections(shared);
    let conn = conns
        .into_iter()
        .find(|c| c.id == id_or_name || c.name.eq_ignore_ascii_case(id_or_name))
        .ok_or_else(|| (-32602, format!("Connection '{id_or_name}' not found or not allowed by MCP settings")))?;
    Ok((conn, settings))
}

fn sanitize_connection_summary(c: &ConnectionConfig) -> Value {
    json!({
        "id": c.id,
        "name": c.name,
        "driver": c.driver.display_name(),
        "driver_badge": c.driver.short_badge(),
        "driver_variant": c.effective_driver_variant(),
        "group": c.group,
        "tags": c.tags,
        "color": c.color,
        "host": c.host,
        "port": c.port,
        "database": c.database,
        "ssl_mode": c.ssl_mode.label(),
        "read_only": c.read_only,
        "subtitle": c.subtitle()
    })
}

fn mask_url_password(conn: &ConnectionConfig) -> String {
    let mut masked = conn.clone();
    if !masked.password.is_empty() {
        masked.password = "***".to_string();
    }
    db::format_connection_url(&masked)
}

fn parse_driver_str(raw: &str) -> std::result::Result<DbDriver, String> {
    let key = raw.trim().to_ascii_lowercase();
    match key.as_str() {
        "pg" | "postgres" | "postgresql" => Ok(DbDriver::Postgres),
        "sqlite" | "sqlite3" | "sl" => Ok(DbDriver::Sqlite),
        "mysql" | "my" => Ok(DbDriver::MySql),
        "mariadb" | "ma" => Ok(DbDriver::MariaDb),
        "cockroach" | "cockroachdb" | "cr" => Ok(DbDriver::CockroachDb),
        "clickhouse" | "ch" => Ok(DbDriver::ClickHouse),
        "duckdb" | "dk" => Ok(DbDriver::DuckDb),
        "mssql" | "sqlserver" | "microsoft sql server" | "ms" => Ok(DbDriver::SqlServer),
        "oracle" | "or" => Ok(DbDriver::Oracle),
        "cassandra" | "cs" => Ok(DbDriver::Cassandra),
        "dynamodb" | "dy" => Ok(DbDriver::DynamoDb),
        "bigquery" | "bq" => Ok(DbDriver::BigQuery),
        "snowflake" | "sf" => Ok(DbDriver::Snowflake),
        "mongo" | "mongodb" | "mg" => Ok(DbDriver::MongoDb),
        "redis" | "rd" => Ok(DbDriver::Redis),
        _ => Err(format!("Unsupported driver '{raw}'")),
    }
}

fn parse_ssl_mode_str(raw: &str) -> std::result::Result<SslMode, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "disable" | "disabled" => Ok(SslMode::Disable),
        "prefer" | "preferred" => Ok(SslMode::Prefer),
        "require" | "required" => Ok(SslMode::Require),
        other => Err(format!("Invalid ssl_mode '{other}' (expected disable, prefer, require)")),
    }
}

fn parse_pg_format_str(raw: Option<&str>) -> PgBackupFormat {
    match raw.unwrap_or("custom").trim().to_ascii_lowercase().as_str() {
        "plain" | "plain_sql" | "sql" | "p" => PgBackupFormat::PlainSql,
        "tar" | "t" => PgBackupFormat::Tar,
        "directory" | "dir" | "d" => PgBackupFormat::Directory,
        _ => PgBackupFormat::Custom,
    }
}

fn json_to_cell_value(v: &Value) -> CellValue {
    match v {
        Value::Null => CellValue::Null,
        Value::Bool(b) => CellValue::Bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                CellValue::Int(i)
            } else if let Some(f) = n.as_f64() {
                CellValue::Float(f)
            } else {
                CellValue::Text(n.to_string())
            }
        }
        Value::String(s) => CellValue::Text(s.clone()),
        other => CellValue::Json(other.to_string()),
    }
}

fn apply_connection_fields(conn: &mut ConnectionConfig, args: &Value) -> std::result::Result<(), String> {
    if let Some(name) = args.get("name").and_then(|v| v.as_str()) {
        if !name.trim().is_empty() {
            conn.name = name.trim().to_string();
        }
    }
    if let Some(drv) = args.get("driver").and_then(|v| v.as_str()) {
        conn.driver = parse_driver_str(drv)?;
        if conn.port == 0 {
            conn.port = conn.driver.default_port();
        }
    }
    if let Some(dv) = args.get("driver_variant").and_then(|v| v.as_str()) {
        conn.driver_variant = dv.trim().to_string();
    }
    if let Some(host) = args.get("host").and_then(|v| v.as_str()) {
        conn.host = host.trim().to_string();
    }
    if let Some(port) = args.get("port").and_then(|v| v.as_u64()) {
        conn.port = port.min(u16::MAX as u64) as u16;
    }
    if let Some(user) = args.get("username").and_then(|v| v.as_str()) {
        conn.username = user.trim().to_string();
    }
    if let Some(pass) = args.get("password").and_then(|v| v.as_str()) {
        conn.password = pass.to_string();
    }
    if let Some(db_name) = args.get("database").and_then(|v| v.as_str()) {
        conn.database = db_name.trim().to_string();
    }
    if let Some(grp) = args.get("group").and_then(|v| v.as_str()) {
        conn.group = grp.trim().to_string();
    }
    if let Some(tags) = args.get("tags").and_then(|v| v.as_array()) {
        conn.tags = tags
            .iter()
            .filter_map(|t| t.as_str().map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .collect();
    }
    if let Some(color) = args.get("color").and_then(|v| v.as_str()) {
        if !color.trim().is_empty() {
            conn.color = color.trim().to_string();
        }
    }
    if let Some(ssl) = args.get("ssl_mode").and_then(|v| v.as_str()) {
        conn.ssl_mode = parse_ssl_mode_str(ssl)?;
    }
    if let Some(ro) = args.get("read_only").and_then(|v| v.as_bool()) {
        conn.read_only = ro;
    }
    if let Some(boot) = args.get("bootstrap_commands").and_then(|v| v.as_str()) {
        conn.bootstrap_commands = boot.to_string();
    }
    conn.updated_at = Utc::now();
    Ok(())
}

fn ensure_writable(conn: &ConnectionConfig, settings: &McpSettings, action: &str) -> std::result::Result<(), String> {
    if settings.read_only {
        return Err(format!(
            "Blocked '{action}' while MCP Read-Only Guard is enabled. Disable Read-Only Guard in MCP settings to permit mutations."
        ));
    }
    if conn.read_only {
        return Err(format!(
            "Blocked '{action}': connection '{}' is marked Read-Only.",
            conn.name
        ));
    }
    Ok(())
}

fn mcp_resources_list(shared: &McpSharedState) -> Value {
    let (conns, _) = allowed_connections(shared);
    let mut resources = vec![json!({
        "uri": "rstablegui://connections",
        "name": "Saved Database Connections",
        "mimeType": "application/json"
    })];
    for c in conns {
        resources.push(json!({
            "uri": format!("rstablegui://connections/{}/objects", c.id),
            "name": format!("{} ({}) · Objects", c.name, c.driver.display_name()),
            "mimeType": "application/json"
        }));
        resources.push(json!({
            "uri": format!("rstablegui://connections/{}/er-diagram", c.id),
            "name": format!("{} ({}) · ER Diagram (Mermaid)", c.name, c.driver.display_name()),
            "mimeType": "text/plain"
        }));
        resources.push(json!({
            "uri": format!("rstablegui://connections/{}/schema-health", c.id),
            "name": format!("{} ({}) · Schema Health", c.name, c.driver.display_name()),
            "mimeType": "application/json"
        }));
    }
    json!({ "resources": resources })
}

async fn mcp_resources_read(params: &Value, shared: &McpSharedState) -> Result<Value, (i64, String)> {
    let uri = params
        .get("uri")
        .and_then(|v| v.as_str())
        .ok_or_else(|| (-32602, "Missing uri".to_string()))?;

    if uri == "rstablegui://connections" {
        let (conns, _) = allowed_connections(shared);
        let sanitized: Vec<Value> = conns.iter().map(sanitize_connection_summary).collect();
        return Ok(json!({
            "contents": [{
                "uri": uri,
                "mimeType": "application/json",
                "text": serde_json::to_string_pretty(&sanitized).unwrap_or_default()
            }]
        }));
    }

    let rest = uri
        .strip_prefix("rstablegui://connections/")
        .ok_or_else(|| (-32602, "Unsupported resource URI".to_string()))?;

    if let Some(id) = rest.strip_suffix("/objects") {
        let (conn, _) = resolve_connection(shared, id)?;
        let objs = db::list_objects(conn)
            .await
            .map_err(|e| (-32000, e.to_string()))?;
        return Ok(json!({
            "contents": [{
                "uri": uri,
                "mimeType": "application/json",
                "text": serde_json::to_string_pretty(&objs).unwrap_or_default()
            }]
        }));
    }

    if let Some(id) = rest.strip_suffix("/er-diagram") {
        let (conn, _) = resolve_connection(shared, id)?;
        let er = build_er_diagram_data(&conn, 40)
            .await
            .map_err(|e| (-32000, e))?;
        return Ok(json!({
            "contents": [{
                "uri": uri,
                "mimeType": "text/plain",
                "text": er.to_mermaid()
            }]
        }));
    }

    if let Some(id) = rest.strip_suffix("/schema-health") {
        let (conn, _) = resolve_connection(shared, id)?;
        let report = run_schema_health(&conn, None, None, 40)
            .await
            .map_err(|e| (-32000, e))?;
        return Ok(json!({
            "contents": [{
                "uri": uri,
                "mimeType": "application/json",
                "text": serde_json::to_string_pretty(&report).unwrap_or_default()
            }]
        }));
    }

    Err((-32602, "Unsupported resource URI".to_string()))
}

async fn build_er_diagram_data(
    conn: &ConnectionConfig,
    max_tables: usize,
) -> std::result::Result<ErDiagramState, String> {
    let objs = db::list_objects(conn.clone())
        .await
        .map_err(|e| e.to_string())?;
    let table_objs: Vec<DbObject> = objs
        .into_iter()
        .filter(|o| o.kind == "table" || o.kind == "collection")
        .take(max_tables.clamp(1, 100))
        .collect();
    let mut structures = Vec::with_capacity(table_objs.len());
    for obj in table_objs {
        if let Ok(st) = db::describe_object(conn.clone(), obj).await {
            structures.push(st);
        }
    }
    Ok(ErDiagramState::build_from_structures(structures))
}

async fn run_schema_health(
    conn: &ConnectionConfig,
    object_name: Option<&str>,
    schema: Option<String>,
    max_tables: usize,
) -> std::result::Result<Value, String> {
    let targets: Vec<DbObject> = if let Some(name) = object_name.filter(|s| !s.trim().is_empty()) {
        vec![DbObject {
            name: name.trim().to_string(),
            schema,
            kind: "table".to_string(),
            row_estimate: None,
        }]
    } else {
        db::list_objects(conn.clone())
            .await
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|o| o.kind == "table" || o.kind == "collection")
            .take(max_tables.clamp(1, 100))
            .collect()
    };

    let mut table_reports = Vec::new();
    let mut total_warnings = 0usize;
    let mut total_info = 0usize;

    for obj in targets {
        let st = db::describe_object(conn.clone(), obj)
            .await
            .map_err(|e| e.to_string())?;
        let findings = codegen::lint_table_structure(&st);
        if !findings.is_empty() {
            let items: Vec<Value> = findings
                .into_iter()
                .map(|f| {
                    let sev = match f.severity {
                        SchemaHealthSeverity::Warning => {
                            total_warnings += 1;
                            "warning"
                        }
                        SchemaHealthSeverity::Info => {
                            total_info += 1;
                            "info"
                        }
                    };
                    json!({
                        "severity": sev,
                        "title": f.title,
                        "detail": f.detail,
                        "fix_sql": f.fix_sql
                    })
                })
                .collect();
            table_reports.push(json!({
                "table": st.object_name,
                "findings": items
            }));
        }
    }

    Ok(json!({
        "connection": conn.name,
        "warning_count": total_warnings,
        "info_count": total_info,
        "tables_with_findings": table_reports
    }))
}

async fn mcp_tools_call(params: &Value, shared: &McpSharedState) -> Result<Value, (i64, String)> {
    let tool_name = params
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| (-32602, "Missing tool name".to_string()))?;
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));

    let text_res = match tool_name {
        "list_connections" => {
            let (conns, _) = allowed_connections(shared);
            let sanitized: Vec<Value> = conns.iter().map(sanitize_connection_summary).collect();
            shared.push_log(
                "tools/call",
                Some(tool_name.into()),
                "ok",
                format!("Returned {} connections", sanitized.len()),
            );
            Ok(serde_json::to_string_pretty(&sanitized).unwrap_or_default())
        }
        "get_connection" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let (c, _) = resolve_connection(shared, cid)?;
            let mut detail = sanitize_connection_summary(&c);
            if let Some(obj) = detail.as_object_mut() {
                obj.insert("has_password".into(), json!(!c.password.is_empty()));
                obj.insert("connection_url_masked".into(), json!(mask_url_password(&c)));
                obj.insert("cli_command".into(), json!(db::format_cli_command(&c)));
                obj.insert("bootstrap_commands".into(), json!(c.bootstrap_commands));
                obj.insert("created_at".into(), json!(c.created_at));
                obj.insert("updated_at".into(), json!(c.updated_at));
            }
            shared.push_log("tools/call", Some(tool_name.into()), "ok", c.name);
            Ok(serde_json::to_string_pretty(&detail).unwrap_or_default())
        }
        "create_connection" => {
            let mut conn = if let Some(url_str) = args.get("url").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
                match db::parse_connection_url(url_str) {
                    Ok(c) => c,
                    Err(e) => return Ok(mcp_err(e.to_string())),
                }
            } else {
                let drv_str = args.get("driver").and_then(|v| v.as_str()).unwrap_or("postgres");
                let drv = match parse_driver_str(drv_str) {
                    Ok(d) => d,
                    Err(e) => return Ok(mcp_err(e)),
                };
                ConnectionConfig::new(drv)
            };

            if let Err(e) = apply_connection_fields(&mut conn, &args) {
                return Ok(mcp_err(e));
            }

            let mut vault = shared.vault.lock().map(|g| g.clone()).unwrap_or_default();
            if !conn.group.is_empty() && !vault.groups.iter().any(|g| g == &conn.group) {
                vault.groups.push(conn.group.clone());
            }
            vault.connections.push(conn.clone());
            if let Err(e) = shared.persist_and_notify_vault(vault) {
                return Ok(mcp_err(format!("Failed to save vault: {e:#}")));
            }
            shared.push_log("tools/call", Some(tool_name.into()), "ok", format!("Created '{}'", conn.name));
            Ok(serde_json::to_string_pretty(&json!({
                "status": "created",
                "connection": sanitize_connection_summary(&conn)
            }))
            .unwrap_or_default())
        }
        "update_connection" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let (existing, _) = resolve_connection(shared, cid)?;
            let mut vault = shared.vault.lock().map(|g| g.clone()).unwrap_or_default();
            let Some(target) = vault.connections.iter_mut().find(|c| c.id == existing.id) else {
                return Ok(mcp_err("Connection no longer exists in vault".into()));
            };
            if let Err(e) = apply_connection_fields(target, &args) {
                return Ok(mcp_err(e));
            }
            let updated = target.clone();
            if !updated.group.is_empty() && !vault.groups.iter().any(|g| g == &updated.group) {
                vault.groups.push(updated.group.clone());
            }
            if let Err(e) = shared.persist_and_notify_vault(vault) {
                return Ok(mcp_err(format!("Failed to save vault: {e:#}")));
            }
            shared.push_log("tools/call", Some(tool_name.into()), "ok", format!("Updated '{}'", updated.name));
            Ok(serde_json::to_string_pretty(&json!({
                "status": "updated",
                "connection": sanitize_connection_summary(&updated)
            }))
            .unwrap_or_default())
        }
        "delete_connection" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let (existing, settings) = resolve_connection(shared, cid)?;
            if settings.read_only {
                return Ok(mcp_err("Blocked 'delete_connection' while MCP Read-Only Guard is enabled.".into()));
            }
            let mut vault = shared.vault.lock().map(|g| g.clone()).unwrap_or_default();
            vault.connections.retain(|c| c.id != existing.id);
            if let Err(e) = shared.persist_and_notify_vault(vault) {
                return Ok(mcp_err(format!("Failed to save vault: {e:#}")));
            }
            shared.push_log("tools/call", Some(tool_name.into()), "ok", format!("Deleted '{}'", existing.name));
            Ok(serde_json::to_string_pretty(&json!({
                "status": "deleted",
                "id": existing.id,
                "name": existing.name
            }))
            .unwrap_or_default())
        }
        "test_connection" => {
            let cfg = if let Some(cid) = args.get("connection_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                let (c, _) = resolve_connection(shared, cid)?;
                c
            } else if let Some(url_str) = args.get("url").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
                match db::parse_connection_url(url_str) {
                    Ok(c) => c,
                    Err(e) => return Ok(mcp_err(e.to_string())),
                }
            } else {
                let drv_str = args.get("driver").and_then(|v| v.as_str()).unwrap_or("postgres");
                let drv = match parse_driver_str(drv_str) {
                    Ok(d) => d,
                    Err(e) => return Ok(mcp_err(e)),
                };
                let mut c = ConnectionConfig::new(drv);
                if let Err(e) = apply_connection_fields(&mut c, &args) {
                    return Ok(mcp_err(e));
                }
                c
            };
            match db::test_connection(cfg.clone()).await {
                Ok(msg) => {
                    shared.push_log("tools/call", Some(tool_name.into()), "ok", msg.clone());
                    Ok(serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "connection": cfg.name,
                        "message": msg
                    }))
                    .unwrap_or_default())
                }
                Err(e) => {
                    shared.push_log("tools/call", Some(tool_name.into()), "error", e.to_string());
                    Err(format!("{e:#}"))
                }
            }
        }
        "manage_groups" => {
            let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
            let mut vault = shared.vault.lock().map(|g| g.clone()).unwrap_or_default();
            match action {
                "list" => Ok(serde_json::to_string_pretty(&json!({ "groups": vault.groups })).unwrap_or_default()),
                "create" => {
                    let name = args.get("group_name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                    if name.is_empty() {
                        Err("group_name cannot be empty".into())
                    } else {
                        if !vault.groups.iter().any(|g| g == &name) {
                            vault.groups.push(name.clone());
                        }
                        if let Err(e) = shared.persist_and_notify_vault(vault.clone()) {
                            Err(format!("{e:#}"))
                        } else {
                            Ok(serde_json::to_string_pretty(&json!({ "groups": vault.groups })).unwrap_or_default())
                        }
                    }
                }
                "rename" => {
                    let old_name = args.get("group_name").and_then(|v| v.as_str()).unwrap_or("").trim();
                    let new_name = args.get("new_name").and_then(|v| v.as_str()).unwrap_or("").trim();
                    if old_name.is_empty() || new_name.is_empty() {
                        Err("Both group_name and new_name are required".into())
                    } else {
                        for g in &mut vault.groups {
                            if g == old_name {
                                *g = new_name.to_string();
                            }
                        }
                        for c in &mut vault.connections {
                            if c.group == old_name {
                                c.group = new_name.to_string();
                            }
                        }
                        if let Err(e) = shared.persist_and_notify_vault(vault.clone()) {
                            Err(format!("{e:#}"))
                        } else {
                            Ok(serde_json::to_string_pretty(&json!({ "groups": vault.groups })).unwrap_or_default())
                        }
                    }
                }
                "delete" => {
                    let settings = shared.settings.lock().map(|g| g.clone()).unwrap_or_default();
                    if settings.read_only {
                        Err("Blocked 'manage_groups:delete' while MCP Read-Only Guard is enabled.".into())
                    } else {
                        let name = args.get("group_name").and_then(|v| v.as_str()).unwrap_or("").trim();
                        vault.groups.retain(|g| g != name);
                        for c in &mut vault.connections {
                            if c.group == name {
                                c.group.clear();
                            }
                        }
                        if let Err(e) = shared.persist_and_notify_vault(vault.clone()) {
                            Err(format!("{e:#}"))
                        } else {
                            Ok(serde_json::to_string_pretty(&json!({ "groups": vault.groups })).unwrap_or_default())
                        }
                    }
                }
                "move_connections" => {
                    let target_group = args.get("group_name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                    let ids: Vec<String> = args
                        .get("connection_ids")
                        .and_then(|v| v.as_array())
                        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(String::from)).collect())
                        .unwrap_or_default();
                    if !target_group.is_empty() && !vault.groups.iter().any(|g| g == &target_group) {
                        vault.groups.push(target_group.clone());
                    }
                    let mut moved = 0usize;
                    for c in &mut vault.connections {
                        if ids.iter().any(|id| id == &c.id || c.name.eq_ignore_ascii_case(id)) {
                            c.group = target_group.clone();
                            moved += 1;
                        }
                    }
                    if let Err(e) = shared.persist_and_notify_vault(vault) {
                        Err(format!("{e:#}"))
                    } else {
                        Ok(serde_json::to_string_pretty(&json!({ "moved": moved, "group": target_group })).unwrap_or_default())
                    }
                }
                other => Err(format!("Unsupported manage_groups action '{other}'")),
            }
        }
        "list_objects" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let kind_filter = args.get("kind").and_then(|v| v.as_str()).map(|s| s.trim().to_ascii_lowercase());
            let search_filter = args.get("search").and_then(|v| v.as_str()).map(|s| s.trim().to_ascii_lowercase());
            let (conn, _) = resolve_connection(shared, cid)?;
            match db::list_objects(conn).await {
                Ok(mut objs) => {
                    if let Some(k) = kind_filter.filter(|s| !s.is_empty()) {
                        objs.retain(|o| o.kind.to_ascii_lowercase() == k);
                    }
                    if let Some(q) = search_filter.filter(|s| !s.is_empty()) {
                        objs.retain(|o| o.name.to_ascii_lowercase().contains(&q));
                    }
                    shared.push_log("tools/call", Some(tool_name.into()), "ok", format!("{} objects", objs.len()));
                    Ok(serde_json::to_string_pretty(&objs).unwrap_or_default())
                }
                Err(e) => Err(format!("{e:#}")),
            }
        }
        "describe_object" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let obj_name = args.get("object_name").and_then(|v| v.as_str()).unwrap_or("");
            let schema = args.get("schema").and_then(|v| v.as_str()).map(|s| s.to_string());
            let kind = args.get("kind").and_then(|v| v.as_str()).unwrap_or("table").to_string();
            let (conn, _) = resolve_connection(shared, cid)?;
            let obj = DbObject {
                name: obj_name.to_string(),
                schema,
                kind,
                row_estimate: None,
            };
            match db::describe_object(conn, obj).await {
                Ok(structure) => {
                    shared.push_log("tools/call", Some(tool_name.into()), "ok", obj_name.to_string());
                    Ok(serde_json::to_string_pretty(&structure).unwrap_or_default())
                }
                Err(e) => Err(format!("{e:#}")),
            }
        }
        "sample_data" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let obj_name = args.get("object_name").and_then(|v| v.as_str()).unwrap_or("");
            let schema = args.get("schema").and_then(|v| v.as_str()).map(|s| s.to_string());
            let where_clause = args.get("where_clause").and_then(|v| v.as_str()).map(|s| s.to_string());
            let order_by = args.get("order_by").and_then(|v| v.as_str()).map(|s| s.to_string());
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(25) as usize;
            let offset = args.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let mask_pii = args.get("mask_pii").and_then(|v| v.as_bool()).unwrap_or(false);

            let (conn, settings) = resolve_connection(shared, cid)?;
            let capped = limit.clamp(1, settings.max_rows.max(1));
            let obj = DbObject {
                name: obj_name.to_string(),
                schema,
                kind: "table".to_string(),
                row_estimate: None,
            };
            match db::fetch_rows(conn, obj, where_clause, order_by, capped, offset).await {
                Ok(res) => {
                    shared.push_log(
                        "tools/call",
                        Some(tool_name.into()),
                        "ok",
                        format!("Fetched {} rows from {} (offset {offset})", res.rows.len(), obj_name),
                    );
                    Ok(query_result_to_json(&res, mask_pii))
                }
                Err(e) => Err(format!("{e:#}")),
            }
        }
        "fetch_linked_row" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let target_table = args.get("target_table").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let target_schema = args.get("target_schema").and_then(|v| v.as_str()).map(String::from);
            let target_column = args.get("target_column").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let val = json_to_cell_value(args.get("value").unwrap_or(&Value::Null));
            let (conn, _) = resolve_connection(shared, cid)?;
            match db::fetch_linked_row(conn, target_schema, target_table.clone(), target_column, val).await {
                Ok((st, res)) => {
                    let qr_val: Value = serde_json::from_str(&query_result_to_json(&res, false)).unwrap_or(Value::Null);
                    shared.push_log("tools/call", Some(tool_name.into()), "ok", target_table);
                    Ok(serde_json::to_string_pretty(&json!({
                        "structure": st,
                        "result": qr_val
                    }))
                    .unwrap_or_default())
                }
                Err(e) => Err(format!("{e:#}")),
            }
        }
        "query" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let (conn, settings) = resolve_connection(shared, cid)?;
            let req_max = args
                .get("max_rows")
                .and_then(|v| v.as_u64())
                .map(|n| (n as usize).clamp(1, settings.max_rows.max(1)))
                .unwrap_or(settings.max_rows);
            match db::execute_query(conn, query.to_string(), settings.read_only, Some(req_max)).await {
                Ok(res) => {
                    shared.push_log(
                        "tools/call",
                        Some(tool_name.into()),
                        "ok",
                        format!("{} rows ({} ms)", res.rows.len(), res.elapsed_ms),
                    );
                    Ok(query_result_to_json(&res, false))
                }
                Err(e) => {
                    shared.push_log("tools/call", Some(tool_name.into()), "error", e.to_string());
                    Err(format!("{e:#}"))
                }
            }
        }
        "explain_query" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let raw_q = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let trimmed = raw_q.trim().trim_end_matches(';').trim();
            if trimmed.is_empty() {
                Err("Query cannot be empty".into())
            } else if db::is_mutating_sql(trimmed) {
                Err("explain_query only accepts read-only queries (SELECT/WITH/VALUES)".into())
            } else {
                let (conn, _) = resolve_connection(shared, cid)?;
                let explain_sql = match conn.driver {
                    DbDriver::Postgres | DbDriver::CockroachDb => {
                        format!("EXPLAIN (COSTS true, FORMAT TEXT) {trimmed};")
                    }
                    DbDriver::Sqlite => format!("EXPLAIN QUERY PLAN {trimmed};"),
                    DbDriver::MySql | DbDriver::MariaDb => format!("EXPLAIN {trimmed};"),
                    other => {
                        return Ok(mcp_err(format!(
                            "EXPLAIN is not supported for {} via MCP",
                            other.display_name()
                        )))
                    }
                };
                match db::execute_query(conn, explain_sql, true, Some(2000)).await {
                    Ok(res) => {
                        shared.push_log("tools/call", Some(tool_name.into()), "ok", format!("{} plan rows", res.rows.len()));
                        Ok(query_result_to_json(&res, false))
                    }
                    Err(e) => Err(format!("{e:#}")),
                }
            }
        }
        "validate_sql" => {
            let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let driver = if let Some(cid) = args.get("connection_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                let (conn, _) = resolve_connection(shared, cid)?;
                conn.driver
            } else if let Some(drv) = args.get("driver").and_then(|v| v.as_str()) {
                match parse_driver_str(drv) {
                    Ok(d) => d,
                    Err(e) => return Ok(mcp_err(e)),
                }
            } else {
                DbDriver::Postgres
            };
            let errors = sql_intel::validate_sql(query, driver);
            let items: Vec<Value> = errors
                .iter()
                .map(|e| json!({ "line": e.line + 1, "column": e.column + 1, "message": e.message }))
                .collect();
            Ok(serde_json::to_string_pretty(&json!({
                "valid": items.is_empty(),
                "driver": driver.display_name(),
                "errors": items
            }))
            .unwrap_or_default())
        }
        "format_sql" => {
            let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let formatted = sql_intel::format_sql_basic(query);
            Ok(serde_json::to_string_pretty(&json!({ "formatted": formatted })).unwrap_or_default())
        }
        "update_cell" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let obj_name = args.get("object_name").and_then(|v| v.as_str()).unwrap_or("");
            let schema = args.get("schema").and_then(|v| v.as_str()).map(String::from);
            let pk_col = args.get("pk_column").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let pk_val = json_to_cell_value(args.get("pk_value").unwrap_or(&Value::Null));
            let target_col = args.get("target_column").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let new_val: Option<String> = match args.get("new_value") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.clone()),
                Some(other) => Some(other.to_string()),
            };
            let (conn, settings) = resolve_connection(shared, cid)?;
            if let Err(e) = ensure_writable(&conn, &settings, "update_cell") {
                return Ok(mcp_err(e));
            }
            let obj = DbObject {
                name: obj_name.to_string(),
                schema,
                kind: "table".to_string(),
                row_estimate: None,
            };
            match db::update_cell(conn, obj, pk_col, pk_val, target_col.clone(), new_val).await {
                Ok(()) => {
                    shared.push_log("tools/call", Some(tool_name.into()), "ok", format!("{obj_name}.{target_col}"));
                    Ok(serde_json::to_string_pretty(&json!({ "status": "updated" })).unwrap_or_default())
                }
                Err(e) => Err(format!("{e:#}")),
            }
        }
        "delete_row" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let obj_name = args.get("object_name").and_then(|v| v.as_str()).unwrap_or("");
            let schema = args.get("schema").and_then(|v| v.as_str()).map(String::from);
            let pk_col = args.get("pk_column").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let pk_val = json_to_cell_value(args.get("pk_value").unwrap_or(&Value::Null));
            let (conn, settings) = resolve_connection(shared, cid)?;
            if let Err(e) = ensure_writable(&conn, &settings, "delete_row") {
                return Ok(mcp_err(e));
            }
            let obj = DbObject {
                name: obj_name.to_string(),
                schema,
                kind: "table".to_string(),
                row_estimate: None,
            };
            match db::delete_row(conn, obj, pk_col, pk_val).await {
                Ok(()) => {
                    shared.push_log("tools/call", Some(tool_name.into()), "ok", obj_name.to_string());
                    Ok(serde_json::to_string_pretty(&json!({ "status": "deleted" })).unwrap_or_default())
                }
                Err(e) => Err(format!("{e:#}")),
            }
        }
        "truncate_object" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let obj_name = args.get("object_name").and_then(|v| v.as_str()).unwrap_or("");
            let schema = args.get("schema").and_then(|v| v.as_str()).map(String::from);
            let kind = args.get("kind").and_then(|v| v.as_str()).unwrap_or("table").to_string();
            let (conn, settings) = resolve_connection(shared, cid)?;
            if let Err(e) = ensure_writable(&conn, &settings, "truncate_object") {
                return Ok(mcp_err(e));
            }
            let obj = DbObject {
                name: obj_name.to_string(),
                schema,
                kind,
                row_estimate: None,
            };
            match db::truncate_object(conn, obj).await {
                Ok(()) => {
                    shared.push_log("tools/call", Some(tool_name.into()), "ok", obj_name.to_string());
                    Ok(serde_json::to_string_pretty(&json!({ "status": "truncated", "object": obj_name })).unwrap_or_default())
                }
                Err(e) => Err(format!("{e:#}")),
            }
        }
        "drop_object" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let obj_name = args.get("object_name").and_then(|v| v.as_str()).unwrap_or("");
            let schema = args.get("schema").and_then(|v| v.as_str()).map(String::from);
            let kind = args.get("kind").and_then(|v| v.as_str()).unwrap_or("table").to_string();
            let (conn, settings) = resolve_connection(shared, cid)?;
            if let Err(e) = ensure_writable(&conn, &settings, "drop_object") {
                return Ok(mcp_err(e));
            }
            let obj = DbObject {
                name: obj_name.to_string(),
                schema,
                kind,
                row_estimate: None,
            };
            match db::drop_object(conn, obj).await {
                Ok(()) => {
                    shared.push_log("tools/call", Some(tool_name.into()), "ok", obj_name.to_string());
                    Ok(serde_json::to_string_pretty(&json!({ "status": "dropped", "object": obj_name })).unwrap_or_default())
                }
                Err(e) => Err(format!("{e:#}")),
            }
        }
        "er_diagram" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let max_tables = args.get("max_tables").and_then(|v| v.as_u64()).unwrap_or(40) as usize;
            let fmt = args.get("format").and_then(|v| v.as_str()).unwrap_or("json").to_ascii_lowercase();
            let expand_all = args.get("expand_all").and_then(|v| v.as_bool()).unwrap_or(false);
            let output_path = args.get("output_path").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            let (conn, _) = resolve_connection(shared, cid)?;
            match build_er_diagram_data(&conn, max_tables).await {
                Ok(mut er) => {
                    if expand_all {
                        er.toggle_expand_all();
                    }
                    shared.push_log("tools/call", Some(tool_name.into()), "ok", format!("{} tables ({fmt})", er.structures.len()));
                    match fmt.as_str() {
                        "png" => {
                            let bytes = er.export_png_bytes().map_err(|e| (-32000, format!("{e:#}")))?;
                            let target_path = output_path
                                .map(std::path::PathBuf::from)
                                .unwrap_or_else(|| {
                                    dirs::download_dir()
                                        .or_else(dirs::home_dir)
                                        .unwrap_or_else(std::env::temp_dir)
                                        .join(format!("rstablegui_er_{}.png", uuid::Uuid::new_v4()))
                                });
                            if let Some(parent) = target_path.parent() {
                                if !parent.as_os_str().is_empty() {
                                    let _ = std::fs::create_dir_all(parent);
                                }
                            }
                            std::fs::write(&target_path, &bytes)
                                .map_err(|e| (-32000, format!("Failed to write PNG: {e}")))?;
                            Ok(serde_json::to_string_pretty(&json!({
                                "format": "png",
                                "table_count": er.structures.len(),
                                "edge_count": er.edges.len(),
                                "byte_len": bytes.len(),
                                "output_path": target_path.to_string_lossy()
                            }))
                            .unwrap_or_default())
                        }
                        "markdown" | "md" => {
                            let md = er.to_markdown(Some(&conn.name));
                            if let Some(p) = output_path {
                                if let Some(parent) = std::path::Path::new(p).parent() {
                                    if !parent.as_os_str().is_empty() {
                                        let _ = std::fs::create_dir_all(parent);
                                    }
                                }
                                std::fs::write(p, &md)
                                    .map_err(|e| (-32000, format!("Failed to write Markdown: {e}")))?;
                                Ok(serde_json::to_string_pretty(&json!({
                                    "format": "markdown",
                                    "table_count": er.structures.len(),
                                    "edge_count": er.edges.len(),
                                    "output_path": p
                                }))
                                .unwrap_or_default())
                            } else {
                                Ok(md)
                            }
                        }
                        "mermaid" => {
                            let mmd = er.to_mermaid();
                            if let Some(p) = output_path {
                                std::fs::write(p, &mmd)
                                    .map_err(|e| (-32000, format!("Failed to write Mermaid: {e}")))?;
                            }
                            Ok(mmd)
                        }
                        "svg" => {
                            let svg = er.to_svg();
                            if let Some(p) = output_path {
                                std::fs::write(p, &svg)
                                    .map_err(|e| (-32000, format!("Failed to write SVG: {e}")))?;
                            }
                            Ok(svg)
                        }
                        _ => {
                            let mermaid = er.to_mermaid();
                            let markdown = er.to_markdown(Some(&conn.name));
                            let edges: Vec<Value> = er
                                .edges
                                .iter()
                                .map(|e| json!({ "from_table": e.from_table, "from_column": e.from_col, "to_table": e.to_table }))
                                .collect();
                            Ok(serde_json::to_string_pretty(&json!({
                                "table_count": er.structures.len(),
                                "edge_count": edges.len(),
                                "edges": edges,
                                "mermaid": mermaid,
                                "markdown": markdown,
                                "tables": er.structures
                            }))
                            .unwrap_or_default())
                        }
                    }
                }
                Err(e) => Err(e),
            }
        }
        "schema_health" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let obj_name = args.get("object_name").and_then(|v| v.as_str());
            let schema = args.get("schema").and_then(|v| v.as_str()).map(String::from);
            let max_tables = args.get("max_tables").and_then(|v| v.as_u64()).unwrap_or(40) as usize;
            let (conn, _) = resolve_connection(shared, cid)?;
            match run_schema_health(&conn, obj_name, schema, max_tables).await {
                Ok(report) => {
                    shared.push_log("tools/call", Some(tool_name.into()), "ok", conn.name);
                    Ok(serde_json::to_string_pretty(&report).unwrap_or_default())
                }
                Err(e) => Err(e),
            }
        }
        "generate_code" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let obj_name = args.get("object_name").and_then(|v| v.as_str()).unwrap_or("");
            let schema = args.get("schema").and_then(|v| v.as_str()).map(String::from);
            let lang_str = args.get("language").and_then(|v| v.as_str()).unwrap_or("rust");
            let lang = match lang_str.to_ascii_lowercase().as_str() {
                "rust" => CodegenLang::Rust,
                "typescript" | "ts" => CodegenLang::TypeScript,
                "go" | "golang" => CodegenLang::Go,
                "sql" | "sql_ddl" | "ddl" => CodegenLang::SqlDdl,
                other => return Ok(mcp_err(format!("Unsupported codegen language '{other}'"))),
            };
            let (conn, _) = resolve_connection(shared, cid)?;
            let obj = DbObject {
                name: obj_name.to_string(),
                schema,
                kind: "table".to_string(),
                row_estimate: None,
            };
            match db::describe_object(conn, obj).await {
                Ok(st) => {
                    let code = codegen::generate_code(&st, lang);
                    shared.push_log("tools/call", Some(tool_name.into()), "ok", format!("{obj_name} ({})", lang.label()));
                    Ok(serde_json::to_string_pretty(&json!({
                        "language": lang.label(),
                        "object_name": st.object_name,
                        "code": code
                    }))
                    .unwrap_or_default())
                }
                Err(e) => Err(format!("{e:#}")),
            }
        }
        "generate_seed_sql" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let obj_name = args.get("object_name").and_then(|v| v.as_str()).unwrap_or("");
            let schema = args.get("schema").and_then(|v| v.as_str()).map(String::from);
            let row_count = args.get("row_count").and_then(|v| v.as_u64()).unwrap_or(5).clamp(1, 100) as usize;
            let (conn, _) = resolve_connection(shared, cid)?;
            let obj = DbObject {
                name: obj_name.to_string(),
                schema,
                kind: "table".to_string(),
                row_estimate: None,
            };
            let st = match db::describe_object(conn.clone(), obj.clone()).await {
                Ok(s) => s,
                Err(e) => return Ok(mcp_err(format!("{e:#}"))),
            };
            match db::generate_seed_sql(conn, obj, st, row_count).await {
                Ok(sql) => {
                    shared.push_log("tools/call", Some(tool_name.into()), "ok", format!("{obj_name} x{row_count}"));
                    Ok(serde_json::to_string_pretty(&json!({
                        "object_name": obj_name,
                        "row_count": row_count,
                        "sql": sql
                    }))
                    .unwrap_or_default())
                }
                Err(e) => Err(format!("{e:#}")),
            }
        }
        "export_data" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let fmt = args.get("format").and_then(|v| v.as_str()).unwrap_or("json").to_ascii_lowercase();
            let mask_pii = args.get("mask_pii").and_then(|v| v.as_bool()).unwrap_or(false);
            let output_path = args.get("output_path").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
            let (conn, settings) = resolve_connection(shared, cid)?;

            let mut qr = if let Some(q) = args.get("query").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
                let lim = args.get("limit").and_then(|v| v.as_u64()).map(|n| (n as usize).clamp(1, settings.max_rows.max(1))).unwrap_or(settings.max_rows);
                db::execute_query(conn, q.to_string(), true, Some(lim))
                    .await
                    .map_err(|e| (-32000, format!("{e:#}")))?
            } else if let Some(obj_name) = args.get("object_name").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
                let schema = args.get("schema").and_then(|v| v.as_str()).map(String::from);
                let where_clause = args.get("where_clause").and_then(|v| v.as_str()).map(String::from);
                let order_by = args.get("order_by").and_then(|v| v.as_str()).map(String::from);
                let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(200) as usize;
                let offset = args.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let capped = limit.clamp(1, settings.max_rows.max(1));
                let obj = DbObject {
                    name: obj_name.to_string(),
                    schema,
                    kind: "table".to_string(),
                    row_estimate: None,
                };
                db::fetch_rows(conn, obj, where_clause, order_by, capped, offset)
                    .await
                    .map_err(|e| (-32000, format!("{e:#}")))?
            } else {
                return Ok(mcp_err("Provide either 'object_name' or 'query' to export_data".into()));
            };

            if mask_pii {
                apply_pii_mask(&mut qr);
            }

            let table_name = args
                .get("table_name")
                .and_then(|v| v.as_str())
                .or_else(|| args.get("object_name").and_then(|v| v.as_str()))
                .unwrap_or("exported_rows");

            let content = match fmt.as_str() {
                "csv" => codegen::export_result_csv(&qr),
                "json" => codegen::export_result_json(&qr),
                "sql_inserts" | "sql" => codegen::export_result_sql_inserts(&qr, table_name),
                other => return Ok(mcp_err(format!("Unsupported export format '{other}'"))),
            };

            if let Some(path) = output_path {
                if let Some(parent) = std::path::Path::new(path).parent() {
                    if !parent.as_os_str().is_empty() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                }
                if let Err(e) = std::fs::write(path, &content) {
                    return Ok(mcp_err(format!("Failed to write export file '{path}': {e}")));
                }
                shared.push_log("tools/call", Some(tool_name.into()), "ok", format!("Exported {} rows -> {path}", qr.rows.len()));
                Ok(serde_json::to_string_pretty(&json!({
                    "format": fmt,
                    "row_count": qr.rows.len(),
                    "output_path": path
                }))
                .unwrap_or_default())
            } else {
                shared.push_log("tools/call", Some(tool_name.into()), "ok", format!("Exported {} rows ({fmt})", qr.rows.len()));
                Ok(content)
            }
        }
        "list_saved_filters" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str());
            let mut filters = shared.saved_filters.lock().map(|g| g.clone()).unwrap_or_default();
            if let Some(c) = cid.filter(|s| !s.is_empty()) {
                filters.retain(|f| f.connection_id.as_deref() == Some(c));
            }
            Ok(serde_json::to_string_pretty(&filters).unwrap_or_default())
        }
        "save_filter" => {
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let where_clause = args.get("where_clause").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if name.is_empty() {
                return Ok(mcp_err("Filter 'name' cannot be empty".into()));
            }
            let connection_id = args.get("connection_id").and_then(|v| v.as_str()).map(String::from);
            let object_name = args.get("object_name").and_then(|v| v.as_str()).map(String::from);
            let sort_columns = args
                .get("sort_columns")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            let col = item.get("column")?.as_str()?.to_string();
                            let asc = item.get("ascending").and_then(|b| b.as_bool()).unwrap_or(true);
                            Some((col, asc))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let flt = SavedTableFilter {
                id: Uuid::new_v4().to_string(),
                name,
                connection_id,
                object_name,
                where_clause,
                sort_columns,
            };
            let mut filters = shared.saved_filters.lock().map(|g| g.clone()).unwrap_or_default();
            filters.push(flt.clone());
            if let Err(e) = shared.persist_and_notify_filters(filters) {
                return Ok(mcp_err(format!("Failed to save filter: {e:#}")));
            }
            Ok(serde_json::to_string_pretty(&flt).unwrap_or_default())
        }
        "delete_filter" => {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if id.is_empty() && name.is_empty() {
                return Ok(mcp_err("Provide 'id' or 'name' to delete_filter".into()));
            }
            let mut filters = shared.saved_filters.lock().map(|g| g.clone()).unwrap_or_default();
            let before = filters.len();
            filters.retain(|f| {
                (!id.is_empty() && f.id == id) || (!name.is_empty() && f.name.eq_ignore_ascii_case(name))
                    == false
            });
            let removed = before - filters.len();
            if let Err(e) = shared.persist_and_notify_filters(filters) {
                return Ok(mcp_err(format!("Failed to delete filter: {e:#}")));
            }
            Ok(serde_json::to_string_pretty(&json!({ "deleted": removed })).unwrap_or_default())
        }
        "migrate_database" => {
            let src_id = args.get("source_connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let dst_id = args.get("target_connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let (src, settings) = resolve_connection(shared, src_id)?;
            let (dst, _) = resolve_connection(shared, dst_id)?;
            if src.id == dst.id {
                return Ok(mcp_err("Source and target connections must be different".into()));
            }
            if let Err(e) = ensure_writable(&dst, &settings, "migrate_database") {
                return Ok(mcp_err(e));
            }

            let all_objs = match db::list_objects(src.clone()).await {
                Ok(o) => o,
                Err(e) => return Ok(mcp_err(format!("Failed to list source objects: {e:#}"))),
            };
            let chosen: Vec<DbObject> = if let Some(req_names) = args.get("objects").and_then(|v| v.as_array()) {
                let wanted: Vec<String> = req_names
                    .iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect();
                all_objs
                    .into_iter()
                    .filter(|o| wanted.iter().any(|w| w == &o.name))
                    .collect()
            } else {
                all_objs
            };

            let opts = MigrationOptions {
                create_tables: args.get("create_tables").and_then(|v| v.as_bool()).unwrap_or(true),
                wipe_target: args.get("wipe_target").and_then(|v| v.as_bool()).unwrap_or(true),
                truncate_target: args.get("truncate_target").and_then(|v| v.as_bool()).unwrap_or(false),
                migrate_data: args.get("migrate_data").and_then(|v| v.as_bool()).unwrap_or(true),
                batch_size: args.get("batch_size").and_then(|v| v.as_u64()).unwrap_or(250) as usize,
            };

            let mut logs = Vec::new();
            let obj_count = chosen.len();
            match migrate::run_migration(src.clone(), dst.clone(), chosen, opts, |p| {
                if let Some(line) = p.log_line {
                    logs.push(line);
                }
            })
            .await
            {
                Ok(rows) => {
                    shared.push_log(
                        "tools/call",
                        Some(tool_name.into()),
                        "ok",
                        format!("{} -> {} ({rows} rows)", src.name, dst.name),
                    );
                    Ok(serde_json::to_string_pretty(&json!({
                        "status": "completed",
                        "source": src.name,
                        "target": dst.name,
                        "objects_selected": obj_count,
                        "total_rows_migrated": rows,
                        "logs": logs
                    }))
                    .unwrap_or_default())
                }
                Err(e) => {
                    shared.push_log("tools/call", Some(tool_name.into()), "error", format!("{e:#}"));
                    Err(format!("Migration failed: {e:#}\nLogs:\n{}", logs.join("\n")))
                }
            }
        }
        "backup_database" | "restore_database" => {
            let is_restore = tool_name == "restore_database";
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let dry_run = args.get("dry_run").and_then(|v| v.as_bool()).unwrap_or(false);
            let (conn, settings) = resolve_connection(shared, cid)?;
            if is_restore && !dry_run {
                if let Err(e) = ensure_writable(&conn, &settings, "restore_database") {
                    return Ok(mcp_err(e));
                }
            }
            let req = BackupRequest {
                direction: if is_restore {
                    BackupDirection::Restore
                } else {
                    BackupDirection::Backup
                },
                path,
                pg_format: parse_pg_format_str(args.get("pg_format").and_then(|v| v.as_str())),
                schema_only: args.get("schema_only").and_then(|v| v.as_bool()).unwrap_or(false),
                data_only: args.get("data_only").and_then(|v| v.as_bool()).unwrap_or(false),
                clean_drop: args.get("clean_drop").and_then(|v| v.as_bool()).unwrap_or(false),
                no_owner: args.get("no_owner").and_then(|v| v.as_bool()).unwrap_or(true),
                mongo_gzip: args.get("mongo_gzip").and_then(|v| v.as_bool()).unwrap_or(true),
                custom_binary: args.get("custom_binary").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            };
            if dry_run {
                match backup::build_command_preview(&conn, &req) {
                    Ok((bin, cmd_args, _env)) => Ok(serde_json::to_string_pretty(&json!({
                        "dry_run": true,
                        "binary": bin,
                        "args": cmd_args
                    }))
                    .unwrap_or_default()),
                    Err(e) => Err(format!("{e:#}")),
                }
            } else {
                match backup::run_backup_or_restore(conn, req).await {
                    Ok(summary) => {
                        shared.push_log("tools/call", Some(tool_name.into()), "ok", summary.clone());
                        Ok(serde_json::to_string_pretty(&json!({
                            "status": "completed",
                            "summary": summary
                        }))
                        .unwrap_or_default())
                    }
                    Err(e) => Err(format!("{e:#}")),
                }
            }
        }
        "get_mcp_logs" => {
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(50) as usize;
            let settings = shared.settings.lock().map(|g| g.clone()).unwrap_or_default();
            let mut logs = shared.get_logs();
            if logs.len() > limit {
                logs = logs.split_off(logs.len() - limit);
            }
            let log_items: Vec<Value> = logs
                .into_iter()
                .map(|l| {
                    json!({
                        "timestamp": l.timestamp,
                        "method": l.method,
                        "tool": l.tool,
                        "status": l.status,
                        "detail": l.detail
                    })
                })
                .collect();
            Ok(serde_json::to_string_pretty(&json!({
                "read_only": settings.read_only,
                "max_rows": settings.max_rows,
                "allowed_connection_ids": settings.allowed_connection_ids,
                "logs": log_items
            }))
            .unwrap_or_default())
        }
        "ui_action" => {
            let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("status");
            let snap = shared.ui_snapshot.lock().map(|g| g.clone()).unwrap_or_default();
            match action {
                "status" => Ok(serde_json::to_string_pretty(&snap).unwrap_or_default()),
                "navigate" => {
                    let view = args.get("view").and_then(|v| v.as_str()).unwrap_or("connections");
                    let target = match view.to_ascii_lowercase().as_str() {
                        "connections" => McpUiTarget::Connections,
                        "migration" => McpUiTarget::Migration,
                        "backup" => McpUiTarget::Backup,
                        "settings" => McpUiTarget::Settings,
                        other => return Ok(mcp_err(format!("Unknown view '{other}'"))),
                    };
                    let dispatched = shared.send_ui_command(McpUiCommand::Navigate(target));
                    Ok(serde_json::to_string_pretty(&json!({
                        "gui_attached": snap.gui_attached,
                        "dispatched": dispatched,
                        "view": view
                    }))
                    .unwrap_or_default())
                }
                "open_connection" => {
                    let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
                    let (conn, _) = resolve_connection(shared, cid)?;
                    let object_name = args.get("object_name").and_then(|v| v.as_str()).map(String::from);
                    let mode = args.get("mode").and_then(|v| v.as_str()).map(String::from);
                    let dispatched = shared.send_ui_command(McpUiCommand::Navigate(
                        McpUiTarget::OpenConnection {
                            connection_id: conn.id.clone(),
                            object_name: object_name.clone(),
                            mode: mode.clone(),
                        },
                    ));
                    Ok(serde_json::to_string_pretty(&json!({
                        "gui_attached": snap.gui_attached,
                        "dispatched": dispatched,
                        "connection_id": conn.id,
                        "object_name": object_name,
                        "mode": mode
                    }))
                    .unwrap_or_default())
                }
                "refresh" => {
                    let dispatched = shared.send_ui_command(McpUiCommand::Refresh);
                    Ok(serde_json::to_string_pretty(&json!({
                        "gui_attached": snap.gui_attached,
                        "dispatched": dispatched
                    }))
                    .unwrap_or_default())
                }
                other => Err(format!("Unsupported ui_action '{other}'")),
            }
        }
        other => return Err((-32602, format!("Unknown tool '{other}'"))),
    };

    match text_res {
        Ok(text) => Ok(json!({
            "content": [{ "type": "text", "text": text }],
            "isError": false
        })),
        Err(err_msg) => Ok(mcp_err(err_msg)),
    }
}

fn mcp_err(err_msg: String) -> Value {
    json!({
        "content": [{ "type": "text", "text": err_msg }],
        "isError": true
    })
}

fn apply_pii_mask(res: &mut QueryResult) {
    let masked_cols: Vec<bool> = res
        .columns
        .iter()
        .map(|c| codegen::is_sensitive_column(c))
        .collect();
    for row in &mut res.rows {
        for (idx, cell) in row.iter_mut().enumerate() {
            if masked_cols.get(idx).copied().unwrap_or(false) && !cell.is_null() {
                *cell = CellValue::Text("••••••••".to_string());
            }
        }
    }
}

fn query_result_to_json(res: &QueryResult, mask_pii: bool) -> String {
    let masked_cols: Vec<bool> = if mask_pii {
        res.columns
            .iter()
            .map(|c| codegen::is_sensitive_column(c))
            .collect()
    } else {
        vec![false; res.columns.len()]
    };
    let rows_json: Vec<Value> = res
        .rows
        .iter()
        .map(|row| {
            let mut obj = serde_json::Map::new();
            for (idx, col) in res.columns.iter().enumerate() {
                let val = if masked_cols.get(idx).copied().unwrap_or(false) {
                    match row.get(idx) {
                        Some(c) if !c.is_null() => "••••••••".to_string(),
                        _ => "NULL".to_string(),
                    }
                } else {
                    row.get(idx).map(|c| c.display()).unwrap_or_default()
                };
                obj.insert(col.clone(), Value::String(val));
            }
            Value::Object(obj)
        })
        .collect();
    serde_json::to_string_pretty(&json!({
        "columns": res.columns,
        "column_types": res.column_types,
        "row_count": res.rows.len(),
        "elapsed_ms": res.elapsed_ms,
        "affected_rows": res.affected_rows,
        "message": res.message,
        "rows": rows_json
    }))
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ConnectionConfig, DbDriver};

    async fn call_tool(shared: &McpSharedState, id: u64, name: &str, args: Value) -> Value {
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": args }
        });
        handle_json_rpc(&req.to_string(), shared).await.unwrap()
    }

    #[tokio::test]
    async fn mcp_json_rpc_initialize_list_and_query_respects_readonly() {
        let db_path = std::env::temp_dir().join(format!("mcp_test_{}.db", uuid::Uuid::new_v4()));
        let mut conn = ConnectionConfig::new(DbDriver::Sqlite);
        conn.id = "c1".into();
        conn.name = "test_sqlite".into();
        conn.database = db_path.to_string_lossy().to_string();

        db::sqlite::execute_query(
            &conn,
            "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT);
             INSERT INTO notes (id, body) VALUES (1, 'hello mcp');",
            false,
            None,
        )
        .await
        .unwrap();

        let vault = VaultData {
            groups: vec!["Local".into()],
            connections: vec![conn],
        };
        let mut settings = McpSettings::default();
        settings.read_only = true;
        let shared = McpSharedState::new(vault, settings);

        let init_resp = handle_json_rpc(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            &shared,
        )
        .await
        .unwrap();
        assert_eq!(init_resp["result"]["serverInfo"]["name"], "rstablegui-mcp");

        let list_resp = call_tool(&shared, 2, "list_connections", json!({})).await;
        let list_txt = list_resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(list_txt.contains("test_sqlite"));

        let query_resp = call_tool(
            &shared,
            3,
            "query",
            json!({"connection_id": "c1", "query": "SELECT body FROM notes"}),
        )
        .await;
        let q_txt = query_resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(q_txt.contains("hello mcp"));

        // Read-only guard must reject INSERT, update_cell, delete_row, migrate_database
        let blocked_resp = call_tool(
            &shared,
            4,
            "query",
            json!({"connection_id": "c1", "query": "INSERT INTO notes (id, body) VALUES (2, 'hack')"}),
        )
        .await;
        assert_eq!(blocked_resp["result"]["isError"], true);

        let blocked_cell = call_tool(
            &shared,
            5,
            "update_cell",
            json!({"connection_id": "c1", "object_name": "notes", "pk_column": "id", "pk_value": 1, "target_column": "body", "new_value": "x"}),
        )
        .await;
        assert_eq!(blocked_cell["result"]["isError"], true);

        let _ = std::fs::remove_file(db_path);
    }

    #[tokio::test]
    async fn mcp_full_workflow_crud_schema_export_migrate_backup() {
        let src_path = std::env::temp_dir().join(format!("mcp_src_{}.db", uuid::Uuid::new_v4()));
        let dst_path = std::env::temp_dir().join(format!("mcp_dst_{}.db", uuid::Uuid::new_v4()));
        let bkp_path = std::env::temp_dir().join(format!("mcp_bkp_{}.db", uuid::Uuid::new_v4()));

        let mut settings = McpSettings::default();
        settings.read_only = false;
        let shared = McpSharedState::new(VaultData::default(), settings);

        // 1. Create two SQLite connections via MCP
        let c1_resp = call_tool(
            &shared,
            10,
            "create_connection",
            json!({
                "name": "SrcSQLite",
                "driver": "sqlite",
                "database": src_path.to_string_lossy(),
                "group": "Testing"
            }),
        )
        .await;
        assert_eq!(c1_resp["result"]["isError"], false);

        let c2_resp = call_tool(
            &shared,
            11,
            "create_connection",
            json!({
                "url": format!("sqlite://{}", dst_path.to_string_lossy()),
                "name": "DstSQLite"
            }),
        )
        .await;
        assert_eq!(c2_resp["result"]["isError"], false);

        // 2. Test connection, create schema & seed data via query
        let test_resp = call_tool(&shared, 12, "test_connection", json!({"connection_id": "SrcSQLite"})).await;
        assert_eq!(test_resp["result"]["isError"], false);

        let ddl_resp = call_tool(
            &shared,
            13,
            "query",
            json!({
                "connection_id": "SrcSQLite",
                "query": "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL, password_hash TEXT);
                          INSERT INTO users VALUES (1, 'a@example.com', 'secret123');
                          CREATE TABLE empty_tbl (id INTEGER PRIMARY KEY, label TEXT);"
            }),
        )
        .await;
        assert_eq!(ddl_resp["result"]["isError"], false);

        // 3. Schema health, codegen, ER diagram, explain, validate, export with PII mask
        let health_resp = call_tool(&shared, 14, "schema_health", json!({"connection_id": "SrcSQLite"})).await;
        assert_eq!(health_resp["result"]["isError"], false);

        let code_resp = call_tool(
            &shared,
            15,
            "generate_code",
            json!({"connection_id": "SrcSQLite", "object_name": "users", "language": "rust"}),
        )
        .await;
        assert!(code_resp["result"]["content"][0]["text"].as_str().unwrap().contains("pub struct Users"));

        let er_resp = call_tool(&shared, 16, "er_diagram", json!({"connection_id": "SrcSQLite"})).await;
        assert!(er_resp["result"]["content"][0]["text"].as_str().unwrap().contains("erDiagram"));

        let exp_resp = call_tool(
            &shared,
            17,
            "export_data",
            json!({"connection_id": "SrcSQLite", "object_name": "users", "format": "csv", "mask_pii": true}),
        )
        .await;
        let csv = exp_resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(csv.contains("a@example.com"));
        assert!(!csv.contains("secret123"));

        let val_resp = call_tool(
            &shared,
            18,
            "validate_sql",
            json!({"connection_id": "SrcSQLite", "query": "SELECT * FROM users"}),
        )
        .await;
        assert!(val_resp["result"]["content"][0]["text"].as_str().unwrap().contains("\"valid\": true"));

        // 4. Update cell via MCP
        let upd_resp = call_tool(
            &shared,
            19,
            "update_cell",
            json!({
                "connection_id": "SrcSQLite",
                "object_name": "users",
                "pk_column": "id",
                "pk_value": 1,
                "target_column": "email",
                "new_value": "updated@example.com"
            }),
        )
        .await;
        assert_eq!(upd_resp["result"]["isError"], false);

        // 5. Migrate SrcSQLite -> DstSQLite via MCP (including empty_tbl + wipe_target)
        let mig_resp = call_tool(
            &shared,
            20,
            "migrate_database",
            json!({
                "source_connection_id": "SrcSQLite",
                "target_connection_id": "DstSQLite",
                "wipe_target": true
            }),
        )
        .await;
        assert_eq!(mig_resp["result"]["isError"], false);
        let mig_txt = mig_resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(mig_txt.contains("\"total_rows_migrated\": 1"));
        assert!(mig_txt.contains("Wiping target database"));

        // 6. Verify migrated row in DstSQLite + backup via MCP
        let verify_resp = call_tool(
            &shared,
            21,
            "sample_data",
            json!({"connection_id": "DstSQLite", "object_name": "users"}),
        )
        .await;
        assert!(verify_resp["result"]["content"][0]["text"].as_str().unwrap().contains("updated@example.com"));

        let bkp_resp = call_tool(
            &shared,
            22,
            "backup_database",
            json!({"connection_id": "DstSQLite", "path": bkp_path.to_string_lossy()}),
        )
        .await;
        assert_eq!(bkp_resp["result"]["isError"], false);
        assert!(bkp_path.exists());

        let _ = std::fs::remove_file(src_path);
        let _ = std::fs::remove_file(dst_path);
        let _ = std::fs::remove_file(bkp_path);
    }

    #[tokio::test]
    async fn mcp_stdio_stream_processes_json_rpc_lines() {
        let shared = McpSharedState::new(VaultData::default(), McpSettings::default());
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#, "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized","params":{}}"#, "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#, "\n",
        );
        let mut out = Vec::new();
        process_stdio_stream(input.as_bytes(), &mut out, shared)
            .await
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        let v1: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(v1["id"], 1);
        assert_eq!(v1["result"]["serverInfo"]["name"], "rstablegui-mcp");
        let v2: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(v2["id"], 2);
        assert!(v2["result"]["tools"].as_array().unwrap().len() >= 30);
    }
}
