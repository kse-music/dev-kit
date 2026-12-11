pub(in crate::database) mod dictionary;
use super::table_change::validate_name;
use super::{TableRef, quote_identifier};
use crate::database::{Cell, DriverKind, ResultSet};
use anyhow::{Context, Result, ensure};

mod index_key;
pub use index_key::IndexKey;
pub(in crate::database) mod objects;
pub use objects::{DesignItem, ItemGroup, TableObjects, TableOptions};
pub(in crate::database) mod sqlite;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldDesign {
    pub source: Option<usize>,
    pub name: String,
    pub data_type: String,
    pub length: String,
    pub scale: String,
    pub not_null: bool,
    pub generated: Option<String>,
    pub key: Option<usize>,
    pub key_descending: bool,
    pub comment: String,
    pub sqlite_default: String,
    pub sqlite_virtual: bool,
    pub sqlite_collation: String,
}

impl Default for FieldDesign {
    fn default() -> Self {
        Self {
            source: None,
            name: String::new(),
            data_type: "varchar".into(),
            length: "255".into(),
            scale: String::new(),
            not_null: false,
            generated: None,
            key: None,
            key_descending: false,
            comment: String::new(),
            sqlite_default: String::new(),
            sqlite_virtual: false,
            sqlite_collation: String::new(),
        }
    }
}

impl FieldDesign {
    pub fn for_driver(kind: DriverKind) -> Self {
        if kind == DriverKind::Sqlite {
            Self {
                data_type: "text".into(),
                length: String::new(),
                ..Self::default()
            }
        } else if kind == DriverKind::Oracle {
            Self {
                data_type: "varchar2".into(),
                ..Self::default()
            }
        } else {
            Self::default()
        }
    }

    pub fn supports_index_prefix(&self) -> bool {
        matches!(
            self.data_type.to_ascii_lowercase().as_str(),
            "char"
                | "varchar"
                | "binary"
                | "varbinary"
                | "tinytext"
                | "text"
                | "mediumtext"
                | "longtext"
                | "tinyblob"
                | "blob"
                | "mediumblob"
                | "longblob"
        )
    }
    fn sql_type(&self) -> String {
        if self.length.is_empty() {
            self.data_type.clone()
        } else if self.scale.is_empty() {
            format!("{}({})", self.data_type, self.length)
        } else {
            format!("{}({},{})", self.data_type, self.length, self.scale)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableDefinition {
    pub fields: Vec<FieldDesign>,
    pub comment: String,
    pub objects: TableObjects,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesignSnapshot {
    pub definition: TableDefinition,
    pub primary_name: String,
    // Exact server definitions retain DEFAULT, AUTO_INCREMENT, collation and vendor attributes
    // when MySQL requires a full column definition for CHANGE / MODIFY.
    pub(in crate::database) mysql_fields: Vec<String>,
    pub(in crate::database) sqlite_definition: Option<String>,
    pub(in crate::database) trigger_context:
        std::collections::BTreeMap<String, objects::TriggerContext>,
}

#[derive(Clone, Debug)]
pub struct DesignCatalog {
    pub snapshot: DesignSnapshot,
}

#[derive(Debug)]
pub struct PartialDesign {
    pub catalog: DesignCatalog,
    pub draft: TableDefinition,
    pub(in crate::database) completed: usize,
}
impl std::fmt::Display for PartialDesign {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "此前已执行 {} 条语句，已重新读取表设计。请检查剩余 SQL 后保存",
            self.completed
        )
    }
}
impl std::error::Error for PartialDesign {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesignEdit {
    pub before: Option<DesignSnapshot>,
    pub after: TableDefinition,
}
pub(in crate::database) struct SavePlan {
    pub(in crate::database) statements: Vec<String>,
    pub(in crate::database) table_statement: Option<usize>,
    pub(in crate::database) trigger_steps: Vec<(usize, String)>,
    pub(in crate::database) sqlite_rebuild: Option<TableDefinition>,
    pub(in crate::database) sqlite_after_rebuild: Vec<String>,
}

pub const FIELD_TYPES: &[&str] = &[
    "varchar",
    "char",
    "text",
    "smallint",
    "integer",
    "int",
    "bigint",
    "numeric",
    "decimal",
    "real",
    "boolean",
    "date",
    "time",
    "timestamp",
    "json",
];
pub const SQLITE_FIELD_TYPES: &[&str] =
    &["int", "integer", "real", "text", "blob", "numeric", "any"];
pub const SQLITE_STRICT_FIELD_TYPES: &[&str] = &["int", "integer", "real", "text", "blob", "any"];
pub const ORACLE_FIELD_TYPES: &[&str] = &[
    "varchar2",
    "nvarchar2",
    "char",
    "nchar",
    "number",
    "float",
    "binary_float",
    "binary_double",
    "integer",
    "smallint",
    "int",
    "numeric",
    "decimal",
    "real",
    "date",
    "timestamp",
    "timestamp with time zone",
    "timestamp with local time zone",
    "raw",
    "clob",
    "nclob",
    "blob",
    "varchar",
];

fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}
pub(in crate::database) fn cell(row: &[Cell], i: usize) -> String {
    row.get(i)
        .filter(|v| !matches!(v, Cell::Null))
        .map(Cell::text)
        .unwrap_or_default()
}
fn split_type(s: &str) -> (String, String, String) {
    if let Some((base, args)) = s.strip_suffix(')').and_then(|s| s.split_once('(')) {
        let (len, scale) = args.split_once(',').unwrap_or((args, ""));
        if !len.is_empty()
            && len.bytes().all(|b| b.is_ascii_digit())
            && scale.bytes().all(|b| b.is_ascii_digit())
        {
            return (base.into(), len.into(), scale.into());
        }
    }
    (s.into(), String::new(), String::new())
}

pub(in crate::database) fn fields(data: ResultSet) -> Vec<FieldDesign> {
    let primary_order = data
        .columns
        .iter()
        .position(|name| name == "primary_key_order");
    data.rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let (data_type, length, scale) = split_type(&cell(row, 1));
            let expr = cell(row, 3);
            FieldDesign {
                source: Some(i),
                name: cell(row, 0),
                data_type,
                length,
                scale,
                not_null: cell(row, 2) == "NO",
                generated: (!expr.is_empty()).then_some(expr),
                key: cell(row, 4).parse().ok(),
                key_descending: primary_order.is_some_and(|i| cell(row, i) == "D"),
                comment: cell(row, 5),
                sqlite_default: String::new(),
                sqlite_virtual: false,
                sqlite_collation: String::new(),
            }
        })
        .collect()
}

/// Return a plain column name, or None for index expressions and decorated keys.
pub fn column_identifier(term: &str, kind: DriverKind) -> Option<String> {
    if kind == DriverKind::Sqlite {
        if let Some(inner) = term.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            return (!inner.contains(']')).then(|| inner.to_owned());
        }
    }
    let quote =
        if kind == DriverKind::Mysql || (kind == DriverKind::Sqlite && term.starts_with('`')) {
            '`'
        } else {
            '"'
        };
    if term.starts_with(quote) {
        let mut chars = term.strip_prefix(quote)?.strip_suffix(quote)?.chars();
        let mut name = String::new();
        while let Some(c) = chars.next() {
            if c == quote && chars.next() != Some(quote) {
                return None;
            }
            name.push(c);
        }
        return Some(name);
    }
    if term.is_empty()
        || !term
            .chars()
            .all(|c| !c.is_ascii() || c.is_ascii_alphanumeric() || matches!(c, '_' | '$'))
    {
        return None;
    }
    Some(if kind == DriverKind::Postgres {
        term.to_ascii_lowercase()
    } else {
        term.to_owned()
    })
}

pub fn column_terms(list: &str, kind: DriverKind) -> Result<Vec<&str>> {
    split_sql_parts(list, true, Some(kind))
}

// Split only at top level. Quoted identifiers, literals, nested expressions and vendor
// comments remain intact. The MySQL design session uses NO_BACKSLASH_ESCAPES.
pub(in crate::database) fn sql_parts(s: &str, commas: bool) -> Result<Vec<&str>> {
    split_sql_parts(s, commas, None)
}
fn split_sql_parts(s: &str, commas: bool, fragment: Option<DriverKind>) -> Result<Vec<&str>> {
    let b = s.as_bytes();
    let (mut i, mut start, mut depth) = (0, 0, 0usize);
    let mut parts = Vec::new();
    while i < b.len() {
        let c = b[i];
        if matches!(c, b'\'' | b'"')
            || (c == b'`' && fragment != Some(DriverKind::Postgres))
            || (c == b'[' && fragment == Some(DriverKind::Sqlite))
        {
            let end = if c == b'[' { b']' } else { c };
            i += 1;
            loop {
                ensure!(i < b.len(), "引号不完整");
                if b[i] == end {
                    i += 1;
                    if c == b'[' || b.get(i) != Some(&end) {
                        break;
                    }
                }
                i += 1;
            }
            continue;
        }
        if s.as_bytes()[i..].starts_with(b"/*") {
            let end = i + 2 + s[i + 2..].find("*/").context("注释不完整")? + 2;
            if fragment.is_some() && (b[i..].starts_with(b"/*!") || b[i..].starts_with(b"/*M!")) {
                ensure!(
                    matches!(
                        s[i..end].to_ascii_uppercase().as_str(),
                        "/*!80000 INVISIBLE */" | "/*!80016 NOT ENFORCED */"
                    ),
                    "定义中含有可执行版本注释"
                );
            }
            i = end;
            continue;
        }
        if let Some(kind) = fragment {
            ensure!(
                c != b';'
                    && !b[i..].starts_with(b"--")
                    && !(kind == DriverKind::Mysql && c == b'#'),
                "请输入单个 SQL 定义片段"
            );
        }
        match c {
            b'(' => depth += 1,
            b')' => {
                depth = depth.checked_sub(1).context("括号不匹配")?;
            }
            _ if depth == 0
                && (if commas {
                    c == b','
                } else {
                    c.is_ascii_whitespace()
                }) =>
            {
                if !s[start..i].trim().is_empty() {
                    parts.push(s[start..i].trim());
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    ensure!(depth == 0, "括号不匹配");
    if !s[start..].trim().is_empty() {
        parts.push(s[start..].trim());
    }
    Ok(parts)
}

fn validate_expression(s: &str, kind: DriverKind) -> Result<()> {
    ensure!(!s.trim().is_empty(), "请输入生成列表达式");
    ensure!(
        !s.contains([';', '\0', '\\', '$', '#'])
            && (kind == DriverKind::Mysql || !s.contains('`'))
            && !["--", "/*", "*/"].iter().any(|v| s.contains(v)),
        "生成列只接受单个表达式"
    );
    ensure!(sql_parts(s, true)?.len() == 1, "生成列只接受单个表达式");
    Ok(())
}

fn primary(def: &TableDefinition) -> Vec<&FieldDesign> {
    let mut keys: Vec<_> = def.fields.iter().filter(|f| f.key.is_some()).collect();
    keys.sort_by_key(|f| f.key);
    keys
}

impl DesignEdit {
    pub fn removed(&self) -> Vec<&str> {
        let Some(before) = &self.before else {
            return vec![];
        };
        before
            .definition
            .fields
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.after.fields.iter().any(|f| f.source == Some(*i)))
            .map(|(_, f)| f.name.as_str())
            .collect()
    }
    pub fn sql(&self, table: &TableRef, kind: DriverKind) -> Result<Vec<String>> {
        let mut plan = self.save_plan(table, kind)?;
        if let Some(intermediate) = &plan.sqlite_rebuild {
            let before = self.before.as_ref().unwrap();
            plan.statements.push(format!(
                "-- 保存时在同一事务中重建表、复制数据并校验外键。\n-- 以下为目标表定义，保存操作会处理依赖对象。\n{}",
                sqlite::rebuild_definition(
                    before.sqlite_definition.as_deref().unwrap(),
                    &table.qualified_name(kind)?,
                    &table.name,
                    before,
                    intermediate,
                    false,
                )?,
            ));
        }
        plan.statements.extend(plan.sqlite_after_rebuild);
        Ok(plan.statements)
    }
    pub(in crate::database) fn save_plan(
        &self,
        table: &TableRef,
        kind: DriverKind,
    ) -> Result<SavePlan> {
        validate_name(kind, &table.name)?;
        if kind == DriverKind::Sqlite {
            ensure!(
                table.database == "main" && table.schema.is_none(),
                "SQLite 表设计仅支持 main"
            );
            ensure!(self.after.comment.is_empty(), "SQLite 表设计不支持表注释");
            ensure!(
                !self.after.objects.options.sqlite_without_rowid
                    || !primary(&self.after).is_empty(),
                "WITHOUT ROWID 表必须设置主键"
            );
        }
        let name = table.qualified_name(kind)?;
        let q = |s: &str| quote_identifier(kind, s);
        let sqlite_auto =
            kind == DriverKind::Sqlite && self.after.objects.options.sqlite_autoincrement;
        if sqlite_auto {
            ensure!(
                matches!(primary(&self.after).as_slice(), [key] if key.data_type.eq_ignore_ascii_case("integer"))
                    && !self.after.objects.options.sqlite_without_rowid,
                "AUTOINCREMENT 需要单个 INTEGER 主键和 ROWID"
            );
        }
        ensure!(
            !self.after.fields.is_empty()
                || (kind == DriverKind::Postgres
                    && self
                        .before
                        .as_ref()
                        .is_some_and(|s| s.definition.fields.is_empty())),
            "请至少添加一个字段"
        );
        let mut names = std::collections::HashSet::new();
        let mut sources = std::collections::HashSet::new();
        for f in &self.after.fields {
            ensure!(
                !f.key_descending || (kind == DriverKind::Mysql && f.key.is_some()),
                "仅 MySQL/MariaDB 主键字段支持设置降序"
            );
            validate_name(kind, &f.name)?;
            ensure!(
                names.insert(match kind {
                    DriverKind::Mysql => f.name.to_lowercase(),
                    DriverKind::Sqlite => f.name.to_ascii_lowercase(),
                    _ => f.name.clone(),
                }),
                "字段名重复：{}",
                f.name
            );
            let old = match f.source {
                Some(i) => {
                    ensure!(sources.insert(i), "字段来源重复");
                    Some(
                        self.before
                            .as_ref()
                            .and_then(|b| b.definition.fields.get(i))
                            .context("原字段已失效")?,
                    )
                }
                None => None,
            };
            if kind == DriverKind::Sqlite {
                let strict = self.after.objects.options.sqlite_strict;
                let valid_types = if strict {
                    SQLITE_STRICT_FIELD_TYPES
                } else {
                    SQLITE_FIELD_TYPES
                };
                if strict || old.is_none_or(|old| !old.data_type.eq_ignore_ascii_case(&f.data_type))
                {
                    ensure!(
                        valid_types.contains(&f.data_type.to_ascii_lowercase().as_str()),
                        "SQLite 字段「{}」的类型不受当前表选项支持：{}",
                        f.name,
                        f.data_type
                    );
                }
                ensure!(
                    f.length.is_empty() && f.scale.is_empty() && f.comment.is_empty(),
                    "SQLite 表设计不支持字段长度、小数位或注释"
                );
                ensure!(
                    f.generated.is_none() || f.key.is_none(),
                    "SQLite 生成列不能作为主键"
                );
                ensure!(
                    old.is_none_or(|old| old.generated.is_some() == f.generated.is_some()),
                    "不能转换已有 SQLite 字段「{}」的生成列属性",
                    f.name
                );
                if let Some(expr) = &f.generated
                    && old.is_none_or(|old| old.generated != f.generated)
                {
                    sqlite::validate_default(expr)
                        .with_context(|| format!("字段「{}」的生成表达式无效", f.name))?;
                }
                if old.is_none_or(|old| old.sqlite_collation != f.sqlite_collation) {
                    ensure!(
                        ["", "BINARY", "NOCASE", "RTRIM"].contains(&f.sqlite_collation.as_str()),
                        "不支持的 SQLite 排序规则：{}",
                        f.sqlite_collation
                    );
                }
                if !f.sqlite_default.trim().is_empty()
                    && old.is_none_or(|old| old.sqlite_default != f.sqlite_default)
                {
                    ensure!(f.generated.is_none(), "SQLite 生成列不能设置默认值");
                    sqlite::validate_default(&f.sqlite_default)
                        .with_context(|| format!("字段「{}」的默认值无效", f.name))?;
                }
            } else if old.is_none_or(|o| o.sql_type() != f.sql_type()) {
                ensure!(
                    (if kind == DriverKind::Oracle {
                        ORACLE_FIELD_TYPES
                    } else {
                        FIELD_TYPES
                    })
                    .contains(&f.data_type.to_ascii_lowercase().as_str())
                        || matches!(
                            (kind, f.data_type.as_str()),
                            (
                                DriverKind::Mysql,
                                "datetime" | "tinyint" | "double" | "blob"
                            ) | (
                                DriverKind::Dameng,
                                "varchar2"
                                    | "number"
                                    | "clob"
                                    | "blob"
                                    | "varbinary"
                                    | "datetime"
                                    | "bit"
                            ) | (
                                DriverKind::Postgres,
                                "uuid" | "jsonb" | "bytea" | "character varying" | "character"
                            )
                        ),
                    "不支持的字段类型：{}",
                    f.data_type
                );
                ensure!(
                    f.length
                        .bytes()
                        .chain(f.scale.bytes())
                        .all(|c| c.is_ascii_digit())
                        && (!f.length.is_empty() || f.scale.is_empty()),
                    "长度和小数点必须是有效的数字"
                );
            }
            if kind == DriverKind::Dameng {
                ensure!(
                    f.generated.is_none() || f.key.is_none(),
                    "达梦虚拟列不能设为主键"
                );
            }
            if kind != DriverKind::Sqlite {
                if let Some(old) = old {
                    ensure!(
                        old.generated == f.generated,
                        "已有生成列的表达式不能在此修改"
                    );
                } else if let Some(expr) = &f.generated {
                    validate_expression(expr, kind)?;
                }
            }
            ensure!(
                !f.comment.contains('\0') && !self.after.comment.contains('\0'),
                "注释含有无效字符"
            );
        }
        if kind == DriverKind::Sqlite
            && let Some(before) = &self.before
        {
            return sqlite::alter(table, &name, before, &self.after, &sources);
        }
        let keys = primary(&self.after);
        let pk = format!(
            "PRIMARY KEY ({})",
            keys.iter()
                .map(|f| if f.key_descending {
                    format!("{} DESC", q(&f.name))
                } else {
                    q(&f.name)
                })
                .collect::<Vec<_>>()
                .join(", ")
        );
        let column = |f: &FieldDesign| {
            if kind == DriverKind::Sqlite {
                return sqlite::column_sql(f, sqlite_auto);
            }
            let mut d = format!("{} {}", q(&f.name), f.sql_type());
            if let Some(expr) = &f.generated
                && matches!(kind, DriverKind::Oracle | DriverKind::Dameng)
            {
                d.push_str(&format!(" AS ({expr})"));
            } else if let Some(expr) = &f.generated {
                d.push_str(&format!(
                    " GENERATED ALWAYS AS ({expr}) {}",
                    if kind == DriverKind::Mysql {
                        "VIRTUAL"
                    } else {
                        "STORED"
                    }
                ));
            }
            if f.not_null || f.key.is_some() {
                d.push_str(" NOT NULL");
            }
            if kind == DriverKind::Mysql && !f.comment.is_empty() {
                d.push_str(&format!(" COMMENT {}", literal(&f.comment)));
            }
            d
        };
        let mut objects = if kind == DriverKind::Sqlite {
            objects::ObjectPlan::default()
        } else {
            objects::plan(self, table, kind)?
        };
        let mut statements = std::mem::take(&mut objects.before);
        let mut table_statement = None;
        if let Some(before) = &self.before {
            let original = &before.definition;
            let old_keys = primary(original);
            let key_changed = old_keys
                .iter()
                .map(|f| (f.source, f.key_descending))
                .ne(keys.iter().map(|f| (f.source, f.key_descending)));
            let mut alter = std::mem::take(&mut objects.drops);
            if key_changed && !old_keys.is_empty() {
                alter.push(if kind == DriverKind::Mysql {
                    "DROP PRIMARY KEY".into()
                } else {
                    format!("DROP CONSTRAINT {}", q(&before.primary_name))
                });
            }
            for removed in self.removed() {
                alter.push(format!("DROP COLUMN {}", q(removed)));
            }
            let mut order: Vec<_> = original
                .fields
                .iter()
                .filter_map(|f| f.source)
                .filter(|i| sources.contains(i))
                .map(Some)
                .collect();
            for (i, f) in self.after.fields.iter().enumerate() {
                let old = f.source.map(|n| &original.fields[n]);
                let movement = order.get(i) != Some(&f.source) || old.is_none();
                let position = if !movement {
                    String::new()
                } else if kind == DriverKind::Mysql {
                    if i == 0 {
                        " FIRST".into()
                    } else {
                        format!(" AFTER {}", q(&self.after.fields[i - 1].name))
                    }
                } else {
                    ensure!(
                        i == order.len() && old.is_none(),
                        "已有表仅支持在末尾添加字段"
                    );
                    String::new()
                };
                if movement {
                    if old.is_some() {
                        order.remove(
                            order
                                .iter()
                                .position(|v| v == &f.source)
                                .context("原字段顺序已失效")?,
                        );
                    }
                    order.insert(i, f.source);
                }
                let Some(o) = old else {
                    let add = if kind == DriverKind::Oracle {
                        "ADD"
                    } else {
                        "ADD COLUMN"
                    };
                    alter.push(format!("{add} {}{position}", column(f)));
                    continue;
                };
                if kind == DriverKind::Mysql {
                    let attributes = f.sql_type() != o.sql_type()
                        || f.not_null != o.not_null
                        || f.comment != o.comment;
                    let detach = objects.detached_checks.contains(&f.source.unwrap());
                    if attributes || movement || detach {
                        let raw = before
                            .mysql_fields
                            .get(f.source.unwrap())
                            .context("缺少原始字段定义，请刷新表设计")?;
                        let stripped;
                        let raw = if detach {
                            stripped = objects::inline_check(raw)?
                                .context("原始列检查约束已失效")?
                                .1;
                            &stripped
                        } else {
                            raw
                        };
                        let definition = mysql_definition(raw, o, f)?;
                        alter.push(format!(
                            "CHANGE COLUMN {} {} {definition}{position}",
                            q(&o.name),
                            q(&f.name)
                        ));
                    } else if o.name != f.name {
                        alter.push(format!("RENAME COLUMN {} TO {}", q(&o.name), q(&f.name)));
                    }
                } else {
                    if o.name != f.name {
                        statements.push(format!(
                            "ALTER TABLE {name} RENAME COLUMN {} TO {}",
                            q(&o.name),
                            q(&f.name)
                        ));
                    }
                    if o.sql_type() != f.sql_type() {
                        if matches!(kind, DriverKind::Oracle | DriverKind::Dameng) {
                            alter.push(format!("MODIFY {} {}", q(&f.name), f.sql_type()));
                        } else {
                            alter.push(format!(
                                "ALTER COLUMN {} TYPE {}",
                                q(&f.name),
                                f.sql_type()
                            ));
                        }
                    }
                    if o.not_null != f.not_null
                        && matches!(kind, DriverKind::Oracle | DriverKind::Dameng)
                    {
                        alter.push(format!(
                            "MODIFY {} {}",
                            q(&f.name),
                            if f.not_null { "NOT NULL" } else { "NULL" }
                        ));
                    } else if o.not_null != f.not_null {
                        alter.push(format!(
                            "ALTER COLUMN {} {} NOT NULL",
                            q(&f.name),
                            if f.not_null { "SET" } else { "DROP" }
                        ));
                    }
                }
            }
            if key_changed && !keys.is_empty() {
                alter.push(format!("ADD {pk}"));
            }
            alter.extend(objects.definitions.iter().map(|d| format!("ADD {d}")));
            alter.append(&mut objects.options);
            if kind == DriverKind::Mysql && self.after.comment != original.comment {
                alter.push(format!("COMMENT = {}", literal(&self.after.comment)));
            }
            if !alter.is_empty() {
                table_statement = Some(statements.len());
                if matches!(kind, DriverKind::Oracle | DriverKind::Dameng) {
                    statements.extend(
                        alter
                            .into_iter()
                            .map(|clause| format!("ALTER TABLE {name} {clause}")),
                    );
                } else {
                    statements.push(format!("ALTER TABLE {name}\n  {}", alter.join(",\n  ")));
                }
            }
        } else {
            let mut columns: Vec<_> = self.after.fields.iter().map(column).collect();
            if !keys.is_empty() && !sqlite_auto {
                columns.push(pk);
            }
            columns.append(&mut objects.definitions);
            if kind == DriverKind::Sqlite {
                columns.extend(sqlite::foreign::definitions(&table.name, &[], &self.after)?);
                for group in [ItemGroup::Unique, ItemGroup::Check] {
                    columns.extend(sqlite::constraints::definitions(group, &[], &self.after)?);
                }
            }
            let suffix = if kind == DriverKind::Sqlite {
                sqlite::options_sql(&self.after.objects.options)
            } else if kind == DriverKind::Mysql && !self.after.comment.is_empty() {
                format!(" COMMENT = {}", literal(&self.after.comment))
            } else {
                String::new()
            };
            let options = objects.options.join(" ");
            table_statement = Some(statements.len());
            statements.push(format!(
                "CREATE TABLE {name} (\n  {}\n){suffix}{}",
                columns.join(",\n  "),
                if options.is_empty() {
                    options
                } else {
                    format!(" {options}")
                }
            ));
        }
        if matches!(
            kind,
            DriverKind::Postgres | DriverKind::Dameng | DriverKind::Oracle
        ) {
            for f in &self.after.fields {
                let old = f
                    .source
                    .and_then(|i| self.before.as_ref()?.definition.fields.get(i));
                if old.map_or("", |o| o.comment.as_str()) != f.comment {
                    statements.push(format!(
                        "COMMENT ON COLUMN {name}.{} IS {}",
                        q(&f.name),
                        literal(&f.comment)
                    ));
                }
            }
            if self
                .before
                .as_ref()
                .map_or("", |b| b.definition.comment.as_str())
                != self.after.comment
            {
                statements.push(format!(
                    "COMMENT ON TABLE {name} IS {}",
                    literal(&self.after.comment)
                ));
            }
        }
        for (step, _) in &mut objects.trigger_steps {
            *step += statements.len();
        }
        statements.extend(objects.after);
        Ok(SavePlan {
            statements,
            table_statement,
            trigger_steps: objects.trigger_steps,
            sqlite_rebuild: None,
            sqlite_after_rebuild: if kind == DriverKind::Sqlite {
                let mut statements = sqlite::index_changes(table, &[], &self.after)?.1;
                statements.extend(sqlite::triggers::changes(table, &[], &self.after)?.1);
                statements
            } else {
                vec![]
            },
        })
    }
}

fn mysql_definition(raw: &str, old: &FieldDesign, field: &FieldDesign) -> Result<String> {
    if old.sql_type() == field.sql_type()
        && old.comment == field.comment
        && old.not_null == field.not_null
    {
        return Ok(raw.into());
    }
    let ty = old.sql_type();
    let prefix = raw
        .get(..ty.len())
        .filter(|s| s.eq_ignore_ascii_case(&ty))
        .context("服务器返回了特殊字段定义，无法安全修改此字段属性")?;
    let tokens = sql_parts(&raw[prefix.len()..], false)?;
    let mut output = vec![field.sql_type()];
    let mut i = 0;
    while i < tokens.len() {
        let t = tokens[i];
        let next = tokens.get(i + 1);
        if t.eq_ignore_ascii_case("COMMENT") && next.is_some() {
            i += 2;
            continue;
        }
        if t.eq_ignore_ascii_case("NOT") && next.is_some_and(|s| s.eq_ignore_ascii_case("NULL")) {
            i += 2;
            continue;
        }
        if t.eq_ignore_ascii_case("DEFAULT") && next.is_some_and(|s| s.eq_ignore_ascii_case("NULL"))
        {
            if !field.not_null && field.key.is_none() {
                output.push("DEFAULT NULL".into());
            }
            i += 2;
            continue;
        }
        if !t.eq_ignore_ascii_case("NULL") {
            output.push(t.into());
        }
        i += 1;
    }
    output.push(if field.not_null || field.key.is_some() {
        "NOT NULL".into()
    } else {
        "NULL".into()
    });
    if !field.comment.is_empty() {
        output.push(format!("COMMENT {}", literal(&field.comment)));
    }
    Ok(output.join(" "))
}
