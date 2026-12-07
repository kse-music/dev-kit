use crate::database::catalog::TableRef;
use anyhow::{Context, Result, ensure};
use mongodb::bson::{Document, doc};
use std::{collections::BTreeSet, path::PathBuf};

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionValidation {
    pub rule: String,
    pub level: String,
    pub action: String,
}

impl CollectionValidation {
    pub fn from_options(options: &serde_json::Value) -> Self {
        Self {
            rule: options.get("validator").map_or_else(
                || "{}".into(),
                |rule| serde_json::to_string_pretty(rule).expect("valid JSON value"),
            ),
            level: options["validationLevel"]
                .as_str()
                .unwrap_or("strict")
                .into(),
            action: options["validationAction"]
                .as_str()
                .unwrap_or("error")
                .into(),
        }
    }

    pub fn changes_from(&self, original: &Self) -> Result<Document> {
        let validator = document(&self.rule).context("集合验证规则须为 Extended JSON 对象")?;
        let mut changes = Document::new();
        if validator != document(&original.rule)? {
            changes.insert("validator", validator);
        }
        if self.level != original.level {
            ensure!(
                matches!(self.level.as_str(), "off" | "moderate" | "strict"),
                "验证级别须为 off、moderate 或 strict"
            );
            changes.insert("validationLevel", &self.level);
        }
        if self.action != original.action {
            ensure!(
                matches!(self.action.as_str(), "error" | "warn" | "errorAndLog"),
                "验证操作须为 error、warn 或 errorAndLog"
            );
            changes.insert("validationAction", &self.action);
        }
        Ok(changes)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionIndex {
    pub name: String,
    pub keys: String,
    pub unique: bool,
    pub sparse: bool,
    pub background: bool,
    pub expire_after: String,
}

impl CollectionIndex {
    pub fn definition(&self) -> Result<Document> {
        let keys = document(&self.keys).context("索引键须为 Extended JSON 对象")?;
        ensure!(!keys.is_empty(), "请至少指定一个索引键");
        ensure!(
            !self.name.trim().is_empty()
                && !self.name.contains('\0')
                && !matches!(self.name.as_str(), "*" | "_id_"),
            "请输入有效的索引名"
        );
        let mut definition = doc! {"name": &self.name, "key": keys};
        if self.unique {
            definition.insert("unique", true);
        }
        if self.sparse {
            definition.insert("sparse", true);
        }
        if self.background {
            definition.insert("background", true);
        }
        if !self.expire_after.trim().is_empty() {
            let seconds = self
                .expire_after
                .trim()
                .parse::<i32>()
                .context("索引过期秒数须为 0 到 2147483647 之间的整数")?;
            ensure!(seconds >= 0, "索引过期秒数不能为负数");
            ensure!(
                definition.get_document("key")?.len() == 1,
                "TTL 索引须使用单个字段"
            );
            definition.insert("expireAfterSeconds", seconds);
        }
        Ok(definition)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CollectionDesignChanges {
    pub validation: Option<(CollectionValidation, CollectionValidation)>,
    pub preimages: Option<(bool, bool)>,
    pub add_indexes: Vec<CollectionIndex>,
    pub drop_indexes: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewCollectionDesign {
    pub options: serde_json::Value,
    pub indexes: Vec<CollectionIndex>,
}

impl NewCollectionDesign {
    pub fn commands(&self, table: &TableRef) -> Result<Vec<Document>> {
        database_name(&table.database)?;
        collection_name(&table.name)?;
        let options = from_json(self.options.clone())?;
        ensure!(
            options.keys().all(|key| matches!(
                key.as_str(),
                "storageEngine"
                    | "indexOptionDefaults"
                    | "capped"
                    | "size"
                    | "max"
                    | "collation"
                    | "validator"
                    | "validationLevel"
                    | "validationAction"
                    | "clusteredIndex"
                    | "expireAfterSeconds"
                    | "changeStreamPreAndPostImages"
            )),
            "集合设计包含不支持的选项"
        );
        let mut create = doc! {"create": &table.name};
        create.extend(options);
        let mut commands = vec![create];
        let changes = CollectionDesignChanges {
            add_indexes: self.indexes.clone(),
            ..Default::default()
        };
        commands.extend(changes.commands(table)?);
        Ok(commands)
    }
}

impl CollectionDesignChanges {
    pub fn commands(&self, table: &TableRef) -> Result<Vec<Document>> {
        collection_name(&table.name)?;
        let mut commands = Vec::new();
        let mut modify = doc! {"collMod": &table.name};
        if let Some((original, edited)) = &self.validation {
            ensure!(
                !matches!(table.database.as_str(), "admin" | "config" | "local"),
                "系统数据库不允许修改集合验证规则"
            );
            modify.extend(edited.changes_from(original)?);
        }
        if let Some((original, enabled)) = self.preimages
            && original != enabled
        {
            ensure!(
                !matches!(table.database.as_str(), "admin" | "config" | "local"),
                "系统数据库不允许修改变更流前后镜像"
            );
            modify.insert("changeStreamPreAndPostImages", doc! {"enabled":enabled});
        }
        if modify.len() > 1 {
            commands.push(modify);
        }
        if !self.add_indexes.is_empty() {
            let mut names = BTreeSet::new();
            let indexes = self
                .add_indexes
                .iter()
                .map(|index| {
                    ensure!(
                        names.insert(&index.name) && !self.drop_indexes.contains(&index.name),
                        "索引名称重复：{}",
                        index.name
                    );
                    index.definition()
                })
                .collect::<Result<Vec<_>>>()?;
            commands.push(doc! {"createIndexes": &table.name, "indexes": indexes});
        }
        for name in &self.drop_indexes {
            ensure!(
                !name.trim().is_empty()
                    && !name.contains('\0')
                    && !matches!(name.as_str(), "*" | "_id_"),
                "不能删除此索引"
            );
            commands.push(doc! {"dropIndexes": &table.name, "index": name});
        }
        Ok(commands)
    }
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
    CollectionNames(String),
    Create(TableRef),
    CreateCollectionDesign {
        table: TableRef,
        design: NewCollectionDesign,
    },
    CreateDatabase(TableRef),
    DropDatabase(String),
    DesignCollection(TableRef),
    SaveCollectionDesign {
        table: TableRef,
        changes: CollectionDesignChanges,
    },
    ViewDefinition(TableRef),
    SaveView {
        table: TableRef,
        source: String,
        pipeline: String,
        replace: bool,
    },
    PreviewView {
        table: TableRef,
        source: String,
        pipeline: String,
        explain: bool,
    },
    ListFunctions(String),
    FunctionDefinition(TableRef),
    SaveFunction {
        table: TableRef,
        code: String,
        replace: bool,
    },
    DropFunction(TableRef),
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
            Self::CollectionNames(database)
            | Self::DropDatabase(database)
            | Self::ListFunctions(database) => database,
            Self::Create(table)
            | Self::CreateCollectionDesign { table, .. }
            | Self::CreateDatabase(table)
            | Self::DesignCollection(table)
            | Self::SaveCollectionDesign { table, .. }
            | Self::ViewDefinition(table)
            | Self::SaveView { table, .. }
            | Self::PreviewView { table, .. }
            | Self::FunctionDefinition(table)
            | Self::SaveFunction { table, .. }
            | Self::DropFunction(table)
            | Self::CreateIndex { table, .. }
            | Self::DropIndex { table, .. }
            | Self::Import { table, .. }
            | Self::Export { table, .. } => &table.database,
        }
    }
}

pub fn view_pipeline(text: &str) -> Result<Vec<Document>> {
    fn writes(value: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::Object(map) => map
                .iter()
                .any(|(key, val)| matches!(key.as_str(), "$out" | "$merge") || writes(val)),
            serde_json::Value::Array(values) => values.iter().any(writes),
            _ => false,
        }
    }
    let stages =
        serde_json::from_str::<Vec<serde_json::Value>>(text).context("聚合管道须为 JSON 数组")?;
    ensure!(
        !stages.iter().any(writes),
        "视图管道不能包含 $out 或 $merge"
    );
    stages.into_iter().map(from_json).collect()
}
