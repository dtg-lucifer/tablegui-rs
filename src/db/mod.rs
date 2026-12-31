pub mod mongo;
pub mod postgres;
pub mod redis_db;
pub mod sqlite;

use crate::models::{CellValue, ConnectionConfig, DbDriver, DbObject, QueryResult, TableStructure};
use anyhow::Result;
use std::future::Future;
use std::sync::OnceLock;
use tokio::runtime::Runtime;

static TOKIO_RT: OnceLock<Runtime> = OnceLock::new();

pub fn rt() -> &'static Runtime {
    TOKIO_RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(4)
            .build()
            .expect("Failed to initialize Tokio runtime")
    })
}

/// Bridges a Tokio future to an async block that GPUI's executor can `.await` safely.
pub async fn run_on_tokio<F, T>(fut: F) -> Result<T>
where
    F: Future<Output = Result<T>> + Send + 'static,
    T: Send + 'static,
{
    let (tx, rx) = futures::channel::oneshot::channel();
    rt().spawn(async move {
        let res = fut.await;
        let _ = tx.send(res);
    });
    rx.await
        .map_err(|_| anyhow::anyhow!("Background database task was cancelled"))?
}

/// Checks if a SQL statement appears to mutate data or schema.
pub fn is_mutating_sql(sql: &str) -> bool {
    let stripped = strip_sql_comments(sql);
    let upper = stripped.trim_start().to_uppercase();
    if upper.is_empty() {
        return false;
    }
    let first_word = upper.split_whitespace().next().unwrap_or("");
    !matches!(
        first_word,
        "SELECT" | "SHOW" | "EXPLAIN" | "DESCRIBE" | "DESC" | "PRAGMA" | "WITH" | "VALUES"
    )
}

fn strip_sql_comments(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    for line in sql.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("--") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

pub async fn test_connection(config: ConnectionConfig) -> Result<String> {
    run_on_tokio(async move {
        match config.driver {
            DbDriver::Postgres => postgres::test_connection(&config).await,
            DbDriver::Sqlite => sqlite::test_connection(&config).await,
            DbDriver::MongoDb => mongo::test_connection(&config).await,
            DbDriver::Redis => redis_db::test_connection(&config).await,
        }
    })
    .await
}

pub async fn list_objects(config: ConnectionConfig) -> Result<Vec<DbObject>> {
    run_on_tokio(async move {
        match config.driver {
            DbDriver::Postgres => postgres::list_objects(&config).await,
            DbDriver::Sqlite => sqlite::list_objects(&config).await,
            DbDriver::MongoDb => mongo::list_objects(&config).await,
            DbDriver::Redis => redis_db::list_objects(&config).await,
        }
    })
    .await
}

pub async fn describe_object(config: ConnectionConfig, object: DbObject) -> Result<TableStructure> {
    run_on_tokio(async move {
        match config.driver {
            DbDriver::Postgres => postgres::describe_object(&config, &object).await,
            DbDriver::Sqlite => sqlite::describe_object(&config, &object).await,
            DbDriver::MongoDb => mongo::describe_object(&config, &object).await,
            DbDriver::Redis => redis_db::describe_object(&config, &object).await,
        }
    })
    .await
}

pub async fn fetch_linked_row(
    config: ConnectionConfig,
    target_schema: Option<String>,
    target_table: String,
    target_column: String,
    value: CellValue,
) -> Result<(TableStructure, QueryResult)> {
    let target_obj = DbObject {
        name: target_table,
        schema: target_schema,
        kind: "table".to_string(),
        row_estimate: None,
    };
    let structure = describe_object(config.clone(), target_obj.clone()).await?;
    let where_clause = if config.driver == DbDriver::MongoDb {
        format!("{{\"{}\": \"{}\"}}", target_column, value.display())
    } else if value.is_null() {
        format!("\"{}\" IS NULL", target_column.replace('"', "\"\""))
    } else {
        format!(
            "\"{}\" = {}",
            target_column.replace('"', "\"\""),
            value.as_sql_literal()
        )
    };
    let res = fetch_rows(config, target_obj, Some(where_clause), None, 1, 0).await?;
    Ok((structure, res))
}

pub async fn fetch_rows(
    config: ConnectionConfig,
    object: DbObject,
    where_clause: Option<String>,
    order_by: Option<String>,
    limit: usize,
    offset: usize,
) -> Result<QueryResult> {
    run_on_tokio(async move {
        match config.driver {
            DbDriver::Postgres => {
                postgres::fetch_rows(&config, &object, where_clause.as_deref(), order_by.as_deref(), limit, offset).await
            }
            DbDriver::Sqlite => {
                sqlite::fetch_rows(&config, &object, where_clause.as_deref(), order_by.as_deref(), limit, offset).await
            }
            DbDriver::MongoDb => {
                mongo::fetch_rows(&config, &object, where_clause.as_deref(), limit, offset).await
            }
            DbDriver::Redis => redis_db::fetch_rows(&config, &object).await,
        }
    })
    .await
}

pub async fn execute_query(
    config: ConnectionConfig,
    query: String,
    read_only_override: bool,
    max_rows: Option<usize>,
) -> Result<QueryResult> {
    let read_only = config.read_only || read_only_override;
    run_on_tokio(async move {
        match config.driver {
            DbDriver::Postgres => postgres::execute_query(&config, &query, read_only, max_rows).await,
            DbDriver::Sqlite => sqlite::execute_query(&config, &query, read_only, max_rows).await,
            DbDriver::MongoDb => mongo::execute_query(&config, &query, read_only, max_rows).await,
            DbDriver::Redis => redis_db::execute_query(&config, &query, read_only).await,
        }
    })
    .await
}

pub async fn update_cell(
    config: ConnectionConfig,
    object: DbObject,
    pk_col: String,
    pk_val: CellValue,
    target_col: String,
    new_val: Option<String>,
) -> Result<()> {
    if config.read_only {
        anyhow::bail!("Connection is marked read-only");
    }
    run_on_tokio(async move {
        match config.driver {
            DbDriver::Postgres => {
                postgres::update_cell(&config, &object, &pk_col, &pk_val, &target_col, new_val.as_deref()).await
            }
            DbDriver::Sqlite => {
                sqlite::update_cell(&config, &object, &pk_col, &pk_val, &target_col, new_val.as_deref()).await
            }
            DbDriver::MongoDb => {
                mongo::update_cell(&config, &object, &pk_col, &pk_val, &target_col, new_val.as_deref()).await
            }
            DbDriver::Redis => anyhow::bail!("Inline cell editing is not supported for Redis here; use the command editor"),
        }
    })
    .await
}

pub async fn delete_row(
    config: ConnectionConfig,
    object: DbObject,
    pk_col: String,
    pk_val: CellValue,
) -> Result<()> {
    if config.read_only {
        anyhow::bail!("Connection is marked read-only");
    }
    run_on_tokio(async move {
        match config.driver {
            DbDriver::Postgres => postgres::delete_row(&config, &object, &pk_col, &pk_val).await,
            DbDriver::Sqlite => sqlite::delete_row(&config, &object, &pk_col, &pk_val).await,
            DbDriver::MongoDb => mongo::delete_row(&config, &object, &pk_col, &pk_val).await,
            DbDriver::Redis => redis_db::delete_key(&config, &object.name).await,
        }
    })
    .await
}

pub async fn generate_seed_sql(
    config: ConnectionConfig,
    object: DbObject,
    structure: TableStructure,
    row_count: usize,
) -> Result<String> {
    match config.driver {
        DbDriver::Postgres => {
            run_on_tokio(async move {
                postgres::build_seed_sql(&config, &object, &structure, row_count).await
            })
            .await
        }
        DbDriver::Sqlite => {
            sqlite::build_seed_sql(&config, &object, &structure, row_count).await
        }
        _ => Ok(crate::codegen::generate_sample_seed_sql(&structure, row_count)),
    }
}

pub async fn truncate_object(config: ConnectionConfig, object: DbObject) -> Result<()> {
    if config.read_only {
        anyhow::bail!("Connection is marked read-only");
    }
    let quoted = format!("\"{}\"", object.name.replace('"', "\"\""));
    let query = match config.driver {
        DbDriver::Postgres => {
            let full = match &object.schema {
                Some(s) if !s.is_empty() => {
                    format!("\"{}\".{quoted}", s.replace('"', "\"\""))
                }
                _ => quoted,
            };
            format!("TRUNCATE TABLE {full};")
        }
        DbDriver::Sqlite => format!("DELETE FROM {quoted};"),
        DbDriver::MongoDb => format!("db.{}.deleteMany({{}})", object.name),
        DbDriver::Redis => format!("DEL \"{}\"", object.name.replace('"', "\\\"")),
    };
    execute_query(config, query, false, None).await.map(|_| ())
}

pub async fn drop_object(config: ConnectionConfig, object: DbObject) -> Result<()> {
    if config.read_only {
        anyhow::bail!("Connection is marked read-only");
    }
    let quoted = format!("\"{}\"", object.name.replace('"', "\"\""));
    let query = match config.driver {
        DbDriver::Postgres => {
            let full = match &object.schema {
                Some(s) if !s.is_empty() => {
                    format!("\"{}\".{quoted}", s.replace('"', "\"\""))
                }
                _ => quoted,
            };
            let kind = if object.kind.eq_ignore_ascii_case("view") {
                "VIEW"
            } else {
                "TABLE"
            };
            format!("DROP {kind} {full};")
        }
        DbDriver::Sqlite => {
            let kind = if object.kind.eq_ignore_ascii_case("view") {
                "VIEW"
            } else {
                "TABLE"
            };
            format!("DROP {kind} {quoted};")
        }
        DbDriver::MongoDb => serde_json::json!({ "drop": object.name }).to_string(),
        DbDriver::Redis => format!("DEL \"{}\"", object.name.replace('"', "\\\"")),
    };
    execute_query(config, query, false, None).await.map(|_| ())
}

pub fn format_connection_url(c: &ConnectionConfig) -> String {
    match c.driver {
        DbDriver::Sqlite => format!("sqlite://{}", c.database),
        DbDriver::Postgres => {
            let auth = if !c.username.is_empty() && !c.password.is_empty() {
                format!("{}:{}@", c.username, c.password)
            } else if !c.username.is_empty() {
                format!("{}@", c.username)
            } else {
                String::new()
            };
            let port = if c.port == 0 { 5432 } else { c.port };
            format!("postgres://{auth}{}:{port}/{}", c.host, c.database)
        }
        DbDriver::MongoDb => {
            if c.host.starts_with("mongodb") {
                c.host.clone()
            } else {
                let auth = if !c.username.is_empty() && !c.password.is_empty() {
                    format!("{}:{}@", c.username, c.password)
                } else {
                    String::new()
                };
                let port = if c.port == 0 { 27017 } else { c.port };
                format!("mongodb://{auth}{}:{port}/{}", c.host, c.database)
            }
        }
        DbDriver::Redis => {
            let auth = if !c.password.is_empty() {
                format!(":{}@", c.password)
            } else {
                String::new()
            };
            let port = if c.port == 0 { 6379 } else { c.port };
            format!("redis://{auth}{}:{port}/{}", c.host, c.database)
        }
    }
}

pub fn parse_connection_url(raw: &str) -> Result<ConnectionConfig> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        anyhow::bail!("Connection URL cannot be empty");
    }
    let parsed = url::Url::parse(trimmed)
        .map_err(|e| anyhow::anyhow!("Invalid connection URL: {e}"))?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    let driver = match scheme.as_str() {
        "postgres" | "postgresql" => DbDriver::Postgres,
        "sqlite" | "file" => DbDriver::Sqlite,
        "mongodb" | "mongodb+srv" => DbDriver::MongoDb,
        "redis" | "rediss" => DbDriver::Redis,
        other => anyhow::bail!("Unsupported URL scheme '{other}'. Use postgres://, sqlite://, mongodb://, or redis://"),
    };

    let mut cfg = ConnectionConfig::new(driver);
    if driver == DbDriver::Sqlite {
        let path = parsed.path().to_string();
        cfg.database = if path.is_empty() {
            ":memory:".to_string()
        } else {
            path
        };
        cfg.name = std::path::Path::new(&cfg.database)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("SQLite DB")
            .to_string();
        return Ok(cfg);
    }

    if scheme == "mongodb+srv" {
        cfg.host = trimmed.to_string();
    } else if let Some(host) = parsed.host_str() {
        cfg.host = host.to_string();
    }
    if let Some(port) = parsed.port() {
        cfg.port = port;
    }
    if !parsed.username().is_empty() {
        cfg.username = parsed.username().to_string();
    }
    if let Some(pw) = parsed.password() {
        cfg.password = pw.to_string();
    }
    let db_path = parsed.path().trim_start_matches('/');
    if !db_path.is_empty() {
        cfg.database = db_path.to_string();
    }
    cfg.name = format!(
        "{} ({})",
        if cfg.database.is_empty() {
            cfg.host.clone()
        } else {
            cfg.database.clone()
        },
        driver.display_name()
    );
    Ok(cfg)
}
