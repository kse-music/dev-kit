use super::PostgresDriver;
use crate::database::catalog::edit::{CommitOutcome, EditMetadata, EditValue, RowChange};
use crate::database::catalog::edit::{metadata, rejected};
use crate::database::catalog::{TableRef, quote_identifier};
use crate::database::{Cell, DriverKind, QUERY_TIMEOUT};
use anyhow::{Context, Result, ensure};

fn pg_json(columns: &[String], values: impl IntoIterator<Item = (usize, Cell)>) -> String {
    let object: serde_json::Map<_, _> = values
        .into_iter()
        .map(|(index, value)| {
            (
                columns[index].clone(),
                match value {
                    Cell::Null => serde_json::Value::Null,
                    Cell::Text(value) => serde_json::Value::String(value),
                    Cell::Binary(value) => {
                        serde_json::Value::String(format!("\\x{}", hex::encode(value)))
                    }
                },
            )
        })
        .collect();
    serde_json::Value::Object(object).to_string()
}
impl PostgresDriver {
    pub(super) fn edit_metadata(&mut self, table: &TableRef) -> Result<EditMetadata> {
        let schema = table.schema.as_ref().context("请选择 schema")?;
        let columns = self.metadata("SELECT a.attname, CASE WHEN a.attgenerated <> '' OR a.attidentity = 'a' THEN 'YES' ELSE 'NO' END, CASE WHEN COALESCE(NULLIF(ty.typbasetype,0),a.atttypid) = 'bytea'::regtype THEN 'YES' ELSE 'NO' END, CASE COALESCE(NULLIF(ty.typbasetype,0),a.atttypid) WHEN 'json'::regtype THEN 'json' WHEN 'jsonb'::regtype THEN 'jsonb' ELSE '' END, CASE WHEN a.atttypid IN ('int2'::regtype, 'int4'::regtype, 'int8'::regtype) THEN 'YES' ELSE 'NO' END FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c ON c.oid = a.attrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace JOIN pg_catalog.pg_type ty ON ty.oid = a.atttypid WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum", &[schema,&table.name])?;
        ensure!(!columns.rows.is_empty(), "表不存在或无权读取");
        let keys = self.names("SELECT a.attname FROM pg_catalog.pg_index i JOIN pg_catalog.pg_class c ON c.oid = i.indrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace CROSS JOIN LATERAL unnest(i.indkey) WITH ORDINALITY k(attnum,pos) JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid AND a.attnum = k.attnum WHERE n.nspname = $1 AND c.relname = $2 AND i.indisprimary AND k.pos <= i.indnkeyatts ORDER BY k.pos", &[schema,&table.name])?;
        Ok(metadata(columns, keys, None))
    }
    fn edit_statement(
        &mut self,
        sql: &str,
        params: &[&(dyn tokio_postgres::types::ToSql + Sync)],
    ) -> Result<u64> {
        self.runtime
            .block_on(async {
                tokio::time::timeout(QUERY_TIMEOUT, self.client.execute(sql, params)).await
            })
            .context("写入等待超时")?
            .map_err(|error| match error.as_db_error() {
                Some(detail) => {
                    anyhow::anyhow!("{}（SQLSTATE {}）", detail.message(), detail.code().code())
                }
                None => error.into(),
            })
    }
    fn edit_control(&mut self, sql: &str) -> Result<()> {
        self.runtime
            .block_on(async {
                tokio::time::timeout(QUERY_TIMEOUT, self.client.batch_execute(sql)).await
            })
            .context("事务控制等待超时")??;
        Ok(())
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
            let qualified = table.qualified_name(DriverKind::Postgres)?;
            if !transaction_open {
                self.edit_control("BEGIN")?;
            }
            Ok::<_, anyhow::Error>((metadata, qualified))
        })();
        let (metadata, qualified) = match preparation {
            Ok(value) => value,
            Err(error) => return rejected(error),
        };
        let record = |parameter| {
            format!("jsonb_populate_record(NULL::{qualified}, ${parameter}::text::jsonb)")
        };
        let value_expression = |parameter, index: usize| {
            let column = &metadata.columns[index];
            if let Some(kind) = column.json_type {
                // Extract raw JSON input as text, preserving JSON null, whitespace and duplicate keys.
                // Hex encodes the metadata key so its quotes/backslashes never become SQL syntax.
                format!(
                    "(${parameter}::text::jsonb ->> convert_from(decode('{}','hex'),'UTF8'))::{kind}",
                    hex::encode(column.name.as_bytes())
                )
            } else {
                format!(
                    "({}).{}",
                    record(parameter),
                    quote_identifier(DriverKind::Postgres, &column.name)
                )
            }
        };
        let condition = |parameter| {
            metadata
                .primary_key
                .iter()
                .map(|&index| {
                    let name = quote_identifier(DriverKind::Postgres, &columns[index]);
                    format!(
                        "t.{name} IS NOT DISTINCT FROM {}",
                        value_expression(parameter, index)
                    )
                })
                .collect::<Vec<_>>()
                .join(" AND ")
        };
        let result = (|| {
            let schema = table.schema.as_ref().context("请选择 schema")?;
            // Native type output matches the text protocol, including bool and padded CHAR.
            let projection = self.names("SELECT 'pg_catalog.textin(' || quote_ident(pn.nspname) || '.' || quote_ident(p.proname) || '(t.' || quote_ident(a.attname) || '))' FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c ON c.oid = a.attrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace JOIN pg_catalog.pg_type ty ON ty.oid = a.atttypid JOIN pg_catalog.pg_proc p ON p.oid = ty.typoutput JOIN pg_catalog.pg_namespace pn ON pn.oid = p.pronamespace WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum", &[schema,&table.name])?.join(", ");
            for change in changes {
                let original = match change {
                    RowChange::Update { original, .. } | RowChange::Delete { original } => original,
                    _ => continue,
                };
                let key = pg_json(
                    columns,
                    metadata
                        .primary_key
                        .iter()
                        .map(|&index| (index, original[index].clone())),
                );
                let locked = self.metadata(
                    &format!(
                        "SELECT {projection} FROM {qualified} t WHERE {} FOR UPDATE",
                        condition(1)
                    ),
                    &[&key],
                )?;
                ensure!(
                    locked.rows.len() == 1 && locked.rows[0] == *original,
                    "行已被修改或删除，提交已取消；请核对最新数据后重试"
                );
            }
            for change in changes {
                let changed = metadata.changed(change);
                let values = pg_json(
                    columns,
                    changed.iter().filter_map(|(index, value)| match value {
                        EditValue::Value(value) => Some((*index, value.clone())),
                        _ => None,
                    }),
                );
                let key = match change {
                    RowChange::Update { original, .. } | RowChange::Delete { original } => pg_json(
                        columns,
                        metadata
                            .primary_key
                            .iter()
                            .map(|&index| (index, original[index].clone())),
                    ),
                    _ => String::new(),
                };
                let (sql, params): (String, Vec<&(dyn tokio_postgres::types::ToSql + Sync)>) =
                    match change {
                        RowChange::Insert { .. } if changed.is_empty() => {
                            (format!("INSERT INTO {qualified} DEFAULT VALUES"), vec![])
                        }
                        RowChange::Insert { .. } => {
                            let names = changed
                                .iter()
                                .map(|(index, _)| {
                                    quote_identifier(DriverKind::Postgres, &columns[*index])
                                })
                                .collect::<Vec<_>>();
                            let projection = changed
                                .iter()
                                .map(|(index, _)| value_expression(1, *index))
                                .collect::<Vec<_>>()
                                .join(", ");
                            (
                                format!(
                                    "INSERT INTO {qualified} ({}) SELECT {projection}",
                                    names.join(", ")
                                ),
                                vec![&values],
                            )
                        }
                        RowChange::Update { .. } if changed.is_empty() => continue,
                        RowChange::Update { .. } => {
                            let assignments = changed
                                .iter()
                                .map(|(index, value)| {
                                    let name =
                                        quote_identifier(DriverKind::Postgres, &columns[*index]);
                                    format!(
                                        "{name} = {}",
                                        if *value == EditValue::Default {
                                            "DEFAULT".into()
                                        } else {
                                            value_expression(1, *index)
                                        }
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join(", ");
                            // Keep $1 present even when every assignment uses DEFAULT.
                            (
                                format!(
                                    "UPDATE {qualified} t SET {assignments} WHERE {} AND $1::text IS NOT NULL",
                                    condition(2)
                                ),
                                vec![&values, &key],
                            )
                        }
                        RowChange::Delete { .. } => (
                            format!("DELETE FROM {qualified} t WHERE {}", condition(1)),
                            vec![&key],
                        ),
                    };
                let count = self.edit_statement(&sql, &params)?;
                ensure!(count == 1, "写入未影响预期的一行，提交已取消");
            }
            Ok::<_, anyhow::Error>(())
        })();
        if let Err(error) = result {
            return match self.edit_control("ROLLBACK") {
                Ok(()) => rejected(error),
                Err(rollback) => CommitOutcome::Unknown {
                    message: format!("提交失败且无法确认回滚：{error:#}；{rollback:#}"),
                },
            };
        }
        match self.edit_control("COMMIT") {
            Ok(()) => CommitOutcome::Committed {
                rows: changes.len(),
            },
            Err(error) => CommitOutcome::Unknown {
                message: format!("未收到提交确认，请先核对数据库，勿重复提交：{error:#}"),
            },
        }
    }
}
