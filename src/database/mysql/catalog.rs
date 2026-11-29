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
    Views(String),
    Routines(String),
    DropObject {
        object: TableRef,
        kind: DefinitionKind,
    },
    RoutineCall {
        object: TableRef,
        kind: DefinitionKind,
    },
    Dump {
        table: TableRef,
        path: std::path::PathBuf,
        data: bool,
    },
    DumpDatabaseTables {
        database: String,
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
    pub fn keyword(self) -> &'static str {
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
    pub order: Vec<(String, bool)>, // true selects descending order
    pub match_any: bool,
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
            Request::Views(database) => {
                let rows = self.0.exec(
                    "SELECT TABLE_NAME, IS_UPDATABLE FROM information_schema.VIEWS WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME",
                    (database,),
                )?;
                Ok(BrowseReply::MysqlViews(rows))
            }
            Request::Dump { table, path, data } => {
                self.dump_mysql_tables(&table.database, Some(&table.name), path, *data)
            }
            Request::DumpDatabaseTables {
                database,
                path,
                data,
            } => self.dump_mysql_tables(database, None, path, *data),
            Request::Routines(database) => {
                let rows = self.0.exec(
                    "SELECT ROUTINE_NAME, ROUTINE_TYPE = 'PROCEDURE', CAST(LAST_ALTERED AS CHAR), IS_DETERMINISTIC, ROUTINE_COMMENT
                     FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = ? ORDER BY ROUTINE_NAME, ROUTINE_TYPE",
                    (database,),
                )?;
                Ok(BrowseReply::MysqlRoutines(rows))
            }
            Request::DropObject {
                object,
                kind: object_kind,
            } => {
                ensure!(
                    *object_kind != DefinitionKind::Table && !system_database(&object.database),
                    "该对象受保护"
                );
                self.0.query_drop(format!(
                    "DROP {} {}",
                    object_kind.keyword(),
                    object.qualified_name(kind)?
                ))?;
                Ok(BrowseReply::TableChanged)
            }
            Request::RoutineCall {
                object,
                kind: object_kind,
            } => {
                ensure!(
                    matches!(
                        object_kind,
                        DefinitionKind::Function | DefinitionKind::Procedure
                    ),
                    "请选择函数或存储过程"
                );
                let name = object.qualified_name(kind)?;
                let parameters: Vec<(u32, String)> = self.0.exec(
                    "SELECT ORDINAL_POSITION, PARAMETER_MODE FROM information_schema.PARAMETERS
                     WHERE SPECIFIC_SCHEMA = ? AND SPECIFIC_NAME = ? AND ROUTINE_TYPE = ? AND ORDINAL_POSITION > 0
                     ORDER BY ORDINAL_POSITION",
                    (&object.database, &object.name, object_kind.keyword()),
                )?;
                let mut inputs = Vec::new();
                let mut arguments = Vec::new();
                let mut outputs = Vec::new();
                for (position, mode) in parameters {
                    if mode == "IN" {
                        arguments.push(format!("NULL /* 参数 {position} */"));
                    } else {
                        let variable = format!("@arg_{position}");
                        if mode == "INOUT" {
                            inputs.push(format!("SET {variable} = NULL;"));
                        }
                        arguments.push(variable.clone());
                        outputs.push(format!("{variable} AS arg_{position}"));
                    }
                }
                let mut sql = Vec::new();
                if !arguments.is_empty() {
                    sql.push("-- 请按例程要求填写输入参数，再运行。".to_owned());
                }
                sql.extend(inputs);
                let action = if *object_kind == DefinitionKind::Procedure {
                    "CALL"
                } else {
                    "SELECT"
                };
                sql.push(format!("{action} {name}({});", arguments.join(", ")));
                if !outputs.is_empty() {
                    sql.push(format!("SELECT {};", outputs.join(", ")));
                }
                Ok(BrowseReply::Definition(sql.join("\n")))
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
                for (field, desc) in &find.order {
                    order.push(format!(
                        "{} {}",
                        column(field)?,
                        if *desc { "DESC" } else { "ASC" }
                    ));
                }
                for &index in &editing.primary_key {
                    let field = &editing.columns[index].name;
                    if !find.order.iter().any(|(name, _)| name == field) {
                        order.push(quote_identifier(kind, field));
                    }
                }
                let mut sql = format!("SELECT * FROM {}", table.qualified_name(kind)?);
                if !conditions.is_empty() {
                    sql.push_str(&format!(
                        " WHERE {}",
                        conditions.join(if find.match_any { " OR " } else { " AND " })
                    ));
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
