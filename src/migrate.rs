use crate::db;
use crate::models::{
    CellValue, ConnectionConfig, DbDriver, DbObject, TableColumnInfo,
};
use anyhow::{Result, bail};
use mongodb::bson::{Bson, Document};
use serde_json::json;

#[derive(Debug, Clone)]
pub struct MigrationOptions {
    pub create_tables: bool,
    pub truncate_target: bool,
    pub migrate_data: bool,
    pub batch_size: usize,
}

impl Default for MigrationOptions {
    fn default() -> Self {
        Self {
            create_tables: true,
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

fn map_type_to_postgres(sqlite_or_other: &str) -> &'static str {
    let u = sqlite_or_other.to_uppercase();
    if u.contains("INT") {
        "BIGINT"
    } else if u.contains("REAL") || u.contains("FLOAT") || u.contains("DOUBLE") {
        "DOUBLE PRECISION"
    } else if u.contains("NUMERIC") || u.contains("DECIMAL") {
        "NUMERIC"
    } else if u.contains("BOOL") {
        "BOOLEAN"
    } else if u.contains("BLOB") || u.contains("BYTEA") {
        "BYTEA"
    } else if u.contains("JSON") {
        "JSONB"
    } else if u.contains("TIMESTAMP") {
        "TIMESTAMPTZ"
    } else if u.contains("DATE") {
        "DATE"
    } else {
        "TEXT"
    }
}

fn map_type_to_sqlite(pg_or_other: &str) -> &'static str {
    let u = pg_or_other.to_uppercase();
    if u.contains("INT") || u.contains("SERIAL") || u.contains("BOOL") {
        "INTEGER"
    } else if u.contains("REAL")
        || u.contains("FLOAT")
        || u.contains("DOUBLE")
        || u.contains("NUMERIC")
        || u.contains("DECIMAL")
    {
        "REAL"
    } else if u.contains("BLOB") || u.contains("BYTEA") {
        "BLOB"
    } else {
        "TEXT"
    }
}

fn build_create_table_sql(
    target_driver: DbDriver,
    table_name: &str,
    columns: &[TableColumnInfo],
) -> String {
    let mut defs = Vec::with_capacity(columns.len() + 1);
    let mut pks = Vec::new();
    for col in columns {
        let ty = match target_driver {
            DbDriver::Postgres => map_type_to_postgres(&col.data_type),
            DbDriver::Sqlite => map_type_to_sqlite(&col.data_type),
            _ => "TEXT",
        };
        let null_sql = if col.nullable && !col.is_primary_key {
            ""
        } else {
            " NOT NULL"
        };
        defs.push(format!("  {} {}{}", quote_ident(&col.name), ty, null_sql));
        if col.is_primary_key {
            pks.push(quote_ident(&col.name));
        }
    }
    if !pks.is_empty() {
        defs.push(format!("  PRIMARY KEY ({})", pks.join(", ")));
    }
    format!(
        "CREATE TABLE IF NOT EXISTS {} (\n{}\n);",
        quote_ident(table_name),
        defs.join(",\n")
    )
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

    let total_objects = objects.len();
    let mut total_rows: u64 = 0;

    for (idx, obj) in objects.into_iter().enumerate() {
        on_progress(MigrationProgress {
            current_object: obj.name.clone(),
            completed_objects: idx,
            total_objects,
            total_rows_migrated: total_rows,
            log_line: Some(format!(
                "Inspecting {} ({}/{})...",
                obj.name,
                idx + 1,
                total_objects
            )),
            finished: false,
            error: None,
        });

        // Redis -> Redis migration
        if source.driver == DbDriver::Redis && target.driver == DbDriver::Redis {
            let res = db::fetch_rows(source.clone(), obj.clone(), None, None, 1000, 0).await?;
            if obj.kind == "string" {
                if let Some(row) = res.rows.first() {
                    if let Some(val) = row.get(3) {
                        let cmd = format!("SET \"{}\" \"{}\"", obj.name, val.display().replace('"', "\\\""));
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
            continue;
        }

        let structure = db::describe_object(source.clone(), obj.clone()).await?;
        let batch = options.batch_size.max(25);

        // Create target schema if target is SQL
        if options.create_tables && target.driver.is_sql() {
            if !structure.columns.is_empty() {
                let ddl = build_create_table_sql(target.driver, &obj.name, &structure.columns);
                db::execute_query(target.clone(), ddl, false, None).await?;
            }
        }

        if options.truncate_target {
            if target.driver == DbDriver::Postgres {
                let sql = format!("TRUNCATE TABLE {};", quote_ident(&obj.name));
                let _ = db::execute_query(target.clone(), sql, false, None).await;
            } else if target.driver == DbDriver::Sqlite {
                let sql = format!("DELETE FROM {};", quote_ident(&obj.name));
                let _ = db::execute_query(target.clone(), sql, false, None).await;
            } else if target.driver == DbDriver::MongoDb {
                let cmd = format!("db.{}.deleteMany({{}})", obj.name);
                let _ = db::execute_query(target.clone(), cmd, false, None).await;
            }
        }

        if !options.migrate_data {
            continue;
        }

        let mut offset = 0usize;
        let mut obj_rows: u64 = 0;

        loop {
            let chunk = db::fetch_rows(
                source.clone(),
                obj.clone(),
                None,
                None,
                batch,
                offset,
            )
            .await?;

            if chunk.rows.is_empty() {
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
                                            if let Ok(oid) = mongodb::bson::oid::ObjectId::parse_str(s) {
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
                    let cols_quoted: Vec<String> =
                        chunk.columns.iter().map(|c| quote_ident(c)).collect();
                    let mut values_sql = Vec::with_capacity(count_in_chunk);
                    for row in &chunk.rows {
                        let vals: Vec<String> =
                            row.iter().map(|cell| cell.as_sql_literal()).collect();
                        values_sql.push(format!("({})", vals.join(", ")));
                    }
                    let insert_sql = format!(
                        "INSERT INTO {} ({}) VALUES\n{};",
                        quote_ident(&obj.name),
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

        db::sqlite::execute_query(
            &src,
            "CREATE TABLE items (id INTEGER PRIMARY KEY, title TEXT NOT NULL);
             INSERT INTO items (id, title) VALUES (1, 'First'), (2, 'Second'), (3, 'Third');",
            false,
            None,
        )
        .await
        .unwrap();

        let objs = db::sqlite::list_objects(&src).await.unwrap();
        let total = run_migration(src, dst.clone(), objs, MigrationOptions::default(), |_| {})
            .await
            .unwrap();
        assert_eq!(total, 3);

        let dst_rows = db::sqlite::execute_query(&dst, "SELECT id, title FROM items ORDER BY id", true, None)
            .await
            .unwrap();
        assert_eq!(dst_rows.rows.len(), 3);
        assert_eq!(dst_rows.rows[2][1].display(), "Third");

        let _ = std::fs::remove_file(src_path);
        let _ = std::fs::remove_file(dst_path);
    }
}
