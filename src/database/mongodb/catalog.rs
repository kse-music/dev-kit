use crate::database::catalog::TableRef;
use anyhow::{Context, Result, ensure};
use mongodb::bson::Document;
use std::path::PathBuf;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Find {
    pub filter: String,
    pub sort: String,
}

impl Find {
    pub fn documents(&self) -> Result<(Document, Document)> {
        let filter = if self.filter.trim().is_empty() {
            Document::new()
        } else {
            document(&self.filter).context("筛选条件无效")?
        };
        let mut sort = if self.sort.trim().is_empty() {
            Document::new()
        } else {
            document(&self.sort).context("排序条件无效")?
        };
        if !sort.contains_key("_id") {
            sort.insert("_id", 1);
        }
        Ok((filter, sort))
    }
}

pub fn document(text: &str) -> Result<Document> {
    let value =
        serde_json::from_str::<serde_json::Value>(text).context("请输入有效的 JSON 对象")?;
    from_json(value)
}

pub(super) fn from_json(value: serde_json::Value) -> Result<Document> {
    let serde_json::Value::Object(value) = value else {
        anyhow::bail!("文档必须是 JSON 对象");
    };
    Document::try_from(value).context("Extended JSON 格式错误")
}

pub fn database_name(name: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty()
            && name.len() < 64
            && !name.contains([
                '\0', '/', '\\', '.', ' ', '"', '$', '*', '<', '>', ':', '|', '?'
            ]),
        "数据库名必须少于 64 个 UTF-8 字节，且不能包含空格或保留字符"
    );
    Ok(())
}

pub fn collection_name(name: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty() && !name.contains(['\0', '$']) && !name.starts_with("system."),
        "请输入有效集合名，集合名不能包含 $ 或以 system. 开头"
    );
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Json,
    Csv,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Csv => "csv",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    Create(TableRef),
    CreateDatabase(TableRef),
    DropDatabase(String),
    CreateIndex {
        table: TableRef,
        name: String,
        keys: String,
        unique: bool,
    },
    DropIndex {
        table: TableRef,
        name: String,
    },
    Import {
        table: TableRef,
        path: PathBuf,
        format: Format,
    },
    Export {
        table: TableRef,
        path: PathBuf,
        format: Format,
    },
}

impl Operation {
    pub(in crate::database) fn database(&self) -> &str {
        match self {
            Self::DropDatabase(database) => database,
            Self::Create(table)
            | Self::CreateDatabase(table)
            | Self::CreateIndex { table, .. }
            | Self::DropIndex { table, .. }
            | Self::Import { table, .. }
            | Self::Export { table, .. } => &table.database,
        }
    }
}
