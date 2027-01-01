use crate::models::{DbDriver, DbObject, TableColumnInfo};
use anyhow::Result;
use gpui_kit::base::input::{Diagnostic, DiagnosticSeverity, RopeExt as _};
use gpui_kit::component::input::{CompletionProvider, Position, Rope};
use gpui_kit::{App, Task, Window};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit,
    Range as LspRange, TextEdit,
};
use sqlparser::dialect::{
    BigQueryDialect, ClickHouseDialect, DuckDbDialect, GenericDialect, MsSqlDialect, MySqlDialect,
    PostgreSqlDialect, SQLiteDialect, SnowflakeDialect,
};
use sqlparser::parser::{Parser, ParserError};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

#[derive(Debug, Default, Clone)]
pub struct SqlSchemaCache {
    pub objects: Vec<DbObject>,
    pub columns_by_table: HashMap<String, Vec<TableColumnInfo>>,
}

#[derive(Debug, Clone)]
pub struct SqlSyntaxError {
    pub line: u32,      // 0-indexed
    pub column: u32,    // 0-indexed
    pub message: String,
}

const SQL_KEYWORDS: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "AND",
    "OR",
    "NOT",
    "IN",
    "IS",
    "NULL",
    "JOIN",
    "INNER JOIN",
    "LEFT JOIN",
    "RIGHT JOIN",
    "FULL JOIN",
    "ON",
    "GROUP BY",
    "ORDER BY",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "DISTINCT",
    "AS",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "END",
    "INSERT INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE FROM",
    "RETURNING",
    "CREATE TABLE",
    "ALTER TABLE",
    "DROP TABLE",
    "TRUNCATE TABLE",
    "EXISTS",
    "BETWEEN",
    "LIKE",
    "ILIKE",
    "ASC",
    "DESC",
    "COUNT(*)",
    "SUM(",
    "AVG(",
    "MIN(",
    "MAX(",
    "COALESCE(",
    "NOW()",
    "TRUE",
    "FALSE",
];

/// Parses SQL with `sqlparser` (PostgreSQL or SQLite dialect) and returns any syntax errors.
pub fn validate_sql(sql: &str, driver: DbDriver) -> Vec<SqlSyntaxError> {
    if !driver.is_sql() || sql.trim().is_empty() {
        return Vec::new();
    }

    let res = match driver {
        DbDriver::Postgres | DbDriver::CockroachDb => {
            Parser::parse_sql(&PostgreSqlDialect {}, sql)
        }
        DbDriver::Sqlite => Parser::parse_sql(&SQLiteDialect {}, sql),
        DbDriver::MySql | DbDriver::MariaDb => Parser::parse_sql(&MySqlDialect {}, sql),
        DbDriver::ClickHouse => Parser::parse_sql(&ClickHouseDialect {}, sql),
        DbDriver::DuckDb => Parser::parse_sql(&DuckDbDialect {}, sql),
        DbDriver::SqlServer => Parser::parse_sql(&MsSqlDialect {}, sql),
        DbDriver::BigQuery => Parser::parse_sql(&BigQueryDialect {}, sql),
        DbDriver::Snowflake => Parser::parse_sql(&SnowflakeDialect {}, sql),
        _ => Parser::parse_sql(&GenericDialect {}, sql),
    };

    match res {
        Ok(_) => Vec::new(),
        Err(err) => vec![extract_parser_error(&err, sql)],
    }
}

fn extract_parser_error(err: &ParserError, sql: &str) -> SqlSyntaxError {
    let msg = err.to_string();
    // sqlparser formats locations like: "sql parser error: ... at Line: 2, Column: 15"
    let (line, col) = if let Some(loc_idx) = msg.rfind("at Line:") {
        let tail = &msg[loc_idx + "at Line:".len()..];
        let mut parts = tail.split(',');
        let l = parts
            .next()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(1)
            .saturating_sub(1);
        let c = parts
            .next()
            .and_then(|s| s.trim().strip_prefix("Column:"))
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(1)
            .saturating_sub(1);
        (l, c)
    } else {
        let last_line = sql.lines().count().saturating_sub(1) as u32;
        (last_line, 0)
    };

    let clean_msg = msg
        .strip_prefix("sql parser error: ")
        .unwrap_or(&msg)
        .to_string();

    SqlSyntaxError {
        line,
        column: col,
        message: clean_msg,
    }
}

pub fn to_editor_diagnostics(errors: &[SqlSyntaxError], rope: &Rope) -> Vec<Diagnostic> {
    let total_lines = rope.lines_len().max(1) as u32;
    errors
        .iter()
        .map(|e| {
            let line = e.line.min(total_lines - 1);
            let line_len = rope.line_len(line as usize) as u32;
            let start_col = e.column.min(line_len);
            let end_col = (start_col + 6).min(line_len.max(start_col + 1));
            Diagnostic::new(
                Position::new(line, start_col)..Position::new(line, end_col),
                e.message.clone(),
            )
            .with_severity(DiagnosticSeverity::Error)
            .with_source("sqlparser")
        })
        .collect()
}

pub fn format_sql_basic(sql: &str) -> String {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let clause_breaks = [
        "SELECT ",
        "FROM ",
        "WHERE ",
        "INNER JOIN ",
        "LEFT JOIN ",
        "RIGHT JOIN ",
        "JOIN ",
        "GROUP BY ",
        "ORDER BY ",
        "HAVING ",
        "LIMIT ",
        "OFFSET ",
        "VALUES ",
        "SET ",
        "RETURNING ",
    ];
    let mut out = trimmed.to_string();
    for kw in &clause_breaks {
        let lower = kw.to_lowercase();
        out = out.replace(&format!(" {lower}"), &format!("\n{kw}"));
        out = out.replace(&format!(" {kw}"), &format!("\n{kw}"));
    }
    out
}

pub struct RedisCompletionProvider {
    pub schema_cache: Arc<RwLock<SqlSchemaCache>>,
}

impl RedisCompletionProvider {
    pub fn new(schema_cache: Arc<RwLock<SqlSchemaCache>>) -> Self {
        Self { schema_cache }
    }
}

const REDIS_COMMANDS: &[(&str, &str)] = &[
    ("PING", "Test server connection"),
    ("GET", "GET key"),
    ("SET", "SET key value [EX seconds]"),
    ("MGET", "MGET key [key ...]"),
    ("MSET", "MSET key value [key value ...]"),
    ("DEL", "DEL key [key ...]"),
    ("EXISTS", "EXISTS key [key ...]"),
    ("EXPIRE", "EXPIRE key seconds"),
    ("TTL", "TTL key"),
    ("PTTL", "PTTL key"),
    ("PERSIST", "PERSIST key"),
    ("TYPE", "TYPE key"),
    ("RENAME", "RENAME key newkey"),
    ("INCR", "INCR key"),
    ("DECR", "DECR key"),
    ("INCRBY", "INCRBY key increment"),
    ("APPEND", "APPEND key value"),
    ("HGET", "HGET key field"),
    ("HSET", "HSET key field value"),
    ("HGETALL", "HGETALL key"),
    ("HDEL", "HDEL key field [field ...]"),
    ("HKEYS", "HKEYS key"),
    ("HVALS", "HVALS key"),
    ("HLEN", "HLEN key"),
    ("LPUSH", "LPUSH key element [element ...]"),
    ("RPUSH", "RPUSH key element [element ...]"),
    ("LPOP", "LPOP key"),
    ("RPOP", "RPOP key"),
    ("LRANGE", "LRANGE key start stop"),
    ("LLEN", "LLEN key"),
    ("SADD", "SADD key member [member ...]"),
    ("SMEMBERS", "SMEMBERS key"),
    ("SREM", "SREM key member [member ...]"),
    ("SCARD", "SCARD key"),
    ("ZADD", "ZADD key score member"),
    ("ZRANGE", "ZRANGE key start stop [WITHSCORES]"),
    ("ZREM", "ZREM key member [member ...]"),
    ("ZSCORE", "ZSCORE key member"),
    ("ZCARD", "ZCARD key"),
    ("SCAN", "SCAN cursor [MATCH pattern] [COUNT count]"),
    ("KEYS", "KEYS pattern"),
    ("DBSIZE", "Return number of keys in current DB"),
    ("INFO", "INFO [section]"),
    ("SELECT", "SELECT index"),
];

impl CompletionProvider for RedisCompletionProvider {
    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        new_text
            .chars()
            .any(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':' || c == '-' || c == ' ')
    }

    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: CompletionContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let full_text = text.to_string();
        let clamped_offset = offset.min(full_text.len());
        let before_cursor = &full_text[..clamped_offset];
        let cache = self
            .schema_cache
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();

        let items = compute_redis_completions(before_cursor, &cache, text, clamped_offset);
        Task::ready(Ok(CompletionResponse::Array(items)))
    }
}

fn compute_redis_completions(
    before_cursor: &str,
    cache: &SqlSchemaCache,
    rope: &Rope,
    offset: usize,
) -> Vec<CompletionItem> {
    let mut start_byte = offset;
    for (idx, ch) in before_cursor.char_indices().rev() {
        if ch.is_whitespace() || ch == '"' || ch == '\'' {
            break;
        }
        start_byte = idx;
    }
    let token_lower = before_cursor[start_byte..offset].to_lowercase();
    let replace_range = LspRange {
        start: offset_to_position(rope, start_byte),
        end: offset_to_position(rope, offset),
    };

    // Check whether cursor is in command position (first non-whitespace word on current line)
    let line_start = before_cursor.rfind('\n').map(|p| p + 1).unwrap_or(0);
    let on_line_before_token = before_cursor[line_start..start_byte].trim();
    let is_command_pos = on_line_before_token.is_empty();

    let mut items = Vec::new();
    if is_command_pos {
        for (cmd, doc) in REDIS_COMMANDS {
            if token_lower.is_empty() || cmd.to_lowercase().starts_with(&token_lower) {
                items.push(make_item(
                    cmd,
                    CompletionItemKind::KEYWORD,
                    Some((*doc).to_string()),
                    replace_range,
                ));
            }
        }
    } else {
        for obj in &cache.objects {
            if token_lower.is_empty() || obj.name.to_lowercase().contains(&token_lower) {
                items.push(make_item(
                    &obj.name,
                    CompletionItemKind::VALUE,
                    Some(format!("Redis {}", obj.kind)),
                    replace_range,
                ));
            }
        }
    }

    items.truncate(40);
    items
}

pub struct MongoCompletionProvider {
    pub schema_cache: Arc<RwLock<SqlSchemaCache>>,
}

impl MongoCompletionProvider {
    pub fn new(schema_cache: Arc<RwLock<SqlSchemaCache>>) -> Self {
        Self { schema_cache }
    }
}

impl CompletionProvider for MongoCompletionProvider {
    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        new_text
            .chars()
            .any(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
    }

    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: CompletionContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let full_text = text.to_string();
        let clamped_offset = offset.min(full_text.len());
        let before_cursor = &full_text[..clamped_offset];
        let cache = self
            .schema_cache
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();

        let mut start_byte = clamped_offset;
        for (idx, ch) in before_cursor.char_indices().rev() {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                start_byte = idx;
            } else {
                break;
            }
        }
        let token_lower = before_cursor[start_byte..clamped_offset].to_lowercase();
        let replace_range = LspRange {
            start: offset_to_position(text, start_byte),
            end: offset_to_position(text, clamped_offset),
        };
        let mut items = Vec::new();
        for obj in &cache.objects {
            if token_lower.is_empty() || obj.name.to_lowercase().contains(&token_lower) {
                items.push(make_item(
                    &obj.name,
                    CompletionItemKind::CLASS,
                    Some("MongoDB collection".to_string()),
                    replace_range,
                ));
            }
        }
        for snippet in [
            "find({})",
            "findOne({})",
            "aggregate([])",
            "countDocuments({})",
            "insertOne({})",
            "updateOne({}, {$set: {}})",
            "deleteMany({})",
        ] {
            if token_lower.is_empty() || snippet.to_lowercase().starts_with(&token_lower) {
                items.push(make_item(
                    snippet,
                    CompletionItemKind::METHOD,
                    Some("MongoDB query helper".to_string()),
                    replace_range,
                ));
            }
        }
        items.truncate(40);
        Task::ready(Ok(CompletionResponse::Array(items)))
    }
}

pub struct SqlCompletionProvider {
    pub schema_cache: Arc<RwLock<SqlSchemaCache>>,
}

impl SqlCompletionProvider {
    pub fn new(schema_cache: Arc<RwLock<SqlSchemaCache>>) -> Self {
        Self { schema_cache }
    }
}

impl CompletionProvider for SqlCompletionProvider {
    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        new_text
            .chars()
            .any(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == ' ')
    }

    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: CompletionContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let full_text = text.to_string();
        let clamped_offset = offset.min(full_text.len());
        let prefix_text = &full_text[..clamped_offset];
        let cache = self
            .schema_cache
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();

        let items = compute_sql_completions(&full_text, prefix_text, &cache, text, clamped_offset);
        Task::ready(Ok(CompletionResponse::Array(items)))
    }
}

fn compute_sql_completions(
    full_sql: &str,
    before_cursor: &str,
    cache: &SqlSchemaCache,
    rope: &Rope,
    offset: usize,
) -> Vec<CompletionItem> {
    // Determine token prefix right before cursor (supports `alias.col` and `word`)
    let mut start_byte = offset;
    for (idx, ch) in before_cursor.char_indices().rev() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            start_byte = idx;
        } else {
            break;
        }
    }
    let current_token = &before_cursor[start_byte..offset];

    let cursor_pos = offset_to_position(rope, offset);

    // Case 1: `table_or_alias.col_prefix`
    if let Some((qualifier, col_prefix)) = current_token.split_once('.') {
        let qualifier_lower = qualifier.to_lowercase();
        let col_prefix_lower = col_prefix.to_lowercase();
        let dot_start_byte = start_byte + qualifier.len() + 1;
        let replace_range = LspRange {
            start: offset_to_position(rope, dot_start_byte),
            end: cursor_pos,
        };

        let aliases = extract_table_aliases(full_sql);
        let resolved_table = aliases
            .get(&qualifier_lower)
            .cloned()
            .unwrap_or(qualifier_lower);

        let mut items = Vec::new();
        for (tbl_name, cols) in &cache.columns_by_table {
            if tbl_name.eq_ignore_ascii_case(&resolved_table) {
                for c in cols {
                    if col_prefix_lower.is_empty()
                        || c.name.to_lowercase().contains(&col_prefix_lower)
                    {
                        items.push(make_item(
                            &c.name,
                            CompletionItemKind::FIELD,
                            Some(format!("{} · {}", tbl_name, c.data_type)),
                            replace_range,
                        ));
                    }
                }
            }
        }
        return items;
    }

    let word_lower = current_token.to_lowercase();
    let replace_range = LspRange {
        start: offset_to_position(rope, start_byte),
        end: cursor_pos,
    };

    // Detect previous SQL keyword to rank tables vs columns vs keywords
    let before_word = before_cursor[..start_byte].trim_end();
    let prev_kw = before_word
        .split_whitespace()
        .last()
        .unwrap_or("")
        .to_uppercase();
    let expects_table = matches!(
        prev_kw.as_str(),
        "FROM" | "JOIN" | "INTO" | "UPDATE" | "TABLE" | "TRUNCATE"
    );

    let mut items = Vec::new();

    if expects_table {
        for obj in &cache.objects {
            if word_lower.is_empty() || obj.name.to_lowercase().contains(&word_lower) {
                items.push(make_item(
                    &obj.name,
                    CompletionItemKind::CLASS,
                    Some(format!(
                        "{}{}",
                        obj.kind,
                        obj.row_estimate
                            .map(|n| format!(" ({n} rows)"))
                            .unwrap_or_default()
                    )),
                    replace_range,
                ));
            }
        }
        return items;
    }

    // Add columns from tables referenced in the current query first
    let referenced = extract_referenced_tables(full_sql, &cache.objects);
    for tbl in &referenced {
        if let Some(cols) = cache.columns_by_table.get(tbl) {
            for c in cols {
                if word_lower.is_empty() || c.name.to_lowercase().contains(&word_lower) {
                    items.push(make_item(
                        &c.name,
                        CompletionItemKind::FIELD,
                        Some(format!("{tbl}.{}", c.data_type)),
                        replace_range,
                    ));
                }
            }
        }
    }

    // Add table names
    for obj in &cache.objects {
        if word_lower.is_empty() || obj.name.to_lowercase().contains(&word_lower) {
            items.push(make_item(
                &obj.name,
                CompletionItemKind::CLASS,
                Some(obj.kind.clone()),
                replace_range,
            ));
        }
    }

    // Add SQL keywords
    for kw in SQL_KEYWORDS {
        if word_lower.is_empty() || kw.to_lowercase().starts_with(&word_lower) {
            items.push(make_item(
                kw,
                CompletionItemKind::KEYWORD,
                Some("SQL keyword".to_string()),
                replace_range,
            ));
        }
    }

    items.truncate(40);
    items
}

fn make_item(
    label: &str,
    kind: CompletionItemKind,
    detail: Option<String>,
    range: LspRange,
) -> CompletionItem {
    CompletionItem {
        label: label.to_string(),
        kind: Some(kind),
        detail,
        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
            range,
            new_text: label.to_string(),
        })),
        ..Default::default()
    }
}

fn offset_to_position(rope: &Rope, byte_offset: usize) -> Position {
    rope.offset_to_position(byte_offset)
}

fn extract_table_aliases(sql: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let tokens: Vec<&str> = sql
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';' || c == '(' || c == ')')
        .filter(|s| !s.is_empty())
        .collect();
    for i in 0..tokens.len() {
        let upper = tokens[i].to_uppercase();
        if matches!(upper.as_str(), "FROM" | "JOIN" | "UPDATE") {
            if let Some(tbl) = tokens.get(i + 1) {
                let clean_tbl = tbl.trim_matches('"').trim_matches('`');
                let tbl_short = clean_tbl.split('.').last().unwrap_or(clean_tbl).to_lowercase();
                if let Some(next) = tokens.get(i + 2) {
                    let next_up = next.to_uppercase();
                    if next_up == "AS" {
                        if let Some(alias) = tokens.get(i + 3) {
                            map.insert(alias.to_lowercase(), tbl_short.clone());
                        }
                    } else if !SQL_KEYWORDS.iter().any(|k| *k == next_up) {
                        map.insert(next.to_lowercase(), tbl_short.clone());
                    }
                }
            }
        }
    }
    map
}

fn extract_referenced_tables(sql: &str, objects: &[DbObject]) -> Vec<String> {
    let lower = sql.to_lowercase();
    objects
        .iter()
        .filter(|o| lower.contains(&o.name.to_lowercase()))
        .map(|o| o.name.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlparser_catches_syntax_errors_and_accepts_valid_postgres() {
        let ok = validate_sql("SELECT id, name FROM users WHERE id > 10;", DbDriver::Postgres);
        assert!(ok.is_empty());

        let bad = validate_sql("SELECT FROMM users WHERE;", DbDriver::Postgres);
        assert!(!bad.is_empty());
    }

    #[test]
    fn completions_suggest_columns_and_tables() {
        let mut cache = SqlSchemaCache::default();
        cache.objects.push(DbObject {
            name: "orders".into(),
            schema: Some("public".into()),
            kind: "table".into(),
            row_estimate: Some(12),
        });
        cache.columns_by_table.insert(
            "orders".into(),
            vec![TableColumnInfo {
                name: "order_total".into(),
                data_type: "numeric".into(),
                nullable: false,
                default_value: None,
                is_primary_key: false,
            }],
        );

        let sql = "SELECT o.ord FROM orders o";
        let rope = Rope::from(sql);
        let items = compute_sql_completions(sql, &sql[..12], &cache, &rope, 12);
        assert!(items.iter().any(|i| i.label == "order_total"));

        // Redis completion provider must suggest Redis commands & keys, never SQL keywords
        cache.objects.push(DbObject {
            name: "session:user_1".into(),
            schema: Some("db0".into()),
            kind: "string".into(),
            row_estimate: None,
        });
        let r_cmd_rope = Rope::from("HGE");
        let r_cmds = compute_redis_completions("HGE", &cache, &r_cmd_rope, 3);
        assert!(r_cmds.iter().any(|i| i.label == "HGET"));
        assert!(!r_cmds.iter().any(|i| i.label == "SELECT"));

        let r_key_rope = Rope::from("GET ses");
        let r_keys = compute_redis_completions("GET ses", &cache, &r_key_rope, 7);
        assert!(r_keys.iter().any(|i| i.label == "session:user_1"));
    }
}
