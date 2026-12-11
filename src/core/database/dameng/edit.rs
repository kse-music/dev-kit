use super::*;
use crate::database::catalog::{
    TABLE_PAGE_SIZE, TableRef,
    edit::{self, CommitOutcome, EditValue, RowChange},
    finish_data_page,
    mysql_catalog::{Find, Operator},
};
use anyhow::ensure;

pub(super) fn bind(cell: &Cell) -> Value {
    match cell {
        Cell::Null => Value::Null,
        Cell::Binary(bytes) => Value::Bytes(bytes.clone().into()),
        Cell::Text(text) => Value::String(text.clone()),
    }
}

pub(super) fn quote(name: &str) -> String {
    quote_identifier(DriverKind::Dameng, name)
}

impl DamengDriver {
    pub(super) fn editing(&mut self, table: &TableRef) -> Result<EditMetadata> {
        let params = [
            Value::String(table.database.clone()),
            Value::String(table.name.clone()),
        ];
        let columns = self.catalog_query(
            "SELECT c.COLUMN_NAME,
                    CASE WHEN BITAND(sc.INFO2,1)=1 OR c.VIRTUAL_COLUMN IN ('YES','Y') THEN 'YES' ELSE 'NO' END,
                    CASE WHEN c.DATA_TYPE IN ('BINARY','VARBINARY','BLOB','IMAGE','LONGVARBINARY','RAW') THEN 'YES' ELSE 'NO' END
             FROM SYS.ALL_TAB_COLS c
             LEFT JOIN SYS.SYSOBJECTS s ON s.TYPE$='SCH' AND s.NAME=c.OWNER
             LEFT JOIN SYS.SYSOBJECTS t ON t.SCHID=s.ID AND t.NAME=c.TABLE_NAME AND t.TYPE$='SCHOBJ'
             LEFT JOIN SYS.SYSCOLUMNS sc ON sc.ID=t.ID AND sc.NAME=c.COLUMN_NAME
             WHERE c.OWNER=? AND c.TABLE_NAME=? AND c.HIDDEN_COLUMN='NO' ORDER BY c.COLUMN_ID",&params)?;
        ensure!(!columns.rows.is_empty(), "表不存在或没有可见字段");
        let keys = self.names("SELECT k.COLUMN_NAME FROM SYS.ALL_CONSTRAINTS c JOIN SYS.ALL_CONS_COLUMNS k
            ON k.OWNER=c.OWNER AND k.CONSTRAINT_NAME=c.CONSTRAINT_NAME AND k.TABLE_NAME=c.TABLE_NAME
            WHERE c.OWNER=? AND c.TABLE_NAME=? AND c.CONSTRAINT_TYPE='P' AND c.STATUS='ENABLED' ORDER BY k.POSITION", &params)?;
        let relation = self.names("SELECT OBJECT_TYPE FROM SYS.ALL_OBJECTS WHERE OWNER=? AND OBJECT_NAME=? AND OBJECT_TYPE IN
                 ('TABLE','VIEW','MATERIALIZED VIEW')", &params)?;
        let reason = if table.database == "SYS"
            || !relation.iter().any(|k| k == "TABLE")
            || relation.iter().any(|k| k.contains("VIEW"))
        {
            Some("系统表和视图只供浏览".into())
        } else if keys.is_empty() {
            Some("表没有可用主键，只供浏览".into())
        } else {
            None
        };
        let meta = edit::metadata(columns, keys.clone(), reason);
        ensure!(meta.primary_key.len() == keys.len(), "主键列不完整");
        Ok(meta)
    }

    pub(super) fn filtered(
        &mut self,
        table: &TableRef,
        page: u64,
        find: &Find,
    ) -> Result<BrowseReply> {
        let editing = self.editing(table)?;
        let field = |name: &str| -> Result<String> {
            ensure!(
                editing.columns.iter().any(|c| c.name == name),
                "筛选或排序列已不存在"
            );
            Ok(quote(name))
        };
        let mut predicates = Vec::new();
        let mut values = Vec::new();
        for (name, op, value) in &find.filters {
            let col = field(name)?;
            if *value == Cell::Null {
                predicates.push(match op {
                    Operator::Equal => format!("{col} IS NULL"),
                    Operator::NotEqual => format!("{col} IS NOT NULL"),
                    _ => anyhow::bail!("NULL 仅支持等于或不等于"),
                });
            } else {
                predicates.push(match op {
                    Operator::Equal => format!("{col} = ?"),
                    Operator::NotEqual => format!("{col} <> ?"),
                    Operator::Less => format!("{col} < ?"),
                    Operator::Greater => format!("{col} > ?"),
                    Operator::Contains => format!("INSTR({col}, ?) > 0"),
                    Operator::NotContains => format!("INSTR({col}, ?) = 0"),
                });
                values.push(bind(value));
            }
        }
        let mut order = Vec::new();
        for (name, desc) in &find.order {
            order.push(format!(
                "{} {}",
                field(name)?,
                if *desc { "DESC" } else { "ASC" }
            ));
        }
        for &idx in &editing.primary_key {
            let name = &editing.columns[idx].name;
            if !find.order.iter().any(|(col, _)| col == name) {
                order.push(quote(name));
            }
        }
        let mut sql = format!(
            "SELECT * FROM {}",
            table.qualified_name(DriverKind::Dameng)?
        );
        if !predicates.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&predicates.join(if find.match_any { " OR " } else { " AND " }));
        }
        if !order.is_empty() {
            sql.push_str(" ORDER BY ");
            sql.push_str(&order.join(", "));
        }
        let offset = page
            .checked_mul(TABLE_PAGE_SIZE as u64)
            .context("分页位置超出范围")?;
        sql.push_str(&format!(" LIMIT {} OFFSET {offset}", TABLE_PAGE_SIZE + 1));
        Ok(finish_data_page(
            self.catalog_query(&sql, &values)?,
            page,
            editing,
        ))
    }

    pub(super) fn dml(&mut self, sql: &str, params: &[Value]) -> Result<i64> {
        let result = self.runtime.block_on(async {
            tokio::time::timeout(QUERY_TIMEOUT, self.connection.query_multi(sql, params)).await
        })??;
        match result.results.as_slice() {
            [dm_rust::ResultSet::Update(row)] => Ok(row.rows_affected),
            _ => anyhow::bail!("达梦未返回预期的更新计数"),
        }
    }

    pub(super) fn finish_transaction(&mut self, commit: bool) -> Result<()> {
        self.runtime.block_on(async {
            tokio::time::timeout(QUERY_TIMEOUT, async {
                if commit {
                    self.connection.commit().await
                } else {
                    self.connection.rollback().await
                }
            })
            .await
        })??;
        Ok(())
    }

    pub(super) fn save_rows(
        &mut self,
        table: &TableRef,
        columns: &[String],
        changes: &[RowChange],
    ) -> CommitOutcome {
        self.connection.set_auto_commit(false);
        let result = self.apply_changes(table, columns, changes);
        match result {
            Err(error) => match self.finish_transaction(false) {
                Ok(()) => edit::rejected(error),
                Err(rollback) => CommitOutcome::Unknown {
                    message: format!("修改失败且未能确认回滚：{error:#}；{rollback:#}"),
                },
            },
            Ok(rows) => match self.finish_transaction(true) {
                Ok(()) => CommitOutcome::Committed { rows },
                Err(error) => CommitOutcome::Unknown {
                    message: format!("未确认提交结果：{error:#}"),
                },
            },
        }
    }
    fn apply_changes(
        &mut self,
        table: &TableRef,
        columns: &[String],
        changes: &[RowChange],
    ) -> Result<usize> {
        let meta = self.editing(table)?;
        meta.validate(columns, changes)?;
        let name = table.qualified_name(DriverKind::Dameng)?;
        let key = meta
            .primary_key
            .iter()
            .map(|&i| format!("{} = ?", quote(&columns[i])))
            .collect::<Vec<_>>()
            .join(" AND ");
        let mut rows = 0;
        for change in changes {
            let mut key_values = Vec::new();
            if let RowChange::Delete { original } | RowChange::Update { original, .. } = change {
                key_values.extend(meta.primary_key.iter().map(|&i| bind(&original[i])));
                let locked = self.catalog_query(
                    &format!("SELECT * FROM {name} WHERE {key} FOR UPDATE"),
                    &key_values,
                )?;
                ensure!(
                    locked.columns == columns
                        && locked.rows.as_slice() == std::slice::from_ref(original),
                    "行已改变或删除，请刷新后重试"
                );
            }
            let mut fields = Vec::new();
            let mut markers = Vec::new();
            let mut params = Vec::new();
            for (idx, value) in meta.changed(change) {
                fields.push(quote(&columns[idx]));
                match value {
                    EditValue::Default => markers.push("DEFAULT"),
                    EditValue::Value(cell) => {
                        markers.push("?");
                        params.push(bind(&cell));
                    }
                }
            }
            let sql = match change {
                RowChange::Insert { .. } if fields.is_empty() => {
                    format!("INSERT INTO {name} DEFAULT VALUES")
                }
                RowChange::Insert { .. } => format!(
                    "INSERT INTO {name} ({}) VALUES ({})",
                    fields.join(", "),
                    markers.join(", ")
                ),
                RowChange::Update { .. } if fields.is_empty() => continue,
                RowChange::Update { .. } => {
                    let assignments = fields
                        .iter()
                        .zip(markers)
                        .map(|(f, v)| format!("{f} = {v}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("UPDATE {name} SET {assignments} WHERE {key}")
                }
                RowChange::Delete { .. } => format!("DELETE FROM {name} WHERE {key}"),
            };
            params.extend(key_values);
            ensure!(
                self.dml(&sql, &params)? == 1,
                "修改行数与预期不符，已停止提交"
            );
            rows += 1;
        }
        Ok(rows)
    }
}
