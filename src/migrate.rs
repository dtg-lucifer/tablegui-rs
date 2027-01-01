use crate::db;
use crate::models::{
    CellValue, ConnectionConfig, DbDriver, DbObject, TableColumnInfo, TableStructure,
};
use anyhow::{Result, bail};
use mongodb::bson::{Bson, Document};
use serde_json::json;
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Debug, Clone)]
pub struct MigrationOptions {
    pub create_tables: bool,
    pub wipe_target: bool,
    pub truncate_target: bool,
    pub migrate_data: bool,
    pub batch_size: usize,
}

impl Default for MigrationOptions {
    fn default() -> Self {
        Self {
            create_tables: true,
            wipe_target: true,
            truncate_target: false,
            migrate_data: true,
            batch_size: 250,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MigrationProgress {
    pub current_object: String,
    pub completed_objects: usize,
    pub total_objects: usize,
    pub total_rows_migrated: u64,
    pub log_line: Option<String>,
    pub finished: bool,
    pub error: Option<String>,
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn quote_ident_for(driver: DbDriver, name: &str) -> String {
    match driver {
        DbDriver::MySql | DbDriver::MariaDb => format!("`{}`", name.replace('`', "``")),
        _ => quote_ident(name),
    }
}

fn normalize_target_schema(
    target_driver: DbDriver,
    source_schema: Option<&str>,
) -> Option<String> {
    match target_driver {
        DbDriver::Sqlite | DbDriver::DuckDb | DbDriver::MySql | DbDriver::MariaDb => None,
        DbDriver::Postgres | DbDriver::CockroachDb => match source_schema {
            None | Some("") | Some("main") | Some("public") => Some("public".to_string()),
            Some(s) => Some(s.to_string()),
        },
        _ => source_schema
            .filter(|s| !s.is_empty() && *s != "main")
            .map(|s| s.to_string()),
    }
}

fn qualified_target_table(
    target_driver: DbDriver,
    schema: Option<&str>,
    name: &str,
) -> String {
    let q_name = quote_ident_for(target_driver, name);
    match schema.filter(|s| !s.is_empty()) {
        Some(s) => format!("{}.{}", quote_ident_for(target_driver, s), q_name),
        None => q_name,
    }
}

fn map_type_to_postgres(source_type: &str) -> &'static str {
    let u = source_type.to_uppercase();
    if u.contains("SMALLINT") || u == "INT2" {
        "SMALLINT"
    } else if u == "INTEGER" || u == "INT" || u == "INT4" {
        "INTEGER"
    } else if u.contains("INT") {
        "BIGINT"
    } else if u.contains("REAL") || u.contains("FLOAT") || u.contains("DOUBLE") {
        "DOUBLE PRECISION"
    } else if u.contains("NUMERIC") || u.contains("DECIMAL") {
        "NUMERIC"
    } else if u.contains("BOOL") {
        "BOOLEAN"
    } else if u.contains("UUID") {
        "UUID"
    } else if u.contains("BLOB") || u.contains("BYTEA") || u.contains("BINARY") {
        "BYTEA"
    } else if u.contains("JSON") {
        "JSONB"
    } else if u.contains("TIMESTAMP") && u.contains("WITHOUT TIME ZONE") {
        "TIMESTAMP"
    } else if u.contains("TIMESTAMP") {
        "TIMESTAMPTZ"
    } else if u == "DATE" {
        "DATE"
    } else if u.starts_with("TIME") {
        "TIME"
    } else {
        "TEXT"
    }
}

fn map_type_to_sqlite(source_type: &str) -> &'static str {
    let u = source_type.to_uppercase();
    if u.contains("INT") || u.contains("SERIAL") || u.contains("BOOL") {
        "INTEGER"
    } else if u.contains("REAL")
        || u.contains("FLOAT")
        || u.contains("DOUBLE")
        || u.contains("NUMERIC")
        || u.contains("DECIMAL")
    {
        "REAL"
    } else if u.contains("BLOB") || u.contains("BYTEA") || u.contains("BINARY") {
        "BLOB"
    } else {
        "TEXT"
    }
}

fn map_type_to_mysql(source_type: &str) -> &'static str {
    let u = source_type.to_uppercase();
    if u.contains("SMALLINT") || u == "INT2" {
        "SMALLINT"
    } else if u == "INTEGER" || u == "INT" || u == "INT4" {
        "INT"
    } else if u.contains("INT") || u.contains("SERIAL") {
        "BIGINT"
    } else if u.contains("REAL") || u.contains("FLOAT") || u.contains("DOUBLE") {
        "DOUBLE"
    } else if u.contains("NUMERIC") || u.contains("DECIMAL") {
        "DECIMAL(38, 10)"
    } else if u.contains("BOOL") {
        "TINYINT(1)"
    } else if u.contains("BLOB") || u.contains("BYTEA") || u.contains("BINARY") {
        "LONGBLOB"
    } else if u.contains("JSON") {
        "JSON"
    } else if u.contains("TIMESTAMP") {
        "DATETIME(6)"
    } else if u == "DATE" {
        "DATE"
    } else {
        "LONGTEXT"
    }
}

fn is_identity_like_pk(source_driver: DbDriver, col: &TableColumnInfo, target_ty: &str) -> bool {
    if !col.is_primary_key {
        return false;
    }
    let is_int_ty = matches!(target_ty, "SMALLINT" | "INTEGER" | "BIGINT");
    if !is_int_ty {
        return false;
    }
    if let Some(def) = &col.default_value {
        let lower = def.to_lowercase();
        if lower.contains("nextval(") || lower.contains("identity") {
            return true;
        }
    }
    source_driver == DbDriver::Sqlite
}

fn build_create_table_sql(
    source_driver: DbDriver,
    target_driver: DbDriver,
    target_schema: Option<&str>,
    table_name: &str,
    columns: &[TableColumnInfo],
) -> String {
    let mut defs = Vec::with_capacity(columns.len() + 1);
    let mut pks = Vec::new();
    for col in columns {
        let ty = match target_driver {
            DbDriver::Postgres | DbDriver::CockroachDb => map_type_to_postgres(&col.data_type),
            DbDriver::Sqlite | DbDriver::DuckDb => map_type_to_sqlite(&col.data_type),
            DbDriver::MySql | DbDriver::MariaDb => map_type_to_mysql(&col.data_type),
            _ => "TEXT",
        };
        let null_sql = if col.nullable && !col.is_primary_key {
            ""
        } else {
            " NOT NULL"
        };
        let identity_sql = if matches!(target_driver, DbDriver::Postgres | DbDriver::CockroachDb)
            && is_identity_like_pk(source_driver, col, ty)
        {
            " GENERATED BY DEFAULT AS IDENTITY"
        } else {
            ""
        };
        defs.push(format!(
            "  {} {}{}{}",
            quote_ident_for(target_driver, &col.name),
            ty,
            null_sql,
            identity_sql
        ));
        if col.is_primary_key {
            pks.push(quote_ident_for(target_driver, &col.name));
        }
    }
    if !pks.is_empty() {
        defs.push(format!("  PRIMARY KEY ({})", pks.join(", ")));
    }
    let full_name = qualified_target_table(target_driver, target_schema, table_name);
    format!(
        "CREATE TABLE IF NOT EXISTS {} (\n{}\n);",
        full_name,
        defs.join(",\n")
    )
}

fn format_cell_for_sql(
    cell: &CellValue,
    col_type: Option<&str>,
    target_driver: DbDriver,
) -> String {
    if matches!(cell, CellValue::Null) {
        return "NULL".to_string();
    }
    let ty_upper = col_type.unwrap_or("").to_uppercase();
    let is_pg = matches!(target_driver, DbDriver::Postgres | DbDriver::CockroachDb);
    let is_sqlite = target_driver == DbDriver::Sqlite;

    if is_pg {
        let is_text_like = ty_upper.contains("CHAR")
            || ty_upper.contains("TEXT")
            || ty_upper.contains("UUID")
            || ty_upper.contains("INET")
            || ty_upper.contains("CIDR")
            || ty_upper.contains("DATE")
            || ty_upper.contains("TIME")
            || ty_upper.contains("USER-DEFINED")
            || ty_upper.contains("ARRAY");
        if is_text_like {
            return match cell {
                CellValue::Bool(true) => "'t'".to_string(),
                CellValue::Bool(false) => "'f'".to_string(),
                CellValue::Bytes(b) => format!("'\\x{}'", hex::encode(b)),
                other => format!("'{}'", other.display().replace('\'', "''")),
            };
        }
        if ty_upper.contains("BYTEA") || ty_upper.contains("BLOB") {
            return match cell {
                CellValue::Bytes(b) => format!("'\\x{}'::bytea", hex::encode(b)),
                CellValue::Text(s) => format!("'{}'::bytea", s.replace('\'', "''")),
                other => format!("'{}'::bytea", other.display().replace('\'', "''")),
            };
        }
        if ty_upper.contains("BOOL") {
            return match cell {
                CellValue::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
                CellValue::Int(0) => "FALSE".to_string(),
                CellValue::Int(1) => "TRUE".to_string(),
                CellValue::Text(s) => {
                    let l = s.trim().to_ascii_lowercase();
                    if l == "t" || l == "true" || l == "1" {
                        "TRUE".to_string()
                    } else if l == "f" || l == "false" || l == "0" {
                        "FALSE".to_string()
                    } else {
                        format!("'{}'", s.replace('\'', "''"))
                    }
                }
                other => other.as_sql_literal(),
            };
        }
        if ty_upper.contains("JSON") {
            return format!("'{}'", cell.display().replace('\'', "''"));
        }
        if let CellValue::Bytes(b) = cell {
            return format!("'\\x{}'::bytea", hex::encode(b));
        }
    } else if is_sqlite {
        if ty_upper.contains("BLOB") || ty_upper.contains("BYTEA") {
            if let CellValue::Text(s) = cell {
                if let Some(hex_part) = s.strip_prefix("\\x") {
                    return format!("X'{hex_part}'");
                }
            }
        }
    }

    cell.as_sql_literal()
}

fn cell_to_bson(cell: &CellValue) -> Bson {
    match cell {
        CellValue::Null => Bson::Null,
        CellValue::Bool(b) => Bson::Boolean(*b),
        CellValue::Int(i) => Bson::Int64(*i),
        CellValue::Float(f) => Bson::Double(*f),
        CellValue::Text(s) => Bson::String(s.clone()),
        CellValue::Json(j) => serde_json::from_str::<serde_json::Value>(j)
            .ok()
            .and_then(|v| mongodb::bson::to_bson(&v).ok())
            .unwrap_or_else(|| Bson::String(j.clone())),
        CellValue::Bytes(b) => Bson::String(hex::encode(b)),
    }
}

/// Topologically orders tables so parent tables referenced by foreign keys come before child tables.
fn topological_sort_tables(items: Vec<(DbObject, TableStructure)>) -> Vec<(DbObject, TableStructure)> {
    let n = items.len();
    if n <= 1 {
        return items;
    }

    let mut name_to_idx: HashMap<String, usize> = HashMap::with_capacity(n);
    for (idx, (obj, _)) in items.iter().enumerate() {
        name_to_idx.insert(obj.name.clone(), idx);
    }

    let mut indegree = vec![0usize; n];
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut seen_edges: HashSet<(usize, usize)> = HashSet::new();

    for (child_idx, (_, st)) in items.iter().enumerate() {
        for fk in &st.foreign_keys {
            if let Some(&parent_idx) = name_to_idx.get(&fk.target_table) {
                if parent_idx != child_idx && seen_edges.insert((parent_idx, child_idx)) {
                    children[parent_idx].push(child_idx);
                    indegree[child_idx] += 1;
                }
            }
        }
    }

    let mut queue: VecDeque<usize> = (0..n).filter(|&i| indegree[i] == 0).collect();
    let mut ordered_indices = Vec::with_capacity(n);
    let mut visited = vec![false; n];

    while ordered_indices.len() < n {
        let Some(u) = queue.pop_front() else {
            // Break any remaining FK cycle deterministically by picking lowest-indegree unvisited node.
            if let Some(next_idx) = (0..n)
                .filter(|&i| !visited[i])
                .min_by_key(|&i| indegree[i])
            {
                queue.push_back(next_idx);
                continue;
            }
            break;
        };
        if visited[u] {
            continue;
        }
        visited[u] = true;
        ordered_indices.push(u);
        for &v in &children[u] {
            indegree[v] = indegree[v].saturating_sub(1);
            if indegree[v] == 0 && !visited[v] {
                queue.push_back(v);
            }
        }
    }

    let mut opt_items: Vec<Option<(DbObject, TableStructure)>> =
        items.into_iter().map(Some).collect();
    let mut out = Vec::with_capacity(n);
    for idx in ordered_indices {
        if let Some(item) = opt_items[idx].take() {
            out.push(item);
        }
    }
    for rem in opt_items.into_iter().flatten() {
        out.push(rem);
    }
    out
}

async fn wipe_target_database<F>(
    target: &ConnectionConfig,
    total_objects: usize,
    on_progress: &mut F,
) -> Result<()>
where
    F: FnMut(MigrationProgress),
{
    on_progress(MigrationProgress {
        current_object: "Wiping target database...".to_string(),
        completed_objects: 0,
        total_objects,
        total_rows_migrated: 0,
        log_line: Some(format!(
            "Wiping target database '{}' ({}) before migration...",
            target.name,
            target.driver.display_name()
        )),
        finished: false,
        error: None,
    });

    match target.driver {
        DbDriver::Redis => {
            db::execute_query(target.clone(), "FLUSHDB".to_string(), false, None).await?;
            on_progress(MigrationProgress {
                current_object: "Wiping target database...".to_string(),
                completed_objects: 0,
                total_objects,
                total_rows_migrated: 0,
                log_line: Some("  Wiped target Redis database (FLUSHDB).".to_string()),
                finished: false,
                error: None,
            });
            return Ok(());
        }
        DbDriver::Postgres | DbDriver::CockroachDb => {
            let existing = db::list_objects(target.clone()).await?;
            let views: Vec<&DbObject> = existing
                .iter()
                .filter(|o| o.kind.eq_ignore_ascii_case("view"))
                .collect();
            let tables: Vec<&DbObject> = existing
                .iter()
                .filter(|o| !o.kind.eq_ignore_ascii_case("view"))
                .collect();

            if !views.is_empty() || !tables.is_empty() {
                let mut drop_sql = String::new();
                for v in &views {
                    let q = qualified_target_table(target.driver, v.schema.as_deref(), &v.name);
                    drop_sql.push_str(&format!("DROP VIEW IF EXISTS {q} CASCADE;\n"));
                }
                for t in &tables {
                    let q = qualified_target_table(target.driver, t.schema.as_deref(), &t.name);
                    drop_sql.push_str(&format!("DROP TABLE IF EXISTS {q} CASCADE;\n"));
                }
                db::execute_query(target.clone(), drop_sql, false, None).await?;
            }

            // Clean up any leftover standalone sequences and user-defined enum/domain/composite types
            let seq_res = db::execute_query(
                target.clone(),
                "SELECT n.nspname, c.relname
                 FROM pg_class c
                 JOIN pg_namespace n ON n.oid = c.relnamespace
                 WHERE c.relkind = 'S'
                   AND n.nspname NOT IN ('pg_catalog', 'information_schema', 'pg_toast')
                   AND NOT EXISTS (
                       SELECT 1 FROM pg_depend d
                       WHERE d.objid = c.oid AND d.deptype = 'e'
                   )"
                .to_string(),
                true,
                Some(500),
            )
            .await;

            let mut dropped_seqs = 0usize;
            if let Ok(sr) = seq_res {
                if !sr.rows.is_empty() {
                    let mut seq_sql = String::new();
                    for row in &sr.rows {
                        if row.len() >= 2 {
                            let s = row[0].display();
                            let n = row[1].display();
                            let q = qualified_target_table(target.driver, Some(&s), &n);
                            seq_sql.push_str(&format!("DROP SEQUENCE IF EXISTS {q} CASCADE;\n"));
                            dropped_seqs += 1;
                        }
                    }
                    if !seq_sql.is_empty() {
                        let _ = db::execute_query(target.clone(), seq_sql, false, None).await;
                    }
                }
            }

            let type_res = db::execute_query(
                target.clone(),
                "SELECT n.nspname, t.typname
                 FROM pg_type t
                 JOIN pg_namespace n ON n.oid = t.typnamespace
                 WHERE t.typtype IN ('e', 'd', 'c')
                   AND n.nspname NOT IN ('pg_catalog', 'information_schema', 'pg_toast')
                   AND NOT EXISTS (
                       SELECT 1 FROM pg_depend d
                       WHERE d.objid = t.oid AND d.deptype = 'e'
                   )"
                .to_string(),
                true,
                Some(500),
            )
            .await;

            let mut dropped_types = 0usize;
            if let Ok(tr) = type_res {
                if !tr.rows.is_empty() {
                    let mut type_sql = String::new();
                    for row in &tr.rows {
                        if row.len() >= 2 {
                            let s = row[0].display();
                            let n = row[1].display();
                            let q = qualified_target_table(target.driver, Some(&s), &n);
                            type_sql.push_str(&format!("DROP TYPE IF EXISTS {q} CASCADE;\n"));
                            dropped_types += 1;
                        }
                    }
                    if !type_sql.is_empty() {
                        let _ = db::execute_query(target.clone(), type_sql, false, None).await;
                    }
                }
            }

            let summary = if tables.is_empty() && views.is_empty() && dropped_seqs == 0 && dropped_types == 0 {
                "  Target database is already clean (0 existing objects).".to_string()
            } else {
                format!(
                    "  Wiped target DB: dropped {} table(s), {} view(s), {} sequence(s), {} custom type(s).",
                    tables.len(),
                    views.len(),
                    dropped_seqs,
                    dropped_types
                )
            };
            on_progress(MigrationProgress {
                current_object: "Wiping target database...".to_string(),
                completed_objects: 0,
                total_objects,
                total_rows_migrated: 0,
                log_line: Some(summary),
                finished: false,
                error: None,
            });
            return Ok(());
        }
        DbDriver::Sqlite => {
            let existing = db::list_objects(target.clone()).await?;
            if existing.is_empty() {
                on_progress(MigrationProgress {
                    current_object: "Wiping target database...".to_string(),
                    completed_objects: 0,
                    total_objects,
                    total_rows_migrated: 0,
                    log_line: Some("  Target SQLite database is already clean (0 objects).".to_string()),
                    finished: false,
                    error: None,
                });
                return Ok(());
            }
            let mut drop_sql = String::from("PRAGMA foreign_keys = OFF;\n");
            let mut v_count = 0usize;
            let mut t_count = 0usize;
            for o in &existing {
                let q = quote_ident(&o.name);
                if o.kind.eq_ignore_ascii_case("view") {
                    drop_sql.push_str(&format!("DROP VIEW IF EXISTS {q};\n"));
                    v_count += 1;
                } else {
                    drop_sql.push_str(&format!("DROP TABLE IF EXISTS {q};\n"));
                    t_count += 1;
                }
            }
            drop_sql.push_str("PRAGMA foreign_keys = ON;\n");
            db::execute_query(target.clone(), drop_sql, false, None).await?;
            on_progress(MigrationProgress {
                current_object: "Wiping target database...".to_string(),
                completed_objects: 0,
                total_objects,
                total_rows_migrated: 0,
                log_line: Some(format!(
                    "  Wiped target SQLite DB: dropped {t_count} table(s), {v_count} view(s)."
                )),
                finished: false,
                error: None,
            });
            return Ok(());
        }
        DbDriver::MySql | DbDriver::MariaDb => {
            let existing = db::list_objects(target.clone()).await?;
            if existing.is_empty() {
                on_progress(MigrationProgress {
                    current_object: "Wiping target database...".to_string(),
                    completed_objects: 0,
                    total_objects,
                    total_rows_migrated: 0,
                    log_line: Some("  Target database is already clean (0 objects).".to_string()),
                    finished: false,
                    error: None,
                });
                return Ok(());
            }
            let _ = db::execute_query(target.clone(), "SET FOREIGN_KEY_CHECKS = 0;".into(), false, None).await;
            let mut count = 0usize;
            for o in existing.iter().filter(|o| o.kind.eq_ignore_ascii_case("view")) {
                db::drop_object(target.clone(), o.clone()).await?;
                count += 1;
            }
            for o in existing.iter().filter(|o| !o.kind.eq_ignore_ascii_case("view")) {
                db::drop_object(target.clone(), o.clone()).await?;
                count += 1;
            }
            let _ = db::execute_query(target.clone(), "SET FOREIGN_KEY_CHECKS = 1;".into(), false, None).await;
            on_progress(MigrationProgress {
                current_object: "Wiping target database...".to_string(),
                completed_objects: 0,
                total_objects,
                total_rows_migrated: 0,
                log_line: Some(format!("  Wiped target DB: dropped {count} object(s).")),
                finished: false,
                error: None,
            });
            return Ok(());
        }
        _ => {
            let existing = db::list_objects(target.clone()).await?;
            let count = existing.len();
            for o in existing.iter().filter(|o| o.kind.eq_ignore_ascii_case("view")) {
                db::drop_object(target.clone(), o.clone()).await?;
            }
            for o in existing.iter().filter(|o| !o.kind.eq_ignore_ascii_case("view")) {
                db::drop_object(target.clone(), o.clone()).await?;
            }
            on_progress(MigrationProgress {
                current_object: "Wiping target database...".to_string(),
                completed_objects: 0,
                total_objects,
                total_rows_migrated: 0,
                log_line: Some(if count == 0 {
                    "  Target database is already clean (0 objects).".to_string()
                } else {
                    format!("  Wiped target DB: dropped {count} object(s).")
                }),
                finished: false,
                error: None,
            });
            return Ok(());
        }
    }
}

pub async fn run_migration<F>(
    source: ConnectionConfig,
    target: ConnectionConfig,
    objects: Vec<DbObject>,
    options: MigrationOptions,
    mut on_progress: F,
) -> Result<u64>
where
    F: FnMut(MigrationProgress),
{
    if target.read_only {
        bail!("Target connection '{}' is marked Read-Only", target.name);
    }
    if objects.is_empty() {
        bail!("Select at least one table/collection/key to migrate");
    }

    let total_selected = objects.len();

    if options.wipe_target {
        wipe_target_database(&target, total_selected, &mut on_progress).await?;
    }

    let mut migratable_objs = Vec::with_capacity(objects.len());
    for obj in objects {
        if obj.kind.eq_ignore_ascii_case("view") {
            on_progress(MigrationProgress {
                current_object: obj.name.clone(),
                completed_objects: 0,
                total_objects: total_selected,
                total_rows_migrated: 0,
                log_line: Some(format!(
                    "Skipping view '{}' (views are not migrated as base tables).",
                    obj.name
                )),
                finished: false,
                error: None,
            });
        } else {
            migratable_objs.push(obj);
        }
    }

    if migratable_objs.is_empty() {
        on_progress(MigrationProgress {
            current_object: String::new(),
            completed_objects: total_selected,
            total_objects: total_selected,
            total_rows_migrated: 0,
            log_line: Some("No base tables/collections/keys to migrate.".to_string()),
            finished: true,
            error: None,
        });
        return Ok(0);
    }

    let total_objects = migratable_objs.len();
    let mut total_rows: u64 = 0;

    // Redis -> Redis direct key migration
    if source.driver == DbDriver::Redis && target.driver == DbDriver::Redis {
        for (idx, obj) in migratable_objs.into_iter().enumerate() {
            on_progress(MigrationProgress {
                current_object: obj.name.clone(),
                completed_objects: idx,
                total_objects,
                total_rows_migrated: total_rows,
                log_line: Some(format!(
                    "Migrating key {} ({}/{})...",
                    obj.name,
                    idx + 1,
                    total_objects
                )),
                finished: false,
                error: None,
            });
            let res = db::fetch_rows(source.clone(), obj.clone(), None, None, 1000, 0).await?;
            if obj.kind == "string" {
                if let Some(row) = res.rows.first() {
                    if let Some(val) = row.get(3) {
                        let cmd = format!(
                            "SET \"{}\" \"{}\"",
                            obj.name,
                            val.display().replace('"', "\\\"")
                        );
                        db::execute_query(target.clone(), cmd, false, None).await?;
                        total_rows += 1;
                    }
                }
            } else if obj.kind == "hash" {
                for row in &res.rows {
                    if row.len() >= 2 {
                        let cmd = format!(
                            "HSET \"{}\" \"{}\" \"{}\"",
                            obj.name,
                            row[0].display().replace('"', "\\\""),
                            row[1].display().replace('"', "\\\"")
                        );
                        db::execute_query(target.clone(), cmd, false, None).await?;
                        total_rows += 1;
                    }
                }
            } else if obj.kind == "list" {
                for row in &res.rows {
                    if row.len() >= 2 {
                        let cmd = format!(
                            "RPUSH \"{}\" \"{}\"",
                            obj.name,
                            row[1].display().replace('"', "\\\"")
                        );
                        db::execute_query(target.clone(), cmd, false, None).await?;
                        total_rows += 1;
                    }
                }
            } else if obj.kind == "set" {
                for row in &res.rows {
                    if let Some(m) = row.first() {
                        let cmd = format!(
                            "SADD \"{}\" \"{}\"",
                            obj.name,
                            m.display().replace('"', "\\\"")
                        );
                        db::execute_query(target.clone(), cmd, false, None).await?;
                        total_rows += 1;
                    }
                }
            }
        }
        on_progress(MigrationProgress {
            current_object: String::new(),
            completed_objects: total_objects,
            total_objects,
            total_rows_migrated: total_rows,
            log_line: Some(format!(
                "Migration finished: {total_objects} object(s), {total_rows} row(s) transferred."
            )),
            finished: true,
            error: None,
        });
        return Ok(total_rows);
    }

    // Inspect all objects up front so we can topologically sort parent tables before child tables
    on_progress(MigrationProgress {
        current_object: "Inspecting source schemas...".to_string(),
        completed_objects: 0,
        total_objects,
        total_rows_migrated: 0,
        log_line: Some(format!(
            "Analyzing schemas and foreign-key dependencies for {total_objects} object(s)..."
        )),
        finished: false,
        error: None,
    });

    let mut described = Vec::with_capacity(total_objects);
    for obj in migratable_objs {
        let structure = db::describe_object(source.clone(), obj.clone()).await?;
        described.push((obj, structure));
    }
    let ordered = topological_sort_tables(described);

    let batch = options.batch_size.max(25);
    let mut created_schemas: HashSet<String> = HashSet::new();
    let migrated_table_names: HashSet<String> =
        ordered.iter().map(|(o, _)| o.name.clone()).collect();

    for (idx, (obj, structure)) in ordered.iter().enumerate() {
        on_progress(MigrationProgress {
            current_object: obj.name.clone(),
            completed_objects: idx,
            total_objects,
            total_rows_migrated: total_rows,
            log_line: Some(format!(
                "Migrating {} ({}/{})...",
                obj.name,
                idx + 1,
                total_objects
            )),
            finished: false,
            error: None,
        });

        let target_schema = normalize_target_schema(target.driver, obj.schema.as_deref());
        if let Some(ref s) = target_schema {
            if matches!(target.driver, DbDriver::Postgres | DbDriver::CockroachDb)
                && s != "public"
                && created_schemas.insert(s.clone())
            {
                let schema_ddl =
                    format!("CREATE SCHEMA IF NOT EXISTS {};", quote_ident_for(target.driver, s));
                db::execute_query(target.clone(), schema_ddl, false, None).await?;
            }
        }

        if options.create_tables && target.driver.is_sql() && !structure.columns.is_empty() {
            let ddl = build_create_table_sql(
                source.driver,
                target.driver,
                target_schema.as_deref(),
                &obj.name,
                &structure.columns,
            );
            db::execute_query(target.clone(), ddl, false, None).await?;
        }

        if !options.wipe_target && options.truncate_target {
            let full_target =
                qualified_target_table(target.driver, target_schema.as_deref(), &obj.name);
            if matches!(target.driver, DbDriver::Postgres | DbDriver::CockroachDb) {
                let sql = format!("TRUNCATE TABLE {full_target} CASCADE;");
                let _ = db::execute_query(target.clone(), sql, false, None).await;
            } else if target.driver == DbDriver::Sqlite {
                let sql = format!("DELETE FROM {full_target};");
                let _ = db::execute_query(target.clone(), sql, false, None).await;
            } else if matches!(target.driver, DbDriver::MySql | DbDriver::MariaDb) {
                let sql = format!("TRUNCATE TABLE {full_target};");
                let _ = db::execute_query(target.clone(), sql, false, None).await;
            } else if target.driver == DbDriver::MongoDb {
                let cmd = format!("db.{}.deleteMany({{}})", obj.name);
                let _ = db::execute_query(target.clone(), cmd, false, None).await;
            }
        }

        if !options.migrate_data {
            continue;
        }

        let order_by: Option<String> = if source.driver.is_sql() {
            let pk_cols: Vec<String> = structure
                .columns
                .iter()
                .filter(|c| c.is_primary_key)
                .map(|c| format!("{} ASC", quote_ident_for(source.driver, &c.name)))
                .collect();
            if pk_cols.is_empty() {
                None
            } else {
                Some(pk_cols.join(", "))
            }
        } else {
            None
        };

        let col_type_map: HashMap<&str, &str> = structure
            .columns
            .iter()
            .map(|c| (c.name.as_str(), c.data_type.as_str()))
            .collect();

        let mut offset = 0usize;
        let mut obj_rows: u64 = 0;

        loop {
            let chunk = db::fetch_rows(
                source.clone(),
                obj.clone(),
                None,
                order_by.as_deref().map(|s| s.to_string()),
                batch,
                offset,
            )
            .await?;

            if chunk.rows.is_empty() || chunk.columns.is_empty() {
                break;
            }

            let count_in_chunk = chunk.rows.len();

            match target.driver {
                DbDriver::MongoDb => {
                    let docs: Vec<Document> = chunk
                        .rows
                        .iter()
                        .map(|row| {
                            let mut doc = Document::new();
                            for (c_idx, col_name) in chunk.columns.iter().enumerate() {
                                if let Some(val) = row.get(c_idx) {
                                    if col_name == "_id" {
                                        if let CellValue::Text(s) = val {
                                            if let Ok(oid) =
                                                mongodb::bson::oid::ObjectId::parse_str(s)
                                            {
                                                doc.insert("_id", oid);
                                                continue;
                                            }
                                        }
                                    }
                                    doc.insert(col_name, cell_to_bson(val));
                                }
                            }
                            doc
                        })
                        .collect();

                    let target_cfg = target.clone();
                    let coll_name = obj.name.clone();
                    db::run_on_tokio(async move {
                        let uri = if target_cfg.host.starts_with("mongodb") {
                            target_cfg.host.clone()
                        } else if !target_cfg.username.is_empty() {
                            format!(
                                "mongodb://{}:{}@{}:{}/{}?authSource=admin",
                                target_cfg.username,
                                target_cfg.password,
                                target_cfg.host,
                                target_cfg.port,
                                target_cfg.database
                            )
                        } else {
                            format!(
                                "mongodb://{}:{}/{}",
                                target_cfg.host, target_cfg.port, target_cfg.database
                            )
                        };
                        let client = mongodb::Client::with_uri_str(&uri).await?;
                        let db = client.database(&target_cfg.database);
                        db.collection::<Document>(&coll_name)
                            .insert_many(docs)
                            .await?;
                        Ok(())
                    })
                    .await?;
                }
                DbDriver::Redis => {
                    for (r_idx, row) in chunk.rows.iter().enumerate() {
                        let mut map = serde_json::Map::new();
                        for (c_idx, col_name) in chunk.columns.iter().enumerate() {
                            if let Some(cell) = row.get(c_idx) {
                                map.insert(col_name.clone(), json!(cell.display()));
                            }
                        }
                        let key = format!("{}:{}", obj.name, offset + r_idx);
                        let payload = serde_json::to_string(&map)?.replace('"', "\\\"");
                        let cmd = format!("SET \"{key}\" \"{payload}\"");
                        db::execute_query(target.clone(), cmd, false, None).await?;
                    }
                }
                DbDriver::DynamoDb => {
                    for row in &chunk.rows {
                        db::dynamodb::put_item_row(&target, &obj.name, &chunk.columns, row).await?;
                    }
                }
                _ => {
                    let cols_quoted: Vec<String> = chunk
                        .columns
                        .iter()
                        .map(|c| quote_ident_for(target.driver, c))
                        .collect();
                    let mut values_sql = Vec::with_capacity(count_in_chunk);
                    for row in &chunk.rows {
                        let vals: Vec<String> = row
                            .iter()
                            .enumerate()
                            .map(|(c_idx, cell)| {
                                let col_ty = chunk
                                    .columns
                                    .get(c_idx)
                                    .and_then(|name| col_type_map.get(name.as_str()).copied());
                                format_cell_for_sql(cell, col_ty, target.driver)
                            })
                            .collect();
                        values_sql.push(format!("({})", vals.join(", ")));
                    }
                    let full_target = qualified_target_table(
                        target.driver,
                        target_schema.as_deref(),
                        &obj.name,
                    );
                    let insert_sql = format!(
                        "INSERT INTO {} ({}) VALUES\n{};",
                        full_target,
                        cols_quoted.join(", "),
                        values_sql.join(",\n")
                    );
                    db::execute_query(target.clone(), insert_sql, false, None).await?;
                }
            }

            obj_rows += count_in_chunk as u64;
            total_rows += count_in_chunk as u64;
            offset += count_in_chunk;

            on_progress(MigrationProgress {
                current_object: obj.name.clone(),
                completed_objects: idx,
                total_objects,
                total_rows_migrated: total_rows,
                log_line: Some(format!("  {} -> migrated {} rows so far", obj.name, obj_rows)),
                finished: false,
                error: None,
            });

            if count_in_chunk < batch || source.driver == DbDriver::Redis {
                break;
            }
        }
    }

    // Post-load phase: indexes, foreign keys, and Postgres sequence synchronization
    if options.create_tables && target.driver.is_sql() {
        let mut applied_fks = 0usize;
        let mut applied_indexes = 0usize;

        for (obj, structure) in &ordered {
            let target_schema = normalize_target_schema(target.driver, obj.schema.as_deref());
            let full_target =
                qualified_target_table(target.driver, target_schema.as_deref(), &obj.name);

            // Recreate non-PK indexes when source & target share SQL syntax
            if source.driver == target.driver {
                for idx_info in &structure.indexes {
                    if idx_info.name.ends_with("_pkey")
                        || idx_info.name.starts_with("sqlite_autoindex_")
                    {
                        continue;
                    }
                    let unique_kw = if idx_info.is_unique { "UNIQUE " } else { "" };
                    let idx_sql = format!(
                        "CREATE {unique_kw}INDEX IF NOT EXISTS {} ON {} ({});",
                        quote_ident_for(target.driver, &idx_info.name),
                        full_target,
                        idx_info.columns
                    );
                    if db::execute_query(target.clone(), idx_sql, false, None)
                        .await
                        .is_ok()
                    {
                        applied_indexes += 1;
                    }
                }
            }

            // Recreate foreign keys referencing migrated tables (grouped by constraint_name for composite FKs)
            let mut fk_groups: HashMap<&str, Vec<&crate::models::ForeignKeyInfo>> = HashMap::new();
            for fk in &structure.foreign_keys {
                fk_groups
                    .entry(fk.constraint_name.as_str())
                    .or_default()
                    .push(fk);
            }
            for (cname, fks) in fk_groups {
                let Some(first) = fks.first() else {
                    continue;
                };
                if !migrated_table_names.contains(&first.target_table) {
                    continue;
                }
                if matches!(target.driver, DbDriver::Postgres | DbDriver::CockroachDb) {
                    let local_cols: Vec<String> = fks
                        .iter()
                        .map(|f| quote_ident_for(target.driver, &f.column_name))
                        .collect();
                    let ref_cols: Vec<String> = fks
                        .iter()
                        .map(|f| quote_ident_for(target.driver, &f.target_column))
                        .collect();
                    let ref_schema = normalize_target_schema(
                        target.driver,
                        first.target_schema.as_deref(),
                    );
                    let ref_tbl = qualified_target_table(
                        target.driver,
                        ref_schema.as_deref(),
                        &first.target_table,
                    );
                    let fk_sql = format!(
                        "ALTER TABLE {} ADD CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {} ({});",
                        full_target,
                        quote_ident_for(target.driver, cname),
                        local_cols.join(", "),
                        ref_tbl,
                        ref_cols.join(", ")
                    );
                    if db::execute_query(target.clone(), fk_sql, false, None)
                        .await
                        .is_ok()
                    {
                        applied_fks += 1;
                    }
                }
            }

            // Reset PostgreSQL identity sequences to MAX(pk_col)
            if matches!(target.driver, DbDriver::Postgres | DbDriver::CockroachDb) {
                for col in &structure.columns {
                    let ty = map_type_to_postgres(&col.data_type);
                    if is_identity_like_pk(source.driver, col, ty) {
                        let col_q = quote_ident(&col.name);
                        let schema_prefix = target_schema
                            .as_deref()
                            .map(|s| format!("{}.", quote_ident(s)))
                            .unwrap_or_default();
                        let tbl_reg = format!("{schema_prefix}{}", quote_ident(&obj.name))
                            .replace('\'', "''");
                        let col_lit = col.name.replace('\'', "''");
                        let reset_sql = format!(
                            "SELECT setval(pg_get_serial_sequence('{tbl_reg}', '{col_lit}'), COALESCE((SELECT MAX({col_q}) FROM {full_target}), 1), EXISTS(SELECT 1 FROM {full_target}));"
                        );
                        let _ = db::execute_query(target.clone(), reset_sql, false, None).await;
                    }
                }
            }
        }

        if applied_indexes > 0 || applied_fks > 0 {
            on_progress(MigrationProgress {
                current_object: "Finalizing constraints...".to_string(),
                completed_objects: total_objects,
                total_objects,
                total_rows_migrated: total_rows,
                log_line: Some(format!(
                    "  Applied {applied_indexes} index(es) and {applied_fks} foreign key constraint(s)."
                )),
                finished: false,
                error: None,
            });
        }
    }

    on_progress(MigrationProgress {
        current_object: String::new(),
        completed_objects: total_objects,
        total_objects,
        total_rows_migrated: total_rows,
        log_line: Some(format!(
            "Migration finished: {total_objects} object(s), {total_rows} row(s) transferred."
        )),
        finished: true,
        error: None,
    });

    Ok(total_rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ConnectionConfig, DbDriver};

    #[tokio::test]
    async fn migrate_sqlite_to_sqlite_with_schema_and_data() {
        let src_path = std::env::temp_dir().join(format!("mig_src_{}.db", uuid::Uuid::new_v4()));
        let dst_path = std::env::temp_dir().join(format!("mig_dst_{}.db", uuid::Uuid::new_v4()));

        let mut src = ConnectionConfig::new(DbDriver::Sqlite);
        src.database = src_path.to_string_lossy().to_string();
        let mut dst = ConnectionConfig::new(DbDriver::Sqlite);
        dst.database = dst_path.to_string_lossy().to_string();

        // Pre-seed target with an old stale table to verify wipe_target clears it first
        db::sqlite::execute_query(
            &dst,
            "CREATE TABLE stale_old_table (id INTEGER PRIMARY KEY); INSERT INTO stale_old_table VALUES (99);",
            false,
            None,
        )
        .await
        .unwrap();

        db::sqlite::execute_query(
            &src,
            "CREATE TABLE items (id INTEGER PRIMARY KEY, title TEXT NOT NULL);
             CREATE TABLE empty_table (id INTEGER PRIMARY KEY, note TEXT);
             INSERT INTO items (id, title) VALUES (1, 'First'), (2, 'Second'), (3, 'Third');",
            false,
            None,
        )
        .await
        .unwrap();

        let objs = db::sqlite::list_objects(&src).await.unwrap();
        let mut logs = Vec::new();
        let total = run_migration(src, dst.clone(), objs, MigrationOptions::default(), |p| {
            if let Some(l) = p.log_line {
                logs.push(l);
            }
        })
        .await
        .unwrap();
        assert_eq!(total, 3);
        assert!(logs.iter().any(|l| l.contains("Wiping target database")));
        assert!(logs.iter().any(|l| l.contains("Wiped target SQLite DB")));

        // Verify stale table was wiped
        let dst_objs = db::sqlite::list_objects(&dst).await.unwrap();
        assert!(!dst_objs.iter().any(|o| o.name == "stale_old_table"));
        assert!(dst_objs.iter().any(|o| o.name == "empty_table"));

        let dst_rows = db::sqlite::execute_query(&dst, "SELECT id, title FROM items ORDER BY id", true, None)
            .await
            .unwrap();
        assert_eq!(dst_rows.rows.len(), 3);
        assert_eq!(dst_rows.rows[2][1].display(), "Third");

        let _ = std::fs::remove_file(src_path);
        let _ = std::fs::remove_file(dst_path);
    }

    #[tokio::test]
    #[ignore = "requires local PostgreSQL on 127.0.0.1:5432"]
    async fn migrate_live_postgres_collectox_and_edge_cases() {
        let mut admin = ConnectionConfig::new(DbDriver::Postgres);
        admin.host = "127.0.0.1".into();
        admin.port = 5432;
        admin.username = "postgres".into();
        admin.database = "postgres".into();

        let _ = db::postgres::execute_query(&admin, "DROP DATABASE IF EXISTS rstablegui_mig_test WITH (FORCE);", false, None).await;
        db::postgres::execute_query(&admin, "CREATE DATABASE rstablegui_mig_test;", false, None)
            .await
            .unwrap();

        let mut dst = admin.clone();
        dst.database = "rstablegui_mig_test".into();

        // Pre-seed stale table, view, sequence, and enum type to verify wipe_target clears all of them
        db::postgres::execute_query(
            &dst,
            "CREATE TYPE old_status AS ENUM ('a', 'b');
             CREATE SEQUENCE old_seq;
             CREATE TABLE stale_tbl (id INT PRIMARY KEY, st old_status);
             INSERT INTO stale_tbl VALUES (1, 'a');
             CREATE VIEW stale_view AS SELECT * FROM stale_tbl;",
            false,
            None,
        )
        .await
        .unwrap();

        // 1. Migrate real 28-table 'collectox' DB (includes 0-row tables, 31 FKs, self-referential FK, jsonb, numeric, timestamptz)
        let mut src_collectox = admin.clone();
        src_collectox.database = "collectox".into();
        let objs = db::postgres::list_objects(&src_collectox).await.unwrap();
        let mut logs = Vec::new();
        let migrated_rows = run_migration(
            src_collectox.clone(),
            dst.clone(),
            objs,
            MigrationOptions::default(),
            |p| {
                if let Some(l) = p.log_line {
                    logs.push(l);
                }
            },
        )
        .await
        .unwrap();

        assert!(migrated_rows > 0, "expected rows migrated from collectox");
        assert!(logs.iter().any(|l| l.contains("Wiped target DB: dropped 1 table(s), 1 view(s), 1 sequence(s), 1 custom type(s)")));

        let dst_objs = db::postgres::list_objects(&dst).await.unwrap();
        assert!(!dst_objs.iter().any(|o| o.name == "stale_tbl" || o.name == "stale_view"));
        assert!(dst_objs.iter().any(|o| o.name == "addresses"));
        assert!(dst_objs.iter().any(|o| o.name == "order_items"));

        // 2. Test tricky edge-case types: 't', 'f', '00123', bytea, uuid, jsonb, array, empty table, view -> SQLite -> Postgres
        let _ = db::postgres::execute_query(&admin, "DROP DATABASE IF EXISTS rstablegui_edge_src WITH (FORCE);", false, None).await;
        db::postgres::execute_query(&admin, "CREATE DATABASE rstablegui_edge_src;", false, None)
            .await
            .unwrap();
        let mut edge_src = admin.clone();
        edge_src.database = "rstablegui_edge_src".into();
        db::postgres::execute_query(
            &edge_src,
            "CREATE TYPE mood AS ENUM ('happy', 'sad');
             CREATE TABLE edge_items (
                id SERIAL PRIMARY KEY,
                code TEXT NOT NULL,
                flag_str VARCHAR(5) NOT NULL,
                is_active BOOLEAN NOT NULL,
                payload JSONB,
                raw_bytes BYTEA,
                uid UUID,
                tags TEXT[],
                cur_mood mood
             );
             CREATE TABLE edge_empty (id INT PRIMARY KEY, note TEXT);
             CREATE VIEW edge_view AS SELECT id, code FROM edge_items;
             INSERT INTO edge_items (code, flag_str, is_active, payload, raw_bytes, uid, tags, cur_mood)
             VALUES ('00123', 't', true, '{\"ok\":true}', E'\\\\xDEADBEEF', '550e8400-e29b-41d4-a716-446655440000', ARRAY['x','y'], 'happy'),
                    ('00456', 'f', false, '{\"ok\":false}', E'\\\\xCAFE', '550e8400-e29b-41d4-a716-446655440001', ARRAY['z'], 'sad');",
            false,
            None,
        )
        .await
        .unwrap();

        let edge_objs = db::postgres::list_objects(&edge_src).await.unwrap();
        let edge_rows = run_migration(edge_src.clone(), dst.clone(), edge_objs, MigrationOptions::default(), |_| {})
            .await
            .unwrap();
        assert_eq!(edge_rows, 2);

        let check_edge = db::postgres::execute_query(
            &dst,
            "SELECT code, flag_str, is_active, encode(raw_bytes, 'hex') FROM edge_items ORDER BY id",
            true,
            None,
        )
        .await
        .unwrap();
        assert_eq!(check_edge.rows.len(), 2);
        assert_eq!(check_edge.rows[0][0].display(), "00123");
        assert_eq!(check_edge.rows[0][1].display(), "t");
        assert_eq!(check_edge.rows[0][2].display(), "true");
        assert_eq!(check_edge.rows[0][3].display(), "deadbeef");

        // Verify identity sequence was reset so a new insert without explicit id succeeds
        db::postgres::execute_query(
            &dst,
            "INSERT INTO edge_items (code, flag_str, is_active) VALUES ('00789', 't', true);",
            false,
            None,
        )
        .await
        .unwrap();

        // 3. Postgres -> SQLite -> Postgres roundtrip
        let sqlite_path = std::env::temp_dir().join(format!("pg_sq_rt_{}.db", uuid::Uuid::new_v4()));
        let mut sq = ConnectionConfig::new(DbDriver::Sqlite);
        sq.database = sqlite_path.to_string_lossy().to_string();
        let dst_objs2 = db::postgres::list_objects(&dst).await.unwrap();
        let sq_rows = run_migration(dst.clone(), sq.clone(), dst_objs2, MigrationOptions::default(), |_| {})
            .await
            .unwrap();
        assert_eq!(sq_rows, 3);

        let sq_objs = db::sqlite::list_objects(&sq).await.unwrap();
        let back_rows = run_migration(sq.clone(), dst.clone(), sq_objs, MigrationOptions::default(), |_| {})
            .await
            .unwrap();
        assert_eq!(back_rows, 3);

        let _ = std::fs::remove_file(sqlite_path);
        let _ = db::postgres::execute_query(&admin, "DROP DATABASE IF EXISTS rstablegui_mig_test WITH (FORCE);", false, None).await;
        let _ = db::postgres::execute_query(&admin, "DROP DATABASE IF EXISTS rstablegui_edge_src WITH (FORCE);", false, None).await;
    }
}
