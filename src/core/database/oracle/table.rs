use super::*;
use crate::database::catalog::{
    TABLE_PAGE_SIZE,
    edit::{self, CommitOutcome, EditMetadata, EditValue, RowChange},
    finish_data_page,
    mysql_catalog::{Find, Operator},
    quote_identifier,
};
use anyhow::ensure;

pub(super) fn quote(name: &str) -> String {
    quote_identifier(DriverKind::Oracle, name)
}

pub(super) fn bind(value: &Cell) -> &dyn ToSql {
    match value {
        Cell::Null => &None::<String>,
        Cell::Binary(bytes) => bytes,
        Cell::Text(text) => text,
    }
}

impl Oracle {
    pub(super) fn metadata(&self, table: &TableRef) -> Result<EditMetadata> {
        let params = [table.schema.as_deref().context("请选择模式")?, &table.name];
        let identity = if self.major >= 12 {
            " OR IDENTITY_COLUMN='YES'"
        } else {
            ""
        };
        let columns = self.query(&format!("SELECT COLUMN_NAME,
            CASE WHEN VIRTUAL_COLUMN='YES'{identity} THEN 'YES' ELSE 'NO' END,
            CASE WHEN DATA_TYPE IN ('RAW','LONG RAW','BLOB') THEN 'YES' ELSE 'NO' END
            FROM ALL_TAB_COLS WHERE OWNER=:1 AND TABLE_NAME=:2 AND HIDDEN_COLUMN='NO' ORDER BY COLUMN_ID"), &params)?;
        ensure!(!columns.rows.is_empty(), "表不存在或没有可见字段");
        let keys = self.query("SELECT c.COLUMN_NAME FROM ALL_CONSTRAINTS k JOIN ALL_CONS_COLUMNS c
            ON c.OWNER=k.OWNER AND c.CONSTRAINT_NAME=k.CONSTRAINT_NAME
            WHERE k.OWNER=:1 AND k.TABLE_NAME=:2 AND k.CONSTRAINT_TYPE='P' AND k.STATUS='ENABLED' ORDER BY c.POSITION", &params)?;
        let keys: Vec<_> = keys.rows.iter().map(|r| r[0].text()).collect();
        let reason = if !self.writable_table(table)? {
            Some("系统表和视图只供浏览".into())
        } else if keys.is_empty() {
            Some("表没有可用主键，只供浏览".into())
        } else {
            None
        };
        let n = keys.len();
        let meta = edit::metadata(columns, keys, reason);
        ensure!(
            meta.primary_key.len() == n || meta.read_only_reason.is_some(),
            "主键列不完整"
        );
        Ok(meta)
    }

    pub(super) fn writable_table(&self, table: &TableRef) -> Result<bool> {
        let user = if self.major >= 12 {
            "u.ORACLE_MAINTAINED='N'"
        } else {
            "u.USERNAME NOT IN ('SYS','SYSTEM')"
        };
        let rows = self.query(&format!("SELECT 1 FROM ALL_TABLES t JOIN ALL_USERS u ON t.OWNER=u.USERNAME
            WHERE t.OWNER=:1 AND t.TABLE_NAME=:2 AND {user}
            AND NOT EXISTS (SELECT 1 FROM ALL_MVIEWS m WHERE m.OWNER=t.OWNER AND m.CONTAINER_NAME=t.TABLE_NAME)"),
            &[table.schema.as_deref().context("请选择模式")?, &table.name])?;
        Ok(!rows.rows.is_empty())
    }

    pub(super) fn page(&self, table: &TableRef, page: u64, find: &Find) -> Result<BrowseReply> {
        let meta = self.metadata(table)?;
        let source = table.qualified_name(DriverKind::Oracle)?;
        let field = |name: &str| -> Result<String> {
            ensure!(
                meta.columns.iter().any(|c| c.name == name),
                "筛选或排序列已不存在"
            );
            Ok(quote(name))
        };
        let mut binds = Vec::new();
        let mut predicates = Vec::new();
        for (column, op, value) in &find.filters {
            let col = field(column)?;
            let predicate = if *value == Cell::Null {
                match op {
                    Operator::Equal => format!("{col} IS NULL"),
                    Operator::NotEqual => format!("{col} IS NOT NULL"),
                    _ => anyhow::bail!("NULL 仅支持等于或不等于"),
                }
            } else {
                binds.push(bind(value));
                let i = binds.len();
                match op {
                    Operator::Equal => format!("{col} = :{i}"),
                    Operator::NotEqual => format!("{col} <> :{i}"),
                    Operator::Less => format!("{col} < :{i}"),
                    Operator::Greater => format!("{col} > :{i}"),
                    Operator::Contains => format!("INSTR({col}, :{i}) > 0"),
                    Operator::NotContains => format!("INSTR({col}, :{i}) = 0"),
                }
            };
            predicates.push(predicate);
        }
        let mut sql = format!("SELECT * FROM {source}");
        if !predicates.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&predicates.join(if find.match_any { " OR " } else { " AND " }));
        }
        let mut order = Vec::new();
        for (column, desc) in &find.order {
            order.push(format!(
                "{} {}",
                field(column)?,
                if *desc { "DESC" } else { "ASC" }
            ));
        }
        for &idx in &meta.primary_key {
            let key = &meta.columns[idx].name;
            if !find.order.iter().any(|(name, _)| name == key) {
                order.push(quote(key));
            }
        }
        if !order.is_empty() {
            sql.push_str(" ORDER BY ");
            sql.push_str(&order.join(", "));
        }
        let offset = page
            .checked_mul(TABLE_PAGE_SIZE as u64)
            .context("分页位置超出范围")?;
        if self.major >= 12 {
            sql.push_str(&format!(
                " OFFSET {offset} ROWS FETCH NEXT {} ROWS ONLY",
                TABLE_PAGE_SIZE + 1
            ));
        } else {
            let mut marker = "DEVKIT_ROWNUM".to_owned();
            while meta.columns.iter().any(|c| c.name == marker) {
                marker.push('_');
            }
            let fields = meta
                .columns
                .iter()
                .map(|c| quote(&c.name))
                .collect::<Vec<_>>()
                .join(", ");
            let stop = offset
                .checked_add(TABLE_PAGE_SIZE as u64 + 1)
                .context("分页位置超出范围")?;
            sql = format!(
                "SELECT {fields} FROM (SELECT p.*, ROWNUM {marker} FROM ({sql}) p WHERE ROWNUM<={stop}) WHERE {marker}>{offset}"
            );
        }
        let result = collect(
            self.connection.query(&sql, &binds)?,
            TABLE_PAGE_SIZE + 1,
            &mut QueryPreview::default(),
            &AtomicBool::new(false),
        )?;
        Ok(finish_data_page(result, page, meta))
    }

    fn apply_changes(
        &self,
        table: &TableRef,
        columns: &[String],
        changes: &[RowChange],
    ) -> Result<usize> {
        let meta = self.metadata(table)?;
        meta.validate(columns, changes)?;
        let source = table.qualified_name(DriverKind::Oracle)?;
        let predicate = |offset: usize| {
            meta.primary_key
                .iter()
                .enumerate()
                .map(|(i, &idx)| format!("{} = :{}", quote(&columns[idx]), offset + i + 1))
                .collect::<Vec<_>>()
                .join(" AND ")
        };
        let mut count = 0;
        for change in changes {
            let mut keys = Vec::new();
            if let RowChange::Update { original, .. } | RowChange::Delete { original } = change {
                keys.extend(meta.primary_key.iter().map(|&idx| bind(&original[idx])));
                let sql = format!("SELECT * FROM {source} WHERE {} FOR UPDATE", predicate(0));
                let locked = collect(
                    self.connection.query(&sql, &keys)?,
                    2,
                    &mut QueryPreview::default(),
                    &AtomicBool::new(false),
                )?;
                ensure!(
                    locked.columns == columns
                        && locked.rows.as_slice() == std::slice::from_ref(original),
                    "行已改变或删除，请刷新后重试"
                );
            }
            let changed = meta.changed(change);
            let mut binds = Vec::new();
            let mut fields = Vec::new();
            let mut markers = Vec::new();
            for (idx, value) in &changed {
                fields.push(quote(&columns[*idx]));
                markers.push(match value {
                    EditValue::Default => "DEFAULT".into(),
                    EditValue::Value(cell) => {
                        binds.push(bind(cell));
                        format!(":{}", binds.len())
                    }
                });
            }
            let sql = match change {
                RowChange::Insert { .. } if fields.is_empty() => {
                    let col = meta
                        .columns
                        .iter()
                        .find(|c| !c.generated)
                        .context("没有可插入的普通字段")?;
                    format!(
                        "INSERT INTO {source} ({}) VALUES (DEFAULT)",
                        quote(&col.name)
                    )
                }
                RowChange::Insert { .. } => format!(
                    "INSERT INTO {source} ({}) VALUES ({})",
                    fields.join(", "),
                    markers.join(", ")
                ),
                RowChange::Update { .. } if fields.is_empty() => continue,
                RowChange::Update { .. } => {
                    let sets = fields
                        .iter()
                        .zip(markers)
                        .map(|(col, value)| format!("{col} = {value}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!(
                        "UPDATE {source} SET {sets} WHERE {}",
                        predicate(binds.len())
                    )
                }
                RowChange::Delete { .. } => format!("DELETE FROM {source} WHERE {}", predicate(0)),
            };
            binds.extend(keys);
            ensure!(
                self.connection.execute(&sql, &binds)?.row_count()? == 1,
                "修改行数与预期不符，已停止提交"
            );
            count += 1;
        }
        Ok(count)
    }

    pub(super) fn save_rows(
        &self,
        table: &TableRef,
        columns: &[String],
        changes: &[RowChange],
    ) -> CommitOutcome {
        match self.apply_changes(table, columns, changes) {
            Ok(rows) => match self.connection.commit() {
                Ok(()) => CommitOutcome::Committed { rows },
                Err(error) => CommitOutcome::Unknown {
                    message: format!("未确认提交结果：{error}"),
                },
            },
            Err(error) => match self.connection.rollback() {
                Ok(()) => edit::rejected(error),
                Err(rollback) => CommitOutcome::Unknown {
                    message: format!("修改失败且未能确认回滚：{error:#}，{rollback}"),
                },
            },
        }
    }
}
