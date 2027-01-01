use crate::db::is_mutating_sql;
use crate::models::{
    CellValue, ConnectionConfig, DbObject, ForeignKeyInfo, QueryResult, SslMode, TableColumnInfo,
    TableIndexInfo, TableStructure,
};
use anyhow::{Context, Result, bail};
use mysql_async::prelude::*;
use mysql_async::{OptsBuilder, Pool, Row, SslOpts, Value};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Instant;
use tokio::sync::Mutex;

static MYSQL_POOL: OnceLock<Mutex<HashMap<String, Pool>>> = OnceLock::new();

fn pool_key(config: &ConnectionConfig) -> String {
    format!(
        "{}:{}:{}:{}:{}:{:?}",
        config.host.trim(),
        if config.port == 0 { 3306 } else { config.port },
        config.username.trim(),
        config.password,
        config.database.trim(),
        config.ssl_mode
    )
}

fn quote_ident(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

fn qualified_table(object: &DbObject) -> String {
    match &object.schema {
        Some(s) if !s.is_empty() => format!("{}.{}", quote_ident(s), quote_ident(&object.name)),
        _ => quote_ident(&object.name),
    }
}

async fn get_pool(config: &ConnectionConfig) -> Result<Pool> {
    let pools = MYSQL_POOL.get_or_init(|| Mutex::new(HashMap::new()));
    let key = pool_key(config);
    {
        let guard = pools.lock().await;
        if let Some(p) = guard.get(&key) {
            return Ok(p.clone());
        }
    }

    let port = if config.port == 0 { 3306 } else { config.port };
    let mut opts = OptsBuilder::default()
        .ip_or_hostname(config.host.trim())
        .tcp_port(port)
        .user(Some(config.username.trim()).filter(|s| !s.is_empty()))
        .pass(Some(config.password.as_str()).filter(|s| !s.is_empty()))
        .db_name(Some(config.database.trim()).filter(|s| !s.is_empty()));

    if matches!(config.ssl_mode, SslMode::Require) {
        opts = opts.ssl_opts(SslOpts::default());
    }

    let pool = Pool::new(opts);
    let mut guard = pools.lock().await;
    guard.insert(key, pool.clone());
    Ok(pool)
}

fn mysql_value_to_cell(v: Option<Value>) -> CellValue {
    match v {
        None | Some(Value::NULL) => CellValue::Null,
        Some(Value::Int(i)) => CellValue::Int(i),
        Some(Value::UInt(u)) => {
            if let Ok(i) = i64::try_from(u) {
                CellValue::Int(i)
            } else {
                CellValue::Text(u.to_string())
            }
        }
        Some(Value::Float(f)) => CellValue::Float(f as f64),
        Some(Value::Double(d)) => CellValue::Float(d),
        Some(Value::Date(y, m, d, hh, mm, ss, us)) => {
            if hh == 0 && mm == 0 && ss == 0 && us == 0 {
                CellValue::Text(format!("{y:04}-{m:02}-{d:02}"))
            } else {
                CellValue::Text(format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}"))
            }
        }
        Some(Value::Time(neg, d, hh, mm, ss, _)) => {
            let sign = if neg { "-" } else { "" };
            let total_h = d * 24 + hh as u32;
            CellValue::Text(format!("{sign}{total_h:02}:{mm:02}:{ss:02}"))
        }
        Some(Value::Bytes(bytes)) => match String::from_utf8(bytes) {
            Ok(s) => {
                if (s.starts_with('{') && s.ends_with('}'))
                    || (s.starts_with('[') && s.ends_with(']'))
                {
                    if serde_json::from_str::<serde_json::Value>(&s).is_ok() {
                        return CellValue::Json(s);
                    }
                }
                CellValue::Text(s)
            }
            Err(e) => CellValue::Bytes(e.into_bytes()),
        },
    }
}

pub async fn test_connection(config: &ConnectionConfig) -> Result<String> {
    let pool = get_pool(config).await?;
    let mut conn = pool
        .get_conn()
        .await
        .context("Failed to connect to MySQL / MariaDB server")?;
    let ver: Option<String> = conn.query_first("SELECT VERSION()").await?;
    Ok(format!(
        "Connected: {} ({})",
        config.driver.display_name(),
        ver.unwrap_or_else(|| "unknown".into())
    ))
}

pub async fn list_objects(config: &ConnectionConfig) -> Result<Vec<DbObject>> {
    let pool = get_pool(config).await?;
    let mut conn = pool.get_conn().await?;
    let db_filter = if config.database.trim().is_empty() {
        "TABLE_SCHEMA NOT IN ('information_schema', 'mysql', 'performance_schema', 'sys')"
            .to_string()
    } else {
        format!(
            "TABLE_SCHEMA = '{}'",
            config.database.trim().replace('\'', "''")
        )
    };
    let sql = format!(
        "SELECT TABLE_SCHEMA, TABLE_NAME, TABLE_TYPE, COALESCE(TABLE_ROWS, -1)
         FROM information_schema.TABLES
         WHERE {db_filter}
         ORDER BY TABLE_SCHEMA, TABLE_TYPE, TABLE_NAME"
    );
    let rows: Vec<(String, String, String, i64)> = conn.query(sql).await?;
    Ok(rows
        .into_iter()
        .map(|(schema, name, ttype, est)| DbObject {
            name,
            schema: Some(schema),
            kind: if ttype.to_uppercase().contains("VIEW") {
                "view".to_string()
            } else {
                "table".to_string()
            },
            row_estimate: (est >= 0).then_some(est),
        })
        .collect())
}

pub async fn describe_object(
    config: &ConnectionConfig,
    object: &DbObject,
) -> Result<TableStructure> {
    let pool = get_pool(config).await?;
    let mut conn = pool.get_conn().await?;
    let schema = object
        .schema
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(config.database.trim());

    let col_rows: Vec<(String, String, String, Option<String>, String)> = conn
        .exec(
            "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_DEFAULT, COLUMN_KEY
             FROM information_schema.COLUMNS
             WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?
             ORDER BY ORDINAL_POSITION",
            (schema, &object.name),
        )
        .await?;

    let columns = col_rows
        .into_iter()
        .map(|(name, data_type, is_null, default_value, key)| TableColumnInfo {
            name,
            data_type,
            nullable: is_null.eq_ignore_ascii_case("YES"),
            default_value,
            is_primary_key: key.eq_ignore_ascii_case("PRI"),
        })
        .collect();

    let idx_rows: Vec<(String, String, i64)> = conn
        .exec(
            "SELECT INDEX_NAME, GROUP_CONCAT(COLUMN_NAME ORDER BY SEQ_IN_INDEX SEPARATOR ', '), MIN(NON_UNIQUE)
             FROM information_schema.STATISTICS
             WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?
             GROUP BY INDEX_NAME
             ORDER BY INDEX_NAME",
            (schema, &object.name),
        )
        .await
        .unwrap_or_default();

    let indexes = idx_rows
        .into_iter()
        .map(|(name, columns, non_unique)| TableIndexInfo {
            name,
            columns,
            is_unique: non_unique == 0,
        })
        .collect();

    let fk_rows: Vec<(String, String, String, String, String)> = conn
        .exec(
            "SELECT CONSTRAINT_NAME, COLUMN_NAME, REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME
             FROM information_schema.KEY_COLUMN_USAGE
             WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND REFERENCED_TABLE_NAME IS NOT NULL
             ORDER BY CONSTRAINT_NAME, ORDINAL_POSITION",
            (schema, &object.name),
        )
        .await
        .unwrap_or_default();

    let foreign_keys = fk_rows
        .into_iter()
        .map(
            |(constraint_name, column_name, target_schema, target_table, target_column)| {
                ForeignKeyInfo {
                    constraint_name,
                    column_name,
                    target_schema: Some(target_schema),
                    target_table,
                    target_column,
                }
            },
        )
        .collect();

    Ok(TableStructure {
        object_name: object.name.clone(),
        columns,
        indexes,
        foreign_keys,
    })
}

pub async fn fetch_rows(
    config: &ConnectionConfig,
    object: &DbObject,
    where_clause: Option<&str>,
    order_by: Option<&str>,
    limit: usize,
    offset: usize,
) -> Result<QueryResult> {
    let mut sql = format!("SELECT * FROM {}", qualified_table(object));
    if let Some(w) = where_clause.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(" WHERE ");
        sql.push_str(w);
    }
    if let Some(o) = order_by.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(" ORDER BY ");
        sql.push_str(o);
    }
    sql.push_str(&format!(" LIMIT {limit} OFFSET {offset}"));
    execute_query(config, &sql, false, Some(limit)).await
}

pub async fn execute_query(
    config: &ConnectionConfig,
    query: &str,
    read_only: bool,
    max_rows: Option<usize>,
) -> Result<QueryResult> {
    let sql = query.trim();
    if sql.is_empty() {
        bail!("Query is empty");
    }
    if read_only && is_mutating_sql(sql) {
        bail!("Blocked mutating SQL statement while Read-Only mode is enabled");
    }

    let start = Instant::now();
    let pool = get_pool(config).await?;
    let mut conn = pool.get_conn().await?;

    let mut result_set = conn.query_iter(sql).await?;
    let cols: Vec<String> = result_set
        .columns_ref()
        .iter()
        .map(|c| c.name_str().to_string())
        .collect();

    if cols.is_empty() {
        let affected = result_set.affected_rows();
        let _: Vec<Row> = result_set.collect().await?;
        return Ok(QueryResult {
            columns: vec!["Status".into(), "Affected Rows".into()],
            column_types: vec!["text".into(), "bigint".into()],
            rows: vec![vec![
                CellValue::Text("OK".into()),
                CellValue::Int(affected as i64),
            ]],
            affected_rows: Some(affected),
            elapsed_ms: start.elapsed().as_millis(),
            message: Some(format!("{affected} row(s) affected")),
        });
    }

    let column_types = vec!["mysql".to_string(); cols.len()];
    let raw_rows: Vec<Row> = result_set.collect().await?;
    let mut rows_out = Vec::new();
    for r in raw_rows {
        if let Some(cap) = max_rows {
            if rows_out.len() >= cap {
                break;
            }
        }
        let cells = r
            .unwrap_raw()
            .into_iter()
            .map(mysql_value_to_cell)
            .collect();
        rows_out.push(cells);
    }

    Ok(QueryResult {
        columns: cols,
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
        None => "NULL".to_string(),
        Some(s) => format!("'{}'", s.replace('\'', "''")),
    };
    let sql = format!(
        "UPDATE {} SET {} = {} WHERE {} = {}",
        qualified_table(object),
        quote_ident(target_col),
        val_literal,
        quote_ident(pk_col),
        pk_val.as_sql_literal()
    );
    execute_query(config, &sql, false, None).await.map(|_| ())
}

pub async fn delete_row(
    config: &ConnectionConfig,
    object: &DbObject,
    pk_col: &str,
    pk_val: &CellValue,
) -> Result<()> {
    let sql = format!(
        "DELETE FROM {} WHERE {} = {}",
        qualified_table(object),
        quote_ident(pk_col),
        pk_val.as_sql_literal()
    );
    execute_query(config, &sql, false, None).await.map(|_| ())
}
