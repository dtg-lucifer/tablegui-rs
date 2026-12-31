use crate::models::{CellValue, QueryResult, TableStructure};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodegenLang {
    Rust,
    TypeScript,
    Go,
    SqlDdl,
}

impl CodegenLang {
    pub const ALL: [CodegenLang; 4] = [
        CodegenLang::Rust,
        CodegenLang::TypeScript,
        CodegenLang::Go,
        CodegenLang::SqlDdl,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            CodegenLang::Rust => "Rust",
            CodegenLang::TypeScript => "TypeScript",
            CodegenLang::Go => "Go",
            CodegenLang::SqlDdl => "SQL DDL",
        }
    }

    pub fn highlighter_id(&self) -> &'static str {
        match self {
            CodegenLang::Rust => "rust",
            CodegenLang::TypeScript => "typescript",
            CodegenLang::Go => "go",
            CodegenLang::SqlDdl => "sql",
        }
    }
}

fn to_pascal_case(s: &str) -> String {
    let mut out = String::new();
    for part in s.split(|c: char| !c.is_alphanumeric()) {
        if part.is_empty() {
            continue;
        }
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(&chars.as_str().to_lowercase());
        }
    }
    if out.is_empty() {
        "Record".to_string()
    } else {
        out
    }
}

fn rust_type(sql_type: &str, nullable: bool) -> String {
    let u = sql_type.to_uppercase();
    let base = if u.contains("BOOL") {
        "bool"
    } else if u.contains("BIGINT") || u == "INT8" {
        "i64"
    } else if u.contains("SMALLINT") || u == "INT2" {
        "i16"
    } else if u.contains("INT") || u == "INT4" {
        "i32"
    } else if u.contains("DOUBLE") || u.contains("FLOAT") || u.contains("REAL") {
        "f64"
    } else if u.contains("NUMERIC") || u.contains("DECIMAL") {
        "String"
    } else if u.contains("UUID") {
        "uuid::Uuid"
    } else if u.contains("TIMESTAMP") {
        "chrono::DateTime<chrono::Utc>"
    } else if u.contains("JSON") {
        "serde_json::Value"
    } else if u.contains("BYTEA") || u.contains("BLOB") {
        "Vec<u8>"
    } else {
        "String"
    };
    if nullable {
        format!("Option<{base}>")
    } else {
        base.to_string()
    }
}

fn ts_type(sql_type: &str, nullable: bool) -> String {
    let u = sql_type.to_uppercase();
    let base = if u.contains("BOOL") {
        "boolean"
    } else if u.contains("INT")
        || u.contains("FLOAT")
        || u.contains("DOUBLE")
        || u.contains("REAL")
        || u.contains("NUMERIC")
        || u.contains("DECIMAL")
    {
        "number"
    } else if u.contains("JSON") {
        "Record<string, unknown>"
    } else {
        "string"
    };
    if nullable {
        format!("{base} | null")
    } else {
        base.to_string()
    }
}

fn go_type(sql_type: &str, nullable: bool) -> String {
    let u = sql_type.to_uppercase();
    let base = if u.contains("BOOL") {
        "bool"
    } else if u.contains("BIGINT") || u == "INT8" {
        "int64"
    } else if u.contains("INT") {
        "int"
    } else if u.contains("FLOAT")
        || u.contains("DOUBLE")
        || u.contains("REAL")
        || u.contains("NUMERIC")
        || u.contains("DECIMAL")
    {
        "float64"
    } else if u.contains("TIMESTAMP") || u.contains("DATE") {
        "time.Time"
    } else if u.contains("BYTEA") || u.contains("BLOB") {
        "[]byte"
    } else {
        "string"
    };
    if nullable && !base.starts_with("[]") {
        format!("*{base}")
    } else {
        base.to_string()
    }
}

pub fn generate_code(structure: &TableStructure, lang: CodegenLang) -> String {
    let struct_name = to_pascal_case(&structure.object_name);
    match lang {
        CodegenLang::Rust => {
            let mut out = format!(
                "#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]\npub struct {struct_name} {{\n"
            );
            for col in &structure.columns {
                let ty = rust_type(&col.data_type, col.nullable && !col.is_primary_key);
                out.push_str(&format!("    pub {}: {ty},\n", col.name));
            }
            out.push('}');
            out
        }
        CodegenLang::TypeScript => {
            let mut out = format!("export interface {struct_name} {{\n");
            for col in &structure.columns {
                let ty = ts_type(&col.data_type, col.nullable && !col.is_primary_key);
                out.push_str(&format!("  {}: {ty};\n", col.name));
            }
            out.push('}');
            out
        }
        CodegenLang::Go => {
            let mut out = format!("type {struct_name} struct {{\n");
            for col in &structure.columns {
                let field_name = to_pascal_case(&col.name);
                let ty = go_type(&col.data_type, col.nullable && !col.is_primary_key);
                out.push_str(&format!(
                    "    {field_name} {ty} `json:\"{}\" db:\"{}\"`\n",
                    col.name, col.name
                ));
            }
            out.push('}');
            out
        }
        CodegenLang::SqlDdl => {
            let mut lines = Vec::new();
            let mut pks = Vec::new();
            for col in &structure.columns {
                let null_sql = if col.nullable && !col.is_primary_key {
                    ""
                } else {
                    " NOT NULL"
                };
                let def_sql = col
                    .default_value
                    .as_ref()
                    .map(|d| format!(" DEFAULT {d}"))
                    .unwrap_or_default();
                lines.push(format!("  \"{}\" {}{}{}", col.name, col.data_type, null_sql, def_sql));
                if col.is_primary_key {
                    pks.push(format!("\"{}\"", col.name));
                }
            }
            if !pks.is_empty() {
                lines.push(format!("  PRIMARY KEY ({})", pks.join(", ")));
            }
            for fk in &structure.foreign_keys {
                lines.push(format!(
                    "  CONSTRAINT \"{}\" FOREIGN KEY (\"{}\") REFERENCES \"{}\" (\"{}\")",
                    fk.constraint_name, fk.column_name, fk.target_table, fk.target_column
                ));
            }
            format!(
                "CREATE TABLE \"{}\" (\n{}\n);",
                structure.object_name,
                lines.join(",\n")
            )
        }
    }
}

pub fn export_result_csv(res: &QueryResult) -> String {
    let mut out = String::new();
    let escape_csv = |s: &str| -> String {
        if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
            format!("\"{}\"", s.replace('"', "\"\""))
        } else {
            s.to_string()
        }
    };
    let header: Vec<String> = res.columns.iter().map(|c| escape_csv(c)).collect();
    out.push_str(&header.join(","));
    out.push('\n');

    for row in &res.rows {
        let fields: Vec<String> = row
            .iter()
            .map(|c| {
                if c.is_null() {
                    String::new()
                } else {
                    escape_csv(&c.display())
                }
            })
            .collect();
        out.push_str(&fields.join(","));
        out.push('\n');
    }
    out
}

pub fn export_result_json(res: &QueryResult) -> String {
    let rows_json: Vec<serde_json::Value> = res
        .rows
        .iter()
        .map(|row| {
            let mut map = serde_json::Map::new();
            for (i, col) in res.columns.iter().enumerate() {
                let val = match row.get(i) {
                    Some(CellValue::Null) | None => serde_json::Value::Null,
                    Some(CellValue::Bool(b)) => serde_json::Value::Bool(*b),
                    Some(CellValue::Int(n)) => serde_json::json!(n),
                    Some(CellValue::Float(f)) => serde_json::json!(f),
                    Some(CellValue::Text(s)) | Some(CellValue::Json(s)) => {
                        serde_json::Value::String(s.clone())
                    }
                    Some(CellValue::Bytes(b)) => serde_json::Value::String(hex::encode(b)),
                };
                map.insert(col.clone(), val);
            }
            serde_json::Value::Object(map)
        })
        .collect();
    serde_json::to_string_pretty(&rows_json).unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaHealthSeverity {
    Warning,
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaFinding {
    pub severity: SchemaHealthSeverity,
    pub title: String,
    pub detail: String,
    pub fix_sql: Option<String>,
}

/// Purely in-memory schema lint checks over already-loaded metadata (zero DB / background overhead).
pub fn lint_table_structure(structure: &TableStructure) -> Vec<SchemaFinding> {
    let mut findings = Vec::new();
    if structure.columns.is_empty() {
        return findings;
    }

    let tbl = &structure.object_name;
    let has_pk = structure.columns.iter().any(|c| c.is_primary_key);
    if !has_pk {
        findings.push(SchemaFinding {
            severity: SchemaHealthSeverity::Warning,
            title: "Missing Primary Key".into(),
            detail: format!("Table '{tbl}' has no declared primary key; row updates/deletes may be ambiguous."),
            fix_sql: Some(format!("ALTER TABLE \"{tbl}\" ADD PRIMARY KEY (\"id\");")),
        });
    }

    for fk in &structure.foreign_keys {
        let col = &fk.column_name;
        let is_indexed = structure.indexes.iter().any(|idx| {
            leading_index_column(&idx.columns)
                .is_some_and(|lead| lead.eq_ignore_ascii_case(col))
        }) || structure
            .columns
            .iter()
            .any(|c| c.name == *col && c.is_primary_key);

        if !is_indexed {
            findings.push(SchemaFinding {
                severity: SchemaHealthSeverity::Warning,
                title: format!("Unindexed Foreign Key: {col}"),
                detail: format!(
                    "'{col}' references '{}.{}' without a leading index, which can slow JOINs and parent deletes.",
                    fk.target_table, fk.target_column
                ),
                fix_sql: Some(format!(
                    "CREATE INDEX \"idx_{tbl}_{col}\" ON \"{tbl}\" (\"{col}\");"
                )),
            });
        }
    }

    let nullable_bools: Vec<&str> = structure
        .columns
        .iter()
        .filter(|c| {
            c.nullable
                && c.data_type.to_uppercase().contains("BOOL")
                && c.default_value.is_none()
        })
        .map(|c| c.name.as_str())
        .collect();
    if !nullable_bools.is_empty() {
        findings.push(SchemaFinding {
            severity: SchemaHealthSeverity::Info,
            title: format!("Nullable Boolean ({})", nullable_bools.join(", ")),
            detail: "Consider NOT NULL DEFAULT false on boolean flags to avoid 3-valued NULL checks.".into(),
            fix_sql: None,
        });
    }

    findings
}

fn leading_index_column(idx_cols: &str) -> Option<&str> {
    let inner = if idx_cols.trim_start().to_uppercase().starts_with("CREATE ") {
        idx_cols
            .find(" USING ")
            .and_then(|u| idx_cols[u..].find('(').map(|p| u + p))
            .or_else(|| idx_cols.find('('))
            .map(|open| &idx_cols[open + 1..])
            .unwrap_or(idx_cols)
    } else {
        idx_cols
    };
    let first = inner.split(',').next()?.trim();
    let token = first
        .split_whitespace()
        .next()?
        .trim_matches(|c: char| c == '"' || c == '`' || c == '(' || c == ')');
    (!token.is_empty()).then_some(token)
}

pub fn is_sensitive_column(col_name: &str) -> bool {
    let lower = col_name.to_lowercase();
    [
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "apikey",
        "private_key",
        "salt",
        "hash",
        "ssn",
        "credit_card",
        "card_number",
        "cvv",
        "otp",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

/// Generates realistic multi-row SQL INSERT seed statements from column names and types.
pub fn generate_sample_seed_sql(structure: &TableStructure, row_count: usize) -> String {
    if structure.columns.is_empty() || row_count == 0 {
        return String::new();
    }
    let cols: Vec<String> = structure
        .columns
        .iter()
        .map(|c| format!("\"{}\"", c.name.replace('"', "\"\"")))
        .collect();
    let mut rows_sql = Vec::with_capacity(row_count);
    for idx in 1..=row_count {
        let vals: Vec<String> = structure
            .columns
            .iter()
            .map(|c| sample_value_for_column(&c.name, &c.data_type, idx))
            .collect();
        rows_sql.push(format!("  ({})", vals.join(", ")));
    }
    format!(
        "-- Sample seed rows generated from '{}' schema\nINSERT INTO \"{}\" ({})\nVALUES\n{};",
        structure.object_name,
        structure.object_name,
        cols.join(", "),
        rows_sql.join(",\n")
    )
}

fn sample_value_for_column(name: &str, sql_type: &str, idx: usize) -> String {
    let n = name.to_lowercase();
    let t = sql_type.to_uppercase();

    if t.contains("BOOL") || n.starts_with("is_") || n.starts_with("has_") || n == "active" {
        return if idx % 2 == 1 { "true" } else { "false" }.to_string();
    }
    if t.contains("UUID") {
        return format!("'00000000-0000-4000-8000-{idx:012}'");
    }
    if t.contains("INT") {
        return if n.contains("qty") || n.contains("quantity") || n.contains("count") {
            format!("{}", idx * 3)
        } else if n.contains("price") || n.contains("amount") || n.contains("cents") {
            format!("{}", idx * 1990)
        } else {
            idx.to_string()
        };
    }
    if t.contains("NUMERIC") || t.contains("DECIMAL") || t.contains("FLOAT") || t.contains("DOUBLE") || t.contains("REAL") {
        return format!("{:.2}", (idx as f64) * 24.5);
    }
    if t.contains("TIMESTAMP") || n.ends_with("_at") {
        return format!("'2026-01-{idx:02}T10:00:00Z'");
    }
    if t.contains("DATE") {
        return format!("'2026-01-{idx:02}'");
    }
    if t.contains("JSON") {
        return format!("'{{\"sample\": true, \"index\": {idx}}}'");
    }
    if n.contains("email") {
        return format!("'user{idx}@example.com'");
    }
    if n.contains("phone") {
        return format!("'+1555010{idx:04}'");
    }
    if n.contains("url") || n.contains("link") {
        return format!("'https://example.com/item/{idx}'");
    }
    if n.contains("slug") {
        return format!("'sample-item-{idx}'");
    }
    if n == "id" || n.ends_with("_id") {
        return format!("'sample_{idx:04}'");
    }
    if n.contains("status") {
        return if idx % 2 == 1 { "'active'" } else { "'pending'" }.to_string();
    }
    if n.contains("name") || n.contains("title") {
        return format!("'Sample {name} {idx}'");
    }
    format!("'sample_{name}_{idx}'")
}

pub fn export_result_sql_inserts(res: &QueryResult, table_name: &str) -> String {
    let tbl = if table_name.is_empty() {
        "exported_rows"
    } else {
        table_name
    };
    let cols: Vec<String> = res
        .columns
        .iter()
        .map(|c| format!("\"{}\"", c.replace('"', "\"\"")))
        .collect();
    let cols_str = cols.join(", ");
    let mut out = String::new();
    for row in &res.rows {
        let vals: Vec<String> = row.iter().map(|c| c.as_sql_literal()).collect();
        out.push_str(&format!(
            "INSERT INTO \"{tbl}\" ({cols_str}) VALUES ({});\n",
            vals.join(", ")
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::TableColumnInfo;

    #[test]
    fn codegen_and_csv_export_work() {
        let st = TableStructure {
            object_name: "order_items".into(),
            columns: vec![
                TableColumnInfo {
                    name: "id".into(),
                    data_type: "character varying".into(),
                    nullable: false,
                    default_value: None,
                    is_primary_key: true,
                },
                TableColumnInfo {
                    name: "quantity".into(),
                    data_type: "integer".into(),
                    nullable: false,
                    default_value: None,
                    is_primary_key: false,
                },
                TableColumnInfo {
                    name: "note".into(),
                    data_type: "text".into(),
                    nullable: true,
                    default_value: None,
                    is_primary_key: false,
                },
            ],
            indexes: Vec::new(),
            foreign_keys: Vec::new(),
        };

        let rust_code = generate_code(&st, CodegenLang::Rust);
        assert!(rust_code.contains("pub struct OrderItems"));
        assert!(rust_code.contains("pub quantity: i32"));
        assert!(rust_code.contains("pub note: Option<String>"));

        let ts_code = generate_code(&st, CodegenLang::TypeScript);
        assert!(ts_code.contains("export interface OrderItems"));
        assert!(ts_code.contains("note: string | null"));

        let qr = QueryResult {
            columns: vec!["id".into(), "name".into()],
            column_types: vec!["text".into(), "text".into()],
            rows: vec![vec![
                CellValue::Text("1".into()),
                CellValue::Text("A, \"B\"".into()),
            ]],
            affected_rows: None,
            elapsed_ms: 1,
            message: None,
        };
        let csv = export_result_csv(&qr);
        assert!(csv.contains("\"A, \"\"B\"\"\""));

        let findings = lint_table_structure(&st);
        assert!(findings.is_empty());

        let mut fk_st = st.clone();
        fk_st.foreign_keys.push(crate::models::ForeignKeyInfo {
            constraint_name: "fk_merchant".into(),
            column_name: "merchant_id".into(),
            target_schema: Some("public".into()),
            target_table: "merchants".into(),
            target_column: "id".into(),
        });
        assert_eq!(lint_table_structure(&fk_st).len(), 1);
        fk_st.indexes.push(crate::models::TableIndexInfo {
            name: "idx_merchant".into(),
            columns: "CREATE INDEX idx_merchant ON public.order_items USING btree (\"merchant_id\", quantity DESC) WHERE (merchant_id IS NOT NULL)".into(),
            is_unique: false,
        });
        assert!(lint_table_structure(&fk_st).is_empty());

        assert!(is_sensitive_column("password_hash"));
        assert!(!is_sensitive_column("display_name"));

        let seed = generate_sample_seed_sql(&st, 2);
        assert!(seed.contains("INSERT INTO \"order_items\""));
        assert!(seed.contains("'sample_"));
    }
}
