use super::{expression, tokens};
use crate::database::{
    DriverKind,
    catalog::design::{
        DesignItem, ItemGroup, TableDefinition, TableRef, column_identifier, column_terms,
        quote_identifier, validate_name,
    },
};
use anyhow::{Context, Result, ensure};
use std::collections::HashSet;

pub(in crate::database) fn read(name: String, sql: &str) -> Result<DesignItem> {
    let words = tokens(sql)?;
    let header = words
        .iter()
        .position(|word| word.is("TRIGGER"))
        .context("SQLite 触发器缺少定义")?;
    let is = |i: usize, value: &str| words.get(i).is_some_and(|word| word.is(value));
    let mut cursor = header + 1;
    if is(cursor, "IF") {
        cursor += 3;
    }
    cursor += 1; // Name.
    if is(cursor, ".") {
        cursor += 2;
    }
    let timing = if is(cursor, "AFTER") {
        cursor += 1;
        "AFTER"
    } else if is(cursor, "INSTEAD") && is(cursor + 1, "OF") {
        cursor += 2;
        "INSTEAD OF"
    } else {
        if is(cursor, "BEFORE") {
            cursor += 1;
        }
        "BEFORE"
    };
    let event = words
        .get(cursor)
        .context("SQLite 触发器缺少事件")?
        .text
        .to_ascii_uppercase();
    let on = words
        .iter()
        .enumerate()
        .skip(cursor + 1)
        .find(|(_, word)| word.is("ON"))
        .map(|(i, _)| i)
        .context("SQLite 触发器缺少目标表")?;
    let columns = if event == "UPDATE" && is(cursor + 1, "OF") {
        sql[words[cursor + 1].end..words[on].start].trim()
    } else {
        ""
    };
    let begin = words
        .iter()
        .enumerate()
        .skip(on + 2)
        .find(|(_, word)| word.is("BEGIN"))
        .map(|(i, _)| i)
        .context("SQLite 触发器缺少 BEGIN")?;
    let end = words
        .iter()
        .rfind(|word| word.is("END"))
        .context("SQLite 触发器缺少 END")?;
    let when = words[on + 2..begin]
        .iter()
        .find(|word| word.is("WHEN"))
        .map_or("", |word| sql[word.end..words[begin].start].trim());
    let body = sql
        .get(words[begin].end..end.start)
        .context("SQLite 触发器内容不完整")?
        .trim();
    let mut item = DesignItem::existing(name, &format!("{timing} {event}"), body, when);
    item.sqlite_trigger_columns = columns.into();
    Ok(item)
}

pub(in crate::database) fn changes(
    table: &TableRef,
    old: &[DesignItem],
    after: &TableDefinition,
) -> Result<(Vec<String>, Vec<String>)> {
    let kind = DriverKind::Sqlite;
    let q = |name: &str| quote_identifier(kind, name);
    let triggers = after.objects.items(ItemGroup::Trigger);
    let mut names = HashSet::new();
    let mut origins = HashSet::new();
    let mut creates = Vec::new();
    for item in triggers {
        validate_name(kind, &item.name)?;
        ensure!(
            names.insert(item.name.to_ascii_lowercase()),
            "触发器名称重复：{}",
            item.name
        );
        if let Some(name) = &item.original {
            ensure!(
                origins.insert(name) && old.iter().any(|trigger| &trigger.name == name),
                "触发器来源已失效"
            );
        }
        if old.contains(item) {
            continue;
        }
        let (timing, event) = item
            .qualifier
            .split_once(' ')
            .context("请选择触发时机和事件")?;
        ensure!(
            matches!(timing, "BEFORE" | "AFTER") && matches!(event, "INSERT" | "UPDATE" | "DELETE"),
            "SQLite 表触发器需要 BEFORE 或 AFTER 及一个事件"
        );
        let mut event = event.to_owned();
        if !item.sqlite_trigger_columns.trim().is_empty() {
            ensure!(event == "UPDATE", "只有 UPDATE 触发器可选择字段");
            let columns = column_terms(&item.sqlite_trigger_columns, kind)?;
            ensure!(!columns.is_empty(), "请选择有效的 UPDATE 触发字段");
            let columns = columns
                .into_iter()
                .map(|term| {
                    let name =
                        column_identifier(term, kind).context("请选择有效的 UPDATE 触发字段")?;
                    ensure!(
                        after
                            .fields
                            .iter()
                            .any(|field| field.name.eq_ignore_ascii_case(&name)),
                        "触发字段「{name}」已变化，请重新选择"
                    );
                    Ok(q(&name))
                })
                .collect::<Result<Vec<_>>>()?;
            event.push_str(&format!(" OF {}", columns.join(", ")));
        }
        let mut sql = format!(
            "CREATE TRIGGER main.{} {timing} {event} ON {}",
            q(&item.name),
            q(&table.name)
        );
        if !item.rules.trim().is_empty() {
            expression(&item.rules)?;
            ensure!(
                !tokens(&item.rules)?.iter().any(|word| word.is("BEGIN")),
                "WHEN 只接受单个表达式"
            );
            sql.push_str(&format!(" WHEN {}", item.rules));
        }
        let body = item.definition.trim();
        let words = tokens(body)?;
        ensure!(
            !words.is_empty() && !body.contains('\0'),
            "请填写触发器执行语句"
        );
        let terminator = if words.last().is_some_and(|word| word.text == ";") {
            ""
        } else {
            "\n;"
        };
        sql.push_str(&format!("\nBEGIN\n{body}{terminator}\nEND"));
        creates.push(sql);
    }
    let drops = old
        .iter()
        .filter(|trigger| !triggers.contains(trigger))
        .map(|trigger| format!("DROP TRIGGER main.{}", q(&trigger.name)))
        .collect();
    Ok((drops, creates))
}
