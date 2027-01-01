use crate::db::is_mutating_sql;
use crate::models::{
    CellValue, ConnectionConfig, DbObject, ForeignKeyInfo, QueryResult, TableColumnInfo,
    TableIndexInfo, TableStructure,
};
use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use tokio::sync::Mutex;
use tokio_postgres::{Client, NoTls, SimpleQueryMessage};

static PG_POOL: OnceLock<Mutex<HashMap<String, Arc<Client>>>> = OnceLock::new();

fn pg_cache_key(config: &ConnectionConfig) -> String {
    format!(
        "{}:{}:{}:{}:{}",
        config.host.trim(),
        if config.port == 0 { 5432 } else { config.port },
        config.username.trim(),
        config.password,
        config.database.trim()
    )
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn qualified_table(object: &DbObject) -> String {
    match &object.schema {
        Some(schema) if !schema.is_empty() => {
            format!("{}.{}", quote_ident(schema), quote_ident(&object.name))
        }
        _ => quote_ident(&object.name),
    }
}

async fn connect_pg(config: &ConnectionConfig) -> Result<Arc<Client>> {
    let pool = PG_POOL.get_or_init(|| Mutex::new(HashMap::new()));
    let key = pg_cache_key(config);

    {
        let guard = pool.lock().await;
        if let Some(client) = guard.get(&key) {
            if !client.is_closed() {
                return Ok(Arc::clone(client));
            }
        }
    }

    let mut pg_cfg = tokio_postgres::Config::new();
    pg_cfg.host(config.host.trim());
    pg_cfg.port(if config.port == 0 { 5432 } else { config.port });
    if !config.username.is_empty() {
        pg_cfg.user(config.username.trim());
    }
    if !config.password.is_empty() {
        pg_cfg.password(&config.password);
    }
    if !config.database.is_empty() {
        pg_cfg.dbname(config.database.trim());
    }
    pg_cfg.connect_timeout(std::time::Duration::from_secs(8));

    let (client, connection) = pg_cfg
        .connect(NoTls)
        .await
        .context("Failed to connect to PostgreSQL server")?;

    let key_for_evict = key.clone();
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            tracing::warn!("PostgreSQL connection closed: {e}");
        }
        if let Some(p) = PG_POOL.get() {
            let mut guard = p.lock().await;
            guard.remove(&key_for_evict);
        }
    });

    let arc = Arc::new(client);
    let mut guard = pool.lock().await;
    guard.insert(key, Arc::clone(&arc));
    Ok(arc)
}

pub async fn test_connection(config: &ConnectionConfig) -> Result<String> {
    let client = connect_pg(config).await?;
    let row = client.query_one("SELECT version()", &[]).await?;
    let version: String = row.get(0);
    let short = version.split(',').next().unwrap_or(&version);
    Ok(format!("Connected: {short}"))
}

pub async fn list_schemas(config: &ConnectionConfig) -> Result<Vec<String>> {
    let client = connect_pg(config).await?;
    let rows = client
        .query(
            "SELECT nspname
             FROM pg_namespace
             ORDER BY CASE WHEN nspname = 'public' THEN 0 ELSE 1 END, nspname",
            &[],
        )
        .await?;

    Ok(rows.into_iter().map(|r| r.get::<_, String>(0)).collect())
}

/// Lists user-schema tables and views (excluding system catalogs), used by migration and audit workflows.
pub async fn list_objects(config: &ConnectionConfig) -> Result<Vec<DbObject>> {
    let client = connect_pg(config).await?;
    let rows = client
        .query(
            "SELECT t.table_schema, t.table_name, t.table_type,
                    COALESCE(c.reltuples::bigint, -1) AS est_rows
             FROM information_schema.tables t
             LEFT JOIN pg_namespace n ON n.nspname = t.table_schema
             LEFT JOIN pg_class c ON c.relnamespace = n.oid AND c.relname = t.table_name
             WHERE t.table_schema NOT IN ('pg_catalog', 'information_schema')
             ORDER BY t.table_schema, t.table_type, t.table_name",
            &[],
        )
        .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let schema: String = row.get(0);
        let name: String = row.get(1);
        let ttype: String = row.get(2);
        let est: i64 = row.get(3);
        out.push(DbObject {
            name,
            schema: Some(schema),
            kind: if ttype.contains("VIEW") {
                "view".to_string()
            } else {
                "table".to_string()
            },
            row_estimate: (est >= 0).then_some(est),
        });
    }
    Ok(out)
}

fn pg_object_from_relkind(schema: String, name: String, relkind: &str, est_rows: i64) -> DbObject {
    let is_view = matches!(relkind, "v" | "m");
    DbObject {
        name,
        schema: Some(schema),
        kind: if is_view {
            "view".to_string()
        } else {
            "table".to_string()
        },
        row_estimate: (relkind != "v" && est_rows >= 0).then_some(est_rows),
    }
}

/// Lists every table-like relation and view across all schemas, including `pg_catalog`,
/// `information_schema`, `pg_toast`, materialized views, partitioned tables, and foreign tables.
pub async fn list_all_objects(config: &ConnectionConfig) -> Result<Vec<DbObject>> {
    let client = connect_pg(config).await?;
    let rows = client
        .query(
            "SELECT n.nspname AS table_schema,
                    c.relname AS table_name,
                    c.relkind::text AS relkind,
                    COALESCE(c.reltuples::bigint, -1) AS est_rows
             FROM pg_class c
             JOIN pg_namespace n ON n.oid = c.relnamespace
             WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f', 't')
             ORDER BY CASE WHEN n.nspname = 'public' THEN 0 ELSE 1 END,
                      n.nspname,
                      CASE WHEN c.relkind IN ('v', 'm') THEN 1 ELSE 0 END,
                      c.relname",
            &[],
        )
        .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let schema: String = row.get(0);
        let name: String = row.get(1);
        let relkind: String = row.get(2);
        let est: i64 = row.get(3);
        out.push(pg_object_from_relkind(schema, name, &relkind, est));
    }
    Ok(out)
}

pub async fn describe_object(
    config: &ConnectionConfig,
    object: &DbObject,
) -> Result<TableStructure> {
    let client = connect_pg(config).await?;
    let schema = object.schema.as_deref().unwrap_or("public");
    let rows = client
        .query(
            "SELECT c.column_name, c.data_type, c.is_nullable, c.column_default,
                    EXISTS (
                        SELECT 1
                        FROM information_schema.table_constraints tc
                        JOIN information_schema.key_column_usage kcu
                          ON tc.constraint_name = kcu.constraint_name
                         AND tc.table_schema = kcu.table_schema
                        WHERE tc.constraint_type = 'PRIMARY KEY'
                          AND tc.table_schema = c.table_schema
                          AND tc.table_name = c.table_name
                          AND kcu.column_name = c.column_name
                    ) AS is_pk
             FROM information_schema.columns c
             WHERE c.table_schema = $1 AND c.table_name = $2
             ORDER BY c.ordinal_position",
            &[&schema, &object.name],
        )
        .await?;

    let mut columns: Vec<TableColumnInfo> = rows
        .into_iter()
        .map(|r| {
            let nullable_str: String = r.get(2);
            TableColumnInfo {
                name: r.get(0),
                data_type: r.get(1),
                nullable: nullable_str == "YES",
                default_value: r.get(3),
                is_primary_key: r.get(4),
            }
        })
        .collect();

    // Fallback to pg_attribute for relations omitted by information_schema.columns (e.g. materialized views, TOAST tables).
    if columns.is_empty() {
        let attr_rows = client
            .query(
                "SELECT a.attname,
                        pg_catalog.format_type(a.atttypid, a.atttypmod),
                        NOT a.attnotnull,
                        pg_catalog.pg_get_expr(ad.adbin, ad.adrelid),
                        COALESCE(
                            EXISTS (
                                SELECT 1
                                FROM pg_index idx
                                WHERE idx.indrelid = cls.oid
                                  AND idx.indisprimary
                                  AND a.attnum = ANY(idx.indkey)
                            ),
                            false
                        ) AS is_pk
                 FROM pg_class cls
                 JOIN pg_namespace ns ON ns.oid = cls.relnamespace
                 JOIN pg_attribute a ON a.attrelid = cls.oid
                 LEFT JOIN pg_attrdef ad ON ad.adrelid = a.attrelid AND ad.adnum = a.attnum
                 WHERE ns.nspname = $1
                   AND cls.relname = $2
                   AND a.attnum > 0
                   AND NOT a.attisdropped
                 ORDER BY a.attnum",
                &[&schema, &object.name],
            )
            .await
            .unwrap_or_default();

        columns = attr_rows
            .into_iter()
            .map(|r| TableColumnInfo {
                name: r.get(0),
                data_type: r.get(1),
                nullable: r.get(2),
                default_value: r.get(3),
                is_primary_key: r.get(4),
            })
            .collect();
    }

    let idx_rows = client
        .query(
            "SELECT indexname, indexdef FROM pg_indexes WHERE schemaname = $1 AND tablename = $2 ORDER BY indexname",
            &[&schema, &object.name],
        )
        .await?;
    let indexes = idx_rows
        .into_iter()
        .map(|r| {
            let def: String = r.get(1);
            let is_unique = def.to_uppercase().contains("UNIQUE INDEX");
            let cols = extract_pg_index_columns(&def);
            TableIndexInfo {
                name: r.get(0),
                columns: cols,
                is_unique,
            }
        })
        .collect();

    let fk_rows = client
        .query(
            "SELECT
                con.conname,
                att.attname AS column_name,
                f_ns.nspname AS target_schema,
                f_cls.relname AS target_table,
                f_att.attname AS target_column
             FROM pg_constraint con
             JOIN pg_class cls ON cls.oid = con.conrelid
             JOIN pg_namespace ns ON ns.oid = cls.relnamespace
             JOIN pg_class f_cls ON f_cls.oid = con.confrelid
             JOIN pg_namespace f_ns ON f_ns.oid = f_cls.relnamespace
             JOIN LATERAL unnest(con.conkey, con.confkey) WITH ORDINALITY AS k(attnum, fattnum, ord) ON true
             JOIN pg_attribute att ON att.attrelid = con.conrelid AND att.attnum = k.attnum
             JOIN pg_attribute f_att ON f_att.attrelid = con.confrelid AND f_att.attnum = k.fattnum
             WHERE con.contype = 'f'
               AND ns.nspname = $1
               AND cls.relname = $2
             ORDER BY con.conname, k.ord",
            &[&schema, &object.name],
        )
        .await
        .unwrap_or_default();

    let foreign_keys = fk_rows
        .into_iter()
        .map(|r| ForeignKeyInfo {
            constraint_name: r.get(0),
            column_name: r.get(1),
            target_schema: Some(r.get(2)),
            target_table: r.get(3),
            target_column: r.get(4),
        })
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
    execute_query_internal(config, &sql, false, Some(limit), true).await
}

pub async fn execute_query(
    config: &ConnectionConfig,
    query: &str,
    read_only: bool,
    max_rows: Option<usize>,
) -> Result<QueryResult> {
    let trimmed = query.trim();
    let inspect_types = !is_mutating_sql(trimmed) && !trimmed.trim_end_matches(';').contains(';');
    execute_query_internal(config, query, read_only, max_rows, inspect_types).await
}

async fn execute_query_internal(
    config: &ConnectionConfig,
    query: &str,
    read_only: bool,
    max_rows: Option<usize>,
    inspect_types: bool,
) -> Result<QueryResult> {
    let sql = query.trim();
    if sql.is_empty() {
        bail!("Query is empty");
    }
    if read_only && is_mutating_sql(sql) {
        bail!("Blocked mutating SQL statement while Read-Only mode is enabled");
    }

    let start = Instant::now();
    let client = connect_pg(config).await?;
    let prepared_types: Option<Vec<tokio_postgres::types::Type>> = if inspect_types {
        client
            .prepare(sql)
            .await
            .ok()
            .map(|st| st.columns().iter().map(|c| c.type_().clone()).collect())
    } else {
        None
    };

    let messages = client
        .simple_query(sql)
        .await
        .map_err(format_pg_error)?;

    let mut columns: Vec<String> = Vec::new();
    let mut column_types: Vec<String> = Vec::new();
    let mut rows_out: Vec<Vec<CellValue>> = Vec::new();
    let mut total_affected: Option<u64> = None;

    for msg in messages {
        match msg {
            SimpleQueryMessage::RowDescription(cols) => {
                if columns.is_empty() {
                    for (i, col) in cols.iter().enumerate() {
                        columns.push(col.name().to_string());
                        let ty_name = prepared_types
                            .as_ref()
                            .and_then(|ts| ts.get(i))
                            .map(|t| t.name().to_string())
                            .unwrap_or_else(|| "text".to_string());
                        column_types.push(ty_name);
                    }
                }
            }
            SimpleQueryMessage::Row(row) => {
                if columns.is_empty() {
                    for (i, col) in row.columns().iter().enumerate() {
                        columns.push(col.name().to_string());
                        let ty_name = prepared_types
                            .as_ref()
                            .and_then(|ts| ts.get(i))
                            .map(|t| t.name().to_string())
                            .unwrap_or_else(|| "text".to_string());
                        column_types.push(ty_name);
                    }
                }
                if let Some(cap) = max_rows {
                    if rows_out.len() >= cap {
                        continue;
                    }
                }
                let mut vals = Vec::with_capacity(row.len());
                for i in 0..row.len() {
                    let pg_ty = prepared_types.as_ref().and_then(|ts| ts.get(i));
                    let cell = match row.get(i) {
                        None => CellValue::Null,
                        Some(s) => pg_text_cell_with_type(s, pg_ty),
                    };
                    vals.push(cell);
                }
                rows_out.push(vals);
            }
            SimpleQueryMessage::CommandComplete(n) => {
                total_affected = Some(total_affected.unwrap_or(0) + n);
            }
            _ => {}
        }
    }

    if columns.is_empty() {
        if !is_mutating_sql(sql) {
            return Ok(QueryResult {
                columns: Vec::new(),
                column_types: Vec::new(),
                rows: Vec::new(),
                affected_rows: total_affected,
                elapsed_ms: start.elapsed().as_millis(),
                message: Some("0 row(s)".to_string()),
            });
        }
        let affected = total_affected.unwrap_or(0);
        return Ok(QueryResult {
            columns: vec!["Status".to_string(), "Affected Rows".to_string()],
            column_types: vec!["text".to_string(), "int8".to_string()],
            rows: vec![vec![
                CellValue::Text("OK".to_string()),
                CellValue::Int(affected as i64),
            ]],
            affected_rows: Some(affected),
            elapsed_ms: start.elapsed().as_millis(),
            message: Some(format!("{affected} row(s) affected")),
        });
    }

    Ok(QueryResult {
        columns,
        column_types,
        rows: rows_out,
        affected_rows: total_affected,
        elapsed_ms: start.elapsed().as_millis(),
        message: None,
    })
}

fn pg_text_cell_with_type(s: &str, ty: Option<&tokio_postgres::types::Type>) -> CellValue {
    use tokio_postgres::types::Type;
    if let Some(t) = ty {
        return match *t {
            Type::BOOL => CellValue::Bool(s == "t" || s.eq_ignore_ascii_case("true")),
            Type::INT2 | Type::INT4 | Type::INT8 => s
                .parse::<i64>()
                .map(CellValue::Int)
                .unwrap_or_else(|_| CellValue::Text(s.to_string())),
            Type::FLOAT4 | Type::FLOAT8 => s
                .parse::<f64>()
                .map(CellValue::Float)
                .unwrap_or_else(|_| CellValue::Text(s.to_string())),
            Type::JSON | Type::JSONB => CellValue::Json(s.to_string()),
            Type::BYTEA => {
                if let Some(hex_str) = s.strip_prefix("\\x") {
                    if let Ok(bytes) = hex::decode(hex_str) {
                        return CellValue::Bytes(bytes);
                    }
                }
                CellValue::Text(s.to_string())
            }
            _ => CellValue::Text(s.to_string()),
        };
    }
    infer_pg_text_cell(s)
}

fn infer_pg_text_cell(s: &str) -> CellValue {
    if s == "t" {
        return CellValue::Bool(true);
    }
    if s == "f" {
        return CellValue::Bool(false);
    }
    let has_leading_zero = (s.starts_with('0') && s.len() > 1)
        || (s.starts_with("-0") && s.len() > 2)
        || s.starts_with('+');
    if !has_leading_zero {
        if let Ok(i) = s.parse::<i64>() {
            return CellValue::Int(i);
        }
    }
    if (s.starts_with('{') && s.ends_with('}')) || (s.starts_with('[') && s.ends_with(']')) {
        if serde_json::from_str::<serde_json::Value>(s).is_ok() {
            return CellValue::Json(s.to_string());
        }
    }
    CellValue::Text(s.to_string())
}

pub async fn update_cell(
    config: &ConnectionConfig,
    object: &DbObject,
    pk_col: &str,
    pk_val: &CellValue,
    target_col: &str,
    new_val: Option<&str>,
) -> Result<()> {
    let client = connect_pg(config).await?;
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
    client
        .batch_execute(&sql)
        .await
        .map_err(format_pg_error)?;
    Ok(())
}

pub async fn delete_row(
    config: &ConnectionConfig,
    object: &DbObject,
    pk_col: &str,
    pk_val: &CellValue,
) -> Result<()> {
    let client = connect_pg(config).await?;
    let sql = format!(
        "DELETE FROM {} WHERE {} = {}",
        qualified_table(object),
        quote_ident(pk_col),
        pk_val.as_sql_literal()
    );
    client
        .batch_execute(&sql)
        .await
        .map_err(format_pg_error)?;
    Ok(())
}

fn format_pg_error(e: tokio_postgres::Error) -> anyhow::Error {
    if let Some(db) = e.as_db_error() {
        let mut msg = format!("{}: {}", db.severity(), db.message());
        if let Some(detail) = db.detail() {
            if !detail.is_empty() {
                msg.push_str(&format!(" — {detail}"));
            }
        }
        if let Some(hint) = db.hint() {
            if !hint.is_empty() {
                msg.push_str(&format!(" (Hint: {hint})"));
            }
        }
        if let Some(constraint) = db.constraint() {
            if !constraint.is_empty() {
                msg.push_str(&format!(" [constraint: {constraint}]"));
            }
        }
        anyhow::anyhow!(msg)
    } else {
        anyhow::anyhow!("PostgreSQL error: {e}")
    }
}

/// Generates PostgreSQL-valid seed INSERT SQL by reading live column constraints,
/// max lengths, CHECK allowed-value arrays, enum labels, and real parent FK rows.
pub async fn build_seed_sql(
    config: &ConnectionConfig,
    object: &DbObject,
    structure: &TableStructure,
    row_count: usize,
) -> Result<String> {
    let client = connect_pg(config).await?;
    let schema = object.schema.as_deref().unwrap_or("public");
    let tbl_q = qualified_table(object);

    #[derive(Clone)]
    struct PgColMeta {
        name: String,
        data_type: String,
        udt_name: String,
        max_len: Option<usize>,
        nullable: bool,
        has_default: bool,
        is_generated: bool,
        is_pk: bool,
    }

    let col_rows = client
        .query(
            "SELECT c.column_name,
                    c.data_type,
                    c.udt_name,
                    c.character_maximum_length,
                    c.is_nullable = 'YES',
                    c.column_default IS NOT NULL,
                    COALESCE(c.is_generated, 'NEVER') = 'ALWAYS'
             FROM information_schema.columns c
             WHERE c.table_schema = $1 AND c.table_name = $2
             ORDER BY c.ordinal_position",
            &[&schema, &object.name],
        )
        .await?;

    let mut cols: Vec<PgColMeta> = col_rows
        .into_iter()
        .map(|r| {
            let name: String = r.get(0);
            let max_len_i: Option<i32> = r.get(3);
            let is_pk = structure
                .columns
                .iter()
                .find(|sc| sc.name == name)
                .is_some_and(|sc| sc.is_primary_key);
            PgColMeta {
                name,
                data_type: r.get(1),
                udt_name: r.get(2),
                max_len: max_len_i.filter(|v| *v > 0).map(|v| v as usize),
                nullable: r.get(4),
                has_default: r.get(5),
                is_generated: r.get(6),
                is_pk,
            }
        })
        .collect();

    if cols.is_empty() {
        cols = structure
            .columns
            .iter()
            .map(|c| PgColMeta {
                name: c.name.clone(),
                data_type: c.data_type.clone(),
                udt_name: c.data_type.clone(),
                max_len: None,
                nullable: c.nullable,
                has_default: c.default_value.is_some(),
                is_generated: false,
                is_pk: c.is_primary_key,
            })
            .collect();
    }

    // Parse CHECK constraint allowed string enums (ANY (ARRAY['a', 'b'])) & regex hints
    let chk_rows = client
        .query(
            "SELECT pg_get_constraintdef(con.oid)
             FROM pg_constraint con
             JOIN pg_class cls ON cls.oid = con.conrelid
             JOIN pg_namespace ns ON ns.oid = cls.relnamespace
             WHERE con.contype = 'c' AND ns.nspname = $1 AND cls.relname = $2",
            &[&schema, &object.name],
        )
        .await
        .unwrap_or_default();

    let mut check_choices: HashMap<String, Vec<String>> = HashMap::new();
    let mut check_digits10: Vec<String> = Vec::new();
    let mut check_upper_short: Vec<String> = Vec::new();

    for r in chk_rows {
        let def: String = r.get(0);
        for col in &cols {
            if check_references_column(&def, &col.name) {
                if let Some(arr_pos) = def.find("ARRAY[") {
                    let after = &def[arr_pos + 6..];
                    let choices = extract_single_quoted_literals(after);
                    if !choices.is_empty() {
                        check_choices.insert(col.name.clone(), choices);
                    }
                }
                if def.contains("^[0-9]{10}$") {
                    check_digits10.push(col.name.clone());
                }
                if def.contains("^[A-Z0-9]") {
                    check_upper_short.push(col.name.clone());
                }
            }
        }
    }

    // Load pg_enum values for USER-DEFINED types
    let enum_rows = client
        .query(
            "SELECT t.typname, e.enumlabel
             FROM pg_type t
             JOIN pg_enum e ON e.enumtypid = t.oid
             ORDER BY t.typname, e.enumsortorder",
            &[],
        )
        .await
        .unwrap_or_default();
    let mut enum_values: HashMap<String, Vec<String>> = HashMap::new();
    for r in enum_rows {
        let typ: String = r.get(0);
        let lbl: String = r.get(1);
        enum_values.entry(typ).or_default().push(lbl);
    }

    // Resolve real parent FK rows grouped by constraint_name (handles composite FKs like (merchant_id, variant_id))
    let mut fk_groups: HashMap<String, Vec<&ForeignKeyInfo>> = HashMap::new();
    for fk in &structure.foreign_keys {
        fk_groups
            .entry(fk.constraint_name.clone())
            .or_default()
            .push(fk);
    }
    let mut fk_samples_by_col: HashMap<String, Vec<String>> = HashMap::new();
    let mut missing_fk_notes: Vec<String> = Vec::new();
    let mut fk_groups_sorted: Vec<_> = fk_groups.into_iter().collect();
    fk_groups_sorted.sort_by(|a, b| a.0.cmp(&b.0));

    for (_cname, fks) in fk_groups_sorted {
        let Some(first) = fks.first() else {
            continue;
        };
        // Avoid querying optional nullable self-referential FKs if column is nullable
        let all_nullable = fks.iter().all(|fk| {
            cols.iter()
                .find(|c| c.name == fk.column_name)
                .is_some_and(|c| c.nullable)
        });
        if all_nullable {
            continue;
        }
        let target_tbl = match &first.target_schema {
            Some(s) if !s.is_empty() => format!("{}.{}", quote_ident(s), quote_ident(&first.target_table)),
            _ => quote_ident(&first.target_table),
        };
        let target_cols: Vec<String> = fks
            .iter()
            .map(|fk| format!("({}) :: text", quote_ident(&fk.target_column)))
            .collect();
        let q = format!(
            "SELECT {} FROM {} LIMIT {}",
            target_cols.join(", "),
            target_tbl,
            row_count.max(5)
        );
        if let Ok(rows) = client.query(&q, &[]).await {
            if rows.is_empty() {
                missing_fk_notes.push(format!(
                    "-- Parent table {} has no rows yet; insert into it before seeding.",
                    target_tbl
                ));
                for fk in &fks {
                    fk_samples_by_col.insert(
                        fk.column_name.clone(),
                        vec![format!(
                            "(SELECT {} FROM {} LIMIT 1)",
                            quote_ident(&fk.target_column),
                            target_tbl
                        )],
                    );
                }
            } else {
                for (col_pos, fk) in fks.iter().enumerate() {
                    let mut vals = Vec::with_capacity(rows.len());
                    for r in &rows {
                        let raw: Option<String> = r.get(col_pos);
                        match raw {
                            Some(s) => vals.push(format!("'{}'", s.replace('\'', "''"))),
                            None => vals.push("NULL".to_string()),
                        }
                    }
                    fk_samples_by_col
                        .entry(fk.column_name.clone())
                        .or_insert(vals);
                }
            }
        }
    }

    // Decide which columns to include: skip GENERATED ALWAYS, skip nullable columns with defaults,
    // skip non-PK DEFAULT columns unless needed so Postgres triggers/now()/defaults run cleanly.
    let fk_col_set: std::collections::HashSet<&str> = structure
        .foreign_keys
        .iter()
        .map(|f| f.column_name.as_str())
        .collect();

    let insert_cols: Vec<&PgColMeta> = cols
        .iter()
        .filter(|c| !c.is_generated)
        .filter(|c| !c.has_default || c.is_pk)
        .filter(|c| {
            !c.nullable
                || c.is_pk
                || c.name.eq_ignore_ascii_case("name")
                || c.name.eq_ignore_ascii_case("title")
                || c.name.eq_ignore_ascii_case("email")
        })
        .filter(|c| {
            // If nullable FK was intentionally skipped from parent lookup, omit it so it stays NULL cleanly
            !(c.nullable && fk_col_set.contains(c.name.as_str()) && !fk_samples_by_col.contains_key(&c.name))
        })
        .collect();

    let mut out = String::new();
    out.push_str(&format!("-- Seed rows for {tbl_q}\n"));
    for note in missing_fk_notes {
        out.push_str(&note);
        out.push('\n');
    }

    if insert_cols.is_empty() {
        out.push_str(&format!("INSERT INTO {tbl_q} DEFAULT VALUES;"));
        return Ok(out);
    }

    let seed_tag = format!("{:04X}", (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_millis()).unwrap_or(1234)) % 0xFFFF);
    let col_list: Vec<String> = insert_cols.iter().map(|c| quote_ident(&c.name)).collect();
    let mut rows_sql = Vec::with_capacity(row_count);

    for idx in 1..=row_count {
        let mut vals = Vec::with_capacity(insert_cols.len());
        for c in &insert_cols {
            let expr = if let Some(fk_vals) = fk_samples_by_col.get(&c.name) {
                fk_vals[(idx - 1) % fk_vals.len()].clone()
            } else if c.has_default {
                "DEFAULT".to_string()
            } else if let Some(choices) = check_choices.get(&c.name) {
                let pick = &choices[(idx - 1) % choices.len()];
                format!("'{}'", pick.replace('\'', "''"))
            } else if let Some(ev) = enum_values.get(&c.udt_name) {
                let pick = &ev[(idx - 1) % ev.len()];
                format!("'{}'", pick.replace('\'', "''"))
            } else if check_digits10.contains(&c.name) {
                format!("'987650{:04}'", idx)
            } else if check_upper_short.contains(&c.name) {
                let tag_part = &seed_tag[..3.min(seed_tag.len())];
                let idx_s = idx.to_string();
                let mut raw = format!("S{tag_part}{idx_s}");
                if let Some(limit) = c.max_len {
                    if raw.len() > limit {
                        let keep_tag = limit.saturating_sub(1 + idx_s.len());
                        raw = format!("S{}{idx_s}", &tag_part[..keep_tag.min(tag_part.len())]);
                    }
                }
                format!("'{raw}'")
            } else {
                pg_sample_literal(
                    &c.name,
                    &c.data_type,
                    &c.udt_name,
                    c.max_len,
                    c.is_pk,
                    &seed_tag,
                    idx,
                )
            };
            vals.push(expr);
        }
        rows_sql.push(format!("  ({})", vals.join(", ")));
    }

    out.push_str(&format!(
        "INSERT INTO {tbl_q} ({})\nVALUES\n{};",
        col_list.join(", "),
        rows_sql.join(",\n")
    ));
    Ok(out)
}

fn extract_pg_index_columns(indexdef: &str) -> String {
    let search_from = indexdef
        .find(" USING ")
        .and_then(|u| indexdef[u..].find('(').map(|p| u + p))
        .or_else(|| indexdef.find('('));
    let Some(open) = search_from else {
        return indexdef.to_string();
    };
    let mut depth = 0usize;
    for (rel_i, ch) in indexdef[open..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return indexdef[open + 1..open + rel_i].trim().to_string();
                }
            }
            _ => {}
        }
    }
    indexdef.to_string()
}

fn check_references_column(def: &str, col_name: &str) -> bool {
    let bytes = def.as_bytes();
    let needle = col_name.as_bytes();
    if needle.is_empty() {
        return false;
    }
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut start = 0;
    while let Some(pos) = def[start..].find(col_name) {
        let abs = start + pos;
        let before_ok = abs == 0 || !is_ident(bytes[abs - 1]);
        let after_ix = abs + needle.len();
        let after_ok = after_ix >= bytes.len() || !is_ident(bytes[after_ix]);
        if before_ok && after_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

fn extract_single_quoted_literals(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let end = s.find(']').unwrap_or(s.len());
    let slice = &s[..end];
    let mut chars = slice.chars();
    while let Some(ch) = chars.next() {
        if ch == '\'' {
            let mut lit = String::new();
            while let Some(c2) = chars.next() {
                if c2 == '\'' {
                    break;
                }
                lit.push(c2);
            }
            if !lit.is_empty() {
                out.push(lit);
            }
        }
    }
    out
}

fn pg_sample_literal(
    name: &str,
    data_type: &str,
    udt_name: &str,
    max_len: Option<usize>,
    is_pk: bool,
    seed_tag: &str,
    idx: usize,
) -> String {
    let dt = data_type.to_uppercase();
    let udt = udt_name.to_uppercase();
    let n = name.to_lowercase();

    if dt == "ARRAY" || udt.starts_with('_') {
        return "'{}'".to_string();
    }
    if dt == "BOOLEAN" || udt == "BOOL" {
        return if idx % 2 == 1 { "true" } else { "false" }.to_string();
    }
    if dt == "UUID" || udt == "UUID" {
        return format!("'00000000-0000-4000-8000-{seed_tag:0>4}{idx:08}'");
    }
    if dt.contains("INT") || matches!(udt.as_str(), "INT2" | "INT4" | "INT8") {
        let base = if is_pk { 900000 + idx } else { idx * 3 };
        return base.to_string();
    }
    if dt.contains("NUMERIC") || dt.contains("DECIMAL") || dt.contains("DOUBLE") || dt.contains("REAL") {
        return format!("{:.2}", (idx as f64) * 19.5);
    }
    if dt.contains("TIMESTAMP") || udt.contains("TIMESTAMP") {
        return format!("'2026-01-{idx:02}T10:00:00Z'");
    }
    if dt == "DATE" {
        return format!("'2026-01-{idx:02}'");
    }
    if dt == "JSON" || dt == "JSONB" {
        return format!("'{{\"seed\": {idx}}}'");
    }
    if dt == "BYTEA" {
        return "'\\x73656564'".to_string();
    }

    let raw = if n.contains("email") {
        format!("seed_{seed_tag}_{idx}@example.com")
    } else if n.contains("phone") {
        format!("987650{:04}", idx)
    } else if n.contains("slug") {
        format!("seed-{seed_tag}-{idx}").to_lowercase()
    } else if n.contains("url") || n.contains("link") {
        format!("https://example.com/seed/{seed_tag}/{idx}")
    } else if is_pk || n == "id" || n.ends_with("_id") {
        format!("seed_{seed_tag}_{idx}")
    } else {
        format!("Sample {name} {idx}")
    };

    let final_str = match max_len {
        Some(limit) if raw.chars().count() > limit => {
            let suffix = format!("_{idx}");
            if limit > suffix.len() {
                let prefix: String = raw.chars().take(limit - suffix.len()).collect();
                format!("{prefix}{suffix}")
            } else {
                raw.chars().take(limit).collect::<String>()
            }
        }
        _ => raw,
    };
    format!("'{}'", final_str.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::DbDriver;

    #[test]
    fn pg_object_from_relkind_maps_tables_and_views() {
        let tbl = pg_object_from_relkind("pg_catalog".into(), "pg_class".into(), "r", 420);
        assert_eq!(tbl.kind, "table");
        assert_eq!(tbl.schema.as_deref(), Some("pg_catalog"));
        assert_eq!(tbl.row_estimate, Some(420));

        let part = pg_object_from_relkind("public".into(), "events".into(), "p", 10);
        assert_eq!(part.kind, "table");
        assert_eq!(part.row_estimate, Some(10));

        let toast = pg_object_from_relkind("pg_toast".into(), "pg_toast_1234".into(), "t", 0);
        assert_eq!(toast.kind, "table");
        assert_eq!(toast.row_estimate, Some(0));

        let view = pg_object_from_relkind("information_schema".into(), "tables".into(), "v", 0);
        assert_eq!(view.kind, "view");
        assert_eq!(view.row_estimate, None);

        let matview = pg_object_from_relkind("public".into(), "mv_stats".into(), "m", 55);
        assert_eq!(matview.kind, "view");
        assert_eq!(matview.row_estimate, Some(55));
    }

    #[test]
    #[ignore = "requires local PostgreSQL instance on localhost:5434"]
    fn postgres_seed_sql_executes_cleanly_in_rollback() {
        let mut cfg = ConnectionConfig::new(DbDriver::Postgres);
        cfg.port = 5434;
        cfg.database = "launchcommerce".into();
        cfg.password = std::env::var("PGPASSWORD").unwrap_or_else(|_| "postgres".into());

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            for tbl in ["merchants", "customers", "inventory_movements", "products", "orders"] {
                let obj = DbObject {
                    name: tbl.into(),
                    schema: Some("public".into()),
                    kind: "table".into(),
                    row_estimate: None,
                };
                let st = describe_object(&cfg, &obj).await.unwrap();
                let seed_sql = build_seed_sql(&cfg, &obj, &st, 2).await.unwrap();
                let client = connect_pg(&cfg).await.unwrap();
                let wrapped = format!("BEGIN;\n{seed_sql}\nROLLBACK;");
                if let Err(e) = client.batch_execute(&wrapped).await.map_err(format_pg_error) {
                    panic!("Seed SQL failed on {tbl}:\n{seed_sql}\nError: {e:#}");
                }
            }
        });
    }
}
