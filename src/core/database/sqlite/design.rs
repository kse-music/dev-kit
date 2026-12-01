use super::{Sqlite, metadata, quote, table_definition};
use crate::database::{
    DriverKind,
    catalog::{
        TableRef,
        design::{DesignEdit, DesignItem, DesignSnapshot, ItemGroup, TableDefinition, sqlite},
    },
};
use anyhow::{Context, Result, ensure};
use rusqlite::{
    Batch, Connection, OptionalExtension, Transaction, TransactionBehavior,
    fallible_iterator::FallibleIterator, params,
};

impl Sqlite {
    pub(super) fn save_design(&mut self, table: &TableRef, edit: &DesignEdit) -> Result<()> {
        let plan = edit.save_plan(table, DriverKind::Sqlite)?;
        // DROP TABLE would otherwise execute foreign-key cascades during the rebuild.
        let rebuilding = plan.sqlite_rebuild.is_some();
        if rebuilding {
            self.db.pragma_update(None, "foreign_keys", false)?;
        }
        let result = (|| {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let foreign = edit.after.objects.items(ItemGroup::ForeignKey);
            let old_foreign = edit.before.as_ref().map_or(&[][..], |snapshot| {
                snapshot.definition.objects.items(ItemGroup::ForeignKey)
            });
            let mut check_foreign_keys = rebuilding || old_foreign != foreign;
            if let Some(before) = &edit.before {
                ensure!(
                    metadata(&tx, table)?.read_only_reason.is_none(),
                    "只能修改普通表"
                );
                let definition = table_definition(&tx, table)?;
                ensure!(
                    before.sqlite_definition.as_deref() == Some(definition.as_str()),
                    "表结构已变化，请关闭并重新打开表设计后核对"
                );
                let old = before.definition.objects.items(ItemGroup::Index);
                let draft = edit.after.objects.items(ItemGroup::Index);
                if old != draft {
                    ensure!(
                        read_indexes(&tx, table)? == old,
                        "索引已变化，请关闭并重新打开表设计后核对"
                    );
                    check_foreign_keys |= old
                        .iter()
                        .any(|index| index.qualifier == "UNIQUE" && !draft.contains(index));
                }
                let old_triggers = before.definition.objects.items(ItemGroup::Trigger);
                if old_triggers != edit.after.objects.items(ItemGroup::Trigger) {
                    ensure!(
                        read_triggers(&tx, table)? == old_triggers,
                        "触发器已变化，请关闭并重新打开表设计后核对"
                    );
                }
            }
            for statement in plan.statements {
                tx.execute(&statement, [])?;
            }
            if let Some(intermediate) = &plan.sqlite_rebuild {
                rebuild(&tx, table, edit.before.as_ref().unwrap(), intermediate)?;
            }
            for statement in plan.sqlite_after_rebuild {
                let mut batch = Batch::new(&tx, &statement);
                let mut statement = batch.next()?.context("缺少 SQLite 表设计语句")?;
                ensure!(
                    batch.next()?.is_none(),
                    "单条 SQLite 表设计操作不能包含额外语句"
                );
                statement.execute([]).context("无法保存 SQLite 表设计")?;
            }
            for item in foreign.iter().filter(|item| !old_foreign.contains(item)) {
                let parent_exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_list WHERE schema='main'
                     AND name=?1 COLLATE NOCASE AND type='table')",
                    [&item.referenced_table],
                    |row| row.get(0),
                )?;
                ensure!(
                    parent_exists,
                    "找不到外键引用的表「{}」",
                    item.referenced_table
                );
            }
            if check_foreign_keys {
                validate_foreign_keys(&tx)?;
            }
            tx.commit()?;
            Ok(())
        })();
        if rebuilding {
            let restored = self.db.pragma_update(None, "foreign_keys", true);
            result?;
            restored?;
            return Ok(());
        }
        result
    }
}

pub(super) fn read_triggers(db: &Connection, table: &TableRef) -> Result<Vec<DesignItem>> {
    let mut triggers = db.prepare(
        "SELECT name, sql FROM main.sqlite_schema WHERE type='trigger' AND tbl_name=?1 ORDER BY name",
    )?;
    let mut rows = triggers.query([&table.name])?;
    let mut items = Vec::new();
    while let Some(row) = rows.next()? {
        items.push(sqlite::triggers::read(
            row.get(0)?,
            &row.get::<_, String>(1)?,
        )?);
    }
    Ok(items)
}

pub(super) fn read_indexes(db: &Connection, table: &TableRef) -> Result<Vec<DesignItem>> {
    let mut indexes = db.prepare(
        "SELECT i.name, i.\"unique\", i.origin, s.sql
         FROM pragma_index_list(?1, 'main') i
         LEFT JOIN main.sqlite_schema s ON s.type='index' AND s.name=i.name
         ORDER BY i.name",
    )?;
    let mut keys = db.prepare(
        "SELECT name, \"desc\" FROM pragma_index_xinfo(?1, 'main') WHERE \"key\"=1 ORDER BY seqno",
    )?;
    let mut rows = indexes.query([&table.name])?;
    let mut items = Vec::new();
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let origin: String = row.get(2)?;
        let item = if origin == "c" {
            sqlite::read_index(name, row.get(1)?, &row.get::<_, String>(3)?)?
        } else {
            let definition = keys
                .query_map([&name], |row| {
                    let field: String = row.get(0)?;
                    let order = if row.get(1)? { " DESC" } else { "" };
                    Ok(format!("{}{order}", quote(&field)))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
                .join(", ");
            let qualifier = if origin == "pk" {
                "PRIMARY KEY"
            } else {
                "UNIQUE CONSTRAINT"
            };
            DesignItem::existing(name, qualifier, &definition, "")
        };
        items.push(item);
    }
    Ok(items)
}

fn rebuild(
    tx: &Transaction<'_>,
    table: &TableRef,
    before: &DesignSnapshot,
    after: &TableDefinition,
) -> Result<()> {
    let ddl = table_definition(tx, table)?;
    let objects = tx
        .prepare(
            "SELECT sql FROM main.sqlite_schema WHERE tbl_name=?1 AND type IN ('index','trigger')
         AND sql IS NOT NULL ORDER BY CASE type WHEN 'index' THEN 0 ELSE 1 END, rowid",
        )?
        .query_map([&table.name], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let temporary = replacement_name(tx)?;
    let replacement = format!("main.{}", quote(&temporary));
    let source = table.qualified_name(DriverKind::Sqlite)?;
    let create = sqlite::rebuild_definition(&ddl, &replacement, &table.name, before, after, true)?;
    let sequence = if sqlite::has_autoincrement(&create)? && sqlite::has_autoincrement(&ddl)? {
        tx.query_row(
            "SELECT seq FROM main.sqlite_sequence WHERE name=?1",
            [&table.name],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
    } else {
        None
    };
    tx.execute(&create, [])
        .context("无法创建修改后的 SQLite 表结构")?;

    let mut columns: Vec<_> = after
        .fields
        .iter()
        .filter(|f| f.source.is_some() && f.generated.is_none())
        .map(|f| quote(&f.name))
        .collect();
    let mut select = columns.clone();
    let (without_rowid, old_alias) = rowid_layout(tx, &table.name)?;
    let (new_without_rowid, new_alias) = rowid_layout(tx, &temporary)?;
    if !without_rowid && !new_without_rowid && new_alias.is_none() {
        let target_alias = free_rowid_name(after.fields.iter().map(|f| f.name.as_str()))
            .context("所有 rowid 名称都被字段占用，无法保留原行号")?;
        let source_alias = old_alias
            .as_deref()
            .or_else(|| {
                free_rowid_name(
                    after
                        .fields
                        .iter()
                        .filter(|f| f.source.is_some())
                        .map(|f| f.name.as_str()),
                )
            })
            .context("无法读取原表的 rowid")?;
        columns.insert(0, quote(target_alias));
        select.insert(0, quote(source_alias));
    }
    if let Some(alias) = &new_alias {
        if after
            .fields
            .iter()
            .any(|f| f.name == *alias && f.source.is_some())
        {
            let alias = quote(alias);
            let null: bool = tx.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM {source} WHERE {alias} IS NULL)"),
                [],
                |row| row.get(0),
            )?;
            ensure!(!null, "新主键包含 NULL，请先修改已有数据");
        } else {
            let has_data: bool = tx.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM {source})"),
                [],
                |row| row.get(0),
            )?;
            ensure!(
                !has_data,
                "新增主键字段没有已有数据，无法为原有记录设置主键"
            );
        }
    }
    // OR ABORT prevents inherited IGNORE or REPLACE policies from dropping rows on copy.
    tx.execute(
        &format!(
            "INSERT OR ABORT INTO {replacement} ({}) SELECT {} FROM {source}",
            columns.join(", "),
            select.join(", ")
        ),
        [],
    )
    .context("现有数据无法写入修改后的 SQLite 表")?;

    tx.execute(&format!("DROP TABLE {source}"), [])?;
    // Views still refer to the final name while the original table is absent.
    tx.pragma_update(None, "legacy_alter_table", true)?;
    let renamed = tx.execute(
        &format!("ALTER TABLE {replacement} RENAME TO {}", quote(&table.name)),
        [],
    );
    let restored = tx.pragma_update(None, "legacy_alter_table", false);
    renamed?;
    restored?;
    for sql in objects {
        tx.execute(&sql, [])
            .context("无法恢复 SQLite 表的索引或触发器")?;
    }
    if let Some(sequence) = sequence {
        let updated = tx.execute(
            "UPDATE main.sqlite_sequence SET seq=max(seq, ?2) WHERE name=?1",
            params![table.name, sequence],
        )?;
        if updated == 0 {
            tx.execute(
                "INSERT INTO main.sqlite_sequence(name, seq) VALUES(?1, ?2)",
                params![table.name, sequence],
            )?;
        }
    }
    Ok(())
}

fn validate_foreign_keys(tx: &Transaction<'_>) -> Result<()> {
    let mut check = tx
        .prepare("PRAGMA main.foreign_key_check")
        .context("无法校验 SQLite 外键")?;
    let mut violations = check.query([]).context("无法校验 SQLite 外键")?;
    if let Some(row) = violations.next().context("无法校验 SQLite 外键")? {
        let dependent: String = row.get(0)?;
        let parent: String = row.get(2)?;
        anyhow::bail!("外键检查失败：表「{dependent}」引用「{parent}」的记录无效");
    }
    Ok(())
}

fn replacement_name(db: &Connection) -> Result<String> {
    let mut exists =
        db.prepare("SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE)")?;
    for index in 0.. {
        let name = format!("__devkit_rebuild_{index}");
        if !exists.query_row([&name], |row| row.get::<_, bool>(0))? {
            return Ok(name);
        }
    }
    unreachable!()
}

fn rowid_layout(db: &Connection, table: &str) -> Result<(bool, Option<String>)> {
    let without_rowid: bool = db.query_row(
        "SELECT wr FROM pragma_table_list WHERE schema='main' AND name=?1",
        [table],
        |row| row.get(0),
    )?;
    let alias = db
        .query_row(
            "SELECT name FROM pragma_table_xinfo(?1, 'main') WHERE pk=1
         AND NOT EXISTS(SELECT 1 FROM pragma_index_list(?1, 'main') WHERE origin='pk')",
            [table],
            |row| row.get(0),
        )
        .optional()?;
    Ok((without_rowid, alias))
}

pub(super) fn free_rowid_name<'a>(
    names: impl Iterator<Item = &'a str> + Clone,
) -> Option<&'static str> {
    ["rowid", "_rowid_", "oid"]
        .into_iter()
        .find(|alias| !names.clone().any(|name| name.eq_ignore_ascii_case(alias)))
}
