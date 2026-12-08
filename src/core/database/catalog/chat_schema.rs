use super::quote_identifier;
use crate::database::{Cell, DriverKind, ResultSet};
use anyhow::{Context, Result, ensure};
use mongodb::bson::{Bson, spec::ElementType};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub enum ChatSchema {
    Tables(Vec<ChatTable>),
    Collections(Vec<ChatCollection>),
    Indices(Vec<ChatIndex>),
    Redis { database: u32 },
}

#[derive(Clone, Debug, Serialize)]
pub struct ChatTable {
    table: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    comment: Option<String>,
    columns: Vec<ChatColumn>,
}

#[derive(Clone, Debug, Serialize)]
struct ChatColumn {
    name: String,
    data_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    comment: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ChatCollection {
    collection: String,
    fields: Vec<ChatField>,
    #[serde(skip)]
    is_collection: bool,
    #[serde(skip)]
    uuid: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
struct ChatField {
    path: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    types: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ChatIndex {
    index: String,
    fields: Vec<ChatField>,
}

impl ChatSchema {
    pub(crate) fn from_elasticsearch_mapping(value: &Value) -> Result<Self> {
        let entries = value
            .as_object()
            .context("Elasticsearch 索引映射格式无效")?;
        let mut indices = Vec::with_capacity(entries.len());
        for (name, entry) in entries {
            let mapping = entry["mappings"]
                .as_object()
                .context("Elasticsearch 索引映射格式无效")?;
            let mut fields = Vec::new();
            for key in ["properties", "runtime"] {
                if let Some(properties) = mapping.get(key).and_then(Value::as_object) {
                    collect_elasticsearch_fields(properties, &mut Vec::new(), &mut fields);
                }
            }
            fields.sort_by(|a, b| a.path.cmp(&b.path));
            indices.push(ChatIndex {
                index: name.clone(),
                fields,
            });
        }
        indices.sort_by(|a, b| a.index.cmp(&b.index));
        Ok(Self::Indices(indices))
    }

    // Each driver projects namespace, table name, table comment, field name,
    // type, and field comment. The query orders the fields by their ordinal.
    pub(crate) fn from_rows(kind: DriverKind, result: ResultSet) -> Result<Self> {
        ensure!(!result.truncated(), "数据库结构目录返回不完整");
        let mut tables = BTreeMap::new();
        for row in result.rows {
            let [
                Cell::Text(namespace),
                Cell::Text(name),
                table_comment,
                column,
                data_type,
                column_comment,
            ] = <[Cell; 6]>::try_from(row)
                .map_err(|_| anyhow::anyhow!("数据库目录返回了无效的表结构"))?
            else {
                anyhow::bail!("数据库目录返回了无效的表名");
            };
            let table = tables
                .entry(format!(
                    "{}.{}",
                    quote_identifier(kind, &namespace),
                    quote_identifier(kind, &name)
                ))
                .or_insert_with(|| (comment(table_comment), Vec::new()));
            match (column, data_type) {
                (Cell::Text(name), Cell::Text(data_type)) => table.1.push(ChatColumn {
                    name,
                    data_type,
                    comment: comment(column_comment),
                }),
                (Cell::Null, Cell::Null) => {}
                _ => anyhow::bail!("数据库目录返回了无效的字段结构"),
            }
        }
        Ok(Self::Tables(
            tables
                .into_iter()
                .map(|(table, (comment, columns))| ChatTable {
                    table,
                    comment,
                    columns,
                })
                .collect(),
        ))
    }
}

fn collect_elasticsearch_fields(
    properties: &serde_json::Map<String, Value>,
    path: &mut Vec<String>,
    fields: &mut Vec<ChatField>,
) {
    for (name, property) in properties {
        let kind = property["type"]
            .as_str()
            .or_else(|| property["properties"].is_object().then_some("object"));
        let Some(kind) = kind else { continue };
        path.push(name.clone());
        fields.push(ChatField {
            path: path.clone(),
            types: vec![kind.to_owned()],
        });
        for key in ["properties", "fields"] {
            if let Some(children) = property[key].as_object() {
                collect_elasticsearch_fields(children, path, fields);
            }
        }
        path.pop();
    }
}

impl ChatCollection {
    pub(crate) fn from_catalog(entries: Vec<Value>) -> Result<Vec<Self>> {
        let mut collections = Vec::with_capacity(entries.len());
        for entry in entries {
            let name = entry["name"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("MongoDB 目录返回了无效的集合名"))?;
            if name.starts_with("system.") {
                continue;
            }
            let mut fields = Vec::new();
            collect_fields(
                &entry["options"]["validator"]["$jsonSchema"],
                &mut Vec::new(),
                &mut fields,
            );
            collections.push(Self {
                collection: name.to_owned(),
                fields,
                is_collection: matches!(entry["type"].as_str(), Some("collection" | "timeseries")),
                uuid: entry
                    .pointer("/info/uuid/$binary/base64")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            });
        }
        collections.sort_by(|a, b| a.collection.cmp(&b.collection));
        Ok(collections)
    }

    pub(crate) fn sample_target(&self) -> Option<&str> {
        (self.is_collection && self.fields.is_empty()).then_some(self.collection.as_str())
    }

    pub(crate) fn reuse_sample(&mut self, cached: &Self) -> bool {
        if self.uuid != cached.uuid {
            return false;
        }
        self.fields.clone_from(&cached.fields);
        true
    }

    pub(crate) fn infer_fields(&mut self, samples: &[Bson]) {
        let mut observed = BTreeMap::new();
        for sample in samples {
            if let Bson::Document(_) = sample {
                collect_sample_fields(sample, &mut Vec::new(), &mut observed);
            }
        }
        self.fields = observed
            .into_iter()
            .map(|(path, types)| ChatField {
                path,
                types: types.into_iter().map(str::to_owned).collect(),
            })
            .collect();
    }
}

// Only document keys and BSON type tags cross into the model schema.
fn collect_sample_fields(
    value: &Bson,
    path: &mut Vec<String>,
    fields: &mut BTreeMap<Vec<String>, BTreeSet<&'static str>>,
) {
    match value {
        Bson::Document(document) => {
            for (name, field) in document {
                path.push(name.to_owned());
                fields
                    .entry(path.clone())
                    .or_default()
                    .insert(bson_type(field.element_type()));
                collect_sample_fields(field, path, fields);
                path.pop();
            }
        }
        Bson::Array(elements) => {
            for element in elements {
                collect_sample_fields(element, path, fields);
            }
        }
        _ => {}
    }
}

fn bson_type(kind: ElementType) -> &'static str {
    match kind {
        ElementType::Double => "double",
        ElementType::String => "string",
        ElementType::EmbeddedDocument => "object",
        ElementType::Array => "array",
        ElementType::Binary => "binData",
        ElementType::Undefined => "undefined",
        ElementType::ObjectId => "objectId",
        ElementType::Boolean => "bool",
        ElementType::DateTime => "date",
        ElementType::Null => "null",
        ElementType::RegularExpression => "regex",
        ElementType::DbPointer => "dbPointer",
        ElementType::JavaScriptCode => "javascript",
        ElementType::Symbol => "symbol",
        ElementType::JavaScriptCodeWithScope => "javascriptWithScope",
        ElementType::Int32 => "int",
        ElementType::Timestamp => "timestamp",
        ElementType::Int64 => "long",
        ElementType::Decimal128 => "decimal",
        ElementType::MaxKey => "maxKey",
        ElementType::MinKey => "minKey",
    }
}

fn collect_fields(schema: &Value, path: &mut Vec<String>, fields: &mut Vec<ChatField>) {
    if let Some(properties) = schema["properties"].as_object() {
        for (name, property) in properties {
            path.push(name.clone());
            let declared = property.get("bsonType").unwrap_or(&property["type"]);
            let types = declared.as_array().map_or_else(
                || declared.as_str().into_iter().collect::<Vec<_>>(),
                |types| types.iter().filter_map(Value::as_str).collect(),
            );
            let types = types
                .into_iter()
                .filter(|kind| {
                    matches!(
                        *kind,
                        "array"
                            | "binData"
                            | "bool"
                            | "boolean"
                            | "date"
                            | "decimal"
                            | "double"
                            | "int"
                            | "long"
                            | "null"
                            | "number"
                            | "object"
                            | "objectId"
                            | "regex"
                            | "string"
                            | "timestamp"
                    )
                })
                .map(str::to_owned)
                .collect();
            fields.push(ChatField {
                path: path.clone(),
                types,
            });
            collect_fields(property, path, fields);
            path.pop();
        }
    }
    if let Some(items) = schema.get("items").filter(|items| items.is_object()) {
        collect_fields(items, path, fields);
    }
}

fn comment(value: Cell) -> Option<String> {
    match value {
        Cell::Text(value) if !value.trim().is_empty() => Some(value),
        _ => None,
    }
}
