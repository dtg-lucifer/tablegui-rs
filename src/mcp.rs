use crate::db;
use crate::models::{ConnectionConfig, DbObject, McpLogEntry, McpSettings, VaultData};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

const MAX_LOGS: usize = 100;

#[derive(Clone)]
pub struct McpSharedState {
    pub vault: Arc<Mutex<VaultData>>,
    pub settings: Arc<Mutex<McpSettings>>,
    pub logs: Arc<Mutex<VecDeque<McpLogEntry>>>,
}

impl McpSharedState {
    pub fn new(vault: VaultData, settings: McpSettings) -> Self {
        Self {
            vault: Arc::new(Mutex::new(vault)),
            settings: Arc::new(Mutex::new(settings)),
            logs: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOGS))),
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

    let vault = match crate::crypto::try_auto_unlock() {
        Some((_header, data, _secret)) => {
            tracing::info!(
                "rstablegui --mcp-stdio unlocked vault with {} connection(s)",
                data.connections.len()
            );
            data
        }
        None => {
            tracing::warn!(
                "rstablegui --mcp-stdio could not auto-unlock vault (not created or passphrase required); starting with empty connection list"
            );
            VaultData::default()
        }
    };

    let shared = McpSharedState::new(vault, settings.mcp);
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

    // Notifications (no id) require no response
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
    json!({
        "tools": [
            {
                "name": "list_connections",
                "description": "List saved database connections (without credentials) exposed by rstablegui.",
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            },
            {
                "name": "list_objects",
                "description": "List tables, views, collections, or Redis keys in a connection.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "connection_id": { "type": "string", "description": "Connection ID or exact connection name" }
                    },
                    "required": ["connection_id"]
                }
            },
            {
                "name": "describe_object",
                "description": "Describe columns, data types, primary keys, and indexes for a table/collection/key.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "connection_id": { "type": "string" },
                        "object_name": { "type": "string" },
                        "schema": { "type": "string" }
                    },
                    "required": ["connection_id", "object_name"]
                }
            },
            {
                "name": "query",
                "description": "Execute a SQL query (PostgreSQL/SQLite), MongoDB query (db.coll.find({})), or Redis command.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "connection_id": { "type": "string" },
                        "query": { "type": "string" }
                    },
                    "required": ["connection_id", "query"]
                }
            },
            {
                "name": "sample_data",
                "description": "Fetch sample rows/documents from a table, collection, or Redis key.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "connection_id": { "type": "string" },
                        "object_name": { "type": "string" },
                        "schema": { "type": "string" },
                        "limit": { "type": "integer", "default": 25 }
                    },
                    "required": ["connection_id", "object_name"]
                }
            }
        ]
    })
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

fn mcp_resources_list(shared: &McpSharedState) -> Value {
    let (conns, _) = allowed_connections(shared);
    let resources: Vec<Value> = conns
        .into_iter()
        .map(|c| {
            json!({
                "uri": format!("rstablegui://connections/{}/objects", c.id),
                "name": format!("{} ({})", c.name, c.driver.display_name()),
                "mimeType": "application/json"
            })
        })
        .collect();
    json!({ "resources": resources })
}

async fn mcp_resources_read(params: &Value, shared: &McpSharedState) -> Result<Value, (i64, String)> {
    let uri = params
        .get("uri")
        .and_then(|v| v.as_str())
        .ok_or_else(|| (-32602, "Missing uri".to_string()))?;
    let id = uri
        .strip_prefix("rstablegui://connections/")
        .and_then(|s| s.strip_suffix("/objects"))
        .ok_or_else(|| (-32602, "Unsupported resource URI".to_string()))?;
    let (conn, _) = resolve_connection(shared, id)?;
    let objs = db::list_objects(conn)
        .await
        .map_err(|e| (-32000, e.to_string()))?;
    let text = serde_json::to_string_pretty(&objs).unwrap_or_default();
    Ok(json!({
        "contents": [{
            "uri": uri,
            "mimeType": "application/json",
            "text": text
        }]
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
            let sanitized: Vec<Value> = conns
                .into_iter()
                .map(|c| {
                    json!({
                        "id": c.id,
                        "name": c.name,
                        "driver": c.driver.display_name(),
                        "group": c.group,
                        "tags": c.tags,
                        "host": c.host,
                        "port": c.port,
                        "database": c.database,
                        "read_only": c.read_only
                    })
                })
                .collect();
            shared.push_log("tools/call", Some(tool_name.into()), "ok", format!("Returned {} connections", sanitized.len()));
            Ok(serde_json::to_string_pretty(&sanitized).unwrap_or_default())
        }
        "list_objects" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let (conn, _) = resolve_connection(shared, cid)?;
            match db::list_objects(conn).await {
                Ok(objs) => {
                    shared.push_log("tools/call", Some(tool_name.into()), "ok", format!("{} objects", objs.len()));
                    Ok(serde_json::to_string_pretty(&objs).unwrap_or_default())
                }
                Err(e) => Err(e.to_string()),
            }
        }
        "describe_object" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let obj_name = args.get("object_name").and_then(|v| v.as_str()).unwrap_or("");
            let schema = args.get("schema").and_then(|v| v.as_str()).map(|s| s.to_string());
            let (conn, _) = resolve_connection(shared, cid)?;
            let obj = DbObject {
                name: obj_name.to_string(),
                schema,
                kind: "table".to_string(),
                row_estimate: None,
            };
            match db::describe_object(conn, obj).await {
                Ok(structure) => {
                    shared.push_log("tools/call", Some(tool_name.into()), "ok", obj_name.to_string());
                    Ok(serde_json::to_string_pretty(&structure).unwrap_or_default())
                }
                Err(e) => Err(e.to_string()),
            }
        }
        "query" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let (conn, settings) = resolve_connection(shared, cid)?;
            match db::execute_query(conn, query.to_string(), settings.read_only, Some(settings.max_rows)).await {
                Ok(res) => {
                    shared.push_log("tools/call", Some(tool_name.into()), "ok", format!("{} rows ({} ms)", res.rows.len(), res.elapsed_ms));
                    Ok(query_result_to_json(&res))
                }
                Err(e) => {
                    shared.push_log("tools/call", Some(tool_name.into()), "error", e.to_string());
                    Err(e.to_string())
                }
            }
        }
        "sample_data" => {
            let cid = args.get("connection_id").and_then(|v| v.as_str()).unwrap_or("");
            let obj_name = args.get("object_name").and_then(|v| v.as_str()).unwrap_or("");
            let schema = args.get("schema").and_then(|v| v.as_str()).map(|s| s.to_string());
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(25) as usize;
            let (conn, settings) = resolve_connection(shared, cid)?;
            let capped = limit.min(settings.max_rows.max(1));
            let obj = DbObject {
                name: obj_name.to_string(),
                schema,
                kind: "table".to_string(),
                row_estimate: None,
            };
            match db::fetch_rows(conn, obj, None, None, capped, 0).await {
                Ok(res) => {
                    shared.push_log("tools/call", Some(tool_name.into()), "ok", format!("Sampled {} rows from {}", res.rows.len(), obj_name));
                    Ok(query_result_to_json(&res))
                }
                Err(e) => Err(e.to_string()),
            }
        }
        other => return Err((-32602, format!("Unknown tool '{other}'"))),
    };

    match text_res {
        Ok(text) => Ok(json!({
            "content": [{ "type": "text", "text": text }],
            "isError": false
        })),
        Err(err_msg) => Ok(json!({
            "content": [{ "type": "text", "text": err_msg }],
            "isError": true
        })),
    }
}

fn query_result_to_json(res: &crate::models::QueryResult) -> String {
    let rows_json: Vec<Value> = res
        .rows
        .iter()
        .map(|row| {
            let mut obj = serde_json::Map::new();
            for (idx, col) in res.columns.iter().enumerate() {
                let val = row.get(idx).map(|c| c.display()).unwrap_or_default();
                obj.insert(col.clone(), Value::String(val));
            }
            Value::Object(obj)
        })
        .collect();
    serde_json::to_string_pretty(&json!({
        "columns": res.columns,
        "row_count": res.rows.len(),
        "elapsed_ms": res.elapsed_ms,
        "affected_rows": res.affected_rows,
        "rows": rows_json
    }))
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ConnectionConfig, DbDriver};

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

        let list_resp = handle_json_rpc(
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_connections","arguments":{}}}"#,
            &shared,
        )
        .await
        .unwrap();
        let list_txt = list_resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(list_txt.contains("test_sqlite"));

        let query_resp = handle_json_rpc(
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"query","arguments":{"connection_id":"c1","query":"SELECT body FROM notes"}}}"#,
            &shared,
        )
        .await
        .unwrap();
        let q_txt = query_resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(q_txt.contains("hello mcp"));

        // Read-only guard must reject INSERT via MCP
        let blocked_resp = handle_json_rpc(
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"query","arguments":{"connection_id":"c1","query":"INSERT INTO notes (id, body) VALUES (2, 'hack')"}}}"#,
            &shared,
        )
        .await
        .unwrap();
        assert_eq!(blocked_resp["result"]["isError"], true);

        let _ = std::fs::remove_file(db_path);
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
        // Notification produces no response; initialize + tools/list produce 2 JSON lines.
        assert_eq!(lines.len(), 2);
        let v1: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(v1["id"], 1);
        assert_eq!(v1["result"]["serverInfo"]["name"], "rstablegui-mcp");
        let v2: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(v2["id"], 2);
        assert!(v2["result"]["tools"].as_array().unwrap().len() >= 5);
    }
}
