use super::{
    DesignItem, DesignSnapshot, FieldDesign, IndexKey, ItemGroup, SavePlan, TableDefinition,
    TableOptions, TableRef, column_terms, primary, quote_identifier, validate_name,
};
use crate::database::DriverKind;
use anyhow::{Context, Result, ensure};
use std::collections::HashSet;
use std::ops::Range;

pub(in crate::database) mod constraints;
pub(in crate::database) mod foreign;
pub(in crate::database) mod triggers;

pub(super) struct Clause {
    term: usize,
    range: Range<usize>,
    item: DesignItem,
}

pub(super) fn alter(
    target: &TableRef,
    table: &str,
    before: &DesignSnapshot,
    after: &TableDefinition,
    sources: &HashSet<usize>,
) -> Result<SavePlan> {
    ensure!(before.sqlite_definition.is_some(), "请刷新 SQLite 表设计");
    let old_foreign = before.definition.objects.items(ItemGroup::ForeignKey);
    let foreign_changed = old_foreign != after.objects.items(ItemGroup::ForeignKey);
    let constraints_changed = foreign_changed
        || [ItemGroup::Unique, ItemGroup::Check]
            .into_iter()
            .any(|group| before.definition.objects.items(group) != after.objects.items(group));
    let generated_changed = after.fields.iter().any(|field| {
        field
            .source
            .is_some_and(|i| before.definition.fields[i].generated != field.generated)
    });
    if foreign_changed {
        foreign::definitions(&target.name, old_foreign, after)?;
    }
    for group in [ItemGroup::Unique, ItemGroup::Check] {
        constraints::definitions(group, before.definition.objects.items(group), after)?;
    }
    let rebuild = constraints_changed
        || before.definition.objects.options != after.objects.options
        || key_changed(before, after)
        || after.fields.iter().any(|f| {
            f.source.map_or(
                f.not_null || !f.sqlite_default.trim().is_empty() || f.generated.is_some(),
                |i| {
                    let old = &before.definition.fields[i];
                    !old.data_type.eq_ignore_ascii_case(&f.data_type)
                        || old.not_null != f.not_null
                        || old.sqlite_default != f.sqlite_default
                        || old.generated != f.generated
                        || old.sqlite_virtual != f.sqlite_virtual
                        || old.sqlite_collation != f.sqlite_collation
                },
            )
        });
    ensure!(
        after
            .fields
            .iter()
            .map(|f| f.source)
            .eq((0..before.definition.fields.len())
                .filter(|i| sources.contains(i))
                .map(Some)
                .chain(std::iter::repeat_n(
                    None,
                    after.fields.len() - sources.len()
                ))),
        "SQLite 已有表仅支持在末尾添加字段"
    );
    let q = |name: &str| quote_identifier(DriverKind::Sqlite, name);
    let (mut statements, creates) = index_changes(
        target,
        before.definition.objects.items(ItemGroup::Index),
        after,
    )?;
    let (trigger_drops, trigger_creates) = triggers::changes(
        target,
        before.definition.objects.items(ItemGroup::Trigger),
        after,
    )?;
    statements.extend(trigger_drops);
    let final_names: HashSet<_> = after
        .fields
        .iter()
        .map(|f| f.name.to_ascii_lowercase())
        .collect();
    let mut reserved = final_names.clone();
    reserved.extend(
        before
            .definition
            .fields
            .iter()
            .map(|f| f.name.to_ascii_lowercase()),
    );
    let mut temp_names = (0..)
        .map(|i| format!("__devkit_column_{i}"))
        .filter(|name| !reserved.contains(name));
    let rename = |from: &str, to: &str| {
        format!("ALTER TABLE {table} RENAME COLUMN {} TO {}", q(from), q(to))
    };
    let mut occupied = HashSet::new();
    let mut deferred_drops = Vec::new();
    let mut intermediate = after.clone();
    for (i, old) in before.definition.fields.iter().enumerate().rev() {
        if sources.contains(&i) {
            occupied.insert(old.name.to_ascii_lowercase());
        } else {
            ensure!(old.key.is_none(), "SQLite 不能删除主键字段：{}", old.name);
            if constraints_changed || generated_changed {
                // Apply edits to dependent expressions before asking SQLite to check the DROP.
                let mut field = old.clone();
                if final_names.contains(&old.name.to_ascii_lowercase()) {
                    let temporary = temp_names.next().unwrap();
                    statements.push(rename(&old.name, &temporary));
                    field.name = temporary;
                }
                occupied.insert(field.name.to_ascii_lowercase());
                deferred_drops.push(format!(
                    "ALTER TABLE {table} DROP COLUMN {}",
                    q(&field.name)
                ));
                intermediate.fields.push(field);
            } else {
                statements.push(format!("ALTER TABLE {table} DROP COLUMN {}", q(&old.name)));
            }
        }
    }
    let mut renames: Vec<_> = after
        .fields
        .iter()
        .filter_map(|f| {
            let old = &before.definition.fields[f.source?];
            (old.name != f.name).then(|| (old.name.clone(), &f.name))
        })
        .collect();
    while !renames.is_empty() {
        if let Some(i) = renames.iter().position(|(from, to)| {
            from.eq_ignore_ascii_case(to) || !occupied.contains(&to.to_ascii_lowercase())
        }) {
            let (from, to) = renames.remove(i);
            statements.push(rename(&from, to));
            occupied.remove(&from.to_ascii_lowercase());
            occupied.insert(to.to_ascii_lowercase());
        } else {
            // A rename cycle needs a free name until its original destination is available.
            let from = &mut renames[0].0;
            let temp = temp_names.next().unwrap();
            statements.push(rename(from, &temp));
            occupied.remove(&from.to_ascii_lowercase());
            occupied.insert(temp.clone());
            *from = temp;
        }
    }
    if !rebuild {
        statements.extend(
            after
                .fields
                .iter()
                .filter(|f| f.source.is_none())
                .map(|f| format!("ALTER TABLE {table} ADD COLUMN {}", column_sql(f, false))),
        );
    }
    intermediate
        .fields
        .sort_by_key(|field| field.source.unwrap_or(usize::MAX));
    deferred_drops.extend(creates);
    deferred_drops.extend(trigger_creates);
    Ok(SavePlan {
        table_statement: None,
        statements,
        trigger_steps: vec![],
        sqlite_rebuild: rebuild.then_some(intermediate),
        sqlite_after_rebuild: deferred_drops,
    })
}

pub(in crate::database) fn read_index(name: String, unique: bool, sql: &str) -> Result<DesignItem> {
    let parts = tokens(sql)?;
    let keys = parts
        .iter()
        .find(|token| token.text.starts_with('('))
        .context("SQLite 索引缺少字段定义")?;
    let rest = sql[keys.end..].trim();
    let predicate = tokens(rest)?
        .first()
        .filter(|word| word.is("WHERE"))
        .map_or("", |word| rest[word.end..].trim());
    Ok(DesignItem::existing(
        name,
        if unique { "UNIQUE" } else { "INDEX" },
        keys.text[1..keys.text.len() - 1].trim(),
        predicate,
    ))
}

pub(super) fn index_changes(
    table: &TableRef,
    old: &[DesignItem],
    after: &TableDefinition,
) -> Result<(Vec<String>, Vec<String>)> {
    let indexes = after.objects.items(ItemGroup::Index);
    let kind = DriverKind::Sqlite;
    let q = |name: &str| quote_identifier(kind, name);
    let mut names = HashSet::new();
    let mut originals = HashSet::new();
    let mut creates = Vec::new();
    for item in indexes {
        validate_name(kind, &item.name)?;
        ensure!(
            names.insert(item.name.to_ascii_lowercase()),
            "索引名称重复：{}",
            item.name
        );
        if let Some(source) = &item.original {
            ensure!(
                originals.insert(source) && old.iter().any(|index| &index.name == source),
                "索引来源已失效"
            );
        }
        if old.contains(item) {
            continue;
        }
        ensure!(item.sqlite_index_editable(), "SQLite 约束索引由表约束管理");
        let terms = column_terms(&item.definition, kind)?;
        ensure!(!terms.is_empty(), "请为索引「{}」选择字段", item.name);
        for term in terms {
            let key = IndexKey::parse(term, kind)?;
            if let Some(column) = key.column(kind) {
                ensure!(
                    after
                        .fields
                        .iter()
                        .any(|field| field.name.eq_ignore_ascii_case(&column)),
                    "索引「{}」中的字段「{column}」已变化，请重新选择字段",
                    item.name,
                );
            }
        }
        let filter = item.rules.trim();
        ensure!(
            !filter.contains('\0') && tokens(filter)?.iter().all(|token| token.text != ";"),
            "索引 WHERE 条件只接受单个表达式"
        );
        let unique = if item.qualifier == "UNIQUE" {
            "UNIQUE "
        } else {
            ""
        };
        let predicate = if filter.is_empty() {
            String::new()
        } else {
            format!(" WHERE {filter}")
        };
        creates.push(format!(
            "CREATE {unique}INDEX main.{} ON {} ({}){predicate}",
            q(&item.name),
            q(&table.name),
            item.definition,
        ));
    }
    let mut drops = Vec::new();
    for index in old.iter().filter(|index| !indexes.contains(index)) {
        ensure!(index.sqlite_index_editable(), "SQLite 约束索引由表约束管理");
        drops.push(format!("DROP INDEX main.{}", q(&index.name)));
    }
    Ok((drops, creates))
}

fn key_changed(before: &DesignSnapshot, after: &TableDefinition) -> bool {
    primary(&before.definition)
        .iter()
        .map(|f| f.source)
        .ne(primary(after).iter().map(|f| f.source))
}

// Rewrite only edited attributes; defaults, expressions, collations and all other
// constraints come from SQLite's stored CREATE TABLE statement.
pub(in crate::database) fn rebuild_definition(
    ddl: &str,
    target: &str,
    table_name: &str,
    before: &DesignSnapshot,
    after: &TableDefinition,
    prepared: bool,
) -> Result<String> {
    let (terms, suffix) = table_terms(ddl)?;

    let auto = after.objects.options.sqlite_autoincrement;
    let old_auto = before.definition.objects.options.sqlite_autoincrement;
    let replace_key = key_changed(before, after);
    let change_auto = !replace_key && auto != old_auto;
    let q = |name: &str| quote_identifier(DriverKind::Sqlite, name);
    let mut columns = Vec::new();
    let existing = after.fields.iter().filter(|field| field.source.is_some());
    let count = if prepared {
        existing.clone().count()
    } else {
        before.definition.fields.len()
    };
    ensure!(terms.len() >= count, "SQLite 字段定义与目录不一致");
    let old_foreign = before.definition.objects.items(ItemGroup::ForeignKey);
    let new_foreign = after.objects.items(ItemGroup::ForeignKey);
    let mut removed = Vec::new();
    if old_foreign != new_foreign {
        let clauses = foreign::clauses(&terms, count)?;
        ensure!(
            clauses.len() == old_foreign.len(),
            "SQLite 外键定义与目录不一致"
        );
        removed.extend(
            clauses
                .into_iter()
                .zip(old_foreign)
                .filter_map(|(clause, old)| (!new_foreign.contains(old)).then_some(clause)),
        );
    }
    for group in [ItemGroup::Unique, ItemGroup::Check] {
        let old = before.definition.objects.items(group);
        let new = after.objects.items(group);
        if old != new {
            let clauses = constraints::clauses(group, &terms, count)?;
            ensure!(clauses.len() == old.len(), "SQLite 约束定义与目录不一致");
            removed.extend(
                clauses
                    .into_iter()
                    .zip(old)
                    .filter_map(|(clause, original)| (!new.contains(original)).then_some(clause)),
            );
        }
    }
    for (index, field) in existing.enumerate() {
        let source = field.source.unwrap();
        let old = &before.definition.fields[source];
        let term = if prepared { index } else { source };
        let raw = terms[term];
        let parts = tokens(raw)?;
        let name = parts.first().context("SQLite 字段缺少名称")?;
        let expected = if prepared { &field.name } else { &old.name };
        ensure!(
            name.identifier().eq_ignore_ascii_case(expected),
            "SQLite 字段定义与目录不一致：{expected}"
        );
        let mut edits: Vec<(Range<usize>, String)> = Vec::new();
        edits.extend(
            removed
                .iter()
                .filter(|clause| clause.term == term)
                .map(|clause| (clause.range.clone(), String::new())),
        );
        if !prepared && old.name != field.name {
            edits.push((name.start..name.end, q(&field.name)));
        }
        if !old.data_type.eq_ignore_ascii_case(&field.data_type) {
            let end = parts
                .iter()
                .skip(1)
                .find(|p| p.constraint_start())
                .map_or(raw.len(), |p| p.start);
            edits.push((name.end..end, format!(" {} ", field.data_type)));
        }
        if let Some(expr) = &field.generated
            && (old.generated != field.generated || old.sqlite_virtual != field.sqlite_virtual)
        {
            let (group, end) = generated_clause(&parts).context("SQLite 生成列定义与目录不一致")?;
            let expr = if old.generated == field.generated {
                &group.text[1..group.text.len() - 1]
            } else {
                expr
            };
            edits.push((
                group.start..end,
                generated_value(expr, field.sqlite_virtual),
            ));
        }
        let collation_changed = old.sqlite_collation != field.sqlite_collation;
        if collation_changed {
            let clauses = collations(&parts).collect::<Vec<_>>();
            for (i, (name, range)) in clauses.iter().enumerate() {
                if i + 1 == clauses.len() && !field.sqlite_collation.is_empty() {
                    edits.push((name.start..name.end, q(&field.sqlite_collation)));
                } else {
                    edits.push((range.clone(), String::new()));
                }
            }
        }
        let default_changed = old.sqlite_default != field.sqlite_default;
        let mut append_default = false;
        if default_changed {
            let new_default = default_sql(&field.sqlite_default);
            if old.sqlite_default.is_empty() {
                append_default = true;
            } else {
                let defaults = column_defaults(&parts)?;
                let last = defaults
                    .len()
                    .checked_sub(1)
                    .context("SQLite 字段默认值与目录不一致")?;
                for (index, (range, keyword)) in defaults.into_iter().enumerate() {
                    if index == last && !new_default.is_empty() {
                        edits.push((keyword..range.end, new_default.clone()));
                    } else {
                        edits.push((range, String::new()));
                    }
                }
            }
        }
        let mut explicit_not_null = false;
        for (i, part) in parts.iter().enumerate().skip(1) {
            let is_null = part.is("NOT") && parts.get(i + 1).is_some_and(|p| p.is("NULL"));
            let is_key = part.is("PRIMARY") && parts.get(i + 1).is_some_and(|p| p.is("KEY"));
            explicit_not_null |= is_null;
            if (is_null && !field.not_null) || (is_key && (replace_key || change_auto)) {
                let first = if i >= 3 && parts[i - 2].is("CONSTRAINT") {
                    i - 2
                } else {
                    i
                };
                let mut end = i + 2;
                if is_key && parts.get(end).is_some_and(|p| p.is("ASC") || p.is("DESC")) {
                    end += 1;
                }
                if parts.get(end).is_some_and(|p| p.is("ON"))
                    && parts.get(end + 1).is_some_and(|p| p.is("CONFLICT"))
                {
                    end += 3;
                }
                let auto_keyword = is_key && parts.get(end).is_some_and(|p| p.is("AUTOINCREMENT"));
                if is_key && change_auto {
                    if auto {
                        let at = parts[end - 1].end;
                        edits.push((at..at, " AUTOINCREMENT".into()));
                    } else if auto_keyword {
                        edits.push((parts[end].start..parts[end].end, String::new()));
                    }
                } else {
                    let last = end - 1 + usize::from(auto_keyword);
                    edits.push((parts[first].start..parts[last].end, String::new()));
                }
            }
        }
        let mut column = raw.to_owned();
        edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        for (range, replacement) in edits {
            column.replace_range(range, &replacement);
        }
        if append_default {
            column.push('\n');
            column.push_str(&default_sql(&field.sqlite_default));
        }
        if collation_changed
            && old.sqlite_collation.is_empty()
            && !field.sqlite_collation.is_empty()
        {
            column.push_str(&format!("\n COLLATE {}", q(&field.sqlite_collation)));
        }
        if !explicit_not_null
            && ((field.not_null && (!old.not_null || replace_key))
                || (replace_key && field.key.is_some()))
        {
            column.push_str("\n NOT NULL");
        }
        if replace_key && auto && field.key.is_some() {
            column.push_str("\n PRIMARY KEY AUTOINCREMENT");
        }
        columns.push(column);
    }
    columns.extend(
        after
            .fields
            .iter()
            .filter(|f| f.source.is_none())
            .map(|f| column_sql(f, auto)),
    );
    for (i, term) in terms.iter().enumerate().skip(count) {
        if removed.iter().any(|clause| clause.term == i) {
            continue;
        }
        let parts = tokens(term)?;
        let start = if parts.first().is_some_and(|p| p.is("CONSTRAINT")) {
            2
        } else {
            0
        };
        let is_key = parts.get(start).is_some_and(|p| p.is("PRIMARY"));
        if replace_key && is_key {
            continue;
        }
        let mut term = (*term).to_owned();
        if is_key && change_auto {
            let group = &parts[start + 2];
            if auto {
                term.insert_str(group.end - 1, "\n AUTOINCREMENT");
            } else if let Some(token) = tokens(&group.text[1..group.text.len() - 1])?
                .into_iter()
                .find(|token| token.is("AUTOINCREMENT"))
            {
                term.replace_range(
                    group.start + 1 + token.start..group.start + 1 + token.end,
                    "",
                );
            }
        }
        columns.push(term);
    }
    let keys = primary(after);
    if replace_key && !auto && !keys.is_empty() {
        columns.push(format!(
            "PRIMARY KEY ({})",
            keys.iter()
                .map(|f| q(&f.name))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if old_foreign != new_foreign {
        columns.extend(foreign::definitions(table_name, old_foreign, after)?);
    }
    for group in [ItemGroup::Unique, ItemGroup::Check] {
        columns.extend(constraints::definitions(
            group,
            before.definition.objects.items(group),
            after,
        )?);
    }
    let options = &after.objects.options;
    let new_suffix;
    let suffix = if options == &before.definition.objects.options {
        suffix
    } else {
        new_suffix = options_sql(options);
        &new_suffix
    };
    Ok(format!(
        "CREATE TABLE {target} ({}\n){}",
        columns.join("\n, "),
        suffix
    ))
}

// A DEFAULT value is a parenthesized expression or a literal. The scanner keeps
// quoted values and parenthesized expressions intact. Multiple tokens can make
// up an unparenthesized literal, for example -2.5e-3 or X'AB'.
fn column_defaults(parts: &[Token<'_>]) -> Result<Vec<(Range<usize>, usize)>> {
    let mut definitions = Vec::new();
    let mut cursor = 1;
    while let Some(index) = parts
        .iter()
        .enumerate()
        .skip(cursor)
        .find_map(|(i, token)| {
            (token.is("DEFAULT")
                && !["SET", "CONSTRAINT", "COLLATE", "REFERENCES", "MATCH"]
                    .iter()
                    .any(|keyword| parts[i - 1].is(keyword)))
            .then_some(i)
        })
    {
        parts.get(index + 1).context("SQLite DEFAULT 缺少值")?;
        cursor = index + 2;
        while parts
            .get(cursor)
            .is_some_and(|part| !part.constraint_start())
        {
            cursor += 1;
        }
        let last = &parts[cursor - 1];
        let start = if index >= 3 && parts[index - 2].is("CONSTRAINT") {
            parts[index - 2].start
        } else {
            parts[index].start
        };
        definitions.push((start..last.end, parts[index].start));
    }
    Ok(definitions)
}

pub(super) fn validate_default(value: &str) -> Result<()> {
    expression(value)
}

pub(super) fn default_sql(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        String::new()
    } else if value.contains("--") {
        format!(" DEFAULT ({value}\n)")
    } else {
        format!(" DEFAULT ({value})")
    }
}

fn generated_value(expr: &str, virtual_column: bool) -> String {
    let mode = if virtual_column { "VIRTUAL" } else { "STORED" };
    let newline = if expr.contains("--") { "\n" } else { "" };
    format!("({expr}{newline}) {mode}")
}

pub(super) fn column_sql(field: &FieldDesign, autoincrement: bool) -> String {
    let name = quote_identifier(DriverKind::Sqlite, &field.name);
    let mut sql = format!("{name} {}", field.data_type);
    if field.not_null || field.key.is_some() {
        sql.push_str(" NOT NULL");
    }
    if autoincrement && field.key.is_some() {
        sql.push_str(" PRIMARY KEY AUTOINCREMENT");
    }
    if let Some(expr) = &field.generated {
        sql.push_str(" GENERATED ALWAYS AS ");
        sql.push_str(&generated_value(expr, field.sqlite_virtual));
    }
    if !field.sqlite_collation.is_empty() {
        sql.push_str(&format!(
            " COLLATE {}",
            quote_identifier(DriverKind::Sqlite, &field.sqlite_collation)
        ));
    }
    sql.push_str(&default_sql(&field.sqlite_default));
    sql
}

fn generated_clause<'a>(parts: &'a [Token<'a>]) -> Option<(&'a Token<'a>, usize)> {
    let index = parts
        .windows(2)
        .position(|pair| pair[0].is("AS") && pair[1].text.starts_with('('))?;
    let group = &parts[index + 1];
    let end = parts
        .get(index + 2)
        .filter(|word| word.is("STORED") || word.is("VIRTUAL"))
        .map_or(group.end, |word| word.end);
    Some((group, end))
}

fn collations<'a>(parts: &'a [Token<'a>]) -> impl Iterator<Item = (&'a Token<'a>, Range<usize>)> {
    parts
        .windows(2)
        .enumerate()
        .skip(1)
        .filter_map(|(i, pair)| {
            if !pair[0].is("COLLATE")
                || ["CONSTRAINT", "REFERENCES", "MATCH", "DEFAULT", "COLLATE"]
                    .iter()
                    .any(|word| parts[i - 1].is(word))
            {
                return None;
            }
            let start = if i >= 3 && parts[i - 2].is("CONSTRAINT") {
                parts[i - 2].start
            } else {
                pair[0].start
            };
            Some((&pair[1], start..pair[1].end))
        })
}

pub(in crate::database) fn read_field_options(ddl: &str, fields: &mut [FieldDesign]) -> Result<()> {
    let (terms, _) = table_terms(ddl)?;
    ensure!(terms.len() >= fields.len(), "SQLite 字段定义与目录不一致");
    for (field, term) in fields.iter_mut().zip(terms) {
        let parts = tokens(term)?;
        if let Some((name, _)) = collations(&parts).last() {
            field.sqlite_collation = name.identifier();
        }
        if let Some(expr) = &mut field.generated {
            let (group, _) = generated_clause(&parts).context("SQLite 生成列定义与目录不一致")?;
            *expr = group.text[1..group.text.len() - 1].trim().to_owned();
        }
    }
    Ok(())
}

pub(in crate::database) fn read_options(ddl: &str) -> Result<TableOptions> {
    let (_, suffix) = table_terms(ddl)?;
    let words = tokens(suffix)?;
    Ok(TableOptions {
        sqlite_strict: words.iter().any(|word| word.is("STRICT")),
        sqlite_without_rowid: words
            .windows(2)
            .any(|pair| pair[0].is("WITHOUT") && pair[1].is("ROWID")),
        sqlite_autoincrement: has_autoincrement(ddl)?,
        ..Default::default()
    })
}

pub(super) fn options_sql(options: &TableOptions) -> String {
    let mut words = Vec::new();
    if options.sqlite_without_rowid {
        words.push("WITHOUT ROWID");
    }
    if options.sqlite_strict {
        words.push("STRICT");
    }
    if words.is_empty() {
        String::new()
    } else {
        format!(" {}", words.join(", "))
    }
}

fn expression(expr: &str) -> Result<()> {
    let words = tokens(expr)?;
    ensure!(
        !words.is_empty() && !expr.contains('\0') && words.iter().all(|word| word.text != ";"),
        "请输入单个 SQLite 表达式"
    );
    Ok(())
}

fn table_terms(ddl: &str) -> Result<(Vec<&str>, &str)> {
    let top = tokens(ddl)?;
    let body = top
        .iter()
        .find(|token| token.text.starts_with('('))
        .context("无法读取 SQLite 表定义中的字段")?;
    let definition = &ddl[body.start + 1..body.end - 1];
    let mut start = 0;
    let mut terms = Vec::new();
    for separator in tokens(definition)?
        .into_iter()
        .filter(|token| token.text == ",")
    {
        terms.push(&definition[start..separator.start]);
        start = separator.end;
    }
    terms.push(&definition[start..]);
    Ok((terms, &ddl[body.end..]))
}

struct Token<'a> {
    text: &'a str,
    start: usize,
    end: usize,
}

pub(in crate::database) fn has_autoincrement(ddl: &str) -> Result<bool> {
    for term in table_terms(ddl)?.0 {
        let parts = tokens(term)?;
        if parts.iter().skip(1).any(|token| token.is("AUTOINCREMENT")) {
            return Ok(true);
        }
        let start = if parts.first().is_some_and(|p| p.is("CONSTRAINT")) {
            2
        } else {
            0
        };
        if parts.get(start).is_some_and(|p| p.is("PRIMARY"))
            && let Some(group) = parts.get(start + 2)
            && tokens(&group.text[1..group.text.len() - 1])?
                .iter()
                .any(|token| token.is("AUTOINCREMENT"))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Token<'_> {
    fn is(&self, keyword: &str) -> bool {
        self.text.eq_ignore_ascii_case(keyword)
    }

    fn identifier(&self) -> String {
        let first = self.text.as_bytes()[0];
        match first {
            b'[' => self.text[1..self.text.len() - 1].to_owned(),
            b'\'' | b'"' | b'`' => {
                let escaped = format!("{0}{0}", first as char);
                self.text[1..self.text.len() - 1].replace(&escaped, &(first as char).to_string())
            }
            _ => self.text.to_owned(),
        }
    }

    fn constraint_start(&self) -> bool {
        [
            "CONSTRAINT",
            "PRIMARY",
            "NOT",
            "NULL",
            "UNIQUE",
            "CHECK",
            "DEFAULT",
            "COLLATE",
            "REFERENCES",
            "GENERATED",
            "AS",
        ]
        .iter()
        .any(|word| self.is(word))
    }
}

// Keep balanced expressions and quoted tokens opaque when scanning SQLite DDL.
fn tokens(sql: &str) -> Result<Vec<Token<'_>>> {
    let bytes = sql.as_bytes();
    let mut tokens = Vec::new();
    let (mut i, mut depth, mut open) = (0, 0usize, 0);
    while i < bytes.len() {
        let start = i;
        let ch = bytes[i];
        i += 1;
        match ch {
            c if c.is_ascii_whitespace() => continue,
            b'-' if bytes.get(i) == Some(&b'-') => {
                i += sql[i..].find('\n').unwrap_or(sql.len() - i);
                continue;
            }
            b'/' if bytes.get(i) == Some(&b'*') => {
                i += 1;
                i += sql[i..].find("*/").context("SQLite 定义的注释未闭合")? + 2;
                continue;
            }
            b'\'' | b'"' | b'`' | b'[' => {
                let end = if ch == b'[' { b']' } else { ch };
                loop {
                    let offset = bytes[i..]
                        .iter()
                        .position(|c| *c == end)
                        .context("SQLite 定义的引号未闭合")?;
                    i += offset + 1;
                    if ch == b'[' || bytes.get(i) != Some(&end) {
                        break;
                    }
                    i += 1;
                }
            }
            b'(' => {
                if depth == 0 {
                    open = start;
                }
                depth += 1;
                continue;
            }
            b')' => {
                depth = depth.checked_sub(1).context("SQLite 定义的括号不匹配")?;
                if depth == 0 {
                    tokens.push(Token {
                        text: &sql[open..i],
                        start: open,
                        end: i,
                    });
                }
                continue;
            }
            c if c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80 => {
                while bytes.get(i).is_some_and(|c| {
                    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$') || *c >= 0x80
                }) {
                    i += 1;
                }
            }
            _ => {}
        }
        if depth == 0 {
            tokens.push(Token {
                text: &sql[start..i],
                start,
                end: i,
            });
        }
    }
    ensure!(depth == 0, "SQLite 定义的括号不匹配");
    Ok(tokens)
}
