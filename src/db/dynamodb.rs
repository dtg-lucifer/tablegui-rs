use crate::db::is_mutating_sql;
use crate::models::{
    CellValue, ConnectionConfig, DbObject, QueryResult, TableColumnInfo, TableIndexInfo,
    TableStructure,
};
use anyhow::{Context, Result, bail};
use base64::Engine as _;
use chrono::Utc;
use hmac::{Hmac, Mac};
use reqwest::Client;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::sync::OnceLock;
use std::time::Instant;
use tokio::process::Command;

static DDB_HTTP_CLIENT: OnceLock<Client> = OnceLock::new();

fn http_client() -> &'static Client {
    DDB_HTTP_CLIENT.get_or_init(|| {
        Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .expect("DynamoDB HTTP client init")
    })
}

fn region_for(config: &ConnectionConfig) -> &str {
    let r = config.database.trim();
    if r.is_empty() { "us-east-1" } else { r }
}

pub fn endpoint_for(config: &ConnectionConfig) -> String {
    let region = region_for(config);
    let host_raw = config.host.trim();
    if host_raw.starts_with("http://") || host_raw.starts_with("https://") {
        host_raw.trim_end_matches('/').to_string()
    } else if host_raw.is_empty() || host_raw == "127.0.0.1" || host_raw == "localhost" {
        let h = if host_raw.is_empty() { "127.0.0.1" } else { host_raw };
        let port = if config.port == 0 { 8000 } else { config.port };
        format!("http://{h}:{port}")
    } else if host_raw.contains(':') || host_raw.starts_with("dynamodb.") {
        let scheme = if config.port == 8000 { "http" } else { "https" };
        if config.port != 0 && config.port != 443 && config.port != 80 && !host_raw.contains(':') {
            format!("{scheme}://{host_raw}:{}", config.port)
        } else {
            format!("{scheme}://{host_raw}")
        }
    } else {
        format!("https://dynamodb.{region}.amazonaws.com")
    }
}

fn hmac_sha256(key: &[u8], msg: &[u8]) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC key");
    mac.update(msg);
    mac.finalize().into_bytes().to_vec()
}

fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex::encode(h.finalize())
}

pub fn build_sigv4_headers(
    endpoint: &str,
    region: &str,
    target: &str,
    body: &str,
    access_key: &str,
    secret_key: &str,
    now: chrono::DateTime<Utc>,
) -> Result<(String, String)> {
    let url = url::Url::parse(endpoint).context("Invalid DynamoDB endpoint URL")?;
    let host_header = match url.port() {
        Some(p) => format!("{}:{p}", url.host_str().unwrap_or("localhost")),
        None => url.host_str().unwrap_or("localhost").to_string(),
    };
    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let date_stamp = now.format("%Y%m%d").to_string();

    let canonical_headers = format!(
        "content-type:application/x-amz-json-1.0\nhost:{host_header}\nx-amz-date:{amz_date}\nx-amz-target:{target}\n"
    );
    let signed_headers = "content-type;host;x-amz-date;x-amz-target";
    let payload_hash = sha256_hex(body.as_bytes());
    let canonical_request =
        format!("POST\n/\n\n{canonical_headers}\n{signed_headers}\n{payload_hash}");
    let credential_scope = format!("{date_stamp}/{region}/dynamodb/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );

    let k_date = hmac_sha256(format!("AWS4{secret_key}").as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"dynamodb");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex::encode(hmac_sha256(&k_signing, string_to_sign.as_bytes()));

    let auth_header = format!(
        "AWS4-HMAC-SHA256 Credential={access_key}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}"
    );
    Ok((amz_date, auth_header))
}

async fn ddb_http_request(
    config: &ConnectionConfig,
    target: &str,
    payload: &Value,
) -> Result<Value> {
    let region = region_for(config);
    let endpoint = endpoint_for(config);
    let body = serde_json::to_string(payload)?;
    let access_key = if config.username.trim().is_empty() {
        "local"
    } else {
        config.username.trim()
    };
    let secret_key = if config.password.is_empty() {
        "local"
    } else {
        config.password.as_str()
    };
    let (amz_date, auth_header) = build_sigv4_headers(
        &endpoint,
        region,
        target,
        &body,
        access_key,
        secret_key,
        Utc::now(),
    )?;

    let mut req = http_client()
        .post(&endpoint)
        .header("Content-Type", "application/x-amz-json-1.0")
        .header("X-Amz-Date", &amz_date)
        .header("X-Amz-Target", target)
        .header("Authorization", auth_header)
        .body(body);

    if let Ok(session_tok) = std::env::var("AWS_SESSION_TOKEN") {
        if !session_tok.trim().is_empty() {
            req = req.header("X-Amz-Security-Token", session_tok.trim());
        }
    }

    let resp = req
        .send()
        .await
        .context("Failed to connect to DynamoDB endpoint")?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        bail!("DynamoDB HTTP {status}: {text}");
    }
    Ok(serde_json::from_str(&text)?)
}

async fn ddb_cli_command(config: &ConnectionConfig, sub_args: &[&str]) -> Result<Value> {
    let region = region_for(config);
    let endpoint = endpoint_for(config);
    let mut cmd = Command::new("aws");
    cmd.arg("dynamodb")
        .args(sub_args)
        .args(["--region", region, "--output", "json"]);
    if endpoint.starts_with("http://") || config.host.trim().contains("localhost") || config.host.trim() == "127.0.0.1" {
        cmd.args(["--endpoint-url", &endpoint]);
    }
    if !config.username.trim().is_empty() {
        cmd.env("AWS_ACCESS_KEY_ID", config.username.trim());
    }
    if !config.password.is_empty() {
        cmd.env("AWS_SECRET_ACCESS_KEY", &config.password);
    }
    let out = cmd.output().await.context(
        "Failed to invoke `aws` CLI. Install AWS CLI v2 and ensure `aws` is on PATH.",
    )?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("aws dynamodb failed: {stderr}");
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    if stdout.trim().is_empty() {
        return Ok(json!({}));
    }
    Ok(serde_json::from_str(&stdout).unwrap_or_else(|_| json!({ "raw": stdout.trim() })))
}

async fn ddb_call(
    config: &ConnectionConfig,
    target: &str,
    payload: &Value,
    cli_args: Vec<String>,
) -> Result<Value> {
    if config.effective_driver_variant() == "aws-cli" {
        let refs: Vec<&str> = cli_args.iter().map(|s| s.as_str()).collect();
        ddb_cli_command(config, &refs).await
    } else {
        ddb_http_request(config, target, payload).await
    }
}

pub fn ddb_attr_to_json(val: &Value) -> Value {
    let Some(obj) = val.as_object() else {
        return val.clone();
    };
    if let Some(s) = obj.get("S") {
        return s.clone();
    }
    if let Some(n) = obj.get("N").and_then(|v| v.as_str()) {
        if let Ok(i) = n.parse::<i64>() {
            return json!(i);
        }
        if let Ok(f) = n.parse::<f64>() {
            return json!(f);
        }
        return json!(n);
    }
    if let Some(b) = obj.get("BOOL") {
        return b.clone();
    }
    if obj.get("NULL").and_then(|v| v.as_bool()) == Some(true) {
        return Value::Null;
    }
    if let Some(ss) = obj.get("SS") {
        return ss.clone();
    }
    if let Some(ns) = obj.get("NS") {
        return ns.clone();
    }
    if let Some(b) = obj.get("B").and_then(|v| v.as_str()) {
        return json!(b);
    }
    if let Some(l) = obj.get("L").and_then(|v| v.as_array()) {
        return Value::Array(l.iter().map(ddb_attr_to_json).collect());
    }
    if let Some(m) = obj.get("M").and_then(|v| v.as_object()) {
        let mut out = serde_json::Map::new();
        for (k, v) in m {
            out.insert(k.clone(), ddb_attr_to_json(v));
        }
        return Value::Object(out);
    }
    val.clone()
}

pub fn cell_to_ddb_attr(cell: &CellValue) -> Value {
    match cell {
        CellValue::Null => json!({ "NULL": true }),
        CellValue::Bool(b) => json!({ "BOOL": b }),
        CellValue::Int(i) => json!({ "N": i.to_string() }),
        CellValue::Float(f) => json!({ "N": f.to_string() }),
        CellValue::Text(s) => json!({ "S": s }),
        CellValue::Json(j) => {
            if let Ok(v) = serde_json::from_str::<Value>(j) {
                json_to_ddb_attr(&v)
            } else {
                json!({ "S": j })
            }
        }
        CellValue::Bytes(b) => json!({ "B": base64::engine::general_purpose::STANDARD.encode(b) }),
    }
}

fn json_to_ddb_attr(v: &Value) -> Value {
    match v {
        Value::Null => json!({ "NULL": true }),
        Value::Bool(b) => json!({ "BOOL": b }),
        Value::Number(n) => json!({ "N": n.to_string() }),
        Value::String(s) => json!({ "S": s }),
        Value::Array(arr) => json!({ "L": arr.iter().map(json_to_ddb_attr).collect::<Vec<_>>() }),
        Value::Object(map) => {
            let mut m = serde_json::Map::new();
            for (k, val) in map {
                m.insert(k.clone(), json_to_ddb_attr(val));
            }
            json!({ "M": m })
        }
    }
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

fn items_to_query_result(items: Vec<Value>, elapsed_ms: u128) -> QueryResult {
    let objs: Vec<serde_json::Map<String, Value>> = items
        .into_iter()
        .filter_map(|item| {
            let m = item.as_object()?;
            let mut out = serde_json::Map::new();
            for (k, v) in m {
                out.insert(k.clone(), ddb_attr_to_json(v));
            }
            Some(out)
        })
        .collect();
    if objs.is_empty() {
        return QueryResult {
            columns: Vec::new(),
            column_types: Vec::new(),
            rows: Vec::new(),
            affected_rows: None,
            elapsed_ms,
            message: Some("0 items returned".into()),
        };
    }
    let mut col_set = BTreeSet::new();
    for obj in &objs {
        for k in obj.keys() {
            col_set.insert(k.clone());
        }
    }
    let columns: Vec<String> = col_set.into_iter().collect();
    let column_types = vec!["dynamodb".to_string(); columns.len()];
    let rows = objs
        .iter()
        .map(|obj| {
            columns
                .iter()
                .map(|c| obj.get(c).map(json_to_cell).unwrap_or(CellValue::Null))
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

pub async fn test_connection(config: &ConnectionConfig) -> Result<String> {
    let res = ddb_call(
        config,
        "DynamoDB_20120810.ListTables",
        &json!({ "Limit": 10 }),
        vec!["list-tables".into(), "--max-items".into(), "10".into()],
    )
    .await?;
    let count = res
        .get("TableNames")
        .and_then(|t| t.as_array())
        .map(|a| a.len())
        .unwrap_or(0);
    Ok(format!(
        "Connected to DynamoDB via {} ({count} table(s) visible in {})",
        config.driver.driver_label_short(config.effective_driver_variant()),
        region_for(config)
    ))
}

impl crate::models::DbDriver {
    fn driver_label_short(&self, variant: &str) -> &'static str {
        if variant == "aws-cli" {
            "AWS CLI"
        } else {
            "SigV4 HTTP"
        }
    }
}

pub async fn list_objects(config: &ConnectionConfig) -> Result<Vec<DbObject>> {
    let res = ddb_call(
        config,
        "DynamoDB_20120810.ListTables",
        &json!({}),
        vec!["list-tables".into()],
    )
    .await?;
    let names = res
        .get("TableNames")
        .and_then(|t| t.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(names
        .into_iter()
        .filter_map(|v| v.as_str().map(|s| s.to_string()))
        .map(|name| DbObject {
            name,
            schema: Some(region_for(config).to_string()),
            kind: "table".to_string(),
            row_estimate: None,
        })
        .collect())
}

pub async fn describe_object(config: &ConnectionConfig, object: &DbObject) -> Result<TableStructure> {
    let res = ddb_call(
        config,
        "DynamoDB_20120810.DescribeTable",
        &json!({ "TableName": object.name }),
        vec![
            "describe-table".into(),
            "--table-name".into(),
            object.name.clone(),
        ],
    )
    .await?;
    let tbl = res.get("Table").cloned().unwrap_or(Value::Null);
    let key_names: Vec<String> = tbl
        .get("KeySchema")
        .and_then(|k| k.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|e| {
                    e.get("AttributeName")
                        .and_then(|n| n.as_str())
                        .map(|s| s.to_string())
                })
                .collect()
        })
        .unwrap_or_default();

    let columns = tbl
        .get("AttributeDefinitions")
        .and_then(|a| a.as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|a| {
            let name = a
                .get("AttributeName")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string();
            let dt = a
                .get("AttributeType")
                .and_then(|n| n.as_str())
                .unwrap_or("S")
                .to_string();
            let is_pk = key_names.contains(&name);
            TableColumnInfo {
                name,
                data_type: match dt.as_str() {
                    "S" => "String (S)".into(),
                    "N" => "Number (N)".into(),
                    "B" => "Binary (B)".into(),
                    other => other.to_string(),
                },
                nullable: !is_pk,
                default_value: None,
                is_primary_key: is_pk,
            }
        })
        .collect();

    let mut indexes = Vec::new();
    for (idx_key, kind_prefix) in [
        ("GlobalSecondaryIndexes", "GSI"),
        ("LocalSecondaryIndexes", "LSI"),
    ] {
        if let Some(arr) = tbl.get(idx_key).and_then(|v| v.as_array()) {
            for idx in arr {
                let name = idx
                    .get("IndexName")
                    .and_then(|n| n.as_str())
                    .unwrap_or("index")
                    .to_string();
                let keys = idx
                    .get("KeySchema")
                    .and_then(|k| k.as_array())
                    .map(|karr| {
                        karr.iter()
                            .filter_map(|e| {
                                let attr = e.get("AttributeName")?.as_str()?;
                                let ktype = e.get("KeyType").and_then(|t| t.as_str()).unwrap_or("");
                                Some(format!("{attr} ({ktype})"))
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                indexes.push(TableIndexInfo {
                    name: format!("[{kind_prefix}] {name}"),
                    columns: keys,
                    is_unique: false,
                });
            }
        }
    }

    Ok(TableStructure {
        object_name: object.name.clone(),
        columns,
        indexes,
        foreign_keys: Vec::new(),
    })
}

pub async fn fetch_rows(
    config: &ConnectionConfig,
    object: &DbObject,
    where_clause: Option<&str>,
    limit: usize,
) -> Result<QueryResult> {
    if let Some(w) = where_clause.map(str::trim).filter(|s| !s.is_empty()) {
        if !w.starts_with('{') {
            let partiql = format!(
                "SELECT * FROM \"{}\" WHERE {w}",
                object.name.replace('"', "\"\"")
            );
            return execute_query(config, &partiql, true, Some(limit)).await;
        }
    }

    let start = Instant::now();
    let mut payload = json!({
        "TableName": object.name,
        "Limit": limit
    });
    if let Some(w) = where_clause.map(str::trim).filter(|s| s.starts_with('{')) {
        if let Ok(extra) = serde_json::from_str::<serde_json::Map<String, Value>>(w) {
            if let Some(obj) = payload.as_object_mut() {
                for (k, v) in extra {
                    obj.insert(k, v);
                }
            }
        }
    }
    let res = ddb_call(
        config,
        "DynamoDB_20120810.Scan",
        &payload,
        vec![
            "scan".into(),
            "--table-name".into(),
            object.name.clone(),
            "--limit".into(),
            limit.to_string(),
        ],
    )
    .await?;
    let items = res
        .get("Items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(items_to_query_result(items, start.elapsed().as_millis()))
}

pub async fn execute_query(
    config: &ConnectionConfig,
    query: &str,
    read_only: bool,
    _max_rows: Option<usize>,
) -> Result<QueryResult> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        bail!("DynamoDB query is empty");
    }
    let start = Instant::now();

    if trimmed.starts_with('{') {
        let mut payload: Value = serde_json::from_str(trimmed).context("Invalid DynamoDB JSON command")?;
        let target = if let Some(op) = payload
            .as_object_mut()
            .and_then(|m| m.remove("operation"))
            .and_then(|v| v.as_str().map(|s| s.to_string()))
        {
            if read_only && matches!(op.as_str(), "PutItem" | "UpdateItem" | "DeleteItem" | "BatchWriteItem") {
                bail!("Blocked mutating DynamoDB operation '{op}' while Read-Only mode is enabled");
            }
            format!("DynamoDB_20120810.{op}")
        } else {
            "DynamoDB_20120810.Scan".to_string()
        };
        let res = ddb_http_request(config, &target, &payload).await?;
        if let Some(items) = res.get("Items").and_then(|v| v.as_array()).cloned() {
            return Ok(items_to_query_result(items, start.elapsed().as_millis()));
        }
        return Ok(QueryResult::empty_message(
            serde_json::to_string_pretty(&res)?,
            start.elapsed().as_millis(),
        ));
    }

    if read_only && is_mutating_sql(trimmed) {
        bail!("Blocked mutating PartiQL statement while Read-Only mode is enabled");
    }

    let res = ddb_call(
        config,
        "DynamoDB_20120810.ExecuteStatement",
        &json!({ "Statement": trimmed }),
        vec![
            "execute-statement".into(),
            "--statement".into(),
            trimmed.to_string(),
        ],
    )
    .await?;

    let items = res
        .get("Items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if items.is_empty() && is_mutating_sql(trimmed) {
        return Ok(QueryResult::empty_message(
            "PartiQL statement executed",
            start.elapsed().as_millis(),
        ));
    }
    Ok(items_to_query_result(items, start.elapsed().as_millis()))
}

pub async fn update_cell(
    config: &ConnectionConfig,
    object: &DbObject,
    pk_col: &str,
    pk_val: &CellValue,
    target_col: &str,
    new_val: Option<&str>,
) -> Result<()> {
    let stmt = match new_val {
        None => format!(
            "UPDATE \"{}\" REMOVE \"{}\" WHERE \"{}\" = {}",
            object.name.replace('"', "\"\""),
            target_col.replace('"', "\"\""),
            pk_col.replace('"', "\"\""),
            pk_val.as_sql_literal()
        ),
        Some(v) => format!(
            "UPDATE \"{}\" SET \"{}\" = '{}' WHERE \"{}\" = {}",
            object.name.replace('"', "\"\""),
            target_col.replace('"', "\"\""),
            v.replace('\'', "''"),
            pk_col.replace('"', "\"\""),
            pk_val.as_sql_literal()
        ),
    };
    execute_query(config, &stmt, false, None).await.map(|_| ())
}

pub async fn delete_row(
    config: &ConnectionConfig,
    object: &DbObject,
    pk_col: &str,
    pk_val: &CellValue,
) -> Result<()> {
    let stmt = format!(
        "DELETE FROM \"{}\" WHERE \"{}\" = {}",
        object.name.replace('"', "\"\""),
        pk_col.replace('"', "\"\""),
        pk_val.as_sql_literal()
    );
    execute_query(config, &stmt, false, None).await.map(|_| ())
}

pub async fn put_item_row(
    config: &ConnectionConfig,
    table_name: &str,
    columns: &[String],
    row: &[CellValue],
) -> Result<()> {
    let mut item = serde_json::Map::new();
    for (i, col) in columns.iter().enumerate() {
        if let Some(cell) = row.get(i) {
            if !cell.is_null() {
                item.insert(col.clone(), cell_to_ddb_attr(cell));
            }
        }
    }
    let payload = json!({
        "TableName": table_name,
        "Item": item
    });
    ddb_http_request(config, "DynamoDB_20120810.PutItem", &payload)
        .await
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::DbDriver;
    use chrono::TimeZone;

    #[test]
    fn sigv4_and_attribute_conversion_work() {
        let now = Utc.with_ymd_and_hms(2026, 1, 15, 12, 0, 0).unwrap();
        let (date, auth) = build_sigv4_headers(
            "http://localhost:8000",
            "us-east-1",
            "DynamoDB_20120810.ListTables",
            "{}",
            "AKIAEXAMPLE",
            "secretkey",
            now,
        )
        .unwrap();
        assert_eq!(date, "20260115T120000Z");
        assert!(auth.starts_with("AWS4-HMAC-SHA256 Credential=AKIAEXAMPLE/20260115/us-east-1/dynamodb/aws4_request"));
        assert!(auth.contains("Signature="));

        let item = json!({
            "id": { "N": "42" },
            "name": { "S": "Ada" },
            "active": { "BOOL": true },
            "tags": { "L": [{ "S": "vip" }] }
        });
        assert_eq!(ddb_attr_to_json(item.get("id").unwrap()), json!(42));
        assert_eq!(ddb_attr_to_json(item.get("name").unwrap()), json!("Ada"));
        assert_eq!(ddb_attr_to_json(item.get("active").unwrap()), json!(true));

        let mut cfg = ConnectionConfig::new(DbDriver::DynamoDb);
        cfg.host = "127.0.0.1".into();
        cfg.port = 8000;
        assert_eq!(endpoint_for(&cfg), "http://127.0.0.1:8000");
    }
}
