use crate::models::{
    CellValue, ConnectionConfig, DbObject, QueryResult, TableColumnInfo, TableIndexInfo,
    TableStructure,
};
use anyhow::{Context, Result, bail};
use futures::TryStreamExt;
use mongodb::{
    Client, Database,
    bson::{Bson, Document, doc},
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::OnceLock;
use std::time::Instant;
use tokio::sync::Mutex;

static MONGO_POOL: OnceLock<Mutex<HashMap<String, Client>>> = OnceLock::new();

fn mongo_uri(config: &ConnectionConfig) -> String {
    let host = config.host.trim();
    if host.starts_with("mongodb://") || host.starts_with("mongodb+srv://") {
        return host.to_string();
    }
    let port = if config.port == 0 { 27017 } else { config.port };
    if !config.username.trim().is_empty() {
        format!(
            "mongodb://{}:{}@{}:{}/{}?authSource=admin",
            config.username.trim(),
            config.password,
            host,
            port,
            config.database.trim()
        )
    } else {
        format!("mongodb://{host}:{port}/{}", config.database.trim())
    }
}

async fn connect_mongo(config: &ConnectionConfig) -> Result<(Client, Database)> {
    let uri = mongo_uri(config);
    let pool = MONGO_POOL.get_or_init(|| Mutex::new(HashMap::new()));
    let client = {
        let guard = pool.lock().await;
        guard.get(&uri).cloned()
    };

    let client = match client {
        Some(c) => c,
        None => {
            let mut opts = mongodb::options::ClientOptions::parse(&uri)
                .await
                .context("Invalid MongoDB connection URI")?;
            opts.connect_timeout = Some(std::time::Duration::from_secs(8));
            opts.server_selection_timeout = Some(std::time::Duration::from_secs(8));
            let c = Client::with_options(opts)?;
            let mut guard = pool.lock().await;
            guard.insert(uri, c.clone());
            c
        }
    };

    let db_name = if config.database.trim().is_empty() {
        "admin"
    } else {
        config.database.trim()
    };
    let db = client.database(db_name);
    Ok((client, db))
}

pub async fn test_connection(config: &ConnectionConfig) -> Result<String> {
    let (_, db) = connect_mongo(config).await?;
    let res = db.run_command(doc! { "ping": 1 }).await?;
    Ok(format!("Connected to MongoDB (ping={})", res.get_f64("ok").unwrap_or(1.0)))
}

pub async fn list_objects(config: &ConnectionConfig) -> Result<Vec<DbObject>> {
    let (_, db) = connect_mongo(config).await?;
    let mut names = db.list_collection_names().await?;
    names.sort();
    let mut out = Vec::with_capacity(names.len());
    for name in names {
        let count = db
            .collection::<Document>(&name)
            .estimated_document_count()
            .await
            .ok()
            .map(|c| c as i64);
        out.push(DbObject {
            name,
            schema: Some(db.name().to_string()),
            kind: "collection".to_string(),
            row_estimate: count,
        });
    }
    Ok(out)
}

fn bson_type_name(val: &Bson) -> &'static str {
    match val {
        Bson::Double(_) => "Double",
        Bson::String(_) => "String",
        Bson::Array(_) => "Array",
        Bson::Document(_) => "Document",
        Bson::Boolean(_) => "Boolean",
        Bson::Int32(_) => "Int32",
        Bson::Int64(_) => "Int64",
        Bson::ObjectId(_) => "ObjectId",
        Bson::DateTime(_) => "DateTime",
        Bson::Null => "Null",
        Bson::Decimal128(_) => "Decimal128",
        Bson::Binary(_) => "Binary",
        _ => "Bson",
    }
}

fn bson_to_cell(val: &Bson) -> CellValue {
    match val {
        Bson::Null | Bson::Undefined => CellValue::Null,
        Bson::Boolean(b) => CellValue::Bool(*b),
        Bson::Int32(i) => CellValue::Int(*i as i64),
        Bson::Int64(i) => CellValue::Int(*i),
        Bson::Double(f) => CellValue::Float(*f),
        Bson::String(s) => CellValue::Text(s.clone()),
        Bson::ObjectId(oid) => CellValue::Text(oid.to_hex()),
        Bson::DateTime(dt) => CellValue::Text(dt.try_to_rfc3339_string().unwrap_or_else(|_| dt.to_string())),
        Bson::Document(_) | Bson::Array(_) => {
            let json = serde_json::to_string(&val.clone().into_relaxed_extjson())
                .unwrap_or_else(|_| format!("{val}"));
            CellValue::Json(json)
        }
        Bson::Binary(bin) => CellValue::Bytes(bin.bytes.clone()),
        other => CellValue::Text(format!("{other}")),
    }
}

pub async fn describe_object(
    config: &ConnectionConfig,
    object: &DbObject,
) -> Result<TableStructure> {
    let (_, db) = connect_mongo(config).await?;
    let coll = db.collection::<Document>(&object.name);
    let mut cursor = coll.find(doc! {}).limit(50).await?;

    let mut field_types: BTreeMap<String, BTreeSet<&'static str>> = BTreeMap::new();
    while let Some(doc) = cursor.try_next().await? {
        for (k, v) in doc.iter() {
            field_types
                .entry(k.clone())
                .or_default()
                .insert(bson_type_name(v));
        }
    }

    let columns = field_types
        .into_iter()
        .map(|(name, types)| {
            let type_list: Vec<&str> = types.into_iter().collect();
            let nullable = type_list.contains(&"Null") || name != "_id";
            TableColumnInfo {
                is_primary_key: name == "_id",
                name,
                data_type: type_list.join(" | "),
                nullable,
                default_value: None,
            }
        })
        .collect();

    let mut idx_cursor = coll.list_indexes().await?;
    let mut indexes = Vec::new();
    while let Some(idx) = idx_cursor.try_next().await? {
        let name = idx
            .options
            .as_ref()
            .and_then(|o| o.name.clone())
            .unwrap_or_else(|| "index".to_string());
        let is_unique = idx
            .options
            .as_ref()
            .and_then(|o| o.unique)
            .unwrap_or(false);
        let keys = serde_json::to_string(&idx.keys).unwrap_or_default();
        indexes.push(TableIndexInfo {
            name,
            columns: keys,
            is_unique,
        });
    }

    Ok(TableStructure {
        object_name: object.name.clone(),
        columns,
        indexes,
        foreign_keys: Vec::new(),
    })
}

fn docs_to_query_result(docs: Vec<Document>, elapsed_ms: u128) -> QueryResult {
    if docs.is_empty() {
        return QueryResult {
            columns: vec!["_id".to_string()],
            column_types: vec!["ObjectId".to_string()],
            rows: Vec::new(),
            affected_rows: None,
            elapsed_ms,
            message: Some("0 documents".to_string()),
        };
    }

    let mut key_set = BTreeSet::new();
    for d in &docs {
        for k in d.keys() {
            key_set.insert(k.clone());
        }
    }
    let mut columns = Vec::new();
    if key_set.remove("_id") {
        columns.push("_id".to_string());
    }
    columns.extend(key_set);

    let column_types = vec!["bson".to_string(); columns.len()];
    let rows = docs
        .into_iter()
        .map(|d| {
            columns
                .iter()
                .map(|k| d.get(k).map(bson_to_cell).unwrap_or(CellValue::Null))
                .collect()
        })
        .collect();

    QueryResult {
        columns,
        column_types,
        rows,
        affected_rows: None,
        elapsed_ms,
        message: None,
    }
}

pub async fn fetch_rows(
    config: &ConnectionConfig,
    object: &DbObject,
    where_clause: Option<&str>,
    limit: usize,
    offset: usize,
) -> Result<QueryResult> {
    let start = Instant::now();
    let (_, db) = connect_mongo(config).await?;
    let coll = db.collection::<Document>(&object.name);
    let filter: Document = match where_clause.map(str::trim).filter(|s| !s.is_empty()) {
        Some(json_str) => serde_json::from_str(json_str)
            .context("MongoDB filter must be valid JSON (e.g. {\"status\": \"active\"})")?,
        None => doc! {},
    };
    let cursor = coll
        .find(filter)
        .skip(offset as u64)
        .limit(limit as i64)
        .await?;
    let docs: Vec<Document> = cursor.try_collect().await?;
    Ok(docs_to_query_result(docs, start.elapsed().as_millis()))
}

pub async fn execute_query(
    config: &ConnectionConfig,
    query: &str,
    read_only: bool,
    max_rows: Option<usize>,
) -> Result<QueryResult> {
    let start = Instant::now();
    let raw = query.trim();
    if raw.is_empty() {
        bail!("Query is empty");
    }

    let (_, db) = connect_mongo(config).await?;
    let cap = max_rows.unwrap_or(500) as i64;

    // Support raw JSON command object: {"ping": 1}
    if raw.starts_with('{') {
        if read_only
            && (raw.contains("\"insert\"")
                || raw.contains("\"update\"")
                || raw.contains("\"delete\"")
                || raw.contains("\"drop"))
        {
            bail!("Blocked mutating MongoDB command in Read-Only mode");
        }
        let cmd_doc: Document = serde_json::from_str(raw)
            .context("Invalid MongoDB JSON command")?;
        let res = db.run_command(cmd_doc).await?;
        return Ok(docs_to_query_result(vec![res], start.elapsed().as_millis()));
    }

    // Support db.<collection>.<op>(<json_args>)
    let trimmed = raw.strip_prefix("db.").unwrap_or(raw);
    let Some((coll_name, rest)) = trimmed.split_once('.') else {
        bail!("Use MongoDB syntax: db.<collection>.find({{}}) or a JSON command {{...}}");
    };
    let coll = db.collection::<Document>(coll_name.trim());
    let rest = rest.trim().trim_end_matches(';');

    if let Some(inner) = strip_call(rest, "find") {
        let filter: Document = if inner.trim().is_empty() {
            doc! {}
        } else {
            serde_json::from_str(inner).context("Invalid JSON filter in find(...)")?
        };
        let docs: Vec<Document> = coll.find(filter).limit(cap).await?.try_collect().await?;
        Ok(docs_to_query_result(docs, start.elapsed().as_millis()))
    } else if let Some(inner) = strip_call(rest, "aggregate") {
        let pipeline: Vec<Document> =
            serde_json::from_str(inner).context("aggregate(...) expects a JSON array of stages")?;
        let docs: Vec<Document> = coll.aggregate(pipeline).await?.try_collect().await?;
        Ok(docs_to_query_result(docs, start.elapsed().as_millis()))
    } else if let Some(inner) = strip_call(rest, "countDocuments") {
        let filter: Document = if inner.trim().is_empty() {
            doc! {}
        } else {
            serde_json::from_str(inner)?
        };
        let count = coll.count_documents(filter).await?;
        Ok(QueryResult::empty_message(
            format!("count = {count}"),
            start.elapsed().as_millis(),
        ))
    } else if let Some(inner) = strip_call(rest, "insertOne") {
        if read_only {
            bail!("Blocked insertOne in Read-Only mode");
        }
        let doc_val: Document = serde_json::from_str(inner)?;
        let res = coll.insert_one(doc_val).await?;
        Ok(QueryResult::empty_message(
            format!("Inserted _id: {}", res.inserted_id),
            start.elapsed().as_millis(),
        ))
    } else if let Some(inner) = strip_call(rest, "deleteMany") {
        if read_only {
            bail!("Blocked deleteMany in Read-Only mode");
        }
        let filter: Document = serde_json::from_str(inner)?;
        let res = coll.delete_many(filter).await?;
        Ok(QueryResult::empty_message(
            format!("Deleted {} document(s)", res.deleted_count),
            start.elapsed().as_millis(),
        ))
    } else {
        bail!("Unsupported MongoDB operation '{rest}'. Supported: find, aggregate, countDocuments, insertOne, deleteMany, or raw JSON command.")
    }
}

fn strip_call<'a>(expr: &'a str, method: &str) -> Option<&'a str> {
    let prefix = format!("{method}(");
    expr.strip_prefix(&prefix)?.strip_suffix(')')
}

fn parse_id_bson(pk_val: &CellValue) -> Bson {
    match pk_val {
        CellValue::Text(s) => {
            if let Ok(oid) = mongodb::bson::oid::ObjectId::parse_str(s) {
                Bson::ObjectId(oid)
            } else {
                Bson::String(s.clone())
            }
        }
        CellValue::Int(i) => Bson::Int64(*i),
        other => Bson::String(other.display()),
    }
}

pub async fn update_cell(
    config: &ConnectionConfig,
    object: &DbObject,
    pk_col: &str,
    pk_val: &CellValue,
    target_col: &str,
    new_val: Option<&str>,
) -> Result<()> {
    let (_, db) = connect_mongo(config).await?;
    let coll = db.collection::<Document>(&object.name);
    let filter = doc! { pk_col: parse_id_bson(pk_val) };
    let new_bson = match new_val {
        None => Bson::Null,
        Some(s) => {
            if let Ok(json_v) = serde_json::from_str::<serde_json::Value>(s) {
                mongodb::bson::to_bson(&json_v).unwrap_or_else(|_| Bson::String(s.to_string()))
            } else {
                Bson::String(s.to_string())
            }
        }
    };
    coll.update_one(filter, doc! { "$set": { target_col: new_bson } })
        .await?;
    Ok(())
}

pub async fn delete_row(
    config: &ConnectionConfig,
    object: &DbObject,
    pk_col: &str,
    pk_val: &CellValue,
) -> Result<()> {
    let (_, db) = connect_mongo(config).await?;
    let coll = db.collection::<Document>(&object.name);
    coll.delete_one(doc! { pk_col: parse_id_bson(pk_val) }).await?;
    Ok(())
}
