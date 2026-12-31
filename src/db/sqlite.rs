use crate::db::is_mutating_sql;
use crate::models::{
    CellValue, ConnectionConfig, DbObject, ForeignKeyInfo, QueryResult, TableColumnInfo,
    TableIndexInfo, TableStructure,
};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, types::ValueRef};
use std::time::Instant;

fn open_sqlite(config: &ConnectionConfig) -> Result<Connection> {
    let path = if config.database.trim().is_empty() {
        ":memory:"
    } else {
        config.database.trim()
    };
    let conn = Connection::open(path)
        .with_context(|| format!("Failed to open SQLite database at '{path}'"))?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    Ok(conn)
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn value_ref_to_cell(val: ValueRef<'_>) -> CellValue {
    match val {
        ValueRef::Null => CellValue::Null,
        ValueRef::Integer(i) => CellValue::Int(i),
        ValueRef::Real(f) => CellValue::Float(f),
        ValueRef::Text(bytes) => {
            let s = String::from_utf8_lossy(bytes).to_string();
            if (s.starts_with('{') && s.ends_with('}')) || (s.starts_with('[') && s.ends_with(']')) {
                if serde_json::from_str::<serde_json::Value>(&s).is_ok() {
                    return CellValue::Json(s);
                }
            }
            CellValue::Text(s)
        }
        ValueRef::Blob(b) => CellValue::Bytes(b.to_vec()),
    }
}

pub async fn test_connection(config: &ConnectionConfig) -> Result<String> {
    let cfg = config.clone();
    tokio::task::spawn_blocking(move || {
        let conn = open_sqlite(&cfg)?;
        let version: String = conn.query_row("SELECT sqlite_version()", [], |r| r.get(0))?;
        Ok(format!("Connected to SQLite {version}"))
    })
    .await?
}

pub async fn list_objects(config: &ConnectionConfig) -> Result<Vec<DbObject>> {
    let cfg = config.clone();
    tokio::task::spawn_blocking(move || {
        let conn = open_sqlite(&cfg)?;
        let mut stmt = conn.prepare(
            "SELECT name, type FROM sqlite_master
             WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%'
             ORDER BY type, name",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for item in rows {
            let (name, kind) = item?;
            let q = format!("SELECT COUNT(*) FROM {}", quote_ident(&name));
            let count = conn.query_row(&q, [], |r| r.get::<_, i64>(0)).ok();
            out.push(DbObject {
                name,
                schema: Some("main".to_string()),
                kind,
                row_estimate: count,
            });
        }
        Ok(out)
    })
    .await?
}

pub async fn describe_object(
    config: &ConnectionConfig,
    object: &DbObject,
) -> Result<TableStructure> {
    let cfg = config.clone();
    let table_name = object.name.clone();
    tokio::task::spawn_blocking(move || {
        let conn = open_sqlite(&cfg)?;
        let pragma = format!("PRAGMA table_info({})", quote_ident(&table_name));
        let mut stmt = conn.prepare(&pragma)?;
        let cols_iter = stmt.query_map([], |row| {
            Ok(TableColumnInfo {
                name: row.get(1)?,
                data_type: row.get::<_, String>(2).unwrap_or_else(|_| "ANY".into()),
                nullable: row.get::<_, i64>(3)? == 0,
                default_value: row.get(4)?,
                is_primary_key: row.get::<_, i64>(5)? > 0,
            })
        })?;
        let mut columns = Vec::new();
        for col in cols_iter {
            columns.push(col?);
        }

        let idx_pragma = format!("PRAGMA index_list({})", quote_ident(&table_name));
        let mut idx_stmt = conn.prepare(&idx_pragma)?;
        let idx_rows = idx_stmt.query_map([], |row| {
            Ok((row.get::<_, String>(1)?, row.get::<_, i64>(2)? != 0))
        })?;
        let mut indexes = Vec::new();
        for idx in idx_rows {
            let (idx_name, is_unique) = idx?;
            let info_sql = format!("PRAGMA index_info({})", quote_ident(&idx_name));
            let mut info_stmt = conn.prepare(&info_sql)?;
            let col_names: Vec<String> = info_stmt
                .query_map([], |r| r.get::<_, String>(2))?
                .filter_map(|r| r.ok())
                .collect();
            indexes.push(TableIndexInfo {
                name: idx_name,
                columns: col_names.join(", "),
                is_unique,
            });
        }

        let fk_pragma = format!("PRAGMA foreign_key_list({})", quote_ident(&table_name));
        let mut fk_stmt = conn.prepare(&fk_pragma)?;
        let fk_rows = fk_stmt.query_map([], |row| {
            let id: i64 = row.get(0)?;
            let target_table: String = row.get(2)?;
            let from_col: String = row.get(3)?;
            let to_col: Option<String> = row.get(4)?;
            Ok(ForeignKeyInfo {
                constraint_name: format!("fk_{table_name}_{id}"),
                column_name: from_col,
                target_schema: Some("main".to_string()),
                target_table,
                target_column: to_col.unwrap_or_else(|| "id".to_string()),
            })
        })?;
        let mut foreign_keys = Vec::new();
        for fk in fk_rows.flatten() {
            foreign_keys.push(fk);
        }

        Ok(TableStructure {
            object_name: table_name,
            columns,
            indexes,
            foreign_keys,
        })
    })
    .await?
}

pub async fn fetch_rows(
    config: &ConnectionConfig,
    object: &DbObject,
    where_clause: Option<&str>,
    order_by: Option<&str>,
    limit: usize,
    offset: usize,
) -> Result<QueryResult> {
    let cfg = config.clone();
    let table = object.name.clone();
    let where_clause = where_clause.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let order_by = order_by.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());

    tokio::task::spawn_blocking(move || {
        let start = Instant::now();
        let conn = open_sqlite(&cfg)?;
        let mut sql = format!("SELECT * FROM {}", quote_ident(&table));
        if let Some(w) = &where_clause {
            sql.push_str(" WHERE ");
            sql.push_str(w);
        }
        if let Some(o) = &order_by {
            sql.push_str(" ORDER BY ");
            sql.push_str(o);
        }
        sql.push_str(&format!(" LIMIT {limit} OFFSET {offset}"));
        run_select_stmt(&conn, &sql, None, start)
    })
    .await?
}

fn run_select_stmt(
    conn: &Connection,
    sql: &str,
    max_rows: Option<usize>,
    start: Instant,
) -> Result<QueryResult> {
    let mut stmt = conn.prepare(sql)?;
    let col_count = stmt.column_count();
    let columns: Vec<String> = stmt.column_names().into_iter().map(|s| s.to_string()).collect();
    let column_types = vec!["sqlite".to_string(); col_count];
    let mut rows_out = Vec::new();
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        if let Some(cap) = max_rows {
            if rows_out.len() >= cap {
                break;
            }
        }
        let mut vals = Vec::with_capacity(col_count);
        for i in 0..col_count {
            vals.push(value_ref_to_cell(row.get_ref(i)?));
        }
        rows_out.push(vals);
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

pub async fn execute_query(
    config: &ConnectionConfig,
    query: &str,
    read_only: bool,
    max_rows: Option<usize>,
) -> Result<QueryResult> {
    let cfg = config.clone();
    let sql = query.trim().to_string();
    if sql.is_empty() {
        bail!("Query is empty");
    }
    if read_only && is_mutating_sql(&sql) {
        bail!("Blocked mutating SQL statement while Read-Only mode is enabled");
    }

    tokio::task::spawn_blocking(move || {
        let start = Instant::now();
        let conn = open_sqlite(&cfg)?;

        // Split statements cleanly on ';' outside quotes for multi-statement support
        let statements = split_sql_statements(&sql);
        if statements.is_empty() {
            bail!("Query is empty");
        }

        let mut last_result: Option<QueryResult> = None;
        let mut total_affected: u64 = 0;

        for stmt_sql in statements {
            if read_only && is_mutating_sql(&stmt_sql) {
                bail!("Blocked mutating SQL statement while Read-Only mode is enabled");
            }
            let mut stmt = conn.prepare(&stmt_sql)?;
            if stmt.column_count() > 0 {
                drop(stmt);
                last_result = Some(run_select_stmt(&conn, &stmt_sql, max_rows, start)?);
            } else {
                let changed = stmt.execute([])? as u64;
                total_affected += changed;
            }
        }

        if let Some(mut res) = last_result {
            res.elapsed_ms = start.elapsed().as_millis();
            Ok(res)
        } else {
            Ok(QueryResult {
                columns: vec!["Status".to_string(), "Affected Rows".to_string()],
                column_types: vec!["text".to_string(), "integer".to_string()],
                rows: vec![vec![
                    CellValue::Text("OK".to_string()),
                    CellValue::Int(total_affected as i64),
                ]],
                affected_rows: Some(total_affected),
                elapsed_ms: start.elapsed().as_millis(),
                message: Some(format!("{total_affected} row(s) affected")),
            })
        }
    })
    .await?
}

pub async fn update_cell(
    config: &ConnectionConfig,
    object: &DbObject,
    pk_col: &str,
    pk_val: &CellValue,
    target_col: &str,
    new_val: Option<&str>,
) -> Result<()> {
    let cfg = config.clone();
    let table = object.name.clone();
    let pk_col = pk_col.to_string();
    let pk_val = pk_val.clone();
    let target_col = target_col.to_string();
    let new_val = new_val.map(|s| s.to_string());

    tokio::task::spawn_blocking(move || {
        let conn = open_sqlite(&cfg)?;
        let val_literal = match new_val {
            None => "NULL".to_string(),
            Some(s) => format!("'{}'", s.replace('\'', "''")),
        };
        let sql = format!(
            "UPDATE {} SET {} = {} WHERE {} = {}",
            quote_ident(&table),
            quote_ident(&target_col),
            val_literal,
            quote_ident(&pk_col),
            pk_val.as_sql_literal()
        );
        conn.execute(&sql, [])?;
        Ok(())
    })
    .await?
}

pub async fn delete_row(
    config: &ConnectionConfig,
    object: &DbObject,
    pk_col: &str,
    pk_val: &CellValue,
) -> Result<()> {
    let cfg = config.clone();
    let table = object.name.clone();
    let pk_col = pk_col.to_string();
    let pk_val = pk_val.clone();

    tokio::task::spawn_blocking(move || {
        let conn = open_sqlite(&cfg)?;
        let sql = format!(
            "DELETE FROM {} WHERE {} = {}",
            quote_ident(&table),
            quote_ident(&pk_col),
            pk_val.as_sql_literal()
        );
        conn.execute(&sql, [])?;
        Ok(())
    })
    .await?
}

pub async fn build_seed_sql(
    config: &ConnectionConfig,
    object: &DbObject,
    structure: &TableStructure,
    row_count: usize,
) -> Result<String> {
    let cfg = config.clone();
    let table_name = object.name.clone();
    let st = structure.clone();

    tokio::task::spawn_blocking(move || {
        let conn = open_sqlite(&cfg)?;
        let mut fk_samples: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();
        for fk in &st.foreign_keys {
            let q = format!(
                "SELECT {} FROM {} WHERE {} IS NOT NULL LIMIT {}",
                quote_ident(&fk.target_column),
                quote_ident(&fk.target_table),
                quote_ident(&fk.target_column),
                row_count.max(5)
            );
            if let Ok(mut stmt) = conn.prepare(&q) {
                let mut rows = stmt.query([])?;
                let mut vals = Vec::new();
                while let Some(r) = rows.next()? {
                    let v = match r.get_ref(0)? {
                        rusqlite::types::ValueRef::Null => "NULL".to_string(),
                        rusqlite::types::ValueRef::Integer(i) => i.to_string(),
                        rusqlite::types::ValueRef::Real(f) => f.to_string(),
                        rusqlite::types::ValueRef::Text(t) => {
                            let s = String::from_utf8_lossy(t);
                            format!("'{}'", s.replace('\'', "''"))
                        }
                        rusqlite::types::ValueRef::Blob(b) => format!("X'{}'", hex::encode(b)),
                    };
                    vals.push(v);
                }
                if !vals.is_empty() {
                    fk_samples.insert(fk.column_name.clone(), vals);
                }
            }
        }

        let cols: Vec<_> = st
            .columns
            .iter()
            .filter(|c| !c.nullable || c.is_primary_key)
            .collect();
        if cols.is_empty() {
            return Ok(format!(
                "INSERT INTO {} DEFAULT VALUES;",
                quote_ident(&table_name)
            ));
        }
        let col_names: Vec<String> = cols.iter().map(|c| quote_ident(&c.name)).collect();
        let mut rows_sql = Vec::new();
        let base_sql = crate::codegen::generate_sample_seed_sql(&st, row_count);
        if fk_samples.is_empty() {
            return Ok(base_sql);
        }
        for idx in 1..=row_count {
            let mut row_vals = Vec::new();
            for c in &cols {
                if let Some(samples) = fk_samples.get(&c.name) {
                    row_vals.push(samples[(idx - 1) % samples.len()].clone());
                } else {
                    let upper = c.data_type.to_uppercase();
                    if upper.contains("INT") {
                        row_vals.push((idx + 9000).to_string());
                    } else if upper.contains("BOOL") {
                        row_vals.push(if idx % 2 == 1 { "1" } else { "0" }.into());
                    } else {
                        row_vals.push(format!("'seed_{}_{}'", c.name, idx));
                    }
                }
            }
            rows_sql.push(format!("  ({})", row_vals.join(", ")));
        }
        Ok(format!(
            "-- Seed rows for \"{}\"\nINSERT INTO {} ({})\nVALUES\n{};",
            table_name,
            quote_ident(&table_name),
            col_names.join(", "),
            rows_sql.join(",\n")
        ))
    })
    .await?
}

pub fn split_sql_statements(sql: &str) -> Vec<String> {
    let mut stmts = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = sql.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            '\'' if !in_double => {
                cur.push(c);
                if chars.peek() == Some(&'\'') {
                    cur.push(chars.next().unwrap());
                } else {
                    in_single = !in_single;
                }
            }
            '"' if !in_single => {
                cur.push(c);
                in_double = !in_double;
            }
            ';' if !in_single && !in_double => {
                let trimmed = cur.trim();
                if !trimmed.is_empty() {
                    stmts.push(trimmed.to_string());
                }
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    let trimmed = cur.trim();
    if !trimmed.is_empty() {
        stmts.push(trimmed.to_string());
    }
    stmts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ConnectionConfig, DbDriver};

    #[tokio::test]
    async fn sqlite_execute_list_describe_and_crud() {
        let dir = std::env::temp_dir().join(format!("rstablegui_test_{}.db", uuid::Uuid::new_v4()));
        let mut cfg = ConnectionConfig::new(DbDriver::Sqlite);
        cfg.database = dir.to_string_lossy().to_string();

        execute_query(
            &cfg,
            "CREATE TABLE orgs (id INTEGER PRIMARY KEY, title TEXT);
             CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, org_id INTEGER REFERENCES orgs(id));
             INSERT INTO orgs (id, title) VALUES (10, 'Acme');
             INSERT INTO users (id, name, org_id) VALUES (1, 'Alice', 10), (2, 'Bob', 10);",
            false,
            None,
        )
        .await
        .unwrap();

        let objs = list_objects(&cfg).await.unwrap();
        assert_eq!(objs.len(), 2);
        let users_obj = objs.iter().find(|o| o.name == "users").unwrap().clone();
        assert_eq!(users_obj.row_estimate, Some(2));

        let structure = describe_object(&cfg, &users_obj).await.unwrap();
        assert_eq!(structure.columns.len(), 3);
        assert!(structure.columns[0].is_primary_key);
        assert_eq!(structure.foreign_keys.len(), 1);
        assert_eq!(structure.foreign_keys[0].target_table, "orgs");

        let rows = fetch_rows(&cfg, &users_obj, Some("id = 1"), None, 50, 0)
            .await
            .unwrap();
        assert_eq!(rows.rows.len(), 1);
        assert_eq!(rows.rows[0][1].display(), "Alice");

        // Read-only guard must block INSERT
        let blocked = execute_query(&cfg, "INSERT INTO users (id, name) VALUES (3, 'Eve')", true, None).await;
        assert!(blocked.is_err());

        // Update cell
        update_cell(&cfg, &users_obj, "id", &CellValue::Int(1), "name", Some("Alicia"))
            .await
            .unwrap();
        let after = fetch_rows(&cfg, &users_obj, Some("id = 1"), None, 50, 0)
            .await
            .unwrap();
        assert_eq!(after.rows[0][1].display(), "Alicia");

        let _ = std::fs::remove_file(dir);
    }
}
