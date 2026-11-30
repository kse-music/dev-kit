use super::{Clause, Token, table_terms, tokens};
use crate::database::{
    DriverKind,
    catalog::design::{
        DesignItem, ItemGroup, TableDefinition, column_identifier, column_terms, quote_identifier,
        validate_name,
    },
};
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashSet;

pub(in crate::database) fn read(ddl: &str, field_count: usize) -> Result<Vec<DesignItem>> {
    let (terms, _) = table_terms(ddl)?;
    Ok(clauses(&terms, field_count)?
        .into_iter()
        .map(|clause| clause.item)
        .collect())
}

pub(super) fn clauses(terms: &[&str], field_count: usize) -> Result<Vec<Clause>> {
    let mut clauses = Vec::new();
    for (term, raw) in terms.iter().enumerate() {
        let words = tokens(raw)?;
        let Some(first) = words.first() else { continue };
        if term < field_count {
            let mut cursor = 1;
            while let Some(index) = words.iter().enumerate().skip(cursor).find_map(|(i, word)| {
                (word.is("REFERENCES")
                    && !["CONSTRAINT", "COLLATE", "DEFAULT"]
                        .iter()
                        .any(|keyword| words[i - 1].is(keyword)))
                .then_some(i)
            }) {
                let named = index >= 3 && words[index - 2].is("CONSTRAINT");
                let start = if named { index - 2 } else { index };
                let name = named
                    .then(|| words[index - 1].identifier())
                    .unwrap_or_default();
                let (item, end) = parse_reference(
                    &words,
                    index,
                    name,
                    quote(&first.identifier()),
                    clauses.len(),
                )?;
                clauses.push(Clause {
                    term,
                    range: words[start].start..words[end - 1].end,
                    item,
                });
                cursor = end;
            }
        } else {
            let start = if first.is("CONSTRAINT") { 2 } else { 0 };
            if !words.get(start).is_some_and(|word| word.is("FOREIGN")) {
                continue;
            }
            let local = names(words.get(start + 2).context("SQLite 外键缺少本表字段")?)?;
            let name = if start == 0 {
                String::new()
            } else {
                words[1].identifier()
            };
            let (item, end) = parse_reference(&words, start + 3, name, local, clauses.len())?;
            ensure!(end == words.len(), "SQLite 外键定义包含无法识别的选项");
            clauses.push(Clause {
                term,
                range: 0..raw.len(),
                item,
            });
        }
    }
    Ok(clauses)
}

fn parse_reference(
    words: &[Token<'_>],
    index: usize,
    name: String,
    local: String,
    ordinal: usize,
) -> Result<(DesignItem, usize)> {
    ensure!(is(words, index, "REFERENCES"), "SQLite 外键缺少 REFERENCES");
    let parent = words.get(index + 1).context("SQLite 外键缺少被引用的表")?;
    let mut item = DesignItem::existing(name, &local, "", "");
    item.original = Some(ordinal.to_string());
    item.referenced_table = parent.identifier();
    let mut end = index + 2;
    if let Some(list) = words.get(end).filter(|word| word.text.starts_with('(')) {
        item.definition = names(list)?;
        end += 1;
    }
    let (options, end) = suffix(words, end)?;
    item.on_delete = options.on_delete;
    item.on_update = options.on_update;
    item.rules = options.rules.join(" ");
    Ok((item, end))
}

#[derive(Default)]
struct Options {
    on_delete: String,
    on_update: String,
    rules: Vec<String>,
}

fn suffix(words: &[Token<'_>], mut index: usize) -> Result<(Options, usize)> {
    let mut options = Options::default();
    while let Some(word) = words.get(index) {
        if word.is("ON") && (is(words, index + 1, "DELETE") || is(words, index + 1, "UPDATE")) {
            let target = if is(words, index + 1, "DELETE") {
                &mut options.on_delete
            } else {
                &mut options.on_update
            };
            let start = index + 2;
            let action = words.get(start).context("SQLite 外键缺少更新或删除动作")?;
            index = start
                + if action.is("NO") || action.is("SET") {
                    2
                } else {
                    1
                };
            let action = words.get(start..index).context("SQLite 外键动作不完整")?;
            *target = action
                .iter()
                .map(|word| word.text.to_ascii_uppercase())
                .collect::<Vec<_>>()
                .join(" ");
            ensure!(valid_action(target), "SQLite 外键动作无效");
        } else if word.is("MATCH") {
            let name = words.get(index + 1).context("SQLite 外键缺少 MATCH 名称")?;
            options
                .rules
                .push(format!("MATCH {}", quote(&name.identifier())));
            index += 2;
        } else if word.is("DEFERRABLE") || (word.is("NOT") && is(words, index + 1, "DEFERRABLE")) {
            let start = index;
            index += if word.is("NOT") { 2 } else { 1 };
            if is(words, index, "INITIALLY") {
                ensure!(
                    is(words, index + 1, "DEFERRED") || is(words, index + 1, "IMMEDIATE"),
                    "SQLite 外键延迟选项无效"
                );
                index += 2;
            }
            options.rules.push(
                words[start..index]
                    .iter()
                    .map(|word| word.text.to_ascii_uppercase())
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        } else {
            break;
        }
    }
    Ok((options, index))
}

fn is(words: &[Token<'_>], index: usize, keyword: &str) -> bool {
    words.get(index).is_some_and(|word| word.is(keyword))
}

fn names(list: &Token<'_>) -> Result<String> {
    let content = list
        .text
        .strip_prefix('(')
        .and_then(|text| text.strip_suffix(')'))
        .context("SQLite 外键字段缺少括号")?;
    let words = tokens(content)?;
    ensure!(
        words.len() % 2 == 1 && words.iter().skip(1).step_by(2).all(|word| word.text == ","),
        "SQLite 外键字段定义无效"
    );
    Ok(words
        .iter()
        .step_by(2)
        .map(|word| quote(&word.identifier()))
        .collect::<Vec<_>>()
        .join(", "))
}

fn valid_action(action: &str) -> bool {
    matches!(
        action,
        "" | "NO ACTION" | "RESTRICT" | "CASCADE" | "SET NULL" | "SET DEFAULT"
    )
}

fn quote(name: &str) -> String {
    quote_identifier(DriverKind::Sqlite, name)
}

fn field_names(value: &str) -> Result<Vec<String>> {
    column_terms(value, DriverKind::Sqlite)?
        .into_iter()
        .map(|term| {
            let name = column_identifier(term, DriverKind::Sqlite)
                .context("请选择有效的 SQLite 外键字段")?;
            validate_name(DriverKind::Sqlite, &name)?;
            Ok(name)
        })
        .collect()
}

pub(in crate::database) fn definitions(
    table: &str,
    old: &[DesignItem],
    after: &TableDefinition,
) -> Result<Vec<String>> {
    let items = after.objects.items(ItemGroup::ForeignKey);
    let mut origins = HashSet::new();
    let mut definitions = Vec::new();
    for item in items {
        if let Some(original) = &item.original {
            ensure!(
                origins.insert(original)
                    && old
                        .iter()
                        .any(|row| row.original.as_ref() == Some(original)),
                "SQLite 外键来源已失效"
            );
        }
        if old.contains(item) {
            continue;
        }
        ensure!(
            item.referenced_schema.is_empty(),
            "SQLite 外键只能引用同一数据库内的表"
        );
        validate_name(DriverKind::Sqlite, &item.referenced_table)
            .context("请为外键选择被引用的表")?;
        let local = field_names(&item.qualifier)?;
        let parent = field_names(&item.definition)?;
        ensure!(!local.is_empty(), "请选择外键字段");
        ensure!(
            parent.is_empty() || local.len() == parent.len(),
            "外键字段和被引用字段的数量必须一致"
        );
        let selected = |name: &str| {
            after
                .fields
                .iter()
                .any(|field| field.name.eq_ignore_ascii_case(name))
        };
        ensure!(
            local.iter().all(|name| selected(name)),
            "外键引用了已改名或删除的字段，请重新选择"
        );
        if item.referenced_table.eq_ignore_ascii_case(table) {
            ensure!(
                parent.iter().all(|name| selected(name)),
                "外键引用了本表已改名或删除的字段，请重新选择"
            );
        }
        let mut sql = String::new();
        if !item.name.is_empty() {
            validate_name(DriverKind::Sqlite, &item.name)?;
            sql.push_str(&format!("CONSTRAINT {} ", quote(&item.name)));
        }
        let fields = |names: &[String]| {
            names
                .iter()
                .map(|name| quote(name))
                .collect::<Vec<_>>()
                .join(", ")
        };
        sql.push_str(&format!(
            "FOREIGN KEY ({}) REFERENCES {}",
            fields(&local),
            quote(&item.referenced_table)
        ));
        if !parent.is_empty() {
            sql.push_str(&format!(" ({})", fields(&parent)));
        }
        for (event, action) in [("DELETE", &item.on_delete), ("UPDATE", &item.on_update)] {
            if !valid_action(action) {
                bail!("SQLite 外键动作无效");
            }
            if !action.is_empty() {
                sql.push_str(&format!(" ON {event} {action}"));
            }
        }
        let words = tokens(&item.rules)?;
        let (options, end) = suffix(&words, 0)?;
        ensure!(
            end == words.len()
                && options.on_delete.is_empty()
                && options.on_update.is_empty()
                && !item.rules.contains('\0'),
            "SQLite 外键选项无效"
        );
        for rule in options.rules {
            sql.push(' ');
            sql.push_str(&rule);
        }
        definitions.push(sql);
    }
    Ok(definitions)
}
