use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewColumn {
    pub name: String,
    pub data_type: String,
    pub primary_key: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TableChange {
    Design(Box<design::DesignEdit>),
    Create(Vec<NewColumn>),
    Truncate,
    DeleteRows,
    CopyStructure(String),
    Drop,
    Rename(String),
    Copy(String),
    CopyCollectionStructure(String),
    AddColumn { name: String, data_type: String },
    RenameColumn { from: String, to: String },
    DropColumn(String),
}

impl TableChange {
    pub const COLUMN_TYPES: [&'static str; 8] = [
        "VARCHAR(255)",
        "TEXT",
        "INTEGER",
        "BIGINT",
        "DECIMAL(18,2)",
        "BOOLEAN",
        "DATE",
        "TIMESTAMP",
    ];

    pub fn validate(&self, kind: DriverKind, table: &TableRef) -> Result<()> {
        let name = match self {
            Self::Design(edit) => {
                edit.sql(table, kind)?;
                return validate_name(kind, &table.name);
            }
            Self::Create(columns) => {
                ensure!(!columns.is_empty(), "请至少添加一个字段");
                let mut names = std::collections::HashSet::new();
                for (i, column) in columns.iter().enumerate() {
                    validate_name(kind, &column.name)
                        .with_context(|| format!("第 {} 个字段名称无效", i + 1))?;
                    ensure!(
                        Self::COLUMN_TYPES.contains(&column.data_type.as_str()),
                        "请选择字段类型"
                    );
                    let key = if kind == DriverKind::Mysql {
                        column.name.to_lowercase()
                    } else {
                        column.name.clone()
                    };
                    ensure!(names.insert(key), "字段名重复：{}", column.name);
                }
                &table.name
            }
            Self::Rename(name) | Self::Copy(name) => name,
            Self::CopyStructure(name) => {
                ensure!(kind == DriverKind::Mysql, "仅 MySQL 支持此操作");
                name
            }
            Self::DeleteRows => {
                ensure!(kind == DriverKind::Mysql, "仅 MySQL 支持此操作");
                return Ok(());
            }
            Self::CopyCollectionStructure(name) => {
                ensure!(kind == DriverKind::Mongodb, "此操作仅支持 MongoDB");
                name
            }
            Self::AddColumn { name, data_type } => {
                ensure!(
                    Self::COLUMN_TYPES.contains(&data_type.as_str()),
                    "请选择字段类型"
                );
                name
            }
            Self::RenameColumn { to, .. } => to,
            Self::Truncate | Self::Drop | Self::DropColumn(_) => return Ok(()),
        };
        if kind == DriverKind::Mongodb {
            ensure!(name != &table.name, "目标集合名必须与源集合不同");
            return mongo::collection_name(name);
        }
        validate_name(kind, name)
    }

    fn statement(&self, table: &TableRef, kind: DriverKind) -> Result<String> {
        let source = table.qualified_name(kind)?;
        let quote = |name: &str| quote_identifier(kind, name);
        Ok(match self {
            Self::Design(_) => anyhow::bail!("请使用表设计保存流程"),
            Self::Create(columns) => {
                let mut definitions: Vec<_> = columns
                    .iter()
                    .map(|c| format!("{} {}", quote(&c.name), c.data_type))
                    .collect();
                let keys: Vec<_> = columns
                    .iter()
                    .filter(|c| c.primary_key)
                    .map(|c| quote(&c.name))
                    .collect();
                if !keys.is_empty() {
                    definitions.push(format!("PRIMARY KEY ({})", keys.join(", ")));
                }
                format!("CREATE TABLE {source} ({})", definitions.join(", "))
            }
            Self::DeleteRows => format!("DELETE FROM {source}"),
            Self::CopyStructure(name) => {
                let target = TableRef {
                    name: name.clone(),
                    ..table.clone()
                }
                .qualified_name(kind)?;
                format!("CREATE TABLE {target} LIKE {source}")
            }
            Self::Truncate => format!("TRUNCATE TABLE {source}"),
            Self::Drop => format!("DROP TABLE {source}"),
            Self::Rename(name) => format!("ALTER TABLE {source} RENAME TO {}", quote(name)),
            Self::AddColumn { name, data_type } => format!(
                "ALTER TABLE {source} ADD COLUMN {} {data_type} NULL",
                quote(name)
            ),
            Self::RenameColumn { from, to } => format!(
                "ALTER TABLE {source} RENAME COLUMN {} TO {}",
                quote(from),
                quote(to)
            ),
            Self::DropColumn(name) => format!("ALTER TABLE {source} DROP COLUMN {}", quote(name)),
            Self::Copy(_) => anyhow::bail!("复制表需要同时复制结构和数据"),
            Self::CopyCollectionStructure(_) => anyhow::bail!("此操作仅支持 MongoDB"),
        })
    }
}

pub(super) fn validate_name(kind: DriverKind, name: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty() && !name.contains('\0'),
        "请输入有效名称"
    );
    if kind == DriverKind::Postgres {
        ensure!(name.len() <= 63, "名称不能超过 63 个 UTF-8 字节");
    } else {
        ensure!(name.chars().count() <= 64, "名称不能超过 64 个字符");
    }
    Ok(())
}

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

impl PostgresDriver {
    pub(super) fn change_table(
        &mut self,
        table: &TableRef,
        change: &TableChange,
    ) -> Result<BrowseReply> {
        change.validate(DriverKind::Postgres, table)?;
        if let TableChange::Design(edit) = change {
            return self.save_design(table, edit);
        }
        self.runtime.block_on(async {
            tokio::time::timeout(QUERY_TIMEOUT, async {
                let tx = self.client.transaction().await?;
                if let TableChange::Copy(name) = change {
                    copy_postgres_table(&tx, table, name).await?;
                } else {
                    tx.batch_execute(&change.statement(table, DriverKind::Postgres)?)
                        .await?;
                }
                tx.commit().await?;
                Ok(BrowseReply::TableChanged)
            })
            .await
            .context("表操作等待超时，请刷新目录核对结果")?
        })
    }
}

async fn copy_postgres_table(
    tx: &tokio_postgres::Transaction<'_>,
    table: &TableRef,
    name: &str,
) -> Result<()> {
    let kind = DriverKind::Postgres;
    let source = table.qualified_name(kind)?;
    let target = TableRef {
        name: name.to_owned(),
        ..table.clone()
    }
    .qualified_name(kind)?;
    let schema = table
        .schema
        .as_deref()
        .context("请选择 PostgreSQL schema")?;
    tx.batch_execute("SET LOCAL row_security = off").await?;
    tx.batch_execute(&format!(
        "CREATE TABLE {target} (LIKE {source} INCLUDING ALL)"
    ))
    .await?;
    let fields = tx.query(
        "SELECT a.attname::text, a.attidentity <> '', pg_catalog.pg_get_serial_sequence($1, a.attname)
         FROM pg_catalog.pg_attribute a
         WHERE a.attrelid = $1::text::regclass AND a.attnum > 0 AND NOT a.attisdropped
           AND a.attgenerated = '' ORDER BY a.attnum",
        &[&source],
    ).await?;
    let mut columns = Vec::new();
    let mut sequences = Vec::new();
    for field in fields {
        let column: String = field.get(0);
        let quoted = quote_identifier(kind, &column);
        if let Some(sequence) = field.get::<_, Option<String>>(2) {
            if !field.get::<_, bool>(1) {
                copy_serial_sequence(tx, schema, &sequence, &target, &column).await?;
            }
            sequences.push((column, quoted.clone()));
        }
        columns.push(quoted);
    }

    let insertion = if columns.is_empty() {
        format!("INSERT INTO {target} SELECT FROM {source}")
    } else {
        let list = columns.join(", ");
        format!("INSERT INTO {target} ({list}) OVERRIDING SYSTEM VALUE SELECT {list} FROM {source}")
    };
    tx.batch_execute(&insertion).await?;
    for (column, quoted) in sequences {
        let sql = format!(
            "SELECT pg_catalog.setval(seqrelid, next_value, true)
             FROM pg_catalog.pg_sequence
             CROSS JOIN (SELECT max({quoted}) AS hi, min({quoted}) AS lo FROM {target}) vals
             CROSS JOIN LATERAL (SELECT CASE WHEN seqincrement > 0 THEN hi ELSE lo END AS next_value) v
             WHERE seqrelid = pg_catalog.pg_get_serial_sequence($1, $2)::regclass AND
                   CASE WHEN seqincrement > 0 THEN next_value >= seqstart ELSE next_value <= seqstart END"
        );
        tx.query(&sql, &[&target, &column]).await?;
    }
    Ok(())
}

// LIKE copies a serial default verbatim. Give the destination its own sequence
// with the original options, owned by the new column.
async fn copy_serial_sequence(
    tx: &tokio_postgres::Transaction<'_>,
    schema: &str,
    source: &str,
    target: &str,
    column: &str,
) -> Result<()> {
    let schema = quote_identifier(DriverKind::Postgres, schema);
    let sequence = format!("{schema}.devkit_seq_{}", uuid::Uuid::new_v4().simple());
    let row = tx.query_one(
        "SELECT pg_catalog.format('CREATE SEQUENCE %s AS %s INCREMENT BY %s MINVALUE %s MAXVALUE %s START WITH %s CACHE %s %s;
                                   ALTER SEQUENCE %s OWNED BY %s.%I;
                                   ALTER TABLE %s ALTER COLUMN %I SET DEFAULT nextval(%L::regclass)',
                $2::text, seqtypid::regtype, seqincrement, seqmin, seqmax, seqstart, seqcache,
                CASE WHEN seqcycle THEN 'CYCLE' ELSE 'NO CYCLE' END, $2, $3::text, $4::text, $3, $4, $2)
         FROM pg_catalog.pg_sequence WHERE seqrelid = $1::text::regclass",
        &[&source, &sequence, &target, &column],
    ).await?;
    tx.batch_execute(row.get(0)).await?;
    Ok(())
}
