use crate::db::is_mutating_sql;
use crate::models::{
    CellValue, ConnectionConfig, DbObject, ForeignKeyInfo, QueryResult, SslMode, TableColumnInfo,
    TableIndexInfo, TableStructure,
};
use anyhow::{Context, Result, bail};
use std::time::Instant;
use tiberius::{AuthMethod, Client, ColumnData, Config, EncryptionLevel};
use tokio::net::TcpStream;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

fn quote_ident(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

fn qualified_table(object: &DbObject) -> String {
    match &object.schema {
        Some(s) if !s.is_empty() => format!("{}.{}", quote_ident(s), quote_ident(&object.name)),
        _ => quote_ident(&object.name),
    }
}

async fn connect_mssql(config: &ConnectionConfig) -> Result<Client<Compat<TcpStream>>> {
    let mut cfg = Config::new();
    cfg.host(config.host.trim());
    cfg.port(if config.port == 0 { 1433 } else { config.port });
    if !config.database.trim().is_empty() {
        cfg.database(config.database.trim());
    }
    if !config.username.trim().is_empty() {
        cfg.authentication(AuthMethod::sql_server(
            config.username.trim(),
            &config.password,
        ));
    }
    match config.ssl_mode {
        SslMode::Disable => cfg.encryption(EncryptionLevel::Off),
        SslMode::Prefer => {
            cfg.encryption(EncryptionLevel::On);
            cfg.trust_cert();
        }
        SslMode::Require => cfg.encryption(EncryptionLevel::Required),
    }

    let addr = cfg.get_addr();
    let tcp = TcpStream::connect(addr)
        .await
        .context("Failed to open TCP connection to SQL Server")?;
    tcp.set_nodelay(true)?;
    let client = Client::connect(cfg, tcp.compat_write())
        .await
        .context("SQL Server TDS handshake/auth failed")?;
    Ok(client)
}

fn tds_to_cell(val: &ColumnData<'_>) -> CellValue {
    match val {
        ColumnData::U8(Some(n)) => CellValue::Int(*n as i64),
        ColumnData::I16(Some(n)) => CellValue::Int(*n as i64),
        ColumnData::I32(Some(n)) => CellValue::Int(*n as i64),
        ColumnData::I64(Some(n)) => CellValue::Int(*n),
        ColumnData::F32(Some(f)) => CellValue::Float(*f as f64),
        ColumnData::F64(Some(f)) => CellValue::Float(*f),
        ColumnData::Bit(Some(b)) => CellValue::Bool(*b),
        ColumnData::String(Some(s)) => CellValue::Text(s.to_string()),
        ColumnData::Guid(Some(g)) => CellValue::Text(g.to_string()),
        ColumnData::Binary(Some(b)) => CellValue::Bytes(b.to_vec()),
        ColumnData::Numeric(Some(n)) => CellValue::Text(n.to_string()),
        ColumnData::Xml(Some(x)) => CellValue::Text(x.to_string()),
        ColumnData::U8(None)
        | ColumnData::I16(None)
        | ColumnData::I32(None)
        | ColumnData::I64(None)
        | ColumnData::F32(None)
        | ColumnData::F64(None)
        | ColumnData::Bit(None)
        | ColumnData::String(None)
        | ColumnData::Guid(None)
        | ColumnData::Binary(None)
        | ColumnData::Numeric(None)
        | ColumnData::Xml(None) => CellValue::Null,
        other => CellValue::Text(format!("{other:?}")),
    }
}

pub async fn test_connection(config: &ConnectionConfig) -> Result<String> {
    let mut client = connect_mssql(config).await?;
    let row = client
        .query("SELECT @@VERSION", &[])
        .await?
        .into_row()
        .await?;
    let ver = row
        .and_then(|r| r.get::<&str, _>(0).map(|s| s.lines().next().unwrap_or(s).to_string()))
        .unwrap_or_else(|| "SQL Server".into());
    Ok(format!("Connected: {ver}"))
}

pub async fn list_schemas(config: &ConnectionConfig) -> Result<Vec<String>> {
    let mut client = connect_mssql(config).await?;
    let rows = client
        .query(
            "SELECT name
             FROM sys.schemas
             WHERE name NOT IN (
                 'sys', 'INFORMATION_SCHEMA', 'guest',
                 'db_owner', 'db_accessadmin', 'db_securityadmin', 'db_ddladmin',
                 'db_backupoperator', 'db_datareader', 'db_datawriter',
                 'db_denydatareader', 'db_denydatawriter'
             )
             ORDER BY CASE WHEN name = 'dbo' THEN 0 ELSE 1 END, name",
            &[],
        )
        .await?
        .into_first_result()
        .await?;

    Ok(rows
        .into_iter()
        .filter_map(|r| r.get::<&str, _>(0).map(|s| s.to_string()))
        .collect())
}

pub async fn list_objects(config: &ConnectionConfig) -> Result<Vec<DbObject>> {
    let mut client = connect_mssql(config).await?;
    let rows = client
        .query(
            "SELECT TABLE_SCHEMA, TABLE_NAME, TABLE_TYPE
             FROM INFORMATION_SCHEMA.TABLES
             ORDER BY TABLE_SCHEMA, TABLE_TYPE, TABLE_NAME",
            &[],
        )
        .await?
        .into_first_result()
        .await?;

    Ok(rows
        .into_iter()
        .map(|r| {
            let schema = r.get::<&str, _>(0).unwrap_or("dbo").to_string();
            let name = r.get::<&str, _>(1).unwrap_or("").to_string();
            let ttype = r.get::<&str, _>(2).unwrap_or("BASE TABLE");
            DbObject {
                name,
                schema: Some(schema),
                kind: if ttype.contains("VIEW") {
                    "view".to_string()
                } else {
                    "table".to_string()
                },
                row_estimate: None,
            }
        })
        .collect())
}

pub async fn describe_object(
    config: &ConnectionConfig,
    object: &DbObject,
) -> Result<TableStructure> {
    let mut client = connect_mssql(config).await?;
    let schema = object.schema.as_deref().unwrap_or("dbo");
    let rows = client
        .query(
            "SELECT c.COLUMN_NAME, c.DATA_TYPE, c.IS_NULLABLE, c.COLUMN_DEFAULT,
                    CASE WHEN EXISTS (
                        SELECT 1 FROM INFORMATION_SCHEMA.TABLE_CONSTRAINTS tc
                        JOIN INFORMATION_SCHEMA.KEY_COLUMN_USAGE kcu
                          ON tc.CONSTRAINT_NAME = kcu.CONSTRAINT_NAME
                         AND tc.TABLE_SCHEMA = kcu.TABLE_SCHEMA
                        WHERE tc.CONSTRAINT_TYPE = 'PRIMARY KEY'
                          AND tc.TABLE_SCHEMA = c.TABLE_SCHEMA
                          AND tc.TABLE_NAME = c.TABLE_NAME
                          AND kcu.COLUMN_NAME = c.COLUMN_NAME
                    ) THEN 1 ELSE 0 END AS is_pk
             FROM INFORMATION_SCHEMA.COLUMNS c
             WHERE c.TABLE_SCHEMA = @P1 AND c.TABLE_NAME = @P2
             ORDER BY c.ORDINAL_POSITION",
            &[&schema, &object.name],
        )
        .await?
        .into_first_result()
        .await?;

    let columns = rows
        .into_iter()
        .map(|r| TableColumnInfo {
            name: r.get::<&str, _>(0).unwrap_or("").to_string(),
            data_type: r.get::<&str, _>(1).unwrap_or("nvarchar").to_string(),
            nullable: r.get::<&str, _>(2).unwrap_or("YES") == "YES",
            default_value: r.get::<&str, _>(3).map(|s| s.to_string()),
            is_primary_key: r.get::<i32, _>(4).unwrap_or(0) == 1,
        })
        .collect();

    let foreign_keys = {
        let fk_rows = client
            .query(
                "SELECT fk.name, c1.name, s2.name, t2.name, c2.name
                 FROM sys.foreign_keys fk
                 JOIN sys.foreign_key_columns fkc ON fk.object_id = fkc.constraint_object_id
                 JOIN sys.tables t1 ON fkc.parent_object_id = t1.object_id
                 JOIN sys.schemas s1 ON t1.schema_id = s1.schema_id
                 JOIN sys.columns c1 ON fkc.parent_object_id = c1.object_id AND fkc.parent_column_id = c1.column_id
                 JOIN sys.tables t2 ON fkc.referenced_object_id = t2.object_id
                 JOIN sys.schemas s2 ON t2.schema_id = s2.schema_id
                 JOIN sys.columns c2 ON fkc.referenced_object_id = c2.object_id AND fkc.referenced_column_id = c2.column_id
                 WHERE s1.name = @P1 AND t1.name = @P2",
                &[&schema, &object.name],
            )
            .await
            .ok();

        if let Some(stream) = fk_rows {
            stream
                .into_first_result()
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|r| ForeignKeyInfo {
                    constraint_name: r.get::<&str, _>(0).unwrap_or("").to_string(),
                    column_name: r.get::<&str, _>(1).unwrap_or("").to_string(),
                    target_schema: r.get::<&str, _>(2).map(|s| s.to_string()),
                    target_table: r.get::<&str, _>(3).unwrap_or("").to_string(),
                    target_column: r.get::<&str, _>(4).unwrap_or("").to_string(),
                })
                .collect()
        } else {
            Vec::new()
        }
    };

    let indexes = {
        let idx_rows = client
            .query(
                "SELECT i.name, i.is_unique,
                        STRING_AGG(c.name, ', ') WITHIN GROUP (ORDER BY ic.key_ordinal)
                 FROM sys.indexes i
                 JOIN sys.index_columns ic ON i.object_id = ic.object_id AND i.index_id = ic.index_id
                 JOIN sys.columns c ON ic.object_id = c.object_id AND ic.column_id = c.column_id
                 JOIN sys.tables t ON i.object_id = t.object_id
                 JOIN sys.schemas s ON t.schema_id = s.schema_id
                 WHERE s.name = @P1 AND t.name = @P2 AND i.name IS NOT NULL
                 GROUP BY i.name, i.is_unique",
                &[&schema, &object.name],
            )
            .await
            .ok();

        if let Some(stream) = idx_rows {
            stream
                .into_first_result()
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|r| TableIndexInfo {
                    name: r.get::<&str, _>(0).unwrap_or("").to_string(),
                    is_unique: r.get::<bool, _>(1).unwrap_or(false),
                    columns: r.get::<&str, _>(2).unwrap_or("").to_string(),
                })
                .collect()
        } else {
            Vec::new()
        }
    };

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
    let tbl = qualified_table(object);
    let mut sql = if offset == 0 {
        format!("SELECT TOP {limit} * FROM {tbl}")
    } else {
        format!("SELECT * FROM {tbl}")
    };
    if let Some(w) = where_clause.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(" WHERE ");
        sql.push_str(w);
    }
    if let Some(o) = order_by.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(" ORDER BY ");
        sql.push_str(o);
    } else if offset > 0 {
        sql.push_str(" ORDER BY (SELECT NULL)");
    }
    if offset > 0 {
        sql.push_str(&format!(" OFFSET {offset} ROWS FETCH NEXT {limit} ROWS ONLY"));
    }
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
    let mut client = connect_mssql(config).await?;
    let res = client.simple_query(sql).await?;
    let sets = res.into_results().await?;

    if let Some(first) = sets.into_iter().last() {
        let columns: Vec<String> = first
            .first()
            .map(|r| r.columns().iter().map(|c| c.name().to_string()).collect())
            .unwrap_or_default();
        if columns.is_empty() {
            if !is_mutating_sql(sql) {
                return Ok(QueryResult {
                    columns: Vec::new(),
                    column_types: Vec::new(),
                    rows: Vec::new(),
                    affected_rows: None,
                    elapsed_ms: start.elapsed().as_millis(),
                    message: Some("0 row(s)".to_string()),
                });
            }
            return Ok(QueryResult::empty_message("OK", start.elapsed().as_millis()));
        }
        let column_types = vec!["mssql".to_string(); columns.len()];
        let mut rows_out = Vec::new();
        for r in first {
            if let Some(cap) = max_rows {
                if rows_out.len() >= cap {
                    break;
                }
            }
            let cells = r.into_iter().map(|cd| tds_to_cell(&cd)).collect();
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
    } else {
        Ok(QueryResult::empty_message("OK", start.elapsed().as_millis()))
    }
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
