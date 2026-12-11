use super::*;
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemGroup {
    Index,
    ForeignKey,
    Check,
    Trigger,
    Unique,
}

impl ItemGroup {
    pub const ALL: [Self; 5] = [
        Self::Index,
        Self::ForeignKey,
        Self::Check,
        Self::Trigger,
        Self::Unique,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Self::Index => "索引",
            Self::ForeignKey => "外键",
            Self::Check => "检查",
            Self::Trigger => "触发器",
            Self::Unique => "唯一键",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesignItem {
    pub original: Option<String>,
    pub name: String,
    // Index type, referencing columns, or trigger timing and event.
    pub qualifier: String,
    // Index keys, referenced columns, check expression, or trigger body.
    pub definition: String,
    pub rules: String,
    pub index_method: String,
    pub index_comment: String,
    index_prefix: String,
    index_only: bool,
    pub referenced_schema: String,
    pub referenced_table: String,
    pub on_delete: String,
    pub on_update: String,
    pub not_enforced: bool,
    pub sqlite_trigger_columns: String,
    pub(super) trigger_context: Option<TriggerContext>,
    pub(in crate::database) inline_column: Option<usize>,
}

impl DesignItem {
    pub fn detached(&self) -> Self {
        Self {
            original: None,
            inline_column: None,
            trigger_context: None,
            ..self.clone()
        }
    }
    pub fn sqlite_index_editable(&self) -> bool {
        matches!(self.qualifier.as_str(), "INDEX" | "UNIQUE")
    }

    pub fn supports_index_order(&self) -> bool {
        !matches!(
            self.qualifier.as_str(),
            "FULLTEXT" | "SPATIAL" | "UNIQUE CONSTRAINT"
        ) && (self.index_method.is_empty() || self.index_method.eq_ignore_ascii_case("btree"))
    }
    pub fn supports_index_prefix(&self) -> bool {
        !matches!(self.qualifier.as_str(), "FULLTEXT" | "SPATIAL")
    }

    fn same_definition(&self, original: &Self, ignore_index_comment: bool) -> bool {
        if self.original.as_ref() != Some(&original.name) {
            return false;
        }
        let mut compared = original.clone();
        compared.name.clone_from(&self.name);
        if ignore_index_comment {
            compared.index_comment.clone_from(&self.index_comment);
        }
        &compared == self
    }

    pub fn trigger_timing(&self) -> &str {
        let timing = self.qualifier.trim_start_matches("CONSTRAINT ");
        if timing.starts_with("INSTEAD OF") {
            "INSTEAD OF"
        } else {
            timing.split_whitespace().next().unwrap_or("")
        }
    }
    fn trigger_events(&self) -> Vec<String> {
        let tail = self
            .qualifier
            .trim_start_matches("CONSTRAINT ")
            .trim_start_matches(self.trigger_timing());
        // Split at event separators outside quoted UPDATE OF column names.
        let parts = sql_parts(tail, false).unwrap_or_else(|_| vec![tail.trim()]);
        parts
            .split(|w| w.eq_ignore_ascii_case("OR"))
            .filter(|e| !e.is_empty())
            .map(|e| e.join(" "))
            .collect()
    }
    pub fn trigger_has_event(&self, event: &str) -> bool {
        self.trigger_events()
            .iter()
            .any(|s| s.split_whitespace().next() == Some(event))
    }
    fn set_trigger(&mut self, timing: &str, events: &[String]) {
        let prefix = if self.qualifier.starts_with("CONSTRAINT ") {
            "CONSTRAINT "
        } else {
            ""
        };
        self.qualifier = format!("{prefix}{timing} {}", events.join(" OR "))
            .trim_end()
            .to_owned();
    }
    pub fn set_trigger_timing(&mut self, timing: &str) {
        self.set_trigger(timing, &self.trigger_events());
    }
    pub fn set_trigger_event(&mut self, event: &str, checked: bool, multiple: bool) {
        let mut events = self.trigger_events();
        if checked && !self.trigger_has_event(event) {
            if !multiple {
                events.clear();
            }
            events.push(event.to_owned());
        } else if !checked {
            events.retain(|s| s.split_whitespace().next() != Some(event));
        }
        let timing = self.trigger_timing().to_owned();
        self.set_trigger(&timing, &events);
    }
    pub fn new(group: ItemGroup) -> Self {
        Self {
            qualifier: match group {
                ItemGroup::Index => "INDEX",
                ItemGroup::Trigger => "BEFORE INSERT",
                _ => "",
            }
            .into(),
            ..Self::default()
        }
    }
    pub(in crate::database) fn existing(
        name: String,
        qualifier: &str,
        definition: &str,
        rules: &str,
    ) -> Self {
        Self {
            original: Some(name.clone()),
            name,
            qualifier: qualifier.into(),
            definition: definition.into(),
            rules: rules.into(),
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableOptions {
    pub sqlite_strict: bool,
    pub sqlite_without_rowid: bool,
    pub sqlite_autoincrement: bool,
    pub engine: String,
    pub collation: String,
    pub row_format: String,
    pub access_method: String,
    pub owner: String,
    pub storage: String,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableObjects {
    groups: [Vec<DesignItem>; ItemGroup::ALL.len()],
    pub options: TableOptions,
}
impl TableObjects {
    pub fn items(&self, group: ItemGroup) -> &[DesignItem] {
        &self.groups[group as usize]
    }
    pub fn items_mut(&mut self, group: ItemGroup) -> &mut Vec<DesignItem> {
        &mut self.groups[group as usize]
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::database) struct TriggerContext {
    pub definer: String,
    pub mode: String,
    pub enabled: String,
}

#[derive(Default)]
pub(super) struct ObjectPlan {
    pub trigger_steps: Vec<(usize, String)>,
    pub detached_checks: HashSet<usize>,
    pub before: Vec<String>, // Separate PostgreSQL drops, before column changes.
    pub drops: Vec<String>,  // MySQL ALTER clauses.
    pub definitions: Vec<String>, // Constraints in CREATE / ALTER.
    pub options: Vec<String>, // MySQL table options in the same DDL.
    pub after: Vec<String>,  // Indexes, foreign keys, triggers, PostgreSQL options.
}

fn unquote_mysql(s: &str) -> String {
    s.strip_prefix('`')
        .and_then(|s| s.strip_suffix('`'))
        .map(|s| s.replace("``", "`"))
        .unwrap_or_else(|| s.to_owned())
}

fn inside(s: &str) -> Result<&str> {
    s.trim()
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .context("缺少括号")
}

// MariaDB exposes an inline CHECK under its column name, but removing it
// requires redefining that column. Keep every other server-supplied attribute.
pub(in crate::database) fn inline_check(raw: &str) -> Result<Option<(String, String)>> {
    let mut words = sql_parts(raw, false)?;
    let Some(i) = keyword(&words, "CHECK") else {
        return Ok(None);
    };
    let expression = inside(words.get(i + 1).context("缺少列检查表达式")?)?.to_owned();
    words.drain(i..i + 2);
    Ok(Some((expression, words.join(" "))))
}
fn keyword(tokens: &[&str], word: &str) -> Option<usize> {
    tokens.iter().position(|s| s.eq_ignore_ascii_case(word))
}
fn read_index(name: String, ty: &str, body: &str, kind: DriverKind) -> Result<DesignItem> {
    let tokens = sql_parts(body, false)?;
    let keys = tokens
        .iter()
        .position(|t| t.starts_with('('))
        .context("缺少索引字段")?;
    let mut item = DesignItem::existing(name, ty, inside(tokens[keys])?, "");
    // Keep server-specific clauses on their original side of the indexed fields.
    for (part, rest, after_keys) in [
        (&tokens[..keys], &mut item.index_prefix, false),
        (&tokens[keys + 1..], &mut item.rules, true),
    ] {
        if kind == DriverKind::Postgres && after_keys {
            *rest = part.join(" ");
            continue;
        }
        let mut words = part.iter().copied();
        let mut other = Vec::new();
        while let Some(word) = words.next() {
            if word.eq_ignore_ascii_case("USING") {
                item.index_method = words.next().context("缺少索引方法")?.to_owned();
            } else if kind == DriverKind::Mysql && word.eq_ignore_ascii_case("COMMENT") {
                let value = words.next().context("缺少索引注释")?;
                item.index_comment = value
                    .strip_prefix('\'')
                    .and_then(|v| v.strip_suffix('\''))
                    .context("无效的索引注释")?
                    .replace("''", "'");
            } else {
                other.push(word);
            }
        }
        *rest = other.join(" ");
    }
    Ok(item)
}

fn read_constraint(group: ItemGroup, name: String, clause: &str) -> Result<DesignItem> {
    let tokens = sql_parts(clause, false)?;
    if group == ItemGroup::Check {
        let expr = tokens.get(1).context("缺少检查表达式")?;
        let mut item = DesignItem::existing(name, "", inside(expr)?, "");
        let mut extra = tokens[2..].iter().copied().peekable();
        let mut rules = Vec::new();
        while let Some(word) = extra.next() {
            if word.eq_ignore_ascii_case("/*!80016 NOT ENFORCED */") {
                item.not_enforced = true;
            } else if word.eq_ignore_ascii_case("NOT")
                && extra
                    .next_if(|s| s.eq_ignore_ascii_case("ENFORCED"))
                    .is_some()
            {
                item.not_enforced = true;
            } else {
                rules.push(word);
            }
        }
        item.rules = rules.join(" ");
        return Ok(item);
    }
    let refs = keyword(&tokens, "REFERENCES").context("缺少外键引用")?;
    let cols = tokens.get(2).context("缺少外键字段")?;
    let tail = &tokens[refs + 1..];
    let rules = tail
        .iter()
        .position(|s| {
            ["ON", "MATCH", "DEFERRABLE", "NOT", "INITIALLY"]
                .iter()
                .any(|k| s.eq_ignore_ascii_case(k))
        })
        .unwrap_or(tail.len());
    let reference = tail[..rules].join(" ");
    // PostgreSQL may emit parent(id) with no space before the column list.
    let mut quote = None;
    let start = reference
        .char_indices()
        .find_map(|(i, c)| {
            if quote == Some(c) {
                quote = None;
            } else if quote.is_none() {
                if matches!(c, '"' | '`') {
                    quote = Some(c);
                } else if c == '(' {
                    return Some(i);
                }
            }
            None
        })
        .context("缺少外键引用字段")?;
    let mut item = DesignItem::existing(name, inside(cols)?, inside(&reference[start..])?, "");
    // Both catalogs supply the unquoted schema and table names separately.
    let mut words = tail[rules..].iter().copied().peekable();
    let mut extra = Vec::new();
    while let Some(word) = words.next() {
        if word.eq_ignore_ascii_case("ON") {
            let action = match words.next().context("缺少外键动作")? {
                w if w.eq_ignore_ascii_case("UPDATE") => &mut item.on_update,
                w if w.eq_ignore_ascii_case("DELETE") => &mut item.on_delete,
                _ => anyhow::bail!("无法识别外键动作"),
            };
            let w = words.next().context("缺少外键动作")?;
            *action = w.to_owned();
            if ["NO", "SET"].iter().any(|v| w.eq_ignore_ascii_case(v)) {
                action.push(' ');
                action.push_str(words.next().context("缺少外键动作")?);
            }
            if let Some(subset) = words.next_if(|v| v.starts_with('(')) {
                action.push(' ');
                action.push_str(subset);
            }
        } else {
            extra.push(word);
        }
    }
    item.rules = extra.join(" ");
    Ok(item)
}

pub(in crate::database) fn mysql_objects(parts: &[&str]) -> Result<TableObjects> {
    let mut objects = TableObjects::default();
    for line in parts {
        let tokens = sql_parts(line, false)?;
        if tokens
            .first()
            .is_some_and(|v| v.eq_ignore_ascii_case("CONSTRAINT"))
        {
            let name = unquote_mysql(tokens.get(1).context("缺少约束名")?);
            let group = match tokens.get(2).map(|s| s.to_ascii_uppercase()).as_deref() {
                Some("CHECK") => ItemGroup::Check,
                Some("FOREIGN") => ItemGroup::ForeignKey,
                _ => continue,
            };
            objects
                .items_mut(group)
                .push(read_constraint(group, name, &tokens[2..].join(" "))?);
        } else if let Some(i) = keyword(&tokens, "KEY").or_else(|| keyword(&tokens, "INDEX")) {
            if tokens[0].eq_ignore_ascii_case("PRIMARY") {
                continue;
            }
            let Some(name) = tokens.get(i + 1) else {
                continue;
            };
            let ty = if i == 0 { "INDEX" } else { tokens[0] };
            objects.items_mut(ItemGroup::Index).push(read_index(
                unquote_mysql(name),
                ty,
                &tokens[i + 2..].join(" "),
                DriverKind::Mysql,
            )?);
        }
    }
    Ok(objects)
}

pub(in crate::database) fn pg_objects(
    indexes: ResultSet,
    constraints: ResultSet,
    triggers: ResultSet,
) -> Result<(TableObjects, BTreeMap<String, TriggerContext>)> {
    let mut out = TableObjects::default();
    for row in indexes.rows {
        let sql = cell(&row, 1);
        let tokens = sql_parts(&sql, false)?;
        let on = keyword(&tokens, "ON").context("无法识别索引定义")?;
        let constraint = cell(&row, 2);
        let (ty, def) = if !constraint.is_empty() {
            let def = cell(&row, 3);
            let (prefix, body) = def.split_once(' ').context("无法识别索引约束")?;
            (format!("{prefix} CONSTRAINT"), body.to_owned())
        } else {
            let offset = if tokens.get(on + 1) == Some(&"ONLY") {
                on + 3
            } else {
                on + 2
            };
            let body = tokens.get(offset..).context("缺少索引字段")?.join(" ");
            (
                if tokens.get(1) == Some(&"UNIQUE") {
                    "UNIQUE"
                } else {
                    "INDEX"
                }
                .into(),
                body,
            )
        };
        let mut item = read_index(cell(&row, 0), &ty, &def, DriverKind::Postgres)?;
        item.index_only = tokens.get(on + 1) == Some(&"ONLY");
        item.index_comment = cell(&row, 4);
        item.index_method = cell(&row, 5);
        out.items_mut(ItemGroup::Index).push(item);
    }
    for row in constraints.rows {
        let group = if cell(&row, 1) == "f" {
            ItemGroup::ForeignKey
        } else {
            ItemGroup::Check
        };
        let mut item = read_constraint(group, cell(&row, 0), &cell(&row, 2))?;
        if group == ItemGroup::ForeignKey {
            item.referenced_schema = cell(&row, 3);
            item.referenced_table = cell(&row, 4);
            if item.on_delete.is_empty() {
                item.on_delete = "NO ACTION".into();
            }
            if item.on_update.is_empty() {
                item.on_update = "NO ACTION".into();
            }
        }
        out.items_mut(group).push(item);
    }
    let mut contexts = BTreeMap::new();
    for row in triggers.rows {
        let sql = cell(&row, 1);
        let tokens = sql_parts(&sql, false)?;
        let trigger = keyword(&tokens, "TRIGGER").context("无法识别触发器定义")?;
        let on = keyword(&tokens, "ON").context("缺少触发器所属表")?;
        let name = cell(&row, 0);
        let prefix = if trigger > 1 { "CONSTRAINT " } else { "" };
        let timing = format!("{prefix}{}", tokens[trigger + 2..on].join(" "));
        contexts.insert(
            name.clone(),
            TriggerContext {
                enabled: cell(&row, 2),
                ..Default::default()
            },
        );
        out.items_mut(ItemGroup::Trigger).push(DesignItem::existing(
            name,
            &timing,
            &tokens[on + 2..].join(" "),
            "",
        ));
    }
    Ok((out, contexts))
}

fn identifier_word(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub(in crate::database) fn remaining_triggers(
    edit: &DesignEdit,
    current: &DesignCatalog,
    applied: &HashSet<&str>,
) -> TableDefinition {
    let g = ItemGroup::Trigger;
    let mut draft = current.snapshot.definition.clone();
    let actual = current.snapshot.definition.objects.items(g);
    let wanted = edit.after.objects.items(g);
    let before = edit.before.as_ref();
    let old = before.map(|b| b.definition.objects.items(g)).unwrap_or(&[]);
    // A failed CREATE after a successful DROP leaves the trigger missing.
    // Rebase in draft order so a retry can also finish outstanding moves.
    let rows = draft.objects.items_mut(g);
    rows.clear();
    for next in wanted {
        let source = next
            .original
            .as_ref()
            .and_then(|name| old.iter().find(|n| &n.name == name));
        let current = actual.iter().find(|n| n.name == next.name);
        if let Some(current) = current
            && (applied.contains(next.name.as_str()) || source == Some(next))
        {
            rows.push(current.clone());
            continue;
        }
        let mut pending = next.clone();
        pending.original = source
            .and_then(|o| actual.iter().find(|n| n.name == o.name))
            .map(|n| n.name.clone());
        if pending.original.is_none() {
            pending.trigger_context = next.trigger_context.clone().or_else(|| {
                before?
                    .trigger_context
                    .get(next.original.as_ref()?)
                    .cloned()
            });
        }
        rows.push(pending);
    }
    // Preserve unrelated triggers discovered on reload at their catalog positions.
    for (i, item) in actual.iter().enumerate().rev() {
        if !old.iter().any(|o| o.name == item.name) && !applied.contains(item.name.as_str()) {
            let at = actual[i + 1..]
                .iter()
                .find_map(|next| {
                    rows.iter()
                        .position(|row| row.original.as_ref() == Some(&next.name))
                })
                .unwrap_or(rows.len());
            rows.insert(at, item.clone());
        }
    }
    draft
}

// A fragment belongs to one clause. Its parent command supplies the table and object name.
fn fragment(s: &str, commas: bool, kind: DriverKind) -> Result<&str> {
    let s = s.trim();
    ensure!(
        !s.is_empty() && !s.contains('\0'),
        "请输入单个 SQL 定义片段"
    );
    let parts = split_sql_parts(s, true, Some(kind))?;
    ensure!(commas || parts.len() == 1, "定义中含有额外的 SQL 子句");
    Ok(s)
}
// The text protocol accepts multiple commands. A trigger may contain internal
// semicolons, but a delimiter after its outer END must be the last token.
fn check_trigger_body(body: &str, mode: Option<&str>) -> Result<()> {
    let mode = mode.unwrap_or("NO_BACKSLASH_ESCAPES");
    let escapes = !mode.split(',').any(|v| v == "NO_BACKSLASH_ESCAPES");
    let ansi = mode.split(',').any(|v| v == "ANSI_QUOTES");
    ensure!(
        !body.trim().is_empty() && !body.contains('\0'),
        "请输入触发器执行语句"
    );
    let b = body.as_bytes();
    let mut i = 0;
    let mut tokens = vec![];
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        if matches!(c, b'\'' | b'"' | b'`') {
            i += 1;
            loop {
                ensure!(i < b.len(), "触发器定义的引号不完整");
                let v = b[i];
                i += 1;
                if v == c {
                    if b.get(i) != Some(&c) {
                        break;
                    }
                    i += 1;
                } else if v == b'\\' && escapes && c != b'`' && !(ansi && c == b'"') {
                    i += 1;
                }
            }
            tokens.push("literal");
        } else if b[i..].starts_with(b"/*") {
            ensure!(
                !b[i..].starts_with(b"/*!") && !b[i..].starts_with(b"/*M!"),
                "触发器定义不能包含可执行版本注释"
            );
            i += 2 + body[i + 2..].find("*/").context("注释不完整")? + 2;
        } else if c == b'#'
            || (b[i..].starts_with(b"--") && b.get(i + 2).is_none_or(u8::is_ascii_whitespace))
        {
            i += b[i..]
                .iter()
                .position(|c| matches!(c, b'\r' | b'\n'))
                .unwrap_or(b.len() - i);
        } else if c.is_ascii_alphabetic() || c == b'_' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b'$')) {
                i += 1;
            }
            tokens.push(&body[start..i]);
        } else {
            i += 1;
            tokens.push(match c {
                b';' => ";",
                b'.' => ".",
                b':' => ":",
                _ => "symbol",
            });
        }
    }
    if tokens.last() == Some(&";") {
        tokens.pop();
    }
    if tokens.contains(&";") {
        ensure!(
            tokens
                .first()
                .is_some_and(|s| s.eq_ignore_ascii_case("BEGIN"))
                && tokens.last().is_some_and(|s| s.eq_ignore_ascii_case("END")),
            "多条触发语句需放在 BEGIN … END 内"
        );
        let mut depth = 1usize;
        for i in 1..tokens.len() {
            let prev = tokens[i - 1];
            let word = tokens[i];
            let next = tokens.get(i + 1).copied().unwrap_or("");
            if prev == "." {
                continue;
            }
            if word.eq_ignore_ascii_case("CASE") && !prev.eq_ignore_ascii_case("END") {
                depth += 1;
            } else if word.eq_ignore_ascii_case("BEGIN")
                && [";", ":", "BEGIN", "THEN", "ELSE", "DO"]
                    .iter()
                    .any(|v| prev.eq_ignore_ascii_case(v))
                && next != ":"
            {
                depth += 1;
            } else if word.eq_ignore_ascii_case("END")
                && !["IF", "LOOP", "REPEAT", "WHILE"]
                    .iter()
                    .any(|v| next.eq_ignore_ascii_case(v))
            {
                depth = depth.checked_sub(1).context("触发器块不匹配")?;
                ensure!(
                    depth != 0 || i + 1 == tokens.len(),
                    "触发器定义中含有额外语句"
                );
            }
        }
        ensure!(depth == 0, "触发器块不完整");
    }
    Ok(())
}
fn index_body(item: &DesignItem, kind: DriverKind) -> Result<String> {
    let mut parts = Vec::new();
    let method = item.index_method.trim();
    if !method.is_empty()
        && !matches!(
            item.qualifier.as_str(),
            "UNIQUE CONSTRAINT" | "SPATIAL" | "FULLTEXT"
        )
    {
        if kind == DriverKind::Postgres && !identifier_word(method) {
            validate_name(kind, method)?;
            parts.push(format!("USING {}", quote_identifier(kind, method)));
        } else {
            ensure!(identifier_word(method), "无效的索引方法");
            parts.push(format!("USING {method}"));
        }
    }
    if !item.index_prefix.is_empty() {
        parts.push(fragment(&item.index_prefix, false, kind)?.into());
    }
    parts.push(format!("({})", fragment(&item.definition, true, kind)?));
    if !item.rules.is_empty() {
        parts.push(fragment(&item.rules, false, kind)?.into());
    }
    if kind == DriverKind::Mysql && !item.index_comment.is_empty() {
        parts.push(format!("COMMENT {}", literal(&item.index_comment)));
    }
    Ok(parts.join(" "))
}
fn option_map(s: &str) -> Result<BTreeMap<String, String>> {
    let mut result = BTreeMap::new();
    for field in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (key, value) = field
            .split_once('=')
            .context("存储参数格式为 参数=值，多个参数用逗号隔开")?;
        let key = key.trim().to_ascii_lowercase();
        ensure!(
            key.split('.').all(identifier_word)
                && !value.trim().is_empty()
                && !value.contains('\0'),
            "无效的存储参数"
        );
        ensure!(
            result.insert(key, value.trim().to_owned()).is_none(),
            "存储参数重复"
        );
    }
    Ok(result)
}

impl ObjectPlan {
    fn table_options(
        &mut self,
        old: &TableOptions,
        new: &TableOptions,
        target: &str,
        kind: DriverKind,
    ) -> Result<()> {
        if kind == DriverKind::Mysql {
            for (key, a, b) in [
                ("ENGINE", &old.engine, &new.engine),
                ("DEFAULT COLLATE", &old.collation, &new.collation),
                ("ROW_FORMAT", &old.row_format, &new.row_format),
            ] {
                if a != b {
                    ensure!(identifier_word(b), "{key} 需要有效的选项值");
                    self.options.push(format!("{key} = {b}"));
                }
            }
        } else {
            let q = |s: &str| quote_identifier(kind, s);
            if old.access_method != new.access_method {
                validate_name(kind, &new.access_method)?;
                self.after.push(format!(
                    "ALTER TABLE {target} SET ACCESS METHOD {}",
                    q(&new.access_method)
                ));
            }
            if old.storage != new.storage {
                let old = option_map(&old.storage)?;
                let new = option_map(&new.storage)?;
                let removed: Vec<_> = old
                    .keys()
                    .filter(|k| !new.contains_key(*k))
                    .cloned()
                    .collect();
                if !removed.is_empty() {
                    self.after.push(format!(
                        "ALTER TABLE {target} RESET ({})",
                        removed.join(", ")
                    ));
                }
                let set: Vec<_> = new
                    .iter()
                    .filter(|(k, v)| old.get(*k) != Some(*v))
                    .map(|(k, v)| format!("{k} = {}", literal(v)))
                    .collect();
                if !set.is_empty() {
                    self.after
                        .push(format!("ALTER TABLE {target} SET ({})", set.join(", ")));
                }
            }
            // Change ownership last so the remaining DDL uses the original owner's privileges.
            if old.owner != new.owner {
                validate_name(kind, &new.owner)?;
                self.after
                    .push(format!("ALTER TABLE {target} OWNER TO {}", q(&new.owner)));
            }
        }
        Ok(())
    }
}

fn mysql_trigger_order(position: usize, old: &[DesignItem], new: &[DesignItem]) -> String {
    let timing = &new[position].qualifier;
    let Some(next) = new[position + 1..]
        .iter()
        .find(|n| &n.qualifier == timing && old.contains(n))
    else {
        // CREATE already appends to this timing/event group.
        return String::new();
    };
    // Earlier peers already have their final names. A later peer can anchor the
    // first CREATE only when it survives the preliminary drops.
    let neighbor = new[..position]
        .iter()
        .rev()
        .find(|n| &n.qualifier == timing)
        .map(|n| ("FOLLOWS", &n.name))
        .unwrap_or(("PRECEDES", &next.name));
    format!(
        "{} {} ",
        neighbor.0,
        quote_identifier(DriverKind::Mysql, neighbor.1)
    )
}

fn trigger_sql(
    edit: &DesignEdit,
    item: &DesignItem,
    t: &TableRef,
    kind: DriverKind,
    order: &str,
) -> Result<Vec<String>> {
    let mysql = kind == DriverKind::Mysql;
    let table = t.qualified_name(kind)?;
    let q = |s: &str| quote_identifier(kind, s);
    let scoped = |name: &str| {
        format!(
            "{}.{}",
            q(t.schema.as_ref().unwrap_or(&t.database)),
            q(name)
        )
    };
    let name = q(&item.name);
    let ty = item.qualifier.trim();
    let def = item.definition.trim();
    let mut trigger_creates = vec![];
    let ctx = item.trigger_context.as_ref().or_else(|| {
        item.original
            .as_ref()
            .and_then(|n| edit.before.as_ref()?.trigger_context.get(n))
    });
    if matches!(kind, DriverKind::Dameng | DriverKind::Oracle) {
        let events = fragment(ty, false, kind)?;
        ensure!(
            matches!(item.trigger_timing(), "BEFORE" | "AFTER" | "INSTEAD OF")
                && !item.trigger_events().is_empty(),
            "请选择触发时机与事件"
        );
        check_trigger_body(def, None)?;
        let rules = if item.rules.is_empty() {
            ""
        } else {
            fragment(&item.rules, false, kind)?
        };
        trigger_creates.push(format!(
            "CREATE TRIGGER {} {events} ON {table} {rules} {def}",
            scoped(&item.name)
        ));
    } else if mysql {
        let event = ty.to_ascii_uppercase();
        ensure!(
            matches!(
                event.as_str(),
                "BEFORE INSERT"
                    | "BEFORE UPDATE"
                    | "BEFORE DELETE"
                    | "AFTER INSERT"
                    | "AFTER UPDATE"
                    | "AFTER DELETE"
            ),
            "请选择有效的触发时机与事件"
        );
        let owner = ctx
            .map(|c| &c.definer)
            .filter(|s| !s.is_empty())
            .map(|s| {
                let (user, host) = s.rsplit_once('@').context("无法读取触发器定义者")?;
                Ok::<_, anyhow::Error>(format!("DEFINER={}@{} ", q(user), q(host)))
            })
            .transpose()?
            .unwrap_or_default();
        let mode = ctx.map(|c| c.mode.as_str());
        check_trigger_body(def, mode)?;
        if item.original.as_ref() == Some(&item.name) {
            trigger_creates.push(format!("DROP TRIGGER {}", scoped(&item.name)));
        }
        if let Some(mode) = mode {
            ensure!(
                mode.split(',').all(|s| s.is_empty() || identifier_word(s)),
                "无法读取触发器 SQL 模式"
            );
            trigger_creates.push("SET @devkit_design_sql_mode = @@SESSION.sql_mode".into());
            trigger_creates.push(format!("SET SESSION sql_mode = {}", literal(mode)));
        }
        trigger_creates.push(format!(
            "CREATE {owner}TRIGGER {} {event} ON {table} FOR EACH ROW {order}{def}",
            scoped(&item.name)
        ));
        if mode.is_some() {
            trigger_creates.push("SET SESSION sql_mode = @devkit_design_sql_mode".into());
        }
    } else {
        let (prefix, timing) = ty
            .strip_prefix("CONSTRAINT ")
            .map(|v| ("CONSTRAINT ", v))
            .unwrap_or(("", ty));
        ensure!(!item.trigger_events().is_empty(), "请至少选择一个触发事件");
        let timing = fragment(timing, true, kind)?;
        let body = fragment(def, false, kind)?;
        trigger_creates.push(format!(
            "CREATE {prefix}TRIGGER {name} {timing} ON {table} {body}"
        ));
        let flag = ctx.map(|c| c.enabled.as_str()).unwrap_or("O");
        if let Some(state) = match flag {
            "D" => Some("DISABLE"),
            "R" => Some("ENABLE REPLICA"),
            "A" => Some("ENABLE ALWAYS"),
            _ => None,
        } {
            trigger_creates.push(format!("ALTER TABLE {table} {state} TRIGGER {name}"));
        }
    }
    Ok(trigger_creates)
}

pub(super) fn plan(edit: &DesignEdit, t: &TableRef, kind: DriverKind) -> Result<ObjectPlan> {
    let empty = TableObjects::default();
    let before = edit
        .before
        .as_ref()
        .map(|b| &b.definition.objects)
        .unwrap_or(&empty);
    let after = &edit.after.objects;
    let mysql = kind == DriverKind::Mysql;
    let q = |s: &str| quote_identifier(kind, s);
    let table = t.qualified_name(kind)?;
    let namespace = if mysql || kind == DriverKind::Dameng {
        &t.database
    } else {
        t.schema.as_ref().context("缺少模式")?
    };
    let scoped = |s: &str| format!("{}.{}", q(namespace), q(s));
    let mut out = ObjectPlan {
        trigger_steps: vec![],
        detached_checks: HashSet::new(),
        before: vec![],
        drops: vec![],
        definitions: vec![],
        options: vec![],
        after: vec![],
    };
    let mut trigger_drops = vec![];
    let mut trigger_creates = vec![];
    let mut replace_foreign_keys = vec![];
    for group in [
        ItemGroup::ForeignKey,
        ItemGroup::Check,
        ItemGroup::Index,
        ItemGroup::Trigger,
    ] {
        let old = before.items(group);
        let new = after.items(group);
        let mut names = HashSet::new();
        let mut origins = HashSet::new();
        for item in new {
            validate_name(kind, &item.name)?;
            ensure!(
                names.insert(if mysql {
                    item.name.to_lowercase()
                } else {
                    item.name.clone()
                }),
                "{}名称重复：{}",
                group.title(),
                item.name
            );
            if let Some(source) = &item.original {
                ensure!(
                    origins.insert(source) && old.iter().any(|i| &i.name == source),
                    "{}来源已失效",
                    group.title()
                );
            }
        }
        let native_rename = !mysql || group == ItemGroup::Index;
        let pg_index = !mysql && group == ItemGroup::Index;
        for item in old {
            if new
                .iter()
                .any(|i| i == item || (native_rename && i.same_definition(item, pg_index)))
            {
                continue;
            }
            let name = q(&item.name);
            match group {
                ItemGroup::Check if let Some(column) = item.inline_column => {
                    out.detached_checks.insert(column);
                }
                ItemGroup::ForeignKey
                    if mysql && new.iter().any(|n| n.name.eq_ignore_ascii_case(&item.name)) =>
                {
                    // InnoDB rejects replacing the same FK symbol in one rebuilding ALTER.
                    replace_foreign_keys.push(format!("DROP FOREIGN KEY {name}"));
                }
                ItemGroup::Trigger
                    if mysql
                        && new.iter().any(|n| {
                            n.original.as_ref() == Some(&item.name) && n.name == item.name
                        }) => {}
                ItemGroup::Trigger => trigger_drops.push(
                    if mysql || matches!(kind, DriverKind::Dameng | DriverKind::Oracle) {
                        format!("DROP TRIGGER {}", scoped(&item.name))
                    } else {
                        format!("DROP TRIGGER {name} ON {table}")
                    },
                ),
                ItemGroup::Index if !mysql && !item.qualifier.ends_with(" CONSTRAINT") => out
                    .before
                    .push(format!("DROP INDEX {}", scoped(&item.name))),
                _ if mysql => out.drops.push(format!(
                    "DROP {} {name}",
                    match group {
                        ItemGroup::Index => "INDEX",
                        ItemGroup::ForeignKey => "FOREIGN KEY",
                        _ => "CONSTRAINT",
                    }
                )),
                _ => out
                    .before
                    .push(format!("ALTER TABLE {table} DROP CONSTRAINT {name}")),
            }
        }
        // Existing peers in increasing catalog order can stay in place.
        let mut last_retained = BTreeMap::new();
        for (position, item) in new.iter().enumerate() {
            let unchanged = old.iter().position(|previous| previous == item);
            let moved = if mysql
                && group == ItemGroup::Trigger
                && let Some(index) = unchanged
            {
                let last = last_retained.entry(&item.qualifier).or_insert(index);
                let moved = index < *last;
                *last = (*last).max(index);
                moved
            } else {
                false
            };
            if unchanged.is_some() && !moved {
                continue;
            }
            let name = q(&item.name);
            let previous = old.iter().find(|o| item.original.as_ref() == Some(&o.name));
            let metadata_only =
                previous.filter(|o| native_rename && item.same_definition(o, pg_index));
            let write_comment = metadata_only.map_or(!item.index_comment.is_empty(), |o| {
                o.index_comment != item.index_comment
            });
            if pg_index && write_comment {
                let comment = if item.index_comment.is_empty() {
                    "NULL".into()
                } else {
                    literal(&item.index_comment)
                };
                out.after.push(format!(
                    "COMMENT ON INDEX {} IS {comment}",
                    scoped(&item.name)
                ));
            }
            if let Some(previous) = metadata_only {
                if previous.name == item.name {
                    continue;
                }
                let old_name = q(&previous.name);
                if mysql {
                    out.drops.push(format!("RENAME INDEX {old_name} TO {name}"));
                } else {
                    let ddl = match group {
                        ItemGroup::Index if !item.qualifier.ends_with(" CONSTRAINT") => {
                            format!("ALTER INDEX {} RENAME TO {name}", scoped(&previous.name))
                        }
                        ItemGroup::Trigger if kind == DriverKind::Dameng => {
                            format!("ALTER TRIGGER {} RENAME TO {name}", scoped(&previous.name))
                        }
                        ItemGroup::Trigger => {
                            format!("ALTER TRIGGER {old_name} ON {table} RENAME TO {name}")
                        }
                        _ => format!("ALTER TABLE {table} RENAME CONSTRAINT {old_name} TO {name}"),
                    };
                    out.before.push(ddl);
                }
                continue;
            }
            let def = item.definition.trim();
            let ty = item.qualifier.trim();
            let rules = item.rules.trim();
            if !rules.is_empty() {
                fragment(rules, false, kind)?;
            }
            if matches!(group, ItemGroup::Index | ItemGroup::ForeignKey) {
                let local = if group == ItemGroup::Index { def } else { ty };
                for term in column_terms(local, kind)? {
                    let column = if group == ItemGroup::Index {
                        let key = IndexKey::parse(term, kind)?;
                        ensure!(
                            !key.options.descending || item.supports_index_order(),
                            "索引“{}”的类型或方法不支持降序",
                            item.name
                        );
                        let column = key.column(kind);
                        if let Some(prefix) = key.options.prefix {
                            let field = column.as_ref().and_then(|name| {
                                edit.after
                                    .fields
                                    .iter()
                                    .find(|f| f.name.eq_ignore_ascii_case(name))
                            });
                            ensure!(
                                prefix > 0
                                    && item.supports_index_prefix()
                                    && field.is_some_and(|f| f.supports_index_prefix()
                                        && f.length
                                            .parse::<u32>()
                                            .map_or(true, |max| prefix <= max)),
                                "索引“{}”的前缀长度不适用于字段 {}",
                                item.name,
                                key.operand()
                            );
                        }
                        column
                    } else {
                        column_identifier(term, kind)
                    };
                    if let Some(column) = column {
                        ensure!(
                            edit.after.fields.iter().any(|f| f.name == column
                                || (mysql && f.name.eq_ignore_ascii_case(&column))),
                            "{}“{}”中的字段“{column}”已不在表设计中，请重新选择字段",
                            group.title(),
                            item.name
                        );
                    }
                }
            }
            match group {
                ItemGroup::Index => {
                    let ty = ty.to_ascii_uppercase();
                    match ty.as_str() {
                        "UNIQUE CONSTRAINT" | "EXCLUDE CONSTRAINT" if !mysql => {
                            let prefix = ty.trim_end_matches(" CONSTRAINT");
                            out.definitions.push(format!(
                                "CONSTRAINT {name} {prefix} {}",
                                index_body(item, kind)?
                            ));
                        }
                        "INDEX" | "UNIQUE" | "FULLTEXT" | "SPATIAL" => {
                            ensure!(
                                mysql || matches!(ty.as_str(), "INDEX" | "UNIQUE"),
                                "PostgreSQL 索引类型应为 INDEX 或 UNIQUE"
                            );
                            let prefix = if ty == "INDEX" {
                                String::new()
                            } else {
                                format!("{ty} ")
                            };
                            let body = index_body(item, kind)?;
                            if mysql {
                                out.definitions.push(format!("{prefix}INDEX {name} {body}"));
                            } else {
                                let name = if kind == DriverKind::Oracle {
                                    scoped(&item.name)
                                } else {
                                    name
                                };
                                let only = if item.index_only { "ONLY " } else { "" };
                                out.after.insert(
                                    0,
                                    format!("CREATE {prefix}INDEX {name} ON {only}{table} {body}"),
                                );
                            }
                        }
                        _ => anyhow::bail!("不支持的索引类型：{ty}"),
                    }
                }
                ItemGroup::ForeignKey => {
                    ensure!(!ty.is_empty(), "请为外键“{}”选择本表字段", item.name);
                    ensure!(
                        !item.referenced_table.is_empty(),
                        "请为外键“{}”选择被引用的表",
                        item.name
                    );
                    ensure!(!def.is_empty(), "请为外键“{}”选择被引用的字段", item.name);
                    let columns = fragment(ty, true, kind)?;
                    validate_name(kind, &item.referenced_table)?;
                    let reference = if item.referenced_schema.is_empty() {
                        scoped(&item.referenced_table)
                    } else {
                        validate_name(kind, &item.referenced_schema)?;
                        format!(
                            "{}.{}",
                            q(&item.referenced_schema),
                            q(&item.referenced_table)
                        )
                    };
                    let keys = fragment(def, true, kind)?;
                    ensure!(
                        column_terms(columns, kind)?.len() == column_terms(keys, kind)?.len(),
                        "外键“{}”的本表字段与被引用字段数量必须相同，请按对应顺序选择",
                        item.name
                    );
                    let mut clause = format!(
                        "CONSTRAINT {name} FOREIGN KEY ({columns}) REFERENCES {reference} ({keys})"
                    );
                    let words = sql_parts(rules, false)?;
                    let (prefix, suffix) = if words
                        .first()
                        .is_some_and(|w| w.eq_ignore_ascii_case("MATCH"))
                        && words.len() >= 2
                    {
                        words.split_at(2)
                    } else {
                        words.split_at(0)
                    };
                    if !prefix.is_empty() {
                        clause.push_str(&format!(" {}", prefix.join(" ")));
                    }
                    for (action, value) in
                        [("DELETE", &item.on_delete), ("UPDATE", &item.on_update)]
                    {
                        if !value.is_empty() {
                            let rule = fragment(value, false, kind)?;
                            clause.push_str(&format!(" ON {action} {rule}"));
                        }
                    }
                    if !suffix.is_empty() {
                        clause.push_str(&format!(" {}", suffix.join(" ")));
                    }
                    if mysql {
                        out.definitions.push(clause);
                    } else {
                        out.after.push(format!("ALTER TABLE {table} ADD {clause}"));
                    }
                }
                ItemGroup::Check => {
                    let expr = fragment(def, false, kind)?;
                    out.definitions.push(
                        format!(
                            "CONSTRAINT {name} CHECK ({expr}){} {rules}",
                            if item.not_enforced {
                                " NOT ENFORCED"
                            } else {
                                ""
                            }
                        )
                        .trim_end()
                        .to_owned(),
                    );
                }
                ItemGroup::Trigger => {
                    let order = if mysql {
                        mysql_trigger_order(position, old, new)
                    } else {
                        String::new()
                    };
                    let sql = trigger_sql(edit, item, t, kind, &order)?;
                    if mysql && let Some(create) = sql.iter().position(|s| s.starts_with("CREATE "))
                    {
                        out.trigger_steps
                            .push((trigger_creates.len() + create, item.name.clone()));
                    }
                    trigger_creates.extend(sql);
                }
                ItemGroup::Unique => unreachable!("SQLite handles UNIQUE constraints separately"),
            }
        }
    }
    if mysql {
        if !replace_foreign_keys.is_empty() {
            out.before.push(format!(
                "ALTER TABLE {table} {}",
                replace_foreign_keys.join(", ")
            ));
        }
        out.after.extend(trigger_drops);
    } else {
        out.before.splice(0..0, trigger_drops);
    }
    for (step, _) in &mut out.trigger_steps {
        *step += out.after.len();
    }
    out.after.extend(trigger_creates);
    out.table_options(&before.options, &after.options, &table, kind)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structured_cells_preserve_clauses_outside_the_form() {
        let pg = DriverKind::Postgres;
        let mut index = read_index(
            "ix".into(),
            "INDEX",
            "USING btree (lower(code), n DESC) INCLUDE (label) WHERE comment IS NULL",
            pg,
        )
        .unwrap();
        index.definition = "lower(code), n".into();
        assert_eq!(
            index_body(&index, pg).unwrap(),
            "USING btree (lower(code), n) INCLUDE (label) WHERE comment IS NULL"
        );

        let check = |sql| read_constraint(ItemGroup::Check, "ck".into(), sql).unwrap();
        assert!(check("CHECK ((n > 0)) /*!80016 NOT ENFORCED */").not_enforced);
        assert!(check("CHECK ((n > 0)) NOT ENFORCED").not_enforced);
        let unvalidated = check("CHECK ((n > 0)) NOT VALID");
        assert!(!unvalidated.not_enforced);
        assert_eq!(unvalidated.rules, "NOT VALID");

        let mut trigger = DesignItem::existing(
            "tr".into(),
            "BEFORE UPDATE OF \"a OR b\" OR TRUNCATE",
            "",
            "",
        );
        trigger.set_trigger_event("INSERT", true, true);
        trigger.set_trigger_timing("AFTER");
        assert_eq!(
            trigger.qualifier,
            "AFTER UPDATE OF \"a OR b\" OR TRUNCATE OR INSERT"
        );
    }
}
