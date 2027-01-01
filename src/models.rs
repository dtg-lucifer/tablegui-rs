use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DbDriver {
    Postgres,
    Sqlite,
    MongoDb,
    Redis,
}

impl DbDriver {
    pub const ALL: [DbDriver; 4] = [
        DbDriver::Postgres,
        DbDriver::Sqlite,
        DbDriver::MongoDb,
        DbDriver::Redis,
    ];

    pub fn display_name(&self) -> &'static str {
        match self {
            DbDriver::Postgres => "PostgreSQL",
            DbDriver::Sqlite => "SQLite",
            DbDriver::MongoDb => "MongoDB",
            DbDriver::Redis => "Redis",
        }
    }

    pub fn short_badge(&self) -> &'static str {
        match self {
            DbDriver::Postgres => "Pg",
            DbDriver::Sqlite => "SL",
            DbDriver::MongoDb => "MG",
            DbDriver::Redis => "RD",
        }
    }

    pub fn badge_hex(&self) -> &'static str {
        match self {
            DbDriver::Postgres => "#2563eb",
            DbDriver::Sqlite => "#0ea5e9",
            DbDriver::MongoDb => "#16a34a",
            DbDriver::Redis => "#dc2626",
        }
    }

    pub fn default_port(&self) -> u16 {
        match self {
            DbDriver::Postgres => 5432,
            DbDriver::Sqlite => 0,
            DbDriver::MongoDb => 27017,
            DbDriver::Redis => 6379,
        }
    }

    pub fn default_database(&self) -> &'static str {
        match self {
            DbDriver::Postgres => "postgres",
            DbDriver::Sqlite => "./local.db",
            DbDriver::MongoDb => "admin",
            DbDriver::Redis => "0",
        }
    }

    pub fn is_sql(&self) -> bool {
        matches!(self, DbDriver::Postgres | DbDriver::Sqlite)
    }

    pub fn object_noun(&self) -> &'static str {
        match self {
            DbDriver::Postgres | DbDriver::Sqlite => "Tables",
            DbDriver::MongoDb => "Collections",
            DbDriver::Redis => "Keys",
        }
    }

    pub fn query_placeholder(&self) -> &'static str {
        match self {
            DbDriver::Postgres => "SELECT * FROM your_table LIMIT 100;",
            DbDriver::Sqlite => "SELECT * FROM your_table LIMIT 100;",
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
            host: match driver {
                DbDriver::Sqlite => String::new(),
                _ => "127.0.0.1".to_string(),
            },
            port: driver.default_port(),
            username: match driver {
                DbDriver::Postgres => "postgres".to_string(),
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

    pub fn subtitle(&self) -> String {
        match self.driver {
            DbDriver::Sqlite => {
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

#[derive(Debug, Clone, Serialize, Deserialize)]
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
