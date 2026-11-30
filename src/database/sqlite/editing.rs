use super::*;
use catalog::edit::{EditValue, RowChange};
use rusqlite::TransactionBehavior;

impl Sqlite {
    pub(super) fn commit_rows(
        &mut self,
        table: &TableRef,
        columns: &[String],
        changes: &[RowChange],
    ) -> Result<()> {
        // Hold the writer lock from the comparison of the original row through the final write.
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::write_rows(&tx, table, columns, changes)?;
        tx.commit()?;
        Ok(())
    }

    pub(super) fn write_rows(
        tx: &Connection,
        table: &TableRef,
        columns: &[String],
        changes: &[RowChange],
    ) -> Result<()> {
        let info = edit_metadata(tx, table)?;
        info.validate(columns, changes)?;
        let name = table.qualified_name(DriverKind::Sqlite)?;
        for change in changes {
            let changed = info.changed(change);
            match change {
                RowChange::Insert { .. } => {
                    let fields = changed
                        .iter()
                        .map(|(i, _)| quote(&columns[*i]))
                        .collect::<Vec<_>>();
                    let sql = if fields.is_empty() {
                        format!("INSERT INTO {name} DEFAULT VALUES")
                    } else {
                        format!(
                            "INSERT INTO {name} ({}) VALUES ({})",
                            fields.join(", "),
                            vec!["?"; fields.len()].join(", ")
                        )
                    };
                    let args = changed.into_iter().filter_map(|(_, v)| match v {
                        EditValue::Value(cell) => Some(value(&cell)),
                        EditValue::Default => None,
                    });
                    ensure!(tx.execute(&sql, params_from_iter(args))? == 1, "记录未写入");
                }
                RowChange::Update { original, .. } | RowChange::Delete { original } => {
                    let mut keys = Vec::new();
                    let mut predicates = Vec::new();
                    for &i in &info.primary_key {
                        let col = quote(&columns[i]);
                        if info.hidden_columns == 1 {
                            let rowid: i64 = original[i]
                                .text()
                                .parse()
                                .context("原始记录的 ROWID 无效")?;
                            predicates.push(format!("{col} = ?"));
                            keys.push(Value::Integer(rowid));
                            continue;
                        }
                        let mut choices = vec![format!("{col} COLLATE BINARY IS ?")];
                        keys.push(value(&original[i]));
                        // Unaffinitized keys can hold numeric and text values with the same display.
                        if let Cell::Text(s) = &original[i] {
                            if let Ok(n) = s.parse::<i64>()
                                && n.to_string() == *s
                            {
                                choices.push(format!("(typeof({col})='integer' AND {col} IS ?)"));
                                keys.push(Value::Integer(n));
                            }
                            if let Ok(n) = s.parse::<f64>()
                                && n.to_string() == *s
                            {
                                choices.push(format!("(typeof({col})='real' AND {col} IS ?)"));
                                keys.push(Value::Real(n));
                            }
                        }
                        predicates.push(format!("({})", choices.join(" OR ")));
                    }
                    let predicate = predicates.join(" AND ");
                    let read = format!(
                        "SELECT {} FROM {name} WHERE {predicate} LIMIT 2",
                        edit_projection(&info)
                    );
                    let current = rows(&mut tx.prepare(&read)?, params_from_iter(&keys), false)?;
                    ensure!(
                        current.rows.len() == 1 && current.rows[0] == *original,
                        "记录已改变、已删除或主键有歧义，请刷新后重试"
                    );
                    let mut args = Vec::new();
                    let sql = if matches!(change, RowChange::Delete { .. }) {
                        format!("DELETE FROM {name} WHERE {predicate}")
                    } else {
                        if changed.is_empty() {
                            continue;
                        }
                        let mut sets = Vec::new();
                        for (i, v) in changed {
                            let field = quote(&columns[i]);
                            match v {
                                EditValue::Value(cell) => {
                                    sets.push(format!("{field} = ?"));
                                    args.push(value(&cell));
                                }
                                EditValue::Default => {
                                    let default: Option<String> = tx.query_row("SELECT dflt_value FROM pragma_table_xinfo(?1,'main') WHERE name=?2",params![table.name,columns[i]],|r|r.get(0))?;
                                    sets.push(format!(
                                        "{field} = {}",
                                        default.as_deref().unwrap_or("NULL")
                                    ));
                                }
                            }
                        }
                        format!("UPDATE {name} SET {} WHERE {predicate}", sets.join(", "))
                    };
                    args.extend(keys);
                    ensure!(
                        tx.execute(&sql, params_from_iter(args))? == 1,
                        "写入未影响预期记录"
                    );
                }
            }
        }
        Ok(())
    }
}
