use super::{TableRef, design, mongo, quote_identifier};
use crate::database::DriverKind;
use anyhow::{Context, Result, ensure};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewColumn {
    pub name: String,
    pub data_type: String,
    pub primary_key: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TableChange {
    Design(Box<design::DesignEdit>),
    Create(Vec<NewColumn>),
    Truncate,
    DeleteRows,
    CopyStructure(String),
    Drop,
    Rename(String),
    Copy(String),
    CopyCollectionStructure(String),
    AddColumn { name: String, data_type: String },
    RenameColumn { from: String, to: String },
    DropColumn(String),
}

impl TableChange {
    pub const COLUMN_TYPES: [&'static str; 8] = [
        "VARCHAR(255)",
        "TEXT",
        "INTEGER",
        "BIGINT",
        "DECIMAL(18,2)",
        "BOOLEAN",
        "DATE",
        "TIMESTAMP",
    ];

    pub fn validate(&self, kind: DriverKind, table: &TableRef) -> Result<()> {
        let name = match self {
            Self::Design(edit) => {
                edit.sql(table, kind)?;
                return validate_name(kind, &table.name);
            }
            Self::Create(columns) => {
                ensure!(!columns.is_empty(), "请至少添加一个字段");
                let mut names = std::collections::HashSet::new();
                for (i, column) in columns.iter().enumerate() {
                    validate_name(kind, &column.name)
                        .with_context(|| format!("第 {} 个字段名称无效", i + 1))?;
                    ensure!(
                        Self::COLUMN_TYPES.contains(&column.data_type.as_str()),
                        "请选择字段类型"
                    );
                    let key = if kind == DriverKind::Mysql {
                        column.name.to_lowercase()
                    } else {
                        column.name.clone()
                    };
                    ensure!(names.insert(key), "字段名重复：{}", column.name);
                }
                &table.name
            }
            Self::Rename(name) | Self::Copy(name) => name,
            Self::CopyStructure(name) => {
                ensure!(
                    matches!(
                        kind,
                        DriverKind::Mysql | DriverKind::Postgres | DriverKind::Sqlite
                    ),
                    "该驱动不支持复制表结构"
                );
                name
            }
            Self::DeleteRows => {
                ensure!(
                    matches!(
                        kind,
                        DriverKind::Mysql | DriverKind::Postgres | DriverKind::Sqlite
                    ),
                    "该驱动不支持清空表"
                );
                return Ok(());
            }
            Self::CopyCollectionStructure(name) => {
                ensure!(kind == DriverKind::Mongodb, "此操作仅支持 MongoDB");
                name
            }
            Self::AddColumn { name, data_type } => {
                ensure!(
                    Self::COLUMN_TYPES.contains(&data_type.as_str()),
                    "请选择字段类型"
                );
                name
            }
            Self::RenameColumn { to, .. } => to,
            Self::Truncate | Self::Drop | Self::DropColumn(_) => return Ok(()),
        };
        if kind == DriverKind::Mongodb {
            ensure!(name != &table.name, "目标集合名必须与源集合不同");
            return mongo::collection_name(name);
        }
        validate_name(kind, name)
    }

    pub(in crate::database) fn statement(
        &self,
        table: &TableRef,
        kind: DriverKind,
    ) -> Result<String> {
        let source = table.qualified_name(kind)?;
        let quote = |name: &str| quote_identifier(kind, name);
        Ok(match self {
            Self::Design(_) => anyhow::bail!("请使用表设计保存流程"),
            Self::Create(columns) => {
                let mut definitions: Vec<_> = columns
                    .iter()
                    .map(|c| format!("{} {}", quote(&c.name), c.data_type))
                    .collect();
                let keys: Vec<_> = columns
                    .iter()
                    .filter(|c| c.primary_key)
                    .map(|c| quote(&c.name))
                    .collect();
                if !keys.is_empty() {
                    definitions.push(format!("PRIMARY KEY ({})", keys.join(", ")));
                }
                format!("CREATE TABLE {source} ({})", definitions.join(", "))
            }
            Self::DeleteRows => format!("DELETE FROM {source}"),
            Self::CopyStructure(name) => {
                let target = TableRef {
                    name: name.clone(),
                    ..table.clone()
                }
                .qualified_name(kind)?;
                if kind != DriverKind::Mysql {
                    anyhow::bail!("此驱动的表复制需要使用独立事务")
                }
                format!("CREATE TABLE {target} LIKE {source}")
            }
            Self::Truncate => format!("TRUNCATE TABLE {source}"),
            Self::Drop => format!("DROP TABLE {source}"),
            Self::Rename(name) => format!("ALTER TABLE {source} RENAME TO {}", quote(name)),
            Self::AddColumn { name, data_type } => format!(
                "ALTER TABLE {source} ADD COLUMN {} {data_type} NULL",
                quote(name)
            ),
            Self::RenameColumn { from, to } => format!(
                "ALTER TABLE {source} RENAME COLUMN {} TO {}",
                quote(from),
                quote(to)
            ),
            Self::DropColumn(name) => format!("ALTER TABLE {source} DROP COLUMN {}", quote(name)),
            Self::Copy(_) => anyhow::bail!("复制表需要同时复制结构和数据"),
            Self::CopyCollectionStructure(_) => anyhow::bail!("此操作仅支持 MongoDB"),
        })
    }
}

pub(in crate::database) fn validate_name(kind: DriverKind, name: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty() && !name.contains('\0'),
        "请输入有效名称"
    );
    if kind == DriverKind::Postgres {
        ensure!(name.len() <= 63, "名称不能超过 63 个 UTF-8 字节");
    } else if kind != DriverKind::Sqlite {
        ensure!(name.chars().count() <= 64, "名称不能超过 64 个字符");
    }
    Ok(())
}
