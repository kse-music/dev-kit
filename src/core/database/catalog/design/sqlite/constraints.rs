use super::{Clause, expression, table_terms, tokens};
use crate::database::{
    DriverKind,
    catalog::design::{
        DesignItem, ItemGroup, TableDefinition, column_terms, quote_identifier, validate_name,
    },
};
use anyhow::{Context, Result, ensure};
use std::collections::HashSet;

pub(in crate::database) fn read(
    ddl: &str,
    fields: usize,
    group: ItemGroup,
) -> Result<Vec<DesignItem>> {
    let (terms, _) = table_terms(ddl)?;
    Ok(clauses(group, &terms, fields)?
        .into_iter()
        .map(|clause| clause.item)
        .collect())
}

pub(super) fn clauses(group: ItemGroup, terms: &[&str], field_count: usize) -> Result<Vec<Clause>> {
    let mut result = Vec::new();
    let keyword = if group == ItemGroup::Unique {
        "UNIQUE"
    } else {
        "CHECK"
    };
    for (term, raw) in terms.iter().enumerate() {
        let words = tokens(raw)?;
        let Some(first) = words.first() else { continue };
        let inline = term < field_count;
        let start = if inline {
            1
        } else if first.is("CONSTRAINT") {
            2
        } else {
            0
        };
        let mut cursor = start;
        while let Some(index) = words.iter().enumerate().skip(cursor).find_map(|(i, word)| {
            (word.is(keyword)
                && if inline {
                    !["CONSTRAINT", "COLLATE", "DEFAULT", "REFERENCES", "MATCH"]
                        .iter()
                        .any(|other| words[i - 1].is(other))
                } else {
                    i == start
                })
            .then_some(i)
        }) {
            let named = if inline {
                index >= 3 && words[index - 2].is("CONSTRAINT")
            } else {
                start == 2
            };
            let name = if named {
                words[index - 1].identifier()
            } else {
                String::new()
            };
            let mut end = index + 1;
            let definition = if inline && group == ItemGroup::Unique {
                quote_identifier(DriverKind::Sqlite, &first.identifier())
            } else {
                let bracket = words.get(end).context("SQLite 约束缺少括号")?;
                end += 1;
                bracket
                    .text
                    .strip_prefix('(')
                    .and_then(|text| text.strip_suffix(')'))
                    .context("SQLite 约束缺少表达式或字段")?
                    .trim()
                    .to_owned()
            };
            let conflict = if words.get(end).is_some_and(|w| w.is("ON"))
                && words.get(end + 1).is_some_and(|w| w.is("CONFLICT"))
            {
                let action = words.get(end + 2).context("SQLite 约束缺少冲突处理方式")?;
                end += 3;
                action.text.to_ascii_uppercase()
            } else {
                String::new()
            };
            let mut item = DesignItem::existing(name, "", &definition, &conflict);
            item.original = Some(result.len().to_string());
            let first = if named { index - 2 } else { index };
            let range = if inline {
                words[first].start..words[end - 1].end
            } else {
                0..raw.len()
            };
            result.push(Clause { term, range, item });
            cursor = end;
        }
    }
    Ok(result)
}

pub(in crate::database) fn definitions(
    group: ItemGroup,
    old: &[DesignItem],
    after: &TableDefinition,
) -> Result<Vec<String>> {
    let kind = DriverKind::Sqlite;
    let mut origins = HashSet::new();
    let mut result = Vec::new();
    for item in after.objects.items(group) {
        if let Some(id) = &item.original {
            ensure!(
                origins.insert(id) && old.iter().any(|row| row.original.as_ref() == Some(id)),
                "SQLite 约束来源已失效"
            );
        }
        if old.contains(item) {
            continue;
        }
        let mut sql = String::new();
        if !item.name.is_empty() {
            validate_name(kind, &item.name)?;
            sql.push_str(&format!(
                "CONSTRAINT {} ",
                quote_identifier(kind, &item.name)
            ));
        }
        let definition = item.definition.trim();
        if group == ItemGroup::Unique {
            let terms = column_terms(definition, kind)?;
            ensure!(!terms.is_empty(), "请选择唯一键字段");
            for term in terms {
                let words = tokens(term)?;
                let name = words.first().context("缺少唯一键字段")?.identifier();
                ensure!(
                    after
                        .fields
                        .iter()
                        .any(|field| field.name.eq_ignore_ascii_case(&name)),
                    "唯一键字段「{name}」已变化，请重新选择"
                );
            }
            sql.push_str("UNIQUE");
        } else {
            expression(definition)?;
            sql.push_str("CHECK");
        }
        sql.push_str(&format!(" (\n{definition}\n)"));
        if !item.rules.is_empty() {
            ensure!(
                matches!(
                    item.rules.as_str(),
                    "ROLLBACK" | "ABORT" | "FAIL" | "IGNORE" | "REPLACE"
                ),
                "SQLite 约束冲突选项无效"
            );
            sql.push_str(&format!(" ON CONFLICT {}", item.rules));
        }
        result.push(sql);
    }
    Ok(result)
}
