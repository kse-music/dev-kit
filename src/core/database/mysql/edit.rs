use super::MysqlDriver;
use crate::database::catalog::edit::{CommitOutcome, EditMetadata, EditValue, RowChange};
use crate::database::catalog::edit::{metadata, rejected};
use crate::database::catalog::{TableRef, quote_identifier};
use crate::database::{Cell, DriverKind};
use ::mysql::prelude::Queryable;
use anyhow::{Result, ensure};

pub(super) fn mysql_value(value: &Cell) -> mysql::Value {
    match value {
        Cell::Null => mysql::Value::NULL,
        Cell::Text(value) => mysql::Value::Bytes(value.as_bytes().to_vec()),
        Cell::Binary(value) => mysql::Value::Bytes(value.clone()),
    }
}

impl MysqlDriver {
    pub(super) fn edit_metadata(&mut self, table: &TableRef) -> Result<EditMetadata> {
        let columns = self.metadata("SELECT COLUMN_NAME, CASE WHEN GENERATION_EXPRESSION IS NOT NULL AND GENERATION_EXPRESSION <> '' THEN 'YES' ELSE 'NO' END, CASE WHEN DATA_TYPE IN ('binary','varbinary','tinyblob','blob','mediumblob','longblob','bit','geometry') THEN 'YES' ELSE 'NO' END, NULL, CASE WHEN DATA_TYPE IN ('tinyint','smallint','mediumint','int','bigint') THEN 'YES' ELSE 'NO' END FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION", (&table.database,&table.name).into())?;
        ensure!(!columns.rows.is_empty(), "表不存在或无权读取");
        let keys = self.0.exec("SELECT COLUMN_NAME FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND INDEX_NAME = 'PRIMARY' ORDER BY SEQ_IN_INDEX", (&table.database,&table.name))?;
        let transactional: Option<String> = self.0.exec_first("SELECT e.TRANSACTIONS FROM information_schema.TABLES t JOIN information_schema.ENGINES e ON e.ENGINE = t.ENGINE WHERE t.TABLE_SCHEMA = ? AND t.TABLE_NAME = ? AND t.TABLE_TYPE = 'BASE TABLE'", (&table.database,&table.name))?;
        Ok(metadata(
            columns,
            keys,
            (transactional.as_deref() != Some("YES"))
                .then(|| "此表引擎不支持事务，暂不提供暂存提交".into()),
        ))
    }
    pub(super) fn commit_edits(
        &mut self,
        table: &TableRef,
        columns: &[String],
        changes: &[RowChange],
        transaction_open: bool,
    ) -> CommitOutcome {
        let preparation = (|| {
            let metadata = self.edit_metadata(table)?;
            metadata.validate(columns, changes)?;
            let qualified = table.qualified_name(DriverKind::Mysql)?;
            if !transaction_open {
                self.0.query_drop("START TRANSACTION")?;
            }
            Ok::<_, anyhow::Error>((metadata, qualified))
        })();
        let (mut metadata, qualified) = match preparation {
            Ok(value) => value,
            Err(error) => return rejected(error),
        };
        let result = (|| {
            // Hold the table's metadata lock before checking its engine/columns again.
            self.0
                .query_drop(format!("SELECT * FROM {qualified} LIMIT 0"))?;
            metadata = self.edit_metadata(table)?;
            metadata.validate(columns, changes)?;
            // Lock and compare all original rows before issuing any writes.
            for change in changes {
                let original = match change {
                    RowChange::Update { original, .. } | RowChange::Delete { original } => original,
                    _ => continue,
                };
                let condition = metadata
                    .primary_key
                    .iter()
                    .map(|&index| {
                        format!(
                            "{} <=> ?",
                            quote_identifier(DriverKind::Mysql, &columns[index])
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" AND ");
                let params = mysql::Params::Positional(
                    metadata
                        .primary_key
                        .iter()
                        .map(|&index| mysql_value(&original[index]))
                        .collect(),
                );
                let locked = self.metadata(
                    &format!("SELECT * FROM {qualified} WHERE {condition} FOR UPDATE"),
                    params,
                )?;
                ensure!(
                    locked.rows.len() == 1 && locked.rows[0] == *original,
                    "行已被修改或删除，提交已取消；请核对最新数据后重试"
                );
            }
            for change in changes {
                let changed = metadata.changed(change);
                let mut params = Vec::new();
                let mut value_sql = |value: &EditValue| match value {
                    EditValue::Default => "DEFAULT".to_string(),
                    EditValue::Value(value) => {
                        params.push(mysql_value(value));
                        "?".into()
                    }
                };
                let sql = match change {
                    RowChange::Insert { .. } => {
                        if changed.is_empty() {
                            format!("INSERT INTO {qualified} () VALUES ()")
                        } else {
                            let names = changed
                                .iter()
                                .map(|(index, _)| {
                                    quote_identifier(DriverKind::Mysql, &columns[*index])
                                })
                                .collect::<Vec<_>>()
                                .join(", ");
                            let values = changed
                                .iter()
                                .map(|(_, value)| value_sql(value))
                                .collect::<Vec<_>>()
                                .join(", ");
                            format!("INSERT INTO {qualified} ({names}) VALUES ({values})")
                        }
                    }
                    RowChange::Update { .. } if changed.is_empty() => continue,
                    RowChange::Update { .. } => format!(
                        "UPDATE {qualified} SET {}",
                        changed
                            .iter()
                            .map(|(index, value)| format!(
                                "{} = {}",
                                quote_identifier(DriverKind::Mysql, &columns[*index]),
                                value_sql(value)
                            ))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    RowChange::Delete { .. } => format!("DELETE FROM {qualified}"),
                };
                let sql = if let RowChange::Update { original, .. }
                | RowChange::Delete { original } = change
                {
                    let condition = metadata
                        .primary_key
                        .iter()
                        .map(|&index| {
                            params.push(mysql_value(&original[index]));
                            format!(
                                "{} <=> ?",
                                quote_identifier(DriverKind::Mysql, &columns[index])
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(" AND ");
                    format!("{sql} WHERE {condition}")
                } else {
                    sql
                };
                self.0.exec_drop(sql, mysql::Params::Positional(params))?;
                ensure!(
                    match change {
                        RowChange::Update { .. } => self.0.affected_rows() <= 1,
                        _ => self.0.affected_rows() == 1,
                    },
                    "写入未影响预期的一行，已取消"
                );
            }
            Ok::<_, anyhow::Error>(())
        })();
        if let Err(error) = result {
            return match self.0.query_drop("ROLLBACK") {
                Ok(()) => rejected(error),
                Err(rollback) => CommitOutcome::Unknown {
                    message: format!("提交失败且无法确认回滚：{error:#}；{rollback}"),
                },
            };
        }
        match self.0.query_drop("COMMIT") {
            Ok(()) => CommitOutcome::Committed {
                rows: changes.len(),
            },
            Err(error) => CommitOutcome::Unknown {
                message: format!("未收到提交确认，请先核对数据库，勿重复提交：{error}"),
            },
        }
    }
}
