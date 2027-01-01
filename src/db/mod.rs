pub mod cassandra;
pub mod cloud_http;
pub mod dynamodb;
pub mod mongo;
pub mod mssql;
pub mod mysql;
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
            DbDriver::Postgres | DbDriver::CockroachDb => postgres::test_connection(&config).await,
            DbDriver::Sqlite => sqlite::test_connection(&config).await,
            DbDriver::MongoDb => mongo::test_connection(&config).await,
            DbDriver::Redis => redis_db::test_connection(&config).await,
            DbDriver::MySql | DbDriver::MariaDb => mysql::test_connection(&config).await,
            DbDriver::SqlServer => mssql::test_connection(&config).await,
            DbDriver::Cassandra => cassandra::test_connection(&config).await,
            DbDriver::DynamoDb => dynamodb::test_connection(&config).await,
            DbDriver::ClickHouse
            | DbDriver::DuckDb
            | DbDriver::Oracle
            | DbDriver::BigQuery
            | DbDriver::Snowflake => cloud_http::test_connection(&config).await,
        }
    })
    .await
}

async fn list_schemas_inner(config: &ConnectionConfig) -> Result<Vec<String>> {
    match config.driver {
        DbDriver::Postgres | DbDriver::CockroachDb => postgres::list_schemas(config).await,
        DbDriver::SqlServer => mssql::list_schemas(config).await,
        DbDriver::DuckDb | DbDriver::BigQuery | DbDriver::Snowflake => {
            cloud_http::list_schemas(config).await
        }
        _ => Ok(Vec::new()),
    }
}

async fn list_objects_inner(config: &ConnectionConfig) -> Result<Vec<DbObject>> {
    match config.driver {
        DbDriver::Postgres | DbDriver::CockroachDb => postgres::list_objects(config).await,
        DbDriver::Sqlite => sqlite::list_objects(config).await,
        DbDriver::MongoDb => mongo::list_objects(config).await,
        DbDriver::Redis => redis_db::list_objects(config).await,
        DbDriver::MySql | DbDriver::MariaDb => mysql::list_objects(config).await,
        DbDriver::SqlServer => mssql::list_objects(config).await,
        DbDriver::Cassandra => cassandra::list_objects(config).await,
        DbDriver::DynamoDb => dynamodb::list_objects(config).await,
        DbDriver::ClickHouse
        | DbDriver::DuckDb
        | DbDriver::Oracle
        | DbDriver::BigQuery
        | DbDriver::Snowflake => cloud_http::list_objects(config).await,
    }
}

/// Merge explicitly discovered schemas with schemas referenced by loaded objects,
/// keeping the engine's conventional default schema first and sorting the rest.
pub fn merge_schemas(
    driver: DbDriver,
    fetched_schemas: Vec<String>,
    objects: &[DbObject],
) -> Vec<String> {
    let mut set = std::collections::BTreeSet::new();
    for s in fetched_schemas {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            set.insert(trimmed.to_string());
        }
    }
    for obj in objects {
        if let Some(s) = &obj.schema {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                set.insert(trimmed.to_string());
            }
        }
    }
    let mut out = Vec::with_capacity(set.len());
    if let Some(def) = driver.default_schema() {
        if set.remove(def) {
            out.push(def.to_string());
        }
    }
    out.extend(set);
    out
}

async fn list_browser_objects_inner(config: &ConnectionConfig) -> Result<Vec<DbObject>> {
    match config.driver {
        DbDriver::Postgres | DbDriver::CockroachDb => postgres::list_all_objects(config).await,
        _ => list_objects_inner(config).await,
    }
}

pub async fn list_objects(config: ConnectionConfig) -> Result<Vec<DbObject>> {
    run_on_tokio(async move { list_objects_inner(&config).await }).await
}

pub async fn list_objects_and_schemas(
    config: ConnectionConfig,
) -> Result<(Vec<DbObject>, Vec<String>)> {
    run_on_tokio(async move {
        let objects = list_browser_objects_inner(&config).await?;
        let schemas = if config.driver.supports_schemas() {
            let fetched = list_schemas_inner(&config).await.unwrap_or_default();
            merge_schemas(config.driver, fetched, &objects)
        } else {
            Vec::new()
        };
        Ok((objects, schemas))
    })
    .await
}

pub async fn describe_object(config: ConnectionConfig, object: DbObject) -> Result<TableStructure> {
    run_on_tokio(async move {
        match config.driver {
            DbDriver::Postgres | DbDriver::CockroachDb => postgres::describe_object(&config, &object).await,
            DbDriver::Sqlite => sqlite::describe_object(&config, &object).await,
            DbDriver::MongoDb => mongo::describe_object(&config, &object).await,
            DbDriver::Redis => redis_db::describe_object(&config, &object).await,
            DbDriver::MySql | DbDriver::MariaDb => mysql::describe_object(&config, &object).await,
            DbDriver::SqlServer => mssql::describe_object(&config, &object).await,
            DbDriver::Cassandra => cassandra::describe_object(&config, &object).await,
            DbDriver::DynamoDb => dynamodb::describe_object(&config, &object).await,
            DbDriver::ClickHouse
            | DbDriver::DuckDb
            | DbDriver::Oracle
            | DbDriver::BigQuery
            | DbDriver::Snowflake => cloud_http::describe_object(&config, &object).await,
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
            DbDriver::Postgres | DbDriver::CockroachDb => {
                postgres::fetch_rows(&config, &object, where_clause.as_deref(), order_by.as_deref(), limit, offset).await
            }
            DbDriver::Sqlite => {
                sqlite::fetch_rows(&config, &object, where_clause.as_deref(), order_by.as_deref(), limit, offset).await
            }
            DbDriver::MongoDb => {
                mongo::fetch_rows(&config, &object, where_clause.as_deref(), limit, offset).await
            }
            DbDriver::Redis => redis_db::fetch_rows(&config, &object).await,
            DbDriver::MySql | DbDriver::MariaDb => {
                mysql::fetch_rows(&config, &object, where_clause.as_deref(), order_by.as_deref(), limit, offset).await
            }
            DbDriver::SqlServer => {
                mssql::fetch_rows(&config, &object, where_clause.as_deref(), order_by.as_deref(), limit, offset).await
            }
            DbDriver::Cassandra => {
                cassandra::fetch_rows(&config, &object, where_clause.as_deref(), limit).await
            }
            DbDriver::DynamoDb => {
                dynamodb::fetch_rows(&config, &object, where_clause.as_deref(), limit).await
            }
            DbDriver::ClickHouse
            | DbDriver::DuckDb
            | DbDriver::Oracle
            | DbDriver::BigQuery
            | DbDriver::Snowflake => {
                cloud_http::fetch_rows(&config, &object, where_clause.as_deref(), order_by.as_deref(), limit, offset).await
            }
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
        let variant = config.effective_driver_variant();
        if matches!(
            variant,
            "psql"
                | "sqlite3"
                | "mysql"
                | "mariadb"
                | "cockroach"
                | "clickhouse-client"
                | "sqlcmd"
                | "sqlplus"
                | "cqlsh"
                | "bq-cli"
                | "snowsql"
                | "mongosh"
                | "redis-cli"
        ) {
            return cloud_http::execute_query(&config, &query, read_only).await;
        }
        match config.driver {
            DbDriver::Postgres | DbDriver::CockroachDb => {
                postgres::execute_query(&config, &query, read_only, max_rows).await
            }
            DbDriver::Sqlite => sqlite::execute_query(&config, &query, read_only, max_rows).await,
            DbDriver::MongoDb => mongo::execute_query(&config, &query, read_only, max_rows).await,
            DbDriver::Redis => redis_db::execute_query(&config, &query, read_only).await,
            DbDriver::MySql | DbDriver::MariaDb => {
                mysql::execute_query(&config, &query, read_only, max_rows).await
            }
            DbDriver::SqlServer => mssql::execute_query(&config, &query, read_only, max_rows).await,
            DbDriver::Cassandra => {
                cassandra::execute_query(&config, &query, read_only, max_rows).await
            }
            DbDriver::DynamoDb => {
                dynamodb::execute_query(&config, &query, read_only, max_rows).await
            }
            DbDriver::ClickHouse
            | DbDriver::DuckDb
            | DbDriver::Oracle
            | DbDriver::BigQuery
            | DbDriver::Snowflake => cloud_http::execute_query(&config, &query, read_only).await,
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
            DbDriver::Postgres | DbDriver::CockroachDb => {
                postgres::update_cell(&config, &object, &pk_col, &pk_val, &target_col, new_val.as_deref()).await
            }
            DbDriver::Sqlite => {
                sqlite::update_cell(&config, &object, &pk_col, &pk_val, &target_col, new_val.as_deref()).await
            }
            DbDriver::MongoDb => {
                mongo::update_cell(&config, &object, &pk_col, &pk_val, &target_col, new_val.as_deref()).await
            }
            DbDriver::MySql | DbDriver::MariaDb => {
                mysql::update_cell(&config, &object, &pk_col, &pk_val, &target_col, new_val.as_deref()).await
            }
            DbDriver::SqlServer => {
                mssql::update_cell(&config, &object, &pk_col, &pk_val, &target_col, new_val.as_deref()).await
            }
            DbDriver::Cassandra => {
                cassandra::update_cell(&config, &object, &pk_col, &pk_val, &target_col, new_val.as_deref()).await
            }
            DbDriver::DynamoDb => {
                dynamodb::update_cell(&config, &object, &pk_col, &pk_val, &target_col, new_val.as_deref()).await
            }
            DbDriver::Redis => anyhow::bail!("Inline cell editing is not supported for Redis here; use the command editor"),
            _ => {
                let tbl = match (&config.driver, &object.schema) {
                    (DbDriver::Oracle, _) => format!("\"{}\"", object.name.replace('"', "\"\"")),
                    (_, Some(s)) if !s.is_empty() && s != "main" => format!(
                        "\"{}\".\"{}\"",
                        s.replace('"', "\"\""),
                        object.name.replace('"', "\"\"")
                    ),
                    _ => format!("\"{}\"", object.name.replace('"', "\"\"")),
                };
                let val_lit = new_val
                    .as_deref()
                    .map(|s| format!("'{}'", s.replace('\'', "''")))
                    .unwrap_or_else(|| "NULL".to_string());
                let sql = format!(
                    "UPDATE {tbl} SET \"{}\" = {} WHERE \"{}\" = {}",
                    target_col.replace('"', "\"\""),
                    val_lit,
                    pk_col.replace('"', "\"\""),
                    pk_val.as_sql_literal()
                );
                cloud_http::execute_query(&config, &sql, false).await.map(|_| ())
            }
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
            DbDriver::Postgres | DbDriver::CockroachDb => postgres::delete_row(&config, &object, &pk_col, &pk_val).await,
            DbDriver::Sqlite => sqlite::delete_row(&config, &object, &pk_col, &pk_val).await,
            DbDriver::MongoDb => mongo::delete_row(&config, &object, &pk_col, &pk_val).await,
            DbDriver::MySql | DbDriver::MariaDb => mysql::delete_row(&config, &object, &pk_col, &pk_val).await,
            DbDriver::SqlServer => mssql::delete_row(&config, &object, &pk_col, &pk_val).await,
            DbDriver::Cassandra => cassandra::delete_row(&config, &object, &pk_col, &pk_val).await,
            DbDriver::DynamoDb => dynamodb::delete_row(&config, &object, &pk_col, &pk_val).await,
            DbDriver::Redis => redis_db::delete_key(&config, &object.name).await,
            _ => {
                let tbl = match (&config.driver, &object.schema) {
                    (DbDriver::Oracle, _) => format!("\"{}\"", object.name.replace('"', "\"\"")),
                    (_, Some(s)) if !s.is_empty() && s != "main" => format!(
                        "\"{}\".\"{}\"",
                        s.replace('"', "\"\""),
                        object.name.replace('"', "\"\"")
                    ),
                    _ => format!("\"{}\"", object.name.replace('"', "\"\"")),
                };
                let sql = format!(
                    "DELETE FROM {tbl} WHERE \"{}\" = {}",
                    pk_col.replace('"', "\"\""),
                    pk_val.as_sql_literal()
                );
                cloud_http::execute_query(&config, &sql, false).await.map(|_| ())
            }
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
        DbDriver::Postgres
        | DbDriver::CockroachDb
        | DbDriver::ClickHouse
        | DbDriver::Snowflake
        | DbDriver::BigQuery => {
            let full = match &object.schema {
                Some(s) if !s.is_empty() => {
                    format!("\"{}\".{quoted}", s.replace('"', "\"\""))
                }
                _ => quoted,
            };
            format!("TRUNCATE TABLE {full};")
        }
        DbDriver::SqlServer => {
            let full = match &object.schema {
                Some(s) if !s.is_empty() => format!(
                    "[{}].[{}]",
                    s.replace(']', "]]"),
                    object.name.replace(']', "]]")
                ),
                _ => format!("[{}]", object.name.replace(']', "]]")),
            };
            format!("TRUNCATE TABLE {full};")
        }
        DbDriver::DuckDb => {
            let full = match &object.schema {
                Some(s) if !s.is_empty() && s != "main" => {
                    format!("\"{}\".{quoted}", s.replace('"', "\"\""))
                }
                _ => quoted,
            };
            format!("DELETE FROM {full};")
        }
        DbDriver::MySql | DbDriver::MariaDb => {
            let full = match &object.schema {
                Some(s) if !s.is_empty() => format!("`{}`.`{}`", s.replace('`', "``"), object.name.replace('`', "``")),
                _ => format!("`{}`", object.name.replace('`', "``")),
            };
            format!("TRUNCATE TABLE {full};")
        }
        DbDriver::MongoDb => format!("db.{}.deleteMany({{}})", object.name),
        DbDriver::Redis => format!("DEL \"{}\"", object.name.replace('"', "\\\"")),
        _ => format!("DELETE FROM {quoted};"),
    };
    execute_query(config, query, false, None).await.map(|_| ())
}

pub async fn drop_object(config: ConnectionConfig, object: DbObject) -> Result<()> {
    if config.read_only {
        anyhow::bail!("Connection is marked read-only");
    }
    let quoted = format!("\"{}\"", object.name.replace('"', "\"\""));
    let kind = if object.kind.eq_ignore_ascii_case("view") {
        "VIEW"
    } else {
        "TABLE"
    };
    let query = match config.driver {
        DbDriver::Postgres
        | DbDriver::CockroachDb
        | DbDriver::ClickHouse
        | DbDriver::DuckDb
        | DbDriver::Snowflake
        | DbDriver::BigQuery => {
            let full = match &object.schema {
                Some(s) if !s.is_empty() => {
                    format!("\"{}\".{quoted}", s.replace('"', "\"\""))
                }
                _ => quoted,
            };
            format!("DROP {kind} {full};")
        }
        DbDriver::SqlServer => {
            let full = match &object.schema {
                Some(s) if !s.is_empty() => format!(
                    "[{}].[{}]",
                    s.replace(']', "]]"),
                    object.name.replace(']', "]]")
                ),
                _ => format!("[{}]", object.name.replace(']', "]]")),
            };
            format!("DROP {kind} {full};")
        }
        DbDriver::MySql | DbDriver::MariaDb => {
            let full = match &object.schema {
                Some(s) if !s.is_empty() => format!("`{}`.`{}`", s.replace('`', "``"), object.name.replace('`', "``")),
                _ => format!("`{}`", object.name.replace('`', "``")),
            };
            format!("DROP {kind} {full};")
        }
        DbDriver::MongoDb => serde_json::json!({ "drop": object.name }).to_string(),
        DbDriver::Redis => format!("DEL \"{}\"", object.name.replace('"', "\\\"")),
        _ => format!("DROP {kind} {quoted};"),
    };
    execute_query(config, query, false, None).await.map(|_| ())
}

pub fn format_cli_command(c: &ConnectionConfig) -> String {
    let port = if c.port == 0 {
        c.driver.default_port()
    } else {
        c.port
    };
    match c.driver {
        DbDriver::Postgres | DbDriver::CockroachDb => {
            format!("psql \"{}\"", format_connection_url(c))
        }
        DbDriver::Sqlite => format!("sqlite3 \"{}\"", c.database),
        DbDriver::DuckDb => format!("duckdb \"{}\"", c.database),
        DbDriver::MySql | DbDriver::MariaDb => {
            let bin = if c.driver == DbDriver::MariaDb {
                "mariadb"
            } else {
                "mysql"
            };
            format!(
                "{bin} -h {} -P {} -u {} -p {}",
                c.host, port, c.username, c.database
            )
        }
        DbDriver::MongoDb => format!("mongosh \"{}\"", format_connection_url(c)),
        DbDriver::Redis => format!("redis-cli -h {} -p {} -n {}", c.host, port, c.database),
        DbDriver::ClickHouse => {
            format!("clickhouse-client --host {} --port {} --database {}", c.host, port, c.database)
        }
        DbDriver::SqlServer => {
            format!("sqlcmd -S {},{} -U {} -d {}", c.host, port, c.username, c.database)
        }
        DbDriver::Cassandra => {
            format!("cqlsh {} {} -k {}", c.host, port, c.database)
        }
        DbDriver::Oracle => {
            format!("sqlplus {}/<password>@{}:{}/{}", c.username, c.host, port, c.database)
        }
        DbDriver::DynamoDb => {
            format!("aws dynamodb list-tables --region {}", c.database)
        }
        DbDriver::BigQuery => {
            format!("bq query --project_id={} --use_legacy_sql=false \"SELECT 1\"", c.database)
        }
        DbDriver::Snowflake => {
            format!("snowsql -a {} -u {} -d {}", c.host, c.username, c.database)
        }
    }
}

pub fn format_connection_url(c: &ConnectionConfig) -> String {
    let scheme = match c.driver {
        DbDriver::Sqlite => return format!("sqlite://{}", c.database),
        DbDriver::DuckDb => return format!("duckdb://{}", c.database),
        DbDriver::Postgres => "postgres",
        DbDriver::CockroachDb => "cockroachdb",
        DbDriver::MySql => "mysql",
        DbDriver::MariaDb => "mariadb",
        DbDriver::ClickHouse => "clickhouse",
        DbDriver::SqlServer => "mssql",
        DbDriver::Oracle => "oracle",
        DbDriver::Cassandra => "cassandra",
        DbDriver::DynamoDb => "dynamodb",
        DbDriver::BigQuery => "bigquery",
        DbDriver::Snowflake => "snowflake",
        DbDriver::MongoDb => {
            if c.host.starts_with("mongodb") {
                return c.host.clone();
            }
            "mongodb"
        }
        DbDriver::Redis => "redis",
    };
    let auth = if !c.username.is_empty() && !c.password.is_empty() {
        format!("{}:{}@", c.username, c.password)
    } else if !c.username.is_empty() {
        format!("{}@", c.username)
    } else if !c.password.is_empty() {
        format!(":{}@", c.password)
    } else {
        String::new()
    };
    let port = if c.port == 0 {
        c.driver.default_port()
    } else {
        c.port
    };
    format!("{scheme}://{auth}{}:{port}/{}", c.host, c.database)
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
        "cockroachdb" | "cockroach" => DbDriver::CockroachDb,
        "sqlite" | "file" => DbDriver::Sqlite,
        "duckdb" => DbDriver::DuckDb,
        "mongodb" | "mongodb+srv" => DbDriver::MongoDb,
        "redis" | "rediss" => DbDriver::Redis,
        "mysql" => DbDriver::MySql,
        "mariadb" => DbDriver::MariaDb,
        "clickhouse" => DbDriver::ClickHouse,
        "mssql" | "sqlserver" => DbDriver::SqlServer,
        "oracle" => DbDriver::Oracle,
        "cassandra" | "cql" => DbDriver::Cassandra,
        "dynamodb" => DbDriver::DynamoDb,
        "bigquery" => DbDriver::BigQuery,
        "snowflake" => DbDriver::Snowflake,
        other => anyhow::bail!(
            "Unsupported URL scheme '{other}'. Supported: postgres://, sqlite://, mysql://, mariadb://, cockroachdb://, clickhouse://, duckdb://, mssql://, oracle://, cassandra://, dynamodb://, bigquery://, snowflake://, mongodb://, redis://"
        ),
    };

    let mut cfg = ConnectionConfig::new(driver);
    if driver.is_file_based() {
        let path = parsed.path().to_string();
        cfg.database = if path.is_empty() {
            ":memory:".to_string()
        } else {
            path
        };
        cfg.name = std::path::Path::new(&cfg.database)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(driver.display_name())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_15_engines_have_drivers_and_url_roundtrip() {
        assert_eq!(DbDriver::ALL.len(), 15);
        for drv in DbDriver::ALL {
            assert!(!drv.available_drivers().is_empty());
            let cfg = ConnectionConfig::new(drv);
            assert_eq!(cfg.effective_driver_variant(), drv.default_driver_id());
            let url = format_connection_url(&cfg);
            let parsed = parse_connection_url(&url).unwrap();
            assert_eq!(parsed.driver, drv);
        }
    }

    #[test]
    fn supports_schemas_only_for_schema_capable_engines() {
        assert!(DbDriver::Postgres.supports_schemas());
        assert!(DbDriver::CockroachDb.supports_schemas());
        assert!(DbDriver::SqlServer.supports_schemas());
        assert!(DbDriver::DuckDb.supports_schemas());
        assert!(DbDriver::Snowflake.supports_schemas());
        assert!(DbDriver::BigQuery.supports_schemas());

        assert!(!DbDriver::Sqlite.supports_schemas());
        assert!(!DbDriver::MySql.supports_schemas());
        assert!(!DbDriver::MariaDb.supports_schemas());
        assert!(!DbDriver::MongoDb.supports_schemas());
        assert!(!DbDriver::Redis.supports_schemas());
        assert!(!DbDriver::Cassandra.supports_schemas());
        assert!(!DbDriver::ClickHouse.supports_schemas());
        assert!(!DbDriver::DynamoDb.supports_schemas());
        assert!(!DbDriver::Oracle.supports_schemas());
    }

    #[test]
    fn merge_schemas_puts_default_first_and_merges_object_schemas() {
        let objs = vec![
            DbObject {
                name: "events".into(),
                schema: Some("analytics".into()),
                kind: "table".into(),
                row_estimate: None,
            },
            DbObject {
                name: "users".into(),
                schema: Some("public".into()),
                kind: "table".into(),
                row_estimate: None,
            },
        ];
        let merged = merge_schemas(
            DbDriver::Postgres,
            vec!["billing".into(), "public".into(), " ".into()],
            &objs,
        );
        assert_eq!(merged, vec!["public", "analytics", "billing"]);
    }
}
