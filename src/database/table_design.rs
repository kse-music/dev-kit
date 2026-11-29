use super::table_change::validate_name;
use super::*;
#[path = "index_key.rs"]
mod index_key;
pub use index_key::IndexKey;
#[path = "table_design_objects.rs"]
mod objects;
pub use objects::{DesignItem, ItemGroup, TableObjects, TableOptions};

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
    pub comment: String,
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
            comment: String::new(),
        }
    }
}

impl FieldDesign {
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
    mysql_fields: Vec<String>,
    trigger_context: std::collections::BTreeMap<String, objects::TriggerContext>,
}

#[derive(Clone, Debug)]
pub struct DesignCatalog {
    pub snapshot: DesignSnapshot,
}

#[derive(Debug)]
pub struct PartialDesign {
    pub catalog: DesignCatalog,
    pub draft: TableDefinition,
    completed: usize,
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
struct SavePlan {
    statements: Vec<String>,
    table_statement: Option<usize>,
    trigger_steps: Vec<(usize, String)>,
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

fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}
fn cell(row: &[Cell], i: usize) -> String {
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

fn fields(data: ResultSet) -> Vec<FieldDesign> {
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
                comment: cell(row, 5),
            }
        })
        .collect()
}

/// Return a plain column name, or None for index expressions and decorated keys.
pub fn column_identifier(term: &str, kind: DriverKind) -> Option<String> {
    let quote = if kind == DriverKind::Mysql { '`' } else { '"' };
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
fn sql_parts(s: &str, commas: bool) -> Result<Vec<&str>> {
    split_sql_parts(s, commas, None)
}
fn split_sql_parts(s: &str, commas: bool, fragment: Option<DriverKind>) -> Result<Vec<&str>> {
    let b = s.as_bytes();
    let (mut i, mut start, mut depth) = (0, 0, 0usize);
    let mut parts = Vec::new();
    while i < b.len() {
        let c = b[i];
        if matches!(c, b'\'' | b'"') || (c == b'`' && fragment != Some(DriverKind::Postgres)) {
            i += 1;
            loop {
                ensure!(i < b.len(), "引号不完整");
                if b[i] == c {
                    i += 1;
                    if b.get(i) != Some(&c) {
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
        Ok(self.save_plan(table, kind)?.statements)
    }
    fn save_plan(&self, table: &TableRef, kind: DriverKind) -> Result<SavePlan> {
        validate_name(kind, &table.name)?;
        let name = table.qualified_name(kind)?;
        let q = |s: &str| quote_identifier(kind, s);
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
            validate_name(kind, &f.name)?;
            ensure!(
                names.insert(if kind == DriverKind::Mysql {
                    f.name.to_lowercase()
                } else {
                    f.name.clone()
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
            if old.is_none_or(|o| o.sql_type() != f.sql_type()) {
                ensure!(
                    FIELD_TYPES.contains(&f.data_type.to_ascii_lowercase().as_str())
                        || matches!(
                            (kind, f.data_type.as_str()),
                            (
                                DriverKind::Mysql,
                                "datetime" | "tinyint" | "double" | "blob"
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
            if let Some(old) = old {
                ensure!(
                    old.generated == f.generated,
                    "已有生成列的表达式不能在此修改"
                );
            } else if let Some(expr) = &f.generated {
                validate_expression(expr, kind)?;
            }
            ensure!(
                !f.comment.contains('\0') && !self.after.comment.contains('\0'),
                "注释含有无效字符"
            );
        }
        let keys = primary(&self.after);
        let pk = format!(
            "PRIMARY KEY ({})",
            keys.iter()
                .map(|f| q(&f.name))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let column = |f: &FieldDesign| {
            let mut d = format!("{} {}", q(&f.name), f.sql_type());
            if let Some(expr) = &f.generated {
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
        let mut objects = objects::plan(self, table, kind)?;
        let mut statements = std::mem::take(&mut objects.before);
        let mut table_statement = None;
        if let Some(before) = &self.before {
            let original = &before.definition;
            let old_keys = primary(original);
            let key_changed = old_keys
                .iter()
                .map(|f| f.source)
                .ne(keys.iter().map(|f| f.source));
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
                        "PostgreSQL 已有表仅支持在末尾添加字段"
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
                    alter.push(format!("ADD COLUMN {}{position}", column(f)));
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
                        alter.push(format!("ALTER COLUMN {} TYPE {}", q(&f.name), f.sql_type()));
                    }
                    if o.not_null != f.not_null {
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
                statements.push(format!("ALTER TABLE {name}\n  {}", alter.join(",\n  ")));
            }
        } else {
            let mut columns: Vec<_> = self.after.fields.iter().map(column).collect();
            if !keys.is_empty() {
                columns.push(pk);
            }
            columns.append(&mut objects.definitions);
            let suffix = if kind == DriverKind::Mysql && !self.after.comment.is_empty() {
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
        if kind == DriverKind::Postgres {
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

impl MysqlDriver {
    fn design_mode(&mut self) -> Result<String> {
        let previous: String = self
            .0
            .query_first("SELECT @@SESSION.sql_mode")?
            .context("读取 SQL 模式失败")?;
        let mut modes: Vec<_> = previous
            .split(',')
            .filter(|s| !s.is_empty() && *s != "ANSI_QUOTES")
            .collect();
        if !modes.contains(&"NO_BACKSLASH_ESCAPES") {
            modes.push("NO_BACKSLASH_ESCAPES");
        }
        self.0
            .exec_drop("SET SESSION sql_mode = ?", (modes.join(","),))?;
        Ok(previous)
    }
    fn design_catalog(&mut self, t: &TableRef) -> Result<DesignCatalog> {
        let params = mysql::Params::from((&t.database, &t.name));
        let columns = fields(self.metadata(
            "SELECT c.COLUMN_NAME, c.COLUMN_TYPE, c.IS_NULLABLE, c.GENERATION_EXPRESSION,
                    k.ORDINAL_POSITION, c.COLUMN_COMMENT
             FROM information_schema.COLUMNS c
             LEFT JOIN information_schema.KEY_COLUMN_USAGE k ON k.TABLE_SCHEMA=c.TABLE_SCHEMA
                 AND k.TABLE_NAME=c.TABLE_NAME AND k.COLUMN_NAME=c.COLUMN_NAME AND k.CONSTRAINT_NAME='PRIMARY'
             WHERE c.TABLE_SCHEMA=? AND c.TABLE_NAME=? ORDER BY c.ORDINAL_POSITION",
            params.clone(),
        )?);
        ensure!(!columns.is_empty(), "表不存在或无权读取其结构");
        let (_, create): (String, String) = self
            .0
            .query_first(format!(
                "SHOW CREATE TABLE {}",
                t.qualified_name(DriverKind::Mysql)?
            ))?
            .context("无法读取建表定义")?;
        let body = sql_parts(&create, false)?
            .into_iter()
            .find_map(|part| part.strip_prefix('(')?.strip_suffix(')'))
            .context("无法识别服务器建表定义")?;
        let parts = sql_parts(body, true)?;
        let mut raw = vec![];
        for (i, f) in columns.iter().enumerate() {
            let line = parts.get(i).context("字段定义缺失")?;
            let prefix = quote_identifier(DriverKind::Mysql, &f.name);
            raw.push(
                line.strip_prefix(&prefix)
                    .or_else(|| line.strip_prefix(&f.name))
                    .and_then(|s| s.strip_prefix(' '))
                    .context("无法匹配服务器字段定义")?
                    .to_owned(),
            );
        }
        let mut objects = objects::mysql_objects(&parts[columns.len()..])?;
        let references = self.metadata(
            "SELECT k.CONSTRAINT_NAME,k.REFERENCED_TABLE_SCHEMA,k.REFERENCED_TABLE_NAME,r.DELETE_RULE,r.UPDATE_RULE
             FROM information_schema.KEY_COLUMN_USAGE k JOIN information_schema.REFERENTIAL_CONSTRAINTS r
             ON k.CONSTRAINT_SCHEMA=r.CONSTRAINT_SCHEMA AND k.CONSTRAINT_NAME=r.CONSTRAINT_NAME AND k.TABLE_NAME=r.TABLE_NAME
             WHERE k.TABLE_SCHEMA=? AND k.TABLE_NAME=? AND k.ORDINAL_POSITION=1 AND k.REFERENCED_TABLE_NAME IS NOT NULL",
            params.clone(),
        )?;
        for item in objects.items_mut(ItemGroup::ForeignKey) {
            let row = references
                .rows
                .iter()
                .find(|r| cell(r, 0) == item.name)
                .context("缺少外键引用表信息")?;
            item.referenced_schema = cell(row, 1);
            item.referenced_table = cell(row, 2);
            item.on_delete = cell(row, 3);
            item.on_update = cell(row, 4);
        }
        let statistics = self.metadata(
            "SELECT INDEX_NAME,INDEX_TYPE,INDEX_COMMENT FROM information_schema.STATISTICS
             WHERE TABLE_SCHEMA=? AND TABLE_NAME=? AND SEQ_IN_INDEX=1",
            params.clone(),
        )?;
        for item in objects.items_mut(ItemGroup::Index) {
            if let Some(row) = statistics.rows.iter().find(|r| cell(r, 0) == item.name) {
                item.index_method = cell(row, 1);
                item.index_comment = cell(row, 2);
            }
        }
        for (i, raw) in raw.iter().enumerate() {
            if let Some((expression, _)) = objects::inline_check(raw)? {
                let mut item = DesignItem::existing(columns[i].name.clone(), "", &expression, "");
                item.inline_column = Some(i);
                objects.items_mut(ItemGroup::Check).push(item);
            }
        }
        let triggers = self.metadata(
            "SELECT TRIGGER_NAME,ACTION_TIMING,EVENT_MANIPULATION,ACTION_STATEMENT,DEFINER,SQL_MODE,ACTION_ORDER
             FROM information_schema.TRIGGERS WHERE EVENT_OBJECT_SCHEMA=? AND EVENT_OBJECT_TABLE=?
             ORDER BY ACTION_TIMING, EVENT_MANIPULATION, ACTION_ORDER", params.clone(),
        )?;
        let mut trigger_context = std::collections::BTreeMap::new();
        for row in triggers.rows {
            let name = cell(&row, 0);
            let timing = format!("{} {}", cell(&row, 1), cell(&row, 2));
            objects
                .items_mut(ItemGroup::Trigger)
                .push(DesignItem::existing(
                    name.clone(),
                    &timing,
                    &cell(&row, 3),
                    "",
                ));
            trigger_context.insert(
                name,
                objects::TriggerContext {
                    definer: cell(&row, 4),
                    mode: cell(&row, 5),
                    order: cell(&row, 6),
                    ..Default::default()
                },
            );
        }
        let options = self.metadata(
            "SELECT ENGINE AS 引擎, TABLE_COLLATION AS 排序规则, ROW_FORMAT AS 行格式,
                    CREATE_OPTIONS AS 选项, TABLE_COMMENT AS 注释
             FROM information_schema.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME=?",
            params,
        )?;
        let row = options.rows.first().context("表不存在")?;
        objects.options = TableOptions {
            engine: cell(row, 0),
            collation: cell(row, 1),
            row_format: cell(row, 2),
            ..Default::default()
        };
        Ok(DesignCatalog {
            snapshot: DesignSnapshot {
                definition: TableDefinition {
                    fields: columns,
                    comment: cell(row, 4),
                    objects,
                },
                primary_name: "PRIMARY".into(),
                mysql_fields: raw,
                trigger_context,
            },
        })
    }
    pub(super) fn table_design(&mut self, t: &TableRef) -> Result<DesignCatalog> {
        let previous = self.design_mode()?;
        let catalog = self.design_catalog(t);
        self.0.exec_drop("SET SESSION sql_mode = ?", (previous,))?;
        catalog
    }
    pub(super) fn save_design(&mut self, t: &TableRef, edit: &DesignEdit) -> Result<BrowseReply> {
        self.design_mode()?;
        if let Some(before) = &edit.before {
            ensure!(
                &self.design_catalog(t)?.snapshot == before,
                "表结构已更改，请重新载入设计后保存"
            );
        }
        let plan = edit.save_plan(t, DriverKind::Mysql)?;
        let sql = plan.statements;
        ensure!(!sql.is_empty(), "没有可保存的改动");
        for (i, statement) in sql.iter().enumerate() {
            if let Err(cause) = self.0.query_drop(statement) {
                let confirmed = matches!(&cause, mysql::Error::MySqlError(_));
                let error = anyhow::Error::new(cause).context(format!(
                    "第 {} / {} 条设计语句失败，此前已执行 {} 条",
                    i + 1,
                    sql.len(),
                    i
                ));
                if i > 0 && confirmed {
                    let catalog = self
                        .table_design(t)
                        .map_err(|e| anyhow::anyhow!("{error:#}；无法重新读取表设计：{e:#}"))?;
                    let draft =
                        if plan.table_statement.is_some_and(|step| step >= i) {
                            // Only preliminary FK drops succeeded; columns still use the original ordinals.
                            let mut draft = edit.after.clone();
                            let current = catalog
                                .snapshot
                                .definition
                                .objects
                                .items(ItemGroup::ForeignKey);
                            for fk in draft.objects.items_mut(ItemGroup::ForeignKey) {
                                if fk.original.as_ref().is_some_and(|name| {
                                    !current.iter().any(|item| &item.name == name)
                                }) {
                                    fk.original = None;
                                }
                            }
                            draft
                        } else {
                            let applied = plan
                                .trigger_steps
                                .iter()
                                .take_while(|(step, _)| *step < i)
                                .map(|(_, name)| name.as_str())
                                .collect();
                            objects::remaining_triggers(edit, &catalog, &applied)
                        };
                    return Err(error.context(PartialDesign {
                        catalog,
                        draft,
                        completed: i,
                    }));
                }
                return Err(error);
            }
        }
        Ok(BrowseReply::TableChanged)
    }
}

impl PostgresDriver {
    pub(super) fn table_design(&mut self, t: &TableRef) -> Result<DesignCatalog> {
        let qualified = t.qualified_name(DriverKind::Postgres)?;
        let params: &[&(dyn tokio_postgres::types::ToSql + Sync)] = &[&qualified];
        let columns = fields(self.metadata(
            "SELECT a.attname::text, pg_catalog.format_type(a.atttypid,a.atttypmod), CASE WHEN a.attnotnull THEN 'NO' ELSE 'YES' END,
            CASE WHEN a.attgenerated<>'' THEN pg_catalog.pg_get_expr(d.adbin,d.adrelid) END,
            (SELECT k.ord::text FROM pg_catalog.pg_constraint p CROSS JOIN LATERAL unnest(p.conkey) WITH ORDINALITY k(num,ord) WHERE p.conrelid=a.attrelid AND p.contype='p' AND k.num=a.attnum),
            pg_catalog.col_description(a.attrelid,a.attnum)
            FROM pg_catalog.pg_attribute a LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid=a.attrelid AND d.adnum=a.attnum
            WHERE a.attrelid=$1::text::regclass AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum",
            params,
        )?);
        let options = self.metadata(
            r#"SELECT am.amname::text AS "访问方法", pg_catalog.pg_get_userbyid(c.relowner)::text AS "所有者",
                      array_to_string(c.reloptions,', ') AS "存储选项", pg_catalog.obj_description(c.oid,'pg_class') AS "注释",
                      (SELECT conname::text FROM pg_catalog.pg_constraint WHERE conrelid=c.oid AND contype='p') AS "主键约束"
               FROM pg_catalog.pg_class c LEFT JOIN pg_catalog.pg_am am ON c.relam=am.oid WHERE c.oid=$1::text::regclass"#,
            params,
        )?;
        let opt = options.rows.first().context("表不存在")?;
        let indexes = self.metadata(
            "SELECT ix.relname::text,pg_catalog.pg_get_indexdef(ix.oid),c.contype::text,pg_catalog.pg_get_constraintdef(c.oid),pg_catalog.obj_description(ix.oid,'pg_class'),am.amname::text
             FROM pg_catalog.pg_index i JOIN pg_catalog.pg_class ix ON ix.oid=i.indexrelid JOIN pg_catalog.pg_am am ON am.oid=ix.relam
             LEFT JOIN pg_catalog.pg_constraint c ON c.conindid=ix.oid AND c.conrelid=i.indrelid AND c.contype IN ('u','x')
             WHERE i.indrelid=$1::text::regclass AND NOT i.indisprimary ORDER BY ix.relname",params)?;
        let constraints=self.metadata(
            "SELECT c.conname::text,c.contype::text,pg_catalog.pg_get_constraintdef(c.oid),n.nspname::text,r.relname::text
             FROM pg_catalog.pg_constraint c LEFT JOIN pg_catalog.pg_class r ON r.oid=c.confrelid
             LEFT JOIN pg_catalog.pg_namespace n ON n.oid=r.relnamespace
             WHERE c.conrelid=$1::text::regclass AND c.contype IN ('c','f') ORDER BY c.conname",params)?;
        let triggers=self.metadata(
            "SELECT tgname::text,pg_catalog.pg_get_triggerdef(oid),tgenabled::text
             FROM pg_catalog.pg_trigger WHERE tgrelid=$1::text::regclass AND NOT tgisinternal ORDER BY tgname",params)?;
        let (mut objects, trigger_context) = objects::pg_objects(indexes, constraints, triggers)?;
        objects.options = TableOptions {
            access_method: cell(opt, 0),
            owner: cell(opt, 1),
            storage: cell(opt, 2),
            ..Default::default()
        };
        Ok(DesignCatalog {
            snapshot: DesignSnapshot {
                definition: TableDefinition {
                    fields: columns,
                    comment: cell(opt, 3),
                    objects,
                },
                primary_name: cell(opt, 4),
                mysql_fields: vec![],
                trigger_context,
            },
        })
    }
    pub(super) fn save_design(&mut self, t: &TableRef, edit: &DesignEdit) -> Result<BrowseReply> {
        // The browser discards this connection on error; an uncommitted transaction rolls back.
        let lock = if edit.before.is_some() {
            format!(
                "LOCK TABLE {} IN ACCESS EXCLUSIVE MODE",
                t.qualified_name(DriverKind::Postgres)?
            )
        } else {
            String::new()
        };
        self.runtime.block_on(self.client.batch_execute(&format!("BEGIN; SET LOCAL statement_timeout='30s'; SET LOCAL standard_conforming_strings=on; {lock}")))?;
        if let Some(before) = &edit.before {
            ensure!(
                &self.table_design(t)?.snapshot == before,
                "表结构已更改，请重新载入设计后保存"
            );
        }
        let sql = edit.sql(t, DriverKind::Postgres)?;
        ensure!(!sql.is_empty(), "没有可保存的改动");
        self.runtime.block_on(async {
            for (i, statement) in sql.iter().enumerate() {
                tokio::time::timeout(QUERY_TIMEOUT, self.client.execute(statement, &[]))
                    .await
                    .context("保存表设计超时")?
                    .with_context(|| {
                        format!(
                            "第 {} / {} 条设计语句失败，本次事务将回滚",
                            i + 1,
                            sql.len()
                        )
                    })?;
            }
            tokio::time::timeout(QUERY_TIMEOUT, self.client.batch_execute("COMMIT"))
                .await
                .context("提交超时，请刷新核对结果")??;
            Ok(BrowseReply::TableChanged)
        })
    }
}
