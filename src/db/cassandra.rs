use crate::db::is_mutating_sql;
use crate::models::{
    CellValue, ConnectionConfig, DbObject, QueryResult, TableColumnInfo, TableStructure,
};
use anyhow::{Context, Result, bail};
use scylla::client::session::Session;
use scylla::client::session_builder::SessionBuilder;
use scylla::value::{CqlValue, Row};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use tokio::sync::Mutex;

static CQL_POOL: OnceLock<Mutex<HashMap<String, Arc<Session>>>> = OnceLock::new();

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn qualified_table(object: &DbObject) -> String {
    match &object.schema {
        Some(s) if !s.is_empty() => format!("{}.{}", quote_ident(s), quote_ident(&object.name)),
        _ => quote_ident(&object.name),
    }
}

async fn connect_cql(config: &ConnectionConfig) -> Result<Arc<Session>> {
    let port = if config.port == 0 { 9042 } else { config.port };
    let node = format!("{}:{}", config.host.trim(), port);
    let key = format!("{node}:{}:{}", config.username, config.database);
    let pool = CQL_POOL.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(sess) = pool.lock().await.get(&key) {
        return Ok(Arc::clone(sess));
    }

    let mut builder = SessionBuilder::new()
        .known_node(&node)
        .connection_timeout(std::time::Duration::from_secs(8));
    if !config.username.trim().is_empty() {
        builder = builder.user(config.username.trim(), &config.password);
    }
    if !config.database.trim().is_empty() {
        builder = builder.use_keyspace(config.database.trim(), false);
    }
    let session = Arc::new(
        builder
            .build()
            .await
            .context("Failed to connect to Cassandra / ScyllaDB cluster")?,
    );
    pool.lock().await.insert(key, Arc::clone(&session));
    Ok(session)
}

fn cql_to_cell(v: Option<CqlValue>) -> CellValue {
    match v {
        None | Some(CqlValue::Empty) => CellValue::Null,
        Some(CqlValue::Boolean(b)) => CellValue::Bool(b),
        Some(CqlValue::TinyInt(n)) => CellValue::Int(n as i64),
        Some(CqlValue::SmallInt(n)) => CellValue::Int(n as i64),
        Some(CqlValue::Int(n)) => CellValue::Int(n as i64),
        Some(CqlValue::BigInt(n)) => CellValue::Int(n),
        Some(CqlValue::Counter(c)) => CellValue::Int(c.0),
        Some(CqlValue::Float(f)) => CellValue::Float(f as f64),
        Some(CqlValue::Double(d)) => CellValue::Float(d),
        Some(CqlValue::Ascii(s)) | Some(CqlValue::Text(s)) => CellValue::Text(s),
        Some(CqlValue::Blob(b)) => CellValue::Bytes(b),
        Some(CqlValue::Uuid(u)) => CellValue::Text(u.to_string()),
        Some(CqlValue::Timeuuid(u)) => CellValue::Text(u.to_string()),
        Some(CqlValue::Inet(ip)) => CellValue::Text(ip.to_string()),
        Some(other) => CellValue::Text(format!("{other:?}")),
    }
}

pub async fn test_connection(config: &ConnectionConfig) -> Result<String> {
    let session = connect_cql(config).await?;
    let res = session
        .query_unpaged("SELECT release_version FROM system.local", &[])
        .await?
        .into_rows_result()?;
    let ver = res
        .maybe_first_row::<(String,)>()?
        .map(|(v,)| v)
        .unwrap_or_else(|| "unknown".into());
    Ok(format!("Connected to Cassandra CQL ({ver})"))
}

pub async fn list_objects(config: &ConnectionConfig) -> Result<Vec<DbObject>> {
    let session = connect_cql(config).await?;
    let rows = session
        .query_unpaged(
            "SELECT keyspace_name, table_name FROM system_schema.tables",
            &[],
        )
        .await?
        .into_rows_result()?;

    let filter_ks = config.database.trim();
    let mut out = Vec::new();
    for row in rows.rows::<(String, String)>()? {
        let (ks, tbl) = row?;
        if !filter_ks.is_empty() && filter_ks != "system" {
            if ks != filter_ks {
                continue;
            }
        } else if ks.starts_with("system") {
            continue;
        }
        out.push(DbObject {
            name: tbl,
            schema: Some(ks),
            kind: "table".to_string(),
            row_estimate: None,
        });
    }
    out.sort_by(|a, b| a.schema.cmp(&b.schema).then(a.name.cmp(&b.name)));
    Ok(out)
}

pub async fn describe_object(
    config: &ConnectionConfig,
    object: &DbObject,
) -> Result<TableStructure> {
    let session = connect_cql(config).await?;
    let ks = object
        .schema
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(config.database.trim());
    let rows = session
        .query_unpaged(
            "SELECT column_name, type, kind FROM system_schema.columns WHERE keyspace_name = ? AND table_name = ?",
            (ks, &object.name),
        )
        .await?
        .into_rows_result()?;

    let mut columns = Vec::new();
    for r in rows.rows::<(String, String, String)>()? {
        let (name, data_type, kind) = r?;
        let is_pk = kind == "partition_key" || kind == "clustering";
        columns.push(TableColumnInfo {
            name,
            data_type,
            nullable: !is_pk,
            default_value: None,
            is_primary_key: is_pk,
        });
    }

    Ok(TableStructure {
        object_name: object.name.clone(),
        columns,
        indexes: Vec::new(),
        foreign_keys: Vec::new(),
    })
}

pub async fn fetch_rows(
    config: &ConnectionConfig,
    object: &DbObject,
    where_clause: Option<&str>,
    limit: usize,
) -> Result<QueryResult> {
    let mut cql = format!("SELECT * FROM {}", qualified_table(object));
    if let Some(w) = where_clause.map(str::trim).filter(|s| !s.is_empty()) {
        cql.push_str(" WHERE ");
        cql.push_str(w);
        cql.push_str(" ALLOW FILTERING");
    }
    cql.push_str(&format!(" LIMIT {limit}"));
    execute_query(config, &cql, false, Some(limit)).await
}

pub async fn execute_query(
    config: &ConnectionConfig,
    query: &str,
    read_only: bool,
    max_rows: Option<usize>,
) -> Result<QueryResult> {
    let cql = query.trim();
    if cql.is_empty() {
        bail!("CQL query is empty");
    }
    if read_only && is_mutating_sql(cql) {
        bail!("Blocked mutating CQL statement while Read-Only mode is enabled");
    }

    let start = Instant::now();
    let session = connect_cql(config).await?;
    let res = session.query_unpaged(cql, &[]).await?;
    let Ok(rows_res) = res.into_rows_result() else {
        return Ok(QueryResult::empty_message("CQL OK", start.elapsed().as_millis()));
    };

    let columns: Vec<String> = rows_res
        .column_specs()
        .iter()
        .map(|s| s.name().to_string())
        .collect();
    let column_types = vec!["cql".to_string(); columns.len()];
    let mut rows_out = Vec::new();
    for r in rows_res.rows::<Row>()? {
        if let Some(cap) = max_rows {
            if rows_out.len() >= cap {
                break;
            }
        }
        let row = r?;
        let cells = row.columns.into_iter().map(cql_to_cell).collect();
        rows_out.push(cells);
    }

    Ok(QueryResult {
        columns,
        column_types,
        rows: rows_out,
        affected_rows: None,
        elapsed_ms: start.elapsed().as_millis(),
        message: None,
    })
}

pub async fn update_cell(
    config: &ConnectionConfig,
    object: &DbObject,
    pk_col: &str,
    pk_val: &CellValue,
    target_col: &str,
    new_val: Option<&str>,
) -> Result<()> {
    let val_literal = match new_val {
        None => "null".to_string(),
        Some(s) => format!("'{}'", s.replace('\'', "''")),
    };
    let cql = format!(
        "UPDATE {} SET {} = {} WHERE {} = {}",
        qualified_table(object),
        quote_ident(target_col),
        val_literal,
        quote_ident(pk_col),
        pk_val.as_sql_literal()
    );
    execute_query(config, &cql, false, None).await.map(|_| ())
}

pub async fn delete_row(
    config: &ConnectionConfig,
    object: &DbObject,
    pk_col: &str,
    pk_val: &CellValue,
) -> Result<()> {
    let cql = format!(
        "DELETE FROM {} WHERE {} = {}",
        qualified_table(object),
        quote_ident(pk_col),
        pk_val.as_sql_literal()
    );
    execute_query(config, &cql, false, None).await.map(|_| ())
}
