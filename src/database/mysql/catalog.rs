use super::{MysqlDriver, edit::mysql_value};
use crate::database::catalog::validate_name;
use crate::database::catalog::{
    BrowseReply, TABLE_PAGE_SIZE, TableRef, finish_data_page, quote_identifier,
};
use crate::database::{Cell, DriverKind};
use ::mysql::prelude::Queryable;
use anyhow::{Context, Result, ensure};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Routines(String),
    Dump {
        table: TableRef,
        path: std::path::PathBuf,
        data: bool,
    },
    DatabaseOptions(String),
    SaveDatabase {
        name: String,
        create: bool,
        charset: String,
        collation: String,
    },
    DropDatabase(String),
    Definition {
        object: TableRef,
        kind: DefinitionKind,
    },
    Find {
        table: TableRef,
        page: u64,
        find: Find,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefinitionKind {
    Table,
    View,
    Function,
    Procedure,
}

impl DefinitionKind {
    fn keyword(self) -> &'static str {
        match self {
            Self::Table => "TABLE",
            Self::View => "VIEW",
            Self::Function => "FUNCTION",
            Self::Procedure => "PROCEDURE",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Equal,
    NotEqual,
    Contains,
    NotContains,
    Less,
    Greater,
}

impl Operator {
    pub fn label(self) -> &'static str {
        match self {
            Self::Equal => "等于",
            Self::NotEqual => "不等于",
            Self::Contains => "包含",
            Self::NotContains => "不包含",
            Self::Less => "小于",
            Self::Greater => "大于",
        }
    }
    pub const ALL: [Self; 6] = [
        Self::Equal,
        Self::NotEqual,
        Self::Contains,
        Self::NotContains,
        Self::Less,
        Self::Greater,
    ];
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Find {
    pub filters: Vec<(String, Operator, Cell)>,
    pub order: Option<(String, bool)>, // true selects descending order
}

pub fn system_database(name: &str) -> bool {
    ["mysql", "sys", "performance_schema", "information_schema"]
        .iter()
        .any(|s| name.eq_ignore_ascii_case(s))
}

impl MysqlDriver {
    pub(super) fn mysql_catalog(&mut self, request: &Request) -> Result<BrowseReply> {
        let kind = DriverKind::Mysql;
        match request {
            Request::Dump { table, path, data } => self.dump_mysql_table(table, path, *data),
            Request::Routines(database) => {
                let rows = self.0.exec("SELECT ROUTINE_NAME, ROUTINE_TYPE = 'PROCEDURE' FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = ? ORDER BY ROUTINE_NAME, ROUTINE_TYPE", (database,))?;
                Ok(BrowseReply::MysqlRoutines(rows))
            }
            Request::DatabaseOptions(name) => {
                let (charset, collation): (String, String) = self.0.exec_first(
                    "SELECT DEFAULT_CHARACTER_SET_NAME, DEFAULT_COLLATION_NAME FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = ?", (name,))?.context("数据库不存在或无权读取")?;
                Ok(BrowseReply::Names(vec![charset, collation]))
            }
            Request::SaveDatabase {
                name,
                create,
                charset,
                collation,
            } => {
                validate_name(kind, name)?;
                ensure!(!system_database(name), "系统数据库受保护");
                let mut sql = format!(
                    "{} DATABASE {}",
                    if *create { "CREATE" } else { "ALTER" },
                    quote_identifier(kind, name)
                );
                ensure!(
                    *create || !charset.is_empty() || !collation.is_empty(),
                    "请指定字符集或排序规则"
                );
                for (key, value) in [("CHARACTER SET", charset), ("COLLATE", collation)] {
                    if !value.is_empty() {
                        ensure!(
                            value
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                            "字符集和排序规则只接受名称"
                        );
                        sql.push_str(&format!(" {key} {value}"));
                    }
                }
                self.0.query_drop(sql)?;
                Ok(BrowseReply::TableChanged)
            }
            Request::DropDatabase(name) => {
                validate_name(kind, name)?;
                ensure!(!system_database(name), "系统数据库受保护");
                self.0
                    .query_drop(format!("DROP DATABASE {}", quote_identifier(kind, name)))?;
                Ok(BrowseReply::TableChanged)
            }
            Request::Definition {
                object,
                kind: object_kind,
            } => {
                let sql = format!(
                    "SHOW CREATE {} {}",
                    object_kind.keyword(),
                    object.qualified_name(kind)?
                );
                let row: mysql::Row = self.0.query_first(sql)?.context("未返回对象定义")?;
                let index = if matches!(
                    object_kind,
                    DefinitionKind::Function | DefinitionKind::Procedure
                ) {
                    2
                } else {
                    1
                };
                let definition = row
                    .get_opt::<Option<String>, _>(index)
                    .context("缺少定义列")??
                    .context("当前账户不能查看该对象定义")?;
                Ok(BrowseReply::Definition(definition))
            }
            Request::Find { table, page, find } => {
                let editing = self.edit_metadata(table)?;
                let column = |name: &str| -> Result<String> {
                    ensure!(
                        editing.columns.iter().any(|c| c.name == name),
                        "筛选或排序字段已改变，请清除条件"
                    );
                    Ok(quote_identifier(kind, name))
                };
                let mut conditions = Vec::new();
                let mut params = Vec::new();
                for (field, op, value) in &find.filters {
                    let field = column(field)?;
                    if matches!(value, Cell::Null) {
                        let predicate = match op {
                            Operator::Equal => "IS NULL",
                            Operator::NotEqual => "IS NOT NULL",
                            _ => anyhow::bail!("NULL 只支持判空或非空判断"),
                        };
                        conditions.push(format!("{field} {predicate}"));
                        continue;
                    }
                    let sql_op = match op {
                        Operator::Equal => "=",
                        Operator::NotEqual => "<>",
                        Operator::Less => "<",
                        Operator::Greater => ">",
                        Operator::Contains => "LIKE",
                        Operator::NotContains => "NOT LIKE",
                    };
                    let mut expression = format!("{field} {sql_op} ?");
                    let value = match value {
                        Cell::Text(text)
                            if matches!(op, Operator::Contains | Operator::NotContains) =>
                        {
                            expression.push_str(" ESCAPE '!'");
                            format!(
                                "%{}%",
                                text.replace('!', "!!")
                                    .replace('%', "!%")
                                    .replace('_', "!_")
                            )
                            .into()
                        }
                        value => mysql_value(value),
                    };
                    params.push(value);
                    conditions.push(expression);
                }
                let mut order = Vec::new();
                if let Some((field, desc)) = &find.order {
                    order.push(format!(
                        "{} {}",
                        column(field)?,
                        if *desc { "DESC" } else { "ASC" }
                    ));
                }
                for &index in &editing.primary_key {
                    let field = &editing.columns[index].name;
                    if find.order.as_ref().is_none_or(|(name, _)| name != field) {
                        order.push(quote_identifier(kind, field));
                    }
                }
                let mut sql = format!("SELECT * FROM {}", table.qualified_name(kind)?);
                if !conditions.is_empty() {
                    sql.push_str(&format!(" WHERE {}", conditions.join(" AND ")));
                }
                if !order.is_empty() {
                    sql.push_str(&format!(" ORDER BY {}", order.join(", ")));
                }
                let offset = page
                    .checked_mul(TABLE_PAGE_SIZE as u64)
                    .context("分页位置超出范围")?;
                sql.push_str(&format!(" LIMIT {} OFFSET {offset}", TABLE_PAGE_SIZE + 1));
                let result = self.metadata(&sql, mysql::Params::Positional(params))?;
                Ok(finish_data_page(result, *page, editing))
            }
        }
    }
}
