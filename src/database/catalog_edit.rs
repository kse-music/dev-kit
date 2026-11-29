use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditValue {
    Default,
    Value(Cell),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowChange {
    Insert {
        values: Vec<EditValue>,
    },
    Update {
        original: Vec<Cell>,
        values: Vec<EditValue>,
    },
    Delete {
        original: Vec<Cell>,
    },
}
#[derive(Clone, Debug)]
pub struct EditColumn {
    pub name: String,
    pub generated: bool,
    pub binary: bool,
    pub json_type: Option<&'static str>,
}
#[derive(Clone, Debug, Default)]
pub struct EditMetadata {
    pub columns: Vec<EditColumn>,
    pub primary_key: Vec<usize>,
    pub read_only_reason: Option<String>,
    pub hidden_columns: usize,
    pub immutable_columns: Vec<usize>,
}
#[derive(Clone, Debug)]
pub enum CommitOutcome {
    Committed { rows: usize },
    Rejected { message: String },
    Partial { rows: usize, message: String },
    Unknown { message: String },
}
impl EditMetadata {
    pub(crate) fn validate(&self, columns: &[String], changes: &[RowChange]) -> Result<()> {
        ensure!(
            self.read_only_reason.is_none(),
            "{}",
            self.read_only_reason.as_deref().unwrap_or("表只读")
        );
        ensure!(
            columns
                .iter()
                .eq(self.columns.iter().map(|column| &column.name)),
            "表结构已改变，请撤销暂存并刷新后重试"
        );
        ensure!(!changes.is_empty(), "没有需要提交的改动");
        for change in changes {
            let (original, values) = match change {
                RowChange::Insert { values } => (None, Some(values)),
                RowChange::Update { original, values } => (Some(original), Some(values)),
                RowChange::Delete { original } => (Some(original), None),
            };
            if let Some(original) = original {
                ensure!(!self.primary_key.is_empty(), "无主键表不能安全修改或删除行");
                ensure!(original.len() == columns.len(), "原始行与表结构不匹配");
                ensure!(
                    self.primary_key
                        .iter()
                        .all(|&index| !matches!(original[index], Cell::Null)),
                    "主键值缺失"
                );
            }
            if let Some(values) = values {
                ensure!(values.len() == columns.len(), "编辑行与表结构不匹配");
                if let Some(original) = original {
                    ensure!(
                        self.immutable_columns.iter().all(
                            |&index| values[index] == EditValue::Value(original[index].clone())
                        ),
                        "已有记录的标识不能修改"
                    );
                }
                for (index, column) in self.columns.iter().enumerate() {
                    if column.generated {
                        ensure!(
                            match original {
                                Some(original) =>
                                    values[index] == EditValue::Value(original[index].clone()),
                                None => values[index] == EditValue::Default,
                            },
                            "生成字段 {} 不能编辑",
                            column.name
                        );
                    }
                }
            }
        }
        Ok(())
    }
    fn changed(&self, change: &RowChange) -> Vec<(usize, EditValue)> {
        match change {
            RowChange::Delete { .. } => Vec::new(),
            RowChange::Insert { values } => values
                .iter()
                .enumerate()
                .filter(|(index, value)| {
                    !self.columns[*index].generated && **value != EditValue::Default
                })
                .map(|(index, value)| (index, value.clone()))
                .collect(),
            RowChange::Update { original, values } => values
                .iter()
                .enumerate()
                .filter(|(index, value)| {
                    !self.columns[*index].generated
                        && **value != EditValue::Value(original[*index].clone())
                })
                .map(|(index, value)| (index, value.clone()))
                .collect(),
        }
    }
}
fn metadata(columns: ResultSet, keys: Vec<String>, reason: Option<String>) -> EditMetadata {
    let columns: Vec<_> = columns
        .rows
        .into_iter()
        .map(|row| EditColumn {
            name: row[0].text(),
            generated: row[1].text() == "YES",
            binary: row[2].text() == "YES",
            json_type: match row.get(3).map(Cell::text).as_deref() {
                Some("json") => Some("json"),
                Some("jsonb") => Some("jsonb"),
                _ => None,
            },
        })
        .collect();
    let primary_key = keys
        .iter()
        .filter_map(|name| columns.iter().position(|column| &column.name == name))
        .collect();
    EditMetadata {
        columns,
        primary_key,
        read_only_reason: reason,
        ..Default::default()
    }
}
pub(super) fn mysql_value(value: &Cell) -> mysql::Value {
    match value {
        Cell::Null => mysql::Value::NULL,
        Cell::Text(value) => mysql::Value::Bytes(value.as_bytes().to_vec()),
        Cell::Binary(value) => mysql::Value::Bytes(value.clone()),
    }
}
fn rejected(error: anyhow::Error) -> CommitOutcome {
    CommitOutcome::Rejected {
        message: format!("{error:#}"),
    }
}
impl MysqlDriver {
    pub(super) fn edit_metadata(&mut self, table: &TableRef) -> Result<EditMetadata> {
        let columns = self.metadata("SELECT COLUMN_NAME, CASE WHEN GENERATION_EXPRESSION IS NOT NULL AND GENERATION_EXPRESSION <> '' THEN 'YES' ELSE 'NO' END, CASE WHEN DATA_TYPE IN ('binary','varbinary','tinyblob','blob','mediumblob','longblob','bit','geometry') THEN 'YES' ELSE 'NO' END FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION", (&table.database,&table.name).into())?;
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
    ) -> CommitOutcome {
        let preparation = (|| {
            let metadata = self.edit_metadata(table)?;
            metadata.validate(columns, changes)?;
            let qualified = table.qualified_name(DriverKind::Mysql)?;
            self.0.query_drop("START TRANSACTION")?;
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
        let columns = self.metadata("SELECT a.attname, CASE WHEN a.attgenerated <> '' OR a.attidentity = 'a' THEN 'YES' ELSE 'NO' END, CASE WHEN COALESCE(NULLIF(ty.typbasetype,0),a.atttypid) = 'bytea'::regtype THEN 'YES' ELSE 'NO' END, CASE COALESCE(NULLIF(ty.typbasetype,0),a.atttypid) WHEN 'json'::regtype THEN 'json' WHEN 'jsonb'::regtype THEN 'jsonb' ELSE '' END FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c ON c.oid = a.attrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace JOIN pg_catalog.pg_type ty ON ty.oid = a.atttypid WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum", &[schema,&table.name])?;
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
    ) -> CommitOutcome {
        let preparation = (|| {
            let metadata = self.edit_metadata(table)?;
            metadata.validate(columns, changes)?;
            let qualified = table.qualified_name(DriverKind::Postgres)?;
            self.edit_control("BEGIN")?;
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
