use crate::db::is_mutating_sql;
use crate::models::{
    CellValue, ConnectionConfig, DbDriver, DbObject, QueryResult, SslMode, TableColumnInfo,
    TableStructure,
};
use anyhow::{Context, Result, bail};
use reqwest::Client;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Instant;
use tokio::process::Command;

static HTTP_CLIENT: OnceLock<Client> = OnceLock::new();

fn http_client() -> &'static Client {
    HTTP_CLIENT.get_or_init(|| {
        Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .expect("HTTP client init")
    })
}

fn json_to_cell(v: &Value) -> CellValue {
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
        Value::Array(_) | Value::Object(_) => CellValue::Json(v.to_string()),
    }
}

fn json_objects_to_result(objs: &[serde_json::Map<String, Value>], elapsed_ms: u128) -> QueryResult {
    if objs.is_empty() {
        return QueryResult {
            columns: Vec::new(),
            column_types: Vec::new(),
            rows: Vec::new(),
            affected_rows: None,
            elapsed_ms,
            message: Some("0 rows returned".into()),
        };
    }
    let mut col_set = BTreeSet::new();
    for obj in objs {
        for k in obj.keys() {
            col_set.insert(k.clone());
        }
    }
    let columns: Vec<String> = col_set.into_iter().collect();
    let column_types = vec!["json".to_string(); columns.len()];
    let rows = objs
        .iter()
        .map(|obj| {
            columns
                .iter()
                .map(|col| obj.get(col).map(json_to_cell).unwrap_or(CellValue::Null))
                .collect()
        })
        .collect();
    QueryResult {
        columns,
        column_types,
        rows,
        affected_rows: None,
        elapsed_ms,
        message: None,
    }
}

// =========================================================================
// ClickHouse HTTP JSON API
// =========================================================================

fn clickhouse_base_url(config: &ConnectionConfig) -> String {
    let host = config.host.trim();
    if host.starts_with("http://") || host.starts_with("https://") {
        return host.trim_end_matches('/').to_string();
    }
    let scheme = if matches!(config.ssl_mode, SslMode::Require) || config.port == 8443 {
        "https"
    } else {
        "http"
    };
    let port = if config.port == 0 { 8123 } else { config.port };
    format!("{scheme}://{host}:{port}")
}

pub async fn clickhouse_execute(
    config: &ConnectionConfig,
    query: &str,
    read_only: bool,
) -> Result<QueryResult> {
    let sql = query.trim();
    if sql.is_empty() {
        bail!("ClickHouse query is empty");
    }
    if read_only && is_mutating_sql(sql) {
        bail!("Blocked mutating SQL statement while Read-Only mode is enabled");
    }
    let start = Instant::now();
    let url = clickhouse_base_url(config);
    let body_sql = if !is_mutating_sql(sql) && !sql.to_uppercase().contains(" FORMAT ") {
        format!("{sql} FORMAT JSON")
    } else {
        sql.to_string()
    };

    let mut req = http_client().post(&url).body(body_sql);
    if !config.database.trim().is_empty() {
        req = req.query(&[("database", config.database.trim())]);
    }
    if !config.username.trim().is_empty() {
        req = req.header("X-ClickHouse-User", config.username.trim());
    }
    if !config.password.is_empty() {
        req = req.header("X-ClickHouse-Key", &config.password);
    }

    let resp = req
        .send()
        .await
        .context("Failed to connect to ClickHouse HTTP endpoint")?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        bail!("ClickHouse HTTP {status}: {text}");
    }
    if text.trim().is_empty() {
        return Ok(QueryResult::empty_message("OK", start.elapsed().as_millis()));
    }
    if let Ok(json) = serde_json::from_str::<Value>(&text) {
        if let (Some(meta), Some(data)) = (
            json.get("meta").and_then(|m| m.as_array()),
            json.get("data").and_then(|d| d.as_array()),
        ) {
            let columns: Vec<String> = meta
                .iter()
                .filter_map(|m| m.get("name").and_then(|n| n.as_str()).map(|s| s.to_string()))
                .collect();
            let column_types: Vec<String> = meta
                .iter()
                .filter_map(|m| m.get("type").and_then(|n| n.as_str()).map(|s| s.to_string()))
                .collect();
            let rows = data
                .iter()
                .filter_map(|r| r.as_object())
                .map(|obj| {
                    columns
                        .iter()
                        .map(|c| obj.get(c).map(json_to_cell).unwrap_or(CellValue::Null))
                        .collect()
                })
                .collect();
            return Ok(QueryResult {
                columns,
                column_types,
                rows,
                affected_rows: None,
                elapsed_ms: start.elapsed().as_millis(),
                message: None,
            });
        }
    }
    Ok(QueryResult::empty_message(text, start.elapsed().as_millis()))
}

// =========================================================================
// DuckDB CLI (`duckdb <path> -json -c ...`)
// =========================================================================

pub async fn duckdb_execute(
    config: &ConnectionConfig,
    query: &str,
    read_only: bool,
) -> Result<QueryResult> {
    let sql = query.trim();
    if sql.is_empty() {
        bail!("DuckDB query is empty");
    }
    if read_only && is_mutating_sql(sql) {
        bail!("Blocked mutating SQL statement while Read-Only mode is enabled");
    }
    let start = Instant::now();
    let db_path = if config.database.trim().is_empty() {
        ":memory:"
    } else {
        config.database.trim()
    };

    let mut cmd = Command::new("duckdb");
    cmd.arg(db_path);
    if read_only && db_path != ":memory:" {
        cmd.arg("-readonly");
    }
    cmd.arg("-json").arg("-c").arg(sql);

    let out = cmd.output().await.context(
        "Failed to invoke `duckdb` CLI. Install DuckDB CLI and ensure `duckdb` is on PATH.",
    )?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("DuckDB error: {stderr}");
    }
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if stdout.is_empty() {
        return Ok(QueryResult::empty_message("OK", start.elapsed().as_millis()));
    }
    let arr: Vec<serde_json::Map<String, Value>> =
        serde_json::from_str(&stdout).unwrap_or_default();
    if arr.is_empty() {
        return Ok(QueryResult::empty_message("0 rows", start.elapsed().as_millis()));
    }
    Ok(json_objects_to_result(&arr, start.elapsed().as_millis()))
}

// =========================================================================
// Oracle ORDS REST SQL (`/_/sql`) & sqlplus CLI
// =========================================================================

pub async fn oracle_execute(
    config: &ConnectionConfig,
    query: &str,
    read_only: bool,
) -> Result<QueryResult> {
    let sql = query.trim();
    if read_only && is_mutating_sql(sql) {
        bail!("Blocked mutating SQL statement while Read-Only mode is enabled");
    }
    if config.effective_driver_variant() == "sqlplus" {
        return run_cli_query("sqlplus", config, sql).await;
    }

    let start = Instant::now();
    let host = config.host.trim();
    let base = if host.starts_with("http://") || host.starts_with("https://") {
        host.trim_end_matches('/').to_string()
    } else {
        let scheme = if matches!(config.ssl_mode, SslMode::Require) || config.port == 443 {
            "https"
        } else {
            "http"
        };
        let port = if config.port == 0 { 8080 } else { config.port };
        format!("{scheme}://{host}:{port}/ords")
    };
    let schema_seg = if config.username.trim().is_empty() {
        "admin".to_string()
    } else {
        config.username.trim().to_lowercase()
    };
    let url = format!("{base}/{schema_seg}/_/sql");

    let mut req = http_client()
        .post(&url)
        .header("Content-Type", "application/sql")
        .body(sql.to_string());
    if !config.username.trim().is_empty() {
        req = req.basic_auth(config.username.trim(), Some(&config.password));
    }
    let resp = req
        .send()
        .await
        .context("Failed to connect to Oracle ORDS endpoint")?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        bail!("Oracle ORDS HTTP {status}: {text}");
    }
    let json: Value = serde_json::from_str(&text).context("Invalid ORDS JSON response")?;
    let items = json
        .get("items")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|first| first.get("resultSet"))
        .and_then(|rs| rs.get("items"))
        .and_then(|it| it.as_array())
        .cloned()
        .unwrap_or_default();
    let objs: Vec<serde_json::Map<String, Value>> = items
        .into_iter()
        .filter_map(|v| v.as_object().cloned())
        .collect();
    if objs.is_empty() {
        return Ok(QueryResult::empty_message("OK", start.elapsed().as_millis()));
    }
    Ok(json_objects_to_result(&objs, start.elapsed().as_millis()))
}

// =========================================================================
// Google BigQuery REST API v2
// =========================================================================

async fn bigquery_execute(
    config: &ConnectionConfig,
    query: &str,
    read_only: bool,
) -> Result<QueryResult> {
    let sql = query.trim();
    if read_only && is_mutating_sql(sql) {
        bail!("Blocked mutating SQL statement while Read-Only mode is enabled");
    }
    let start = Instant::now();
    let project = config.database.trim();
    if project.is_empty() {
        bail!("Set BigQuery GCP Project ID in the Database field");
    }
    let host = if config.host.trim().is_empty() || config.host.trim() == "127.0.0.1" {
        "https://bigquery.googleapis.com".to_string()
    } else if config.host.starts_with("http") {
        config.host.trim_end_matches('/').to_string()
    } else {
        format!("https://{}", config.host.trim())
    };
    let url = format!("{host}/bigquery/v2/projects/{project}/queries");
    let body = json!({
        "query": sql,
        "useLegacySql": false,
        "maxResults": 500
    });
    let mut req = http_client().post(&url).json(&body);
    if !config.password.trim().is_empty() {
        req = req.bearer_auth(config.password.trim());
    }
    let resp = req.send().await.context("BigQuery HTTP request failed")?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        bail!("BigQuery HTTP {status}: {text}");
    }
    let json: Value = serde_json::from_str(&text)?;
    let fields = json
        .get("schema")
        .and_then(|s| s.get("fields"))
        .and_then(|f| f.as_array())
        .cloned()
        .unwrap_or_default();
    let columns: Vec<String> = fields
        .iter()
        .filter_map(|f| f.get("name").and_then(|n| n.as_str()).map(|s| s.to_string()))
        .collect();
    let column_types: Vec<String> = fields
        .iter()
        .filter_map(|f| f.get("type").and_then(|n| n.as_str()).map(|s| s.to_string()))
        .collect();
    let raw_rows = json
        .get("rows")
        .and_then(|r| r.as_array())
        .cloned()
        .unwrap_or_default();
    let rows = raw_rows
        .into_iter()
        .map(|row| {
            let cells = row
                .get("f")
                .and_then(|f| f.as_array())
                .cloned()
                .unwrap_or_default();
            cells
                .into_iter()
                .map(|c| c.get("v").map(json_to_cell).unwrap_or(CellValue::Null))
                .collect()
        })
        .collect();
    Ok(QueryResult {
        columns,
        column_types,
        rows,
        affected_rows: None,
        elapsed_ms: start.elapsed().as_millis(),
        message: None,
    })
}

// =========================================================================
// Snowflake SQL REST API v2
// =========================================================================

async fn snowflake_execute(
    config: &ConnectionConfig,
    query: &str,
    read_only: bool,
) -> Result<QueryResult> {
    let sql = query.trim();
    if read_only && is_mutating_sql(sql) {
        bail!("Blocked mutating SQL statement while Read-Only mode is enabled");
    }
    let start = Instant::now();
    let host = config.host.trim();
    let base = if host.starts_with("http") {
        host.trim_end_matches('/').to_string()
    } else {
        format!("https://{host}")
    };
    let url = format!("{base}/api/v2/statements");
    let body = json!({
        "statement": sql,
        "database": config.database.trim(),
        "timeout": 30
    });
    let mut req = http_client()
        .post(&url)
        .header("Accept", "application/json")
        .header("User-Agent", "rstablegui/0.2")
        .json(&body);
    if !config.password.trim().is_empty() {
        req = req.bearer_auth(config.password.trim());
    }
    let resp = req.send().await.context("Snowflake SQL REST API request failed")?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        bail!("Snowflake HTTP {status}: {text}");
    }
    let json: Value = serde_json::from_str(&text)?;
    let row_type = json
        .get("resultSetMetaData")
        .and_then(|m| m.get("rowType"))
        .and_then(|r| r.as_array())
        .cloned()
        .unwrap_or_default();
    let columns: Vec<String> = row_type
        .iter()
        .filter_map(|c| c.get("name").and_then(|n| n.as_str()).map(|s| s.to_string()))
        .collect();
    let column_types: Vec<String> = row_type
        .iter()
        .filter_map(|c| c.get("type").and_then(|n| n.as_str()).map(|s| s.to_string()))
        .collect();
    let data = json
        .get("data")
        .and_then(|d| d.as_array())
        .cloned()
        .unwrap_or_default();
    let rows = data
        .into_iter()
        .filter_map(|r| r.as_array().cloned())
        .map(|arr| arr.iter().map(json_to_cell).collect())
        .collect();
    Ok(QueryResult {
        columns,
        column_types,
        rows,
        affected_rows: None,
        elapsed_ms: start.elapsed().as_millis(),
        message: None,
    })
}

// =========================================================================
// Generic CLI Driver Wrapper (`psql`, `sqlite3`, `mysql`, `mariadb`, `cockroach`, `clickhouse-client`, `sqlcmd`, `sqlplus`, `cqlsh`, `bq`, `snowsql`, `mongosh`, `redis-cli`, `aws`)
// =========================================================================

pub async fn run_cli_query(bin: &str, config: &ConnectionConfig, query: &str) -> Result<QueryResult> {
    let start = Instant::now();
    let mut cmd = Command::new(bin);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());

    match bin {
        "psql" => {
            if !config.password.is_empty() {
                cmd.env("PGPASSWORD", &config.password);
            }
            cmd.args(["-h", config.host.trim(), "-p", &config.port.to_string(), "-U", config.username.trim(), "-d", config.database.trim(), "--csv", "-c", query]);
        }
        "sqlite3" => {
            cmd.args(["-json", config.database.trim(), query]);
        }
        "mysql" | "mariadb" => {
            if !config.password.is_empty() {
                cmd.env("MYSQL_PWD", &config.password);
            }
            cmd.args(["-h", config.host.trim(), "-P", &config.port.to_string(), "-u", config.username.trim(), "-D", config.database.trim(), "-e", query]);
        }
        "clickhouse-client" => {
            cmd.args(["--host", config.host.trim(), "--port", &config.port.to_string(), "--database", config.database.trim(), "--format", "JSON", "--query", query]);
            if !config.username.is_empty() {
                cmd.args(["--user", config.username.trim()]);
            }
            if !config.password.is_empty() {
                cmd.args(["--password", &config.password]);
            }
        }
        "sqlcmd" => {
            cmd.args(["-S", &format!("{},{}", config.host.trim(), config.port), "-d", config.database.trim(), "-U", config.username.trim(), "-P", &config.password, "-Q", query]);
        }
        "cqlsh" => {
            cmd.args([config.host.trim(), &config.port.to_string(), "-k", config.database.trim(), "-e", query]);
        }
        "bq" => {
            cmd.args(["query", "--format=json", "--use_legacy_sql=false", query]);
        }
        "snowsql" => {
            cmd.args(["-a", config.host.trim(), "-u", config.username.trim(), "-d", config.database.trim(), "-q", query, "-o", "output_format=csv"]);
        }
        "mongosh" => {
            cmd.args(["--quiet", "--eval", query, config.database.trim()]);
        }
        "redis-cli" => {
            cmd.args(["-h", config.host.trim(), "-p", &config.port.to_string(), "-n", config.database.trim()]);
            for part in query.split_whitespace() {
                cmd.arg(part);
            }
        }
        _ => {
            cmd.arg(query);
        }
    }

    let out = cmd.output().await.with_context(|| {
        format!("Failed to run `{bin}` CLI. Ensure `{bin}` is installed and available on PATH.")
    })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("{bin} failed: {stderr}");
    }
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if stdout.is_empty() {
        return Ok(QueryResult::empty_message("OK", start.elapsed().as_millis()));
    }
    if let Ok(arr) = serde_json::from_str::<Vec<serde_json::Map<String, Value>>>(&stdout) {
        return Ok(json_objects_to_result(&arr, start.elapsed().as_millis()));
    }
    let rows: Vec<Vec<CellValue>> = stdout
        .lines()
        .map(|l| vec![CellValue::Text(l.to_string())])
        .collect();
    Ok(QueryResult {
        columns: vec!["Output".into()],
        column_types: vec!["text".into()],
        rows,
        affected_rows: None,
        elapsed_ms: start.elapsed().as_millis(),
        message: None,
    })
}

// =========================================================================
// Unified Dispatchers for HTTP / CLI Engines
// =========================================================================

pub async fn test_connection(config: &ConnectionConfig) -> Result<String> {
    match config.driver {
        DbDriver::ClickHouse => {
            clickhouse_execute(config, "SELECT version()", true).await?;
            Ok("Connected to ClickHouse HTTP".into())
        }
        DbDriver::DuckDb => {
            let res = duckdb_execute(config, "SELECT version() AS v", true).await?;
            let ver = res
                .rows
                .first()
                .and_then(|r| r.first())
                .map(|c| c.display())
                .unwrap_or_else(|| "DuckDB".into());
            Ok(format!("Connected to DuckDB {ver}"))
        }
        DbDriver::Oracle => {
            oracle_execute(config, "SELECT 1 FROM DUAL", true).await?;
            Ok("Connected to Oracle".into())
        }
        DbDriver::BigQuery => {
            bigquery_execute(config, "SELECT 1 AS ok", true).await?;
            Ok("Connected to Google BigQuery".into())
        }
        DbDriver::Snowflake => {
            snowflake_execute(config, "SELECT CURRENT_VERSION()", true).await?;
            Ok("Connected to Snowflake SQL API".into())
        }
        _ => bail!("Unsupported engine in cloud_http"),
    }
}

pub async fn list_schemas(config: &ConnectionConfig) -> Result<Vec<String>> {
    match config.driver {
        DbDriver::DuckDb => {
            let res = duckdb_execute(
                config,
                "SELECT schema_name FROM information_schema.schemata WHERE schema_name NOT IN ('pg_catalog', 'information_schema') ORDER BY CASE WHEN schema_name = 'main' THEN 0 ELSE 1 END, schema_name",
                true,
            )
            .await?;
            Ok(res
                .rows
                .into_iter()
                .filter_map(|r| r.first().map(|c| c.display()))
                .collect())
        }
        DbDriver::Snowflake => {
            let res = snowflake_execute(
                config,
                "SELECT SCHEMA_NAME FROM INFORMATION_SCHEMA.SCHEMATA WHERE SCHEMA_NAME != 'INFORMATION_SCHEMA' ORDER BY CASE WHEN SCHEMA_NAME = 'PUBLIC' THEN 0 ELSE 1 END, SCHEMA_NAME",
                true,
            )
            .await?;
            Ok(res
                .rows
                .into_iter()
                .filter_map(|r| r.first().map(|c| c.display()))
                .collect())
        }
        DbDriver::BigQuery => {
            let res = bigquery_execute(
                config,
                "SELECT schema_name FROM `region-us`.INFORMATION_SCHEMA.SCHEMATA ORDER BY schema_name",
                true,
            )
            .await?;
            Ok(res
                .rows
                .into_iter()
                .filter_map(|r| r.first().map(|c| c.display()))
                .collect())
        }
        _ => Ok(Vec::new()),
    }
}

pub async fn list_objects(config: &ConnectionConfig) -> Result<Vec<DbObject>> {
    match config.driver {
        DbDriver::ClickHouse => {
            let res = clickhouse_execute(
                config,
                "SELECT database, name, engine, total_rows FROM system.tables WHERE database NOT IN ('system', 'INFORMATION_SCHEMA', 'information_schema') ORDER BY database, name",
                true,
            )
            .await?;
            Ok(res
                .rows
                .into_iter()
                .map(|r| DbObject {
                    schema: r.first().map(|c| c.display()),
                    name: r.get(1).map(|c| c.display()).unwrap_or_default(),
                    kind: if r.get(2).is_some_and(|c| c.display().contains("View")) {
                        "view".into()
                    } else {
                        "table".into()
                    },
                    row_estimate: r.get(3).and_then(|c| match c {
                        CellValue::Int(i) => Some(*i),
                        _ => c.display().parse::<i64>().ok(),
                    }),
                })
                .collect())
        }
        DbDriver::DuckDb => {
            let res = duckdb_execute(
                config,
                "SELECT table_schema, table_name, table_type FROM information_schema.tables WHERE table_schema NOT IN ('pg_catalog', 'information_schema') ORDER BY table_schema, table_name",
                true,
            )
            .await?;
            Ok(res
                .rows
                .into_iter()
                .map(|r| DbObject {
                    schema: r.first().map(|c| c.display()),
                    name: r.get(1).map(|c| c.display()).unwrap_or_default(),
                    kind: if r.get(2).is_some_and(|c| c.display().contains("VIEW")) {
                        "view".into()
                    } else {
                        "table".into()
                    },
                    row_estimate: None,
                })
                .collect())
        }
        DbDriver::Oracle => {
            let res = oracle_execute(
                config,
                "SELECT TABLE_NAME FROM USER_TABLES ORDER BY TABLE_NAME",
                true,
            )
            .await?;
            Ok(res
                .rows
                .into_iter()
                .filter_map(|r| r.first().map(|c| c.display()))
                .map(|name| DbObject {
                    name,
                    schema: Some(config.username.to_uppercase()),
                    kind: "table".into(),
                    row_estimate: None,
                })
                .collect())
        }
        DbDriver::BigQuery => {
            let res = bigquery_execute(
                config,
                "SELECT table_schema, table_name, table_type FROM `region-us`.INFORMATION_SCHEMA.TABLES LIMIT 200",
                true,
            )
            .await?;
            Ok(res
                .rows
                .into_iter()
                .map(|r| DbObject {
                    schema: r.first().map(|c| c.display()),
                    name: r.get(1).map(|c| c.display()).unwrap_or_default(),
                    kind: "table".into(),
                    row_estimate: None,
                })
                .collect())
        }
        DbDriver::Snowflake => {
            let res = snowflake_execute(
                config,
                "SELECT TABLE_SCHEMA, TABLE_NAME, TABLE_TYPE FROM INFORMATION_SCHEMA.TABLES WHERE TABLE_SCHEMA != 'INFORMATION_SCHEMA' ORDER BY TABLE_SCHEMA, TABLE_NAME",
                true,
            )
            .await?;
            Ok(res
                .rows
                .into_iter()
                .map(|r| DbObject {
                    schema: r.first().map(|c| c.display()),
                    name: r.get(1).map(|c| c.display()).unwrap_or_default(),
                    kind: "table".into(),
                    row_estimate: None,
                })
                .collect())
        }
        _ => Ok(Vec::new()),
    }
}

pub async fn describe_object(config: &ConnectionConfig, object: &DbObject) -> Result<TableStructure> {
    match config.driver {
        DbDriver::ClickHouse => {
            let schema = object.schema.as_deref().unwrap_or(config.database.trim());
            let sql = format!(
                "SELECT name, type, default_expression, is_in_primary_key FROM system.columns WHERE database = '{}' AND table = '{}'",
                schema.replace('\'', "''"),
                object.name.replace('\'', "''")
            );
            let res = clickhouse_execute(config, &sql, true).await?;
            let columns = res
                .rows
                .into_iter()
                .map(|r| {
                    let dt = r.get(1).map(|c| c.display()).unwrap_or_default();
                    TableColumnInfo {
                        name: r.first().map(|c| c.display()).unwrap_or_default(),
                        nullable: dt.starts_with("Nullable("),
                        data_type: dt,
                        default_value: r
                            .get(2)
                            .map(|c| c.display())
                            .filter(|s| !s.is_empty()),
                        is_primary_key: r.get(3).is_some_and(|c| c.display() == "1"),
                    }
                })
                .collect();
            Ok(TableStructure {
                object_name: object.name.clone(),
                columns,
                indexes: Vec::new(),
                foreign_keys: Vec::new(),
            })
        }
        DbDriver::DuckDb => {
            let qualified = match &object.schema {
                Some(s) if !s.is_empty() && s != "main" => {
                    format!(
                        "\"{}\".\"{}\"",
                        s.replace('"', "\"\""),
                        object.name.replace('"', "\"\"")
                    )
                }
                _ => object.name.clone(),
            };
            let sql = format!("PRAGMA table_info('{}')", qualified.replace('\'', "''"));
            let res = duckdb_execute(config, &sql, true).await?;
            let columns = res
                .rows
                .into_iter()
                .map(|r| TableColumnInfo {
                    name: r.get(1).map(|c| c.display()).unwrap_or_default(),
                    data_type: r.get(2).map(|c| c.display()).unwrap_or_default(),
                    nullable: r.get(3).is_some_and(|c| c.display() == "false" || c.display() == "0"),
                    default_value: r.get(4).filter(|c| !c.is_null()).map(|c| c.display()),
                    is_primary_key: r.get(5).is_some_and(|c| c.display() == "true" || c.display() == "1"),
                })
                .collect();
            Ok(TableStructure {
                object_name: object.name.clone(),
                columns,
                indexes: Vec::new(),
                foreign_keys: Vec::new(),
            })
        }
        _ => Ok(TableStructure {
            object_name: object.name.clone(),
            columns: Vec::new(),
            indexes: Vec::new(),
            foreign_keys: Vec::new(),
        }),
    }
}

pub async fn fetch_rows(
    config: &ConnectionConfig,
    object: &DbObject,
    where_clause: Option<&str>,
    order_by: Option<&str>,
    limit: usize,
    offset: usize,
) -> Result<QueryResult> {
    let tbl = match &object.schema {
        Some(s) if !s.is_empty() && config.driver != DbDriver::Oracle => {
            format!("\"{s}\".\"{}\"", object.name)
        }
        _ => format!("\"{}\"", object.name),
    };
    let mut sql = format!("SELECT * FROM {tbl}");
    if let Some(w) = where_clause.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(" WHERE ");
        sql.push_str(w);
    }
    if let Some(o) = order_by.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(" ORDER BY ");
        sql.push_str(o);
    }
    if config.driver == DbDriver::Oracle {
        sql.push_str(&format!(" OFFSET {offset} ROWS FETCH NEXT {limit} ROWS ONLY"));
    } else {
        sql.push_str(&format!(" LIMIT {limit} OFFSET {offset}"));
    }
    execute_query(config, &sql, false).await
}

pub async fn execute_query(
    config: &ConnectionConfig,
    query: &str,
    read_only: bool,
) -> Result<QueryResult> {
    let variant = config.effective_driver_variant();
    if matches!(
        variant,
        "psql"
            | "sqlite3"
            | "mysql"
            | "mariadb"
            | "cockroach"
            | "clickhouse-client"
            | "sqlcmd"
            | "sqlplus"
            | "cqlsh"
            | "bq-cli"
            | "snowsql"
            | "mongosh"
            | "redis-cli"
    ) {
        if read_only && is_mutating_sql(query) {
            bail!("Blocked mutating query while Read-Only mode is enabled");
        }
        let bin = if variant == "bq-cli" { "bq" } else { variant };
        return run_cli_query(bin, config, query).await;
    }

    match config.driver {
        DbDriver::ClickHouse => clickhouse_execute(config, query, read_only).await,
        DbDriver::DuckDb => duckdb_execute(config, query, read_only).await,
        DbDriver::Oracle => oracle_execute(config, query, read_only).await,
        DbDriver::BigQuery => bigquery_execute(config, query, read_only).await,
        DbDriver::Snowflake => snowflake_execute(config, query, read_only).await,
        _ => bail!("Unsupported engine for HTTP/CLI execution"),
    }
}
