use crate::models::{
    CellValue, ConnectionConfig, DbObject, QueryResult, TableColumnInfo, TableStructure,
};
use anyhow::{Context, Result, bail};
use redis::{Value, aio::MultiplexedConnection};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Instant;
use tokio::sync::Mutex;

static REDIS_POOL: OnceLock<Mutex<HashMap<String, MultiplexedConnection>>> = OnceLock::new();

fn redis_url(config: &ConnectionConfig) -> String {
    let host = config.host.trim();
    if host.starts_with("redis://") || host.starts_with("rediss://") {
        return host.to_string();
    }
    let port = if config.port == 0 { 6379 } else { config.port };
    let db_idx = config.database.trim();
    let db_part = if db_idx.is_empty() { "0" } else { db_idx };
    if !config.password.is_empty() && !config.username.is_empty() {
        format!("redis://{}:{}@{host}:{port}/{db_part}", config.username, config.password)
    } else if !config.password.is_empty() {
        format!("redis://:{}@{host}:{port}/{db_part}", config.password)
    } else {
        format!("redis://{host}:{port}/{db_part}")
    }
}

async fn connect_redis(config: &ConnectionConfig) -> Result<MultiplexedConnection> {
    let url = redis_url(config);
    let pool = REDIS_POOL.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(cached) = pool.lock().await.get(&url).cloned() {
        return Ok(cached);
    }
    let client = redis::Client::open(url.clone()).context("Invalid Redis URL")?;
    let con = client
        .get_multiplexed_async_connection()
        .await
        .context("Failed to connect to Redis server")?;
    pool.lock().await.insert(url, con.clone());
    Ok(con)
}

pub async fn test_connection(config: &ConnectionConfig) -> Result<String> {
    let mut con = connect_redis(config).await?;
    let pong: String = redis::cmd("PING").query_async(&mut con).await?;
    Ok(format!("Connected to Redis ({pong})"))
}

pub async fn list_objects(config: &ConnectionConfig) -> Result<Vec<DbObject>> {
    let mut con = connect_redis(config).await?;
    let keys: Vec<String> = redis::cmd("KEYS").arg("*").query_async(&mut con).await?;
    let mut sorted = keys;
    sorted.sort();
    let limit = sorted.len().min(500);
    let mut out = Vec::with_capacity(limit);
    for key in sorted.into_iter().take(limit) {
        let key_type: String = redis::cmd("TYPE")
            .arg(&key)
            .query_async(&mut con)
            .await
            .unwrap_or_else(|_| "key".to_string());
        out.push(DbObject {
            name: key,
            schema: Some(format!("db{}", config.database)),
            kind: key_type,
            row_estimate: None,
        });
    }
    Ok(out)
}

pub async fn describe_object(
    config: &ConnectionConfig,
    object: &DbObject,
) -> Result<TableStructure> {
    let mut con = connect_redis(config).await?;
    let key_type: String = redis::cmd("TYPE").arg(&object.name).query_async(&mut con).await?;
    let ttl: i64 = redis::cmd("TTL").arg(&object.name).query_async(&mut con).await.unwrap_or(-1);

    let columns = vec![
        TableColumnInfo {
            name: "Key".to_string(),
            data_type: object.name.clone(),
            nullable: false,
            default_value: None,
            is_primary_key: true,
        },
        TableColumnInfo {
            name: "Type".to_string(),
            data_type: key_type,
            nullable: false,
            default_value: None,
            is_primary_key: false,
        },
        TableColumnInfo {
            name: "TTL (seconds)".to_string(),
            data_type: if ttl < 0 { "persistent (-1)".to_string() } else { ttl.to_string() },
            nullable: true,
            default_value: None,
            is_primary_key: false,
        },
    ];

    Ok(TableStructure {
        object_name: object.name.clone(),
        columns,
        indexes: Vec::new(),
        foreign_keys: Vec::new(),
    })
}

pub async fn fetch_rows(config: &ConnectionConfig, object: &DbObject) -> Result<QueryResult> {
    let start = Instant::now();
    let mut con = connect_redis(config).await?;
    let key = &object.name;
    let key_type: String = redis::cmd("TYPE").arg(key).query_async(&mut con).await?;
    let ttl: i64 = redis::cmd("TTL").arg(key).query_async(&mut con).await.unwrap_or(-1);

    match key_type.as_str() {
        "string" => {
            let val: Option<String> = redis::cmd("GET").arg(key).query_async(&mut con).await?;
            Ok(QueryResult {
                columns: vec!["Key".into(), "Type".into(), "TTL".into(), "Value".into()],
                column_types: vec!["text".into(); 4],
                rows: vec![vec![
                    CellValue::Text(key.clone()),
                    CellValue::Text(key_type),
                    CellValue::Int(ttl),
                    val.map(CellValue::Text).unwrap_or(CellValue::Null),
                ]],
                affected_rows: None,
                elapsed_ms: start.elapsed().as_millis(),
                message: None,
            })
        }
        "hash" => {
            let pairs: Vec<(String, String)> =
                redis::cmd("HGETALL").arg(key).query_async(&mut con).await?;
            let rows = pairs
                .into_iter()
                .map(|(f, v)| vec![CellValue::Text(f), CellValue::Text(v)])
                .collect();
            Ok(QueryResult {
                columns: vec!["Field".into(), "Value".into()],
                column_types: vec!["text".into(), "text".into()],
                rows,
                affected_rows: None,
                elapsed_ms: start.elapsed().as_millis(),
                message: None,
            })
        }
        "list" => {
            let items: Vec<String> = redis::cmd("LRANGE")
                .arg(key)
                .arg(0)
                .arg(499)
                .query_async(&mut con)
                .await?;
            let rows = items
                .into_iter()
                .enumerate()
                .map(|(i, v)| vec![CellValue::Int(i as i64), CellValue::Text(v)])
                .collect();
            Ok(QueryResult {
                columns: vec!["Index".into(), "Value".into()],
                column_types: vec!["int".into(), "text".into()],
                rows,
                affected_rows: None,
                elapsed_ms: start.elapsed().as_millis(),
                message: None,
            })
        }
        "set" => {
            let members: Vec<String> =
                redis::cmd("SMEMBERS").arg(key).query_async(&mut con).await?;
            let rows = members.into_iter().map(|m| vec![CellValue::Text(m)]).collect();
            Ok(QueryResult {
                columns: vec!["Member".into()],
                column_types: vec!["text".into()],
                rows,
                affected_rows: None,
                elapsed_ms: start.elapsed().as_millis(),
                message: None,
            })
        }
        "zset" => {
            let items: Vec<(String, f64)> = redis::cmd("ZRANGE")
                .arg(key)
                .arg(0)
                .arg(499)
                .arg("WITHSCORES")
                .query_async(&mut con)
                .await?;
            let rows = items
                .into_iter()
                .map(|(m, s)| vec![CellValue::Text(m), CellValue::Float(s)])
                .collect();
            Ok(QueryResult {
                columns: vec!["Member".into(), "Score".into()],
                column_types: vec!["text".into(), "float".into()],
                rows,
                affected_rows: None,
                elapsed_ms: start.elapsed().as_millis(),
                message: None,
            })
        }
        other => Ok(QueryResult::empty_message(
            format!("Key '{key}' has type '{other}' (TTL={ttl})"),
            start.elapsed().as_millis(),
        )),
    }
}

pub async fn execute_query(
    config: &ConnectionConfig,
    query: &str,
    read_only: bool,
) -> Result<QueryResult> {
    let start = Instant::now();
    let tokens = tokenize_redis_command(query)?;
    if tokens.is_empty() {
        bail!("Command is empty");
    }
    let cmd_name = tokens[0].to_uppercase();
    if read_only
        && !matches!(
            cmd_name.as_str(),
            "PING" | "GET" | "MGET" | "HGET" | "HGETALL" | "LRANGE" | "LLEN" | "SMEMBERS"
                | "ZRANGE" | "KEYS" | "SCAN" | "TYPE" | "TTL" | "PTTL" | "EXISTS" | "DBSIZE"
                | "INFO" | "CONFIG"
        )
    {
        bail!("Blocked mutating Redis command '{cmd_name}' in Read-Only mode");
    }

    let mut con = connect_redis(config).await?;
    let mut cmd = redis::cmd(&cmd_name);
    for arg in &tokens[1..] {
        cmd.arg(arg);
    }
    let val: Value = cmd.query_async(&mut con).await?;
    Ok(redis_value_to_result(val, start.elapsed().as_millis()))
}

pub async fn delete_key(config: &ConnectionConfig, key: &str) -> Result<()> {
    let mut con = connect_redis(config).await?;
    let _: i64 = redis::cmd("DEL").arg(key).query_async(&mut con).await?;
    Ok(())
}

fn redis_value_to_result(val: Value, elapsed_ms: u128) -> QueryResult {
    match val {
        Value::Array(items) => {
            let rows = items
                .into_iter()
                .enumerate()
                .map(|(idx, v)| vec![CellValue::Int(idx as i64), CellValue::Text(format_redis_val(&v))])
                .collect();
            QueryResult {
                columns: vec!["#".into(), "Value".into()],
                column_types: vec!["int".into(), "text".into()],
                rows,
                affected_rows: None,
                elapsed_ms,
                message: None,
            }
        }
        Value::Map(pairs) => {
            let rows = pairs
                .into_iter()
                .map(|(k, v)| {
                    vec![
                        CellValue::Text(format_redis_val(&k)),
                        CellValue::Text(format_redis_val(&v)),
                    ]
                })
                .collect();
            QueryResult {
                columns: vec!["Key".into(), "Value".into()],
                column_types: vec!["text".into(), "text".into()],
                rows,
                affected_rows: None,
                elapsed_ms,
                message: None,
            }
        }
        other => QueryResult::empty_message(format_redis_val(&other), elapsed_ms),
    }
}

fn format_redis_val(val: &Value) -> String {
    match val {
        Value::Nil => "(nil)".to_string(),
        Value::Int(i) => i.to_string(),
        Value::BulkString(b) => String::from_utf8_lossy(b).to_string(),
        Value::SimpleString(s) => s.clone(),
        Value::Okay => "OK".to_string(),
        Value::Double(d) => d.to_string(),
        Value::Boolean(b) => b.to_string(),
        Value::Array(arr) => format!(
            "[{}]",
            arr.iter().map(format_redis_val).collect::<Vec<_>>().join(", ")
        ),
        other => format!("{other:?}"),
    }
}

fn tokenize_redis_command(input: &str) -> Result<Vec<String>> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for line in input.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("--") || trimmed.starts_with('#') {
            continue;
        }
        for c in trimmed.chars() {
            if escaped {
                cur.push(c);
                escaped = false;
                continue;
            }
            if c == '\\' && quote.is_some() {
                escaped = true;
                continue;
            }
            if let Some(q) = quote {
                if c == q {
                    quote = None;
                } else {
                    cur.push(c);
                }
            } else if c == '\'' || c == '"' {
                quote = Some(c);
            } else if c.is_whitespace() {
                if !cur.is_empty() {
                    args.push(std::mem::take(&mut cur));
                }
            } else {
                cur.push(c);
            }
        }
        if !cur.is_empty() {
            args.push(std::mem::take(&mut cur));
        }
        break; // execute first non-comment command line
    }
    if quote.is_some() {
        bail!("Unterminated string quote in Redis command");
    }
    Ok(args)
}
