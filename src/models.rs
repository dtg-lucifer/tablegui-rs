use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DbDriver {
    Postgres,
    Sqlite,
    MongoDb,
    Redis,
    MySql,
    MariaDb,
    CockroachDb,
    ClickHouse,
    DuckDb,
    SqlServer,
    Oracle,
    Cassandra,
    DynamoDb,
    BigQuery,
    Snowflake,
}

impl DbDriver {
    pub const ALL: [DbDriver; 15] = [
        DbDriver::Postgres,
        DbDriver::Sqlite,
        DbDriver::MySql,
        DbDriver::MariaDb,
        DbDriver::CockroachDb,
        DbDriver::ClickHouse,
        DbDriver::DuckDb,
        DbDriver::SqlServer,
        DbDriver::Oracle,
        DbDriver::MongoDb,
        DbDriver::Redis,
        DbDriver::Cassandra,
        DbDriver::DynamoDb,
        DbDriver::BigQuery,
        DbDriver::Snowflake,
    ];

    pub fn display_name(&self) -> &'static str {
        match self {
            DbDriver::Postgres => "PostgreSQL",
            DbDriver::Sqlite => "SQLite",
            DbDriver::MongoDb => "MongoDB",
            DbDriver::Redis => "Redis",
            DbDriver::MySql => "MySQL",
            DbDriver::MariaDb => "MariaDB",
            DbDriver::CockroachDb => "CockroachDB",
            DbDriver::ClickHouse => "ClickHouse",
            DbDriver::DuckDb => "DuckDB",
            DbDriver::SqlServer => "Microsoft SQL Server",
            DbDriver::Oracle => "Oracle",
            DbDriver::Cassandra => "Cassandra",
            DbDriver::DynamoDb => "DynamoDB",
            DbDriver::BigQuery => "BigQuery",
            DbDriver::Snowflake => "Snowflake",
        }
    }

    pub fn short_badge(&self) -> &'static str {
        match self {
            DbDriver::Postgres => "Pg",
            DbDriver::Sqlite => "SL",
            DbDriver::MongoDb => "MG",
            DbDriver::Redis => "RD",
            DbDriver::MySql => "MY",
            DbDriver::MariaDb => "MA",
            DbDriver::CockroachDb => "CR",
            DbDriver::ClickHouse => "CH",
            DbDriver::DuckDb => "DK",
            DbDriver::SqlServer => "MS",
            DbDriver::Oracle => "OR",
            DbDriver::Cassandra => "CS",
            DbDriver::DynamoDb => "DY",
            DbDriver::BigQuery => "BQ",
            DbDriver::Snowflake => "SF",
        }
    }

    pub fn badge_hex(&self) -> &'static str {
        match self {
            DbDriver::Postgres => "#2563eb",
            DbDriver::Sqlite => "#0ea5e9",
            DbDriver::MongoDb => "#16a34a",
            DbDriver::Redis => "#dc2626",
            DbDriver::MySql => "#00758f",
            DbDriver::MariaDb => "#c0765a",
            DbDriver::CockroachDb => "#6933ff",
            DbDriver::ClickHouse => "#eab308",
            DbDriver::DuckDb => "#f59e0b",
            DbDriver::SqlServer => "#cc2927",
            DbDriver::Oracle => "#ea580c",
            DbDriver::Cassandra => "#0891b2",
            DbDriver::DynamoDb => "#4338ca",
            DbDriver::BigQuery => "#3b82f6",
            DbDriver::Snowflake => "#0284c7",
        }
    }

    pub fn default_port(&self) -> u16 {
        match self {
            DbDriver::Postgres => 5432,
            DbDriver::Sqlite | DbDriver::DuckDb => 0,
            DbDriver::MongoDb => 27017,
            DbDriver::Redis => 6379,
            DbDriver::MySql | DbDriver::MariaDb => 3306,
            DbDriver::CockroachDb => 26257,
            DbDriver::ClickHouse => 8123,
            DbDriver::SqlServer => 1433,
            DbDriver::Oracle => 1521,
            DbDriver::Cassandra => 9042,
            DbDriver::DynamoDb => 8000,
            DbDriver::BigQuery | DbDriver::Snowflake => 443,
        }
    }

    pub fn default_database(&self) -> &'static str {
        match self {
            DbDriver::Postgres => "postgres",
            DbDriver::Sqlite => "./local.db",
            DbDriver::MongoDb => "admin",
            DbDriver::Redis => "0",
            DbDriver::MySql | DbDriver::MariaDb => "mysql",
            DbDriver::CockroachDb => "defaultdb",
            DbDriver::ClickHouse => "default",
            DbDriver::DuckDb => "./analytics.duckdb",
            DbDriver::SqlServer => "master",
            DbDriver::Oracle => "FREEPDB1",
            DbDriver::Cassandra => "system",
            DbDriver::DynamoDb => "us-east-1",
            DbDriver::BigQuery => "my-gcp-project",
            DbDriver::Snowflake => "SNOWFLAKE_SAMPLE_DATA",
        }
    }

    pub fn available_drivers(&self) -> &'static [(&'static str, &'static str)] {
        match self {
            DbDriver::Postgres => &[
                ("tokio-postgres", "tokio-postgres (Native)"),
                ("psql", "psql (CLI)"),
            ],
            DbDriver::Sqlite => &[
                ("rusqlite", "rusqlite (Bundled)"),
                ("sqlite3", "sqlite3 (CLI)"),
            ],
            DbDriver::MongoDb => &[
                ("mongodb", "mongodb (Native)"),
                ("mongosh", "mongosh (CLI)"),
            ],
            DbDriver::Redis => &[
                ("redis-rs", "redis-rs (Native)"),
                ("redis-cli", "redis-cli (CLI)"),
            ],
            DbDriver::MySql => &[
                ("mysql_async", "mysql_async (Native)"),
                ("mysql", "mysql (CLI)"),
            ],
            DbDriver::MariaDb => &[
                ("mysql_async", "mysql_async (MySQL Wire)"),
                ("mariadb", "mariadb (CLI)"),
            ],
            DbDriver::CockroachDb => &[
                ("tokio-postgres", "tokio-postgres (PG Wire)"),
                ("cockroach", "cockroach sql (CLI)"),
            ],
            DbDriver::ClickHouse => &[
                ("http", "ClickHouse HTTP JSON API"),
                ("clickhouse-client", "clickhouse-client (CLI)"),
            ],
            DbDriver::DuckDb => &[
                ("duckdb-cli", "DuckDB CLI (duckdb -json)"),
            ],
            DbDriver::SqlServer => &[
                ("tiberius", "tiberius (Native TDS)"),
                ("sqlcmd", "sqlcmd (CLI)"),
            ],
            DbDriver::Oracle => &[
                ("ords", "Oracle ORDS REST API (HTTP)"),
                ("sqlplus", "SQL*Plus (CLI)"),
            ],
            DbDriver::Cassandra => &[
                ("scylla", "Scylla / CQL Native"),
                ("cqlsh", "cqlsh (CLI)"),
            ],
            DbDriver::DynamoDb => &[
                ("aws-http", "DynamoDB HTTP API (SigV4)"),
                ("aws-cli", "AWS CLI (aws dynamodb)"),
            ],
            DbDriver::BigQuery => &[
                ("bq-rest", "BigQuery REST API v2 (HTTP)"),
                ("bq-cli", "Google Cloud CLI (bq)"),
            ],
            DbDriver::Snowflake => &[
                ("snowflake-rest", "Snowflake SQL REST API v2"),
                ("snowsql", "SnowSQL (CLI)"),
            ],
        }
    }

    pub fn default_driver_id(&self) -> &'static str {
        self.available_drivers()[0].0
    }

    pub fn is_file_based(&self) -> bool {
        matches!(self, DbDriver::Sqlite | DbDriver::DuckDb)
    }

    pub fn is_sql(&self) -> bool {
        !matches!(self, DbDriver::MongoDb | DbDriver::Redis | DbDriver::DynamoDb)
    }

    /// Returns `true` if an opened database on this engine can contain multiple schemas
    /// (e.g. PostgreSQL `public` and user-created schemas).
    pub fn supports_schemas(&self) -> bool {
        matches!(
            self,
            DbDriver::Postgres
                | DbDriver::CockroachDb
                | DbDriver::SqlServer
                | DbDriver::DuckDb
                | DbDriver::Snowflake
                | DbDriver::BigQuery
        )
    }

    /// Returns the conventional default schema name for schema-supporting engines.
    pub fn default_schema(&self) -> Option<&'static str> {
        match self {
            DbDriver::Postgres | DbDriver::CockroachDb => Some("public"),
            DbDriver::SqlServer => Some("dbo"),
            DbDriver::DuckDb => Some("main"),
            DbDriver::Snowflake => Some("PUBLIC"),
            _ => None,
        }
    }

    pub fn object_noun(&self) -> &'static str {
        match self {
            DbDriver::MongoDb => "Collections",
            DbDriver::Redis => "Keys",
            DbDriver::DynamoDb => "Tables",
            DbDriver::BigQuery => "Datasets / Tables",
            _ => "Tables",
        }
    }

    pub fn query_placeholder(&self) -> &'static str {
        match self {
            DbDriver::Postgres
            | DbDriver::Sqlite
            | DbDriver::MySql
            | DbDriver::MariaDb
            | DbDriver::CockroachDb
            | DbDriver::ClickHouse
            | DbDriver::DuckDb
            | DbDriver::BigQuery
            | DbDriver::Snowflake => "SELECT * FROM your_table LIMIT 100;",
            DbDriver::SqlServer => "SELECT TOP 100 * FROM your_table;",
            DbDriver::Oracle => "SELECT * FROM your_table FETCH FIRST 100 ROWS ONLY;",
            DbDriver::Cassandra => "SELECT * FROM your_keyspace.your_table LIMIT 100;",
            DbDriver::DynamoDb => "SELECT * FROM \"your_table\"\n-- Or JSON Scan: {\"TableName\": \"your_table\", \"Limit\": 50}",
            DbDriver::MongoDb => {
                "db.your_collection.find({})\n// Or JSON command: {\"listCollections\": 1}"
            }
            DbDriver::Redis => "SCAN 0 COUNT 50\n-- Or: GET mykey / SET mykey value / INFO",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SslMode {
    #[default]
    Disable,
    Prefer,
    Require,
}

impl SslMode {
    pub const ALL: [SslMode; 3] = [SslMode::Disable, SslMode::Prefer, SslMode::Require];

    pub fn label(&self) -> &'static str {
        match self {
            SslMode::Disable => "DISABLED",
            SslMode::Prefer => "PREFERRED",
            SslMode::Require => "REQUIRED",
        }
    }
}

pub const TAB_COLOR_PRESETS: [(&str, &str); 8] = [
    ("Blue", "#1d4ed8"),
    ("Green", "#15803d"),
    ("Slate", "#6b7280"),
    ("Amber", "#b45309"),
    ("Crimson", "#991b1b"),
    ("Violet", "#6d28d9"),
    ("Teal", "#0f766e"),
    ("Rose", "#be185d"),
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionConfig {
    pub id: String,
    pub name: String,
    pub group: String,
    pub tags: Vec<String>,
    pub color: String,
    pub driver: DbDriver,
    #[serde(default)]
    pub driver_variant: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub database: String,
    pub ssl_mode: SslMode,
    pub read_only: bool,
    pub bootstrap_commands: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl ConnectionConfig {
    pub fn new(driver: DbDriver) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4().to_string(),
            name: format!("New {} Connection", driver.display_name()),
            group: String::new(),
            tags: Vec::new(),
            color: driver.badge_hex().to_string(),
            driver,
            driver_variant: driver.default_driver_id().to_string(),
            host: match driver {
                DbDriver::Sqlite | DbDriver::DuckDb => String::new(),
                DbDriver::BigQuery => "bigquery.googleapis.com".to_string(),
                DbDriver::Snowflake => "myorg-myaccount.snowflakecomputing.com".to_string(),
                _ => "127.0.0.1".to_string(),
            },
            port: driver.default_port(),
            username: match driver {
                DbDriver::Postgres => "postgres".to_string(),
                DbDriver::MySql | DbDriver::MariaDb | DbDriver::CockroachDb => "root".to_string(),
                DbDriver::ClickHouse => "default".to_string(),
                DbDriver::SqlServer => "sa".to_string(),
                DbDriver::Oracle => "system".to_string(),
                DbDriver::Cassandra => "cassandra".to_string(),
                _ => String::new(),
            },
            password: String::new(),
            database: driver.default_database().to_string(),
            ssl_mode: SslMode::Prefer,
            read_only: false,
            bootstrap_commands: String::new(),
            created_at: now,
            updated_at: now,
        }
    }

    pub fn effective_driver_variant(&self) -> &str {
        if self.driver_variant.trim().is_empty() {
            self.driver.default_driver_id()
        } else {
            self.driver_variant.as_str()
        }
    }

    pub fn subtitle(&self) -> String {
        match self.driver {
            DbDriver::Sqlite | DbDriver::DuckDb => {
                if self.database.is_empty() {
                    ":memory:".to_string()
                } else {
                    self.database.clone()
                }
            }
            DbDriver::Redis => format!("{}:{} : db{}", self.host, self.port, self.database),
            _ => format!("{} : {}", self.host, self.database),
        }
    }

    pub fn primary_tag(&self) -> Option<&str> {
        self.tags.first().map(|s| s.as_str()).filter(|s| !s.is_empty())
    }

    pub fn same_endpoint(&self, other: &Self) -> bool {
        self.driver == other.driver
            && self.effective_driver_variant() == other.effective_driver_variant()
            && self.host == other.host
            && self.port == other.port
            && self.username == other.username
            && self.password == other.password
            && self.database == other.database
            && self.ssl_mode == other.ssl_mode
            && self.read_only == other.read_only
            && self.bootstrap_commands == other.bootstrap_commands
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VaultData {
    pub groups: Vec<String>,
    pub connections: Vec<ConnectionConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum EncryptionMethod {
    Ssh {
        public_key_path: String,
        private_key_path: String,
        key_comment: String,
    },
    Gpg {
        recipient: String,
        fingerprint: String,
        symmetric: bool,
    },
    Ed25519Manual {
        public_key_hex: String,
        key_label: String,
        store_private_locally: bool,
    },
}

impl EncryptionMethod {
    pub fn short_label(&self) -> &'static str {
        match self {
            EncryptionMethod::Ssh { .. } => "SSH Ed25519",
            EncryptionMethod::Gpg { symmetric: true, .. } => "GPG Symmetric",
            EncryptionMethod::Gpg { .. } => "GPG Key",
            EncryptionMethod::Ed25519Manual { .. } => "Manual Ed25519",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbObject {
    pub name: String,
    pub schema: Option<String>,
    pub kind: String,
    pub row_estimate: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableColumnInfo {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub default_value: Option<String>,
    pub is_primary_key: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableIndexInfo {
    pub name: String,
    pub columns: String,
    pub is_unique: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForeignKeyInfo {
    pub constraint_name: String,
    pub column_name: String,
    pub target_schema: Option<String>,
    pub target_table: String,
    pub target_column: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableStructure {
    pub object_name: String,
    pub columns: Vec<TableColumnInfo>,
    pub indexes: Vec<TableIndexInfo>,
    #[serde(default)]
    pub foreign_keys: Vec<ForeignKeyInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryResult {
    pub columns: Vec<String>,
    pub column_types: Vec<String>,
    pub rows: Vec<Vec<CellValue>>,
    pub affected_rows: Option<u64>,
    pub elapsed_ms: u128,
    pub message: Option<String>,
}

impl QueryResult {
    pub fn empty_message(msg: impl Into<String>, elapsed_ms: u128) -> Self {
        Self {
            columns: vec!["Result".to_string()],
            column_types: vec!["text".to_string()],
            rows: vec![vec![CellValue::Text(msg.into())]],
            affected_rows: None,
            elapsed_ms,
            message: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CellValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Json(String),
    Bytes(Vec<u8>),
}

impl CellValue {
    pub fn display(&self) -> String {
        match self {
            CellValue::Null => "NULL".to_string(),
            CellValue::Bool(b) => b.to_string(),
            CellValue::Int(i) => i.to_string(),
            CellValue::Float(f) => f.to_string(),
            CellValue::Text(s) => s.clone(),
            CellValue::Json(j) => j.clone(),
            CellValue::Bytes(b) => format!("<{} bytes>", b.len()),
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, CellValue::Null)
    }

    pub fn as_sql_literal(&self) -> String {
        match self {
            CellValue::Null => "NULL".to_string(),
            CellValue::Bool(b) => {
                if *b {
                    "TRUE".to_string()
                } else {
                    "FALSE".to_string()
                }
            }
            CellValue::Int(i) => i.to_string(),
            CellValue::Float(f) => {
                if f.is_finite() {
                    f.to_string()
                } else {
                    "NULL".to_string()
                }
            }
            CellValue::Text(s) | CellValue::Json(s) => {
                format!("'{}'", s.replace('\'', "''"))
            }
            CellValue::Bytes(b) => format!("X'{}'", hex::encode(b)),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryHistoryEntry {
    pub timestamp: DateTime<Utc>,
    pub connection_name: String,
    pub query: String,
    pub elapsed_ms: u128,
    pub success: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemePreset {
    #[default]
    TablePlusDark,
    TablePlusLight,
    ZedOneDark,
    MidnightSlate,
}

impl ThemePreset {
    pub const ALL: [ThemePreset; 4] = [
        ThemePreset::TablePlusDark,
        ThemePreset::TablePlusLight,
        ThemePreset::ZedOneDark,
        ThemePreset::MidnightSlate,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            ThemePreset::TablePlusDark => "TablePlus Dark",
            ThemePreset::TablePlusLight => "TablePlus Light",
            ThemePreset::ZedOneDark => "Zed One Dark",
            ThemePreset::MidnightSlate => "Midnight Slate",
        }
    }

    pub fn is_dark(&self) -> bool {
        !matches!(self, ThemePreset::TablePlusLight)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpSettings {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub auth_token: String,
    pub require_auth: bool,
    pub read_only: bool,
    pub max_rows: usize,
    pub allowed_connection_ids: Vec<String>, // empty = all connections allowed
}

impl Default for McpSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            host: "127.0.0.1".to_string(),
            port: 7432,
            auth_token: Uuid::new_v4().to_string().replace('-', ""),
            require_auth: false,
            read_only: true,
            max_rows: 200,
            allowed_connection_ids: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedTableFilter {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub connection_id: Option<String>,
    #[serde(default)]
    pub object_name: Option<String>,
    pub where_clause: String,
    #[serde(default)]
    pub sort_columns: Vec<(String, bool)>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct KeybindingsConfig {
    pub command_palette: String,
    pub run_query: String,
    pub commit_edits: String,
    pub refresh_data: String,
    pub explain_query: String,
    pub format_sql: String,
    pub toggle_safe_mode: String,
    pub new_connection: String,
    pub close_tab: String,
}

impl Default for KeybindingsConfig {
    fn default() -> Self {
        let mod_prefix = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        Self {
            command_palette: format!("{mod_prefix}+k"),
            run_query: format!("{mod_prefix}+enter"),
            commit_edits: format!("{mod_prefix}+s"),
            refresh_data: format!("{mod_prefix}+r"),
            explain_query: format!("{mod_prefix}+e"),
            format_sql: format!("{mod_prefix}+shift+f"),
            toggle_safe_mode: format!("{mod_prefix}+shift+p"),
            new_connection: format!("{mod_prefix}+n"),
            close_tab: format!("{mod_prefix}+w"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub theme_preset: ThemePreset,
    pub ui_font_family: String,
    pub ui_font_size: f32,
    pub mono_font_family: String,
    pub mono_font_size: f32,
    pub page_size: usize,
    pub show_line_numbers: bool,
    pub confirm_destructive_queries: bool,
    pub mcp: McpSettings,
    pub keybindings: KeybindingsConfig,
    pub saved_filters: Vec<SavedTableFilter>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme_preset: ThemePreset::TablePlusDark,
            ui_font_family: ".SystemUIFont".to_string(),
            ui_font_size: 13.0,
            mono_font_family: "DejaVu Sans Mono".to_string(),
            mono_font_size: 13.0,
            page_size: 200,
            show_line_numbers: true,
            confirm_destructive_queries: true,
            mcp: McpSettings::default(),
            keybindings: KeybindingsConfig::default(),
            saved_filters: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct McpLogEntry {
    pub timestamp: DateTime<Utc>,
    pub method: String,
    pub tool: Option<String>,
    pub status: String,
    pub detail: String,
}
