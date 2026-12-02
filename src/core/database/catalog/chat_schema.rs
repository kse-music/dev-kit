use super::quote_identifier;
use crate::database::{Cell, DriverKind, ResultSet};
use anyhow::{Result, ensure};
use serde::Serialize;
use std::collections::BTreeMap;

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

impl ChatTable {
    // Each driver projects namespace, table name, table comment, field name,
    // type, and field comment. The query orders the fields by their ordinal.
    pub(crate) fn from_rows(kind: DriverKind, result: ResultSet) -> Result<Vec<Self>> {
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
        Ok(tables
            .into_iter()
            .map(|(table, (comment, columns))| Self {
                table,
                comment,
                columns,
            })
            .collect())
    }
}

fn comment(value: Cell) -> Option<String> {
    match value {
        Cell::Text(value) if !value.trim().is_empty() => Some(value),
        _ => None,
    }
}
