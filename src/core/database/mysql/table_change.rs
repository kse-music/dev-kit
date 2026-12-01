use super::MysqlDriver;
use crate::database::DriverKind;
use crate::database::catalog::{BrowseReply, TableChange, TableRef, quote_identifier};
use ::mysql::prelude::Queryable;
use anyhow::{Result, ensure};

impl MysqlDriver {
    pub(super) fn change_table(
        &mut self,
        table: &TableRef,
        change: &TableChange,
    ) -> Result<BrowseReply> {
        let kind = DriverKind::Mysql;
        change.validate(kind, table)?;
        if let TableChange::Design(edit) = change {
            return self.save_design(table, edit);
        }
        if let TableChange::Copy(name) = change {
            let exists: Option<u8> = self.0.exec_first(
                "SELECT 1 FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND BINARY TABLE_NAME = BINARY ? LIMIT 1",
                (&table.database, name),
            )?;
            ensure!(exists.is_none(), "目标表已存在");
            let source = table.qualified_name(kind)?;
            let target = TableRef {
                name: name.clone(),
                ..table.clone()
            }
            .qualified_name(kind)?;
            let stage = TableRef {
                name: format!("devkit_copy_{}", uuid::Uuid::new_v4().simple()),
                ..table.clone()
            }
            .qualified_name(kind)?;
            // Preserve explicitly stored zeroes in AUTO_INCREMENT columns. The browser
            // discards this DDL session after the operation.
            self.0.query_drop("SET SESSION sql_mode = CONCAT_WS(',', NULLIF(@@SESSION.sql_mode, ''), 'NO_AUTO_VALUE_ON_ZERO')")?;
            // Publish only the finished copy. RENAME fails if the destination already exists.
            self.0
                .query_drop(format!("CREATE TABLE {stage} LIKE {source}"))?;
            let copy = (|| -> Result<()> {
                let columns: Vec<String> = self.0.exec(
                    "SELECT COLUMN_NAME FROM information_schema.COLUMNS WHERE TABLE_SCHEMA=? AND TABLE_NAME=? AND COALESCE(GENERATION_EXPRESSION,'')='' ORDER BY ORDINAL_POSITION",
                    (&table.database, &table.name))?;
                ensure!(!columns.is_empty(), "未找到可复制的字段");
                let columns = columns
                    .iter()
                    .map(|c| quote_identifier(kind, c))
                    .collect::<Vec<_>>()
                    .join(", ");
                self.0.query_drop(format!(
                    "INSERT INTO {stage} ({columns}) SELECT {columns} FROM {source}"
                ))?;
                self.0
                    .query_drop(format!("RENAME TABLE {stage} TO {target}"))?;
                Ok(())
            })();
            if let Err(error) = copy {
                if let Err(cleanup) = self.0.query_drop(format!("DROP TABLE {stage}")) {
                    return Err(error.context(format!(
                        "复制未确认完成，请检查目标表及中间表 {stage}：{cleanup}"
                    )));
                }
                return Err(error);
            }
        } else if let TableChange::Rename(name) = change {
            // MySQL resolves an unqualified destination against the session's default database.
            let target = TableRef {
                name: name.clone(),
                ..table.clone()
            }
            .qualified_name(kind)?;
            self.0.query_drop(format!(
                "RENAME TABLE {} TO {target}",
                table.qualified_name(kind)?
            ))?;
        } else {
            self.0.query_drop(change.statement(table, kind)?)?;
        }
        Ok(BrowseReply::TableChanged)
    }
}
