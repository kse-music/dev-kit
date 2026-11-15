use super::*;

#[path = "catalog_edit.rs"]
pub mod edit;
use edit::{CommitOutcome, EditMetadata, RowChange};

pub const TABLE_PAGE_SIZE: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TableRef {
    pub database: String,
    pub schema: Option<String>,
    pub name: String,
}
impl TableRef {
    pub fn label(&self) -> String {
        match &self.schema {
            Some(schema) => format!("{} / {schema} / {}", self.database, self.name),
            None => format!("{} / {}", self.database, self.name),
        }
    }
    pub fn qualified_name(&self, kind: DriverKind) -> Result<String> {
        let namespace = match kind {
            DriverKind::Mysql => &self.database,
            DriverKind::Postgres => self
                .schema
                .as_ref()
                .context("PostgreSQL 表必须指定 schema")?,
            _ => anyhow::bail!("该驱动不使用 SQL 表名"),
        };
        Ok(format!(
            "{}.{}",
            quote_identifier(kind, namespace),
            quote_identifier(kind, &self.name)
        ))
    }
}
fn quote_identifier(kind: DriverKind, name: &str) -> String {
    match kind {
        DriverKind::Mysql => format!("`{}`", name.replace('`', "``")),
        _ => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BrowseRequest {
    Databases,
    Schemas {
        database: String,
    },
    Tables {
        database: String,
        schema: Option<String>,
    },
    Data {
        table: TableRef,
        page: u64,
    },
    Structure {
        table: TableRef,
    },
    Commit {
        table: TableRef,
        columns: Vec<String>,
        changes: Vec<RowChange>,
    },
}
impl BrowseRequest {
    fn database(&self) -> Option<&str> {
        match self {
            Self::Databases => None,
            Self::Schemas { database } | Self::Tables { database, .. } => Some(database),
            Self::Data { table, .. } | Self::Structure { table } | Self::Commit { table, .. } => {
                Some(&table.database)
            }
        }
    }
}
#[derive(Clone, Debug)]
pub enum BrowseReply {
    Names(Vec<String>),
    Tables(Vec<TableRef>),
    Data {
        result: ResultSet,
        page: u64,
        has_more: bool,
        editing: EditMetadata,
    },
    Structure {
        columns: ResultSet,
        indexes: ResultSet,
    },
    Commit(CommitOutcome),
}

struct BrowseJob {
    request: BrowseRequest,
    response: oneshot::Sender<Result<BrowseReply>>,
}
// Browsing and staged commits use their own session. Database changes reconnect only
// this session, leaving the user's SQL session and transaction untouched.
pub struct Browser {
    sender: mpsc::Sender<BrowseJob>,
    stopped: Arc<AtomicBool>,
}
impl Browser {
    pub fn new(config: ConnectionConfig, password: String) -> Result<Self> {
        let (sender, receiver) = mpsc::channel::<BrowseJob>();
        let stopped = Arc::new(AtomicBool::new(false));
        let shutdown = stopped.clone();
        std::thread::Builder::new()
            .name("devkit-database-browser".into())
            .spawn(move || {
                let mut connection: Option<(String, Box<dyn DatabaseDriver>)> = None;
                for job in receiver {
                    if shutdown.load(Ordering::Relaxed) {
                        break;
                    }
                    if job.response.is_canceled() {
                        continue;
                    }
                    let target = if config.kind() == DriverKind::Postgres {
                        job.request
                            .database()
                            .unwrap_or(&config.database())
                            .to_string()
                    } else {
                        config.database()
                    };
                    let result = (|| {
                        if connection
                            .as_ref()
                            .is_none_or(|(database, _)| database != &target)
                        {
                            let mut selected = config.clone();
                            if let ConnectionConfig::Postgres(server) = &mut selected {
                                server.database = target.clone();
                            }
                            let (driver, _, _) = connect_driver(&selected, &password)?;
                            connection = Some((target.clone(), driver));
                        }
                        connection.as_mut().unwrap().1.browse(&job.request)
                    })();
                    if result.is_err() || matches!(job.request, BrowseRequest::Commit { .. }) {
                        connection = None;
                    }
                    let _ = job.response.send(result);
                }
            })
            .context("无法启动数据库浏览线程")?;
        Ok(Self { sender, stopped })
    }
    pub fn load(&self, request: BrowseRequest) -> Result<oneshot::Receiver<Result<BrowseReply>>> {
        let (response, receiver) = oneshot::channel();
        self.sender
            .send(BrowseJob { request, response })
            .map_err(|_| anyhow::anyhow!("数据库浏览会话已关闭，请重新连接"))?;
        Ok(receiver)
    }
}
impl Drop for Browser {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
}

fn data_page(
    driver: &mut dyn DatabaseDriver,
    kind: DriverKind,
    table: &TableRef,
    page: u64,
    editing: EditMetadata,
) -> Result<BrowseReply> {
    let offset = page
        .checked_mul(TABLE_PAGE_SIZE as u64)
        .context("分页位置超出范围")?;
    let order = if editing.primary_key.is_empty() {
        String::new()
    } else {
        format!(
            " ORDER BY {}",
            editing
                .primary_key
                .iter()
                .map(|&index| quote_identifier(kind, &editing.columns[index].name))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let sql = format!(
        "SELECT * FROM {}{order} LIMIT {} OFFSET {offset}",
        table.qualified_name(kind)?,
        TABLE_PAGE_SIZE + 1
    );
    let mut execution = driver.execute(&sql, &AtomicBool::new(false));
    if let Some(error) = execution.error {
        anyhow::bail!("{error}");
    }
    let mut result = execution.results.pop().context("表数据查询未返回结果集")?;
    let has_more = result.rows.len() > TABLE_PAGE_SIZE;
    result.rows.truncate(TABLE_PAGE_SIZE);
    result.row_count = result.rows.len() as u64;
    Ok(BrowseReply::Data {
        result,
        page,
        has_more,
        editing,
    })
}

impl MysqlDriver {
    fn metadata(&mut self, sql: &str, params: mysql::Params) -> Result<ResultSet> {
        let mut query = self.0.exec_iter(sql, params)?;
        let columns = query.columns().as_ref().to_vec();
        let mut rows = Vec::new();
        for row in &mut query {
            rows.push(
                row?.unwrap()
                    .into_iter()
                    .zip(&columns)
                    .map(|(value, column)| mysql_cell(value, column))
                    .collect(),
            );
        }
        Ok(ResultSet {
            columns: columns
                .iter()
                .map(|column| column.name_str().into_owned())
                .collect(),
            row_count: rows.len() as u64,
            rows,
            ..Default::default()
        })
    }
    pub(super) fn browse_request(&mut self, request: &BrowseRequest) -> Result<BrowseReply> {
        match request {
            BrowseRequest::Databases => Ok(BrowseReply::Names(self.0.query("SHOW DATABASES")?)),
            BrowseRequest::Schemas { .. } => anyhow::bail!("MySQL 数据库下直接展示表"),
            BrowseRequest::Tables { database, .. } => {
                let names: Vec<String> = self.0.exec("SELECT TABLE_NAME FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_TYPE = 'BASE TABLE' ORDER BY TABLE_NAME", (database,))?;
                Ok(BrowseReply::Tables(
                    names
                        .into_iter()
                        .map(|name| TableRef {
                            database: database.clone(),
                            schema: None,
                            name,
                        })
                        .collect(),
                ))
            }
            BrowseRequest::Data { table, page } => {
                let editing = self.edit_metadata(table)?;
                data_page(self, DriverKind::Mysql, table, *page, editing)
            }
            BrowseRequest::Commit {
                table,
                columns,
                changes,
            } => Ok(BrowseReply::Commit(
                self.commit_edits(table, columns, changes),
            )),
            BrowseRequest::Structure { table } => {
                let columns = self.metadata("SELECT COLUMN_NAME AS `字段`, COLUMN_TYPE AS `类型`, IS_NULLABLE AS `允许NULL`, COLUMN_KEY AS `键`, COLUMN_DEFAULT AS `默认值`, EXTRA AS `扩展`, COLUMN_COMMENT AS `注释` FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION", (&table.database, &table.name).into())?;
                ensure!(!columns.rows.is_empty(), "表不存在或无权读取其结构");
                let indexes = self.metadata("SELECT INDEX_NAME AS `索引`, CASE NON_UNIQUE WHEN 0 THEN '是' ELSE '否' END AS `唯一`, SEQ_IN_INDEX AS `列顺序`, COLUMN_NAME AS `字段`, INDEX_TYPE AS `类型`, INDEX_COMMENT AS `注释` FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY INDEX_NAME, SEQ_IN_INDEX", (&table.database, &table.name).into())?;
                Ok(BrowseReply::Structure { columns, indexes })
            }
        }
    }
}
impl PostgresDriver {
    fn metadata(
        &mut self,
        sql: &str,
        params: &[&(dyn tokio_postgres::types::ToSql + Sync)],
    ) -> Result<ResultSet> {
        let rows = self
            .runtime
            .block_on(async {
                tokio::time::timeout(QUERY_TIMEOUT, self.client.query(sql, params)).await
            })
            .context("读取 PostgreSQL 目录超时")??;
        // Prepared statements retain the column names even for an empty result.
        let columns = if let Some(row) = rows.first() {
            row.columns()
                .iter()
                .map(|column| column.name().to_string())
                .collect()
        } else {
            let statement = self
                .runtime
                .block_on(async {
                    tokio::time::timeout(QUERY_TIMEOUT, self.client.prepare(sql)).await
                })
                .context("读取 PostgreSQL 列信息超时")??;
            statement
                .columns()
                .iter()
                .map(|column| column.name().to_string())
                .collect()
        };
        let values = rows
            .into_iter()
            .map(|row| {
                (0..row.len())
                    .map(|index| {
                        Ok(row
                            .try_get::<_, Option<String>>(index)?
                            .map(Cell::Text)
                            .unwrap_or(Cell::Null))
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(ResultSet {
            columns,
            row_count: values.len() as u64,
            rows: values,
            ..Default::default()
        })
    }
    fn names(
        &mut self,
        sql: &str,
        params: &[&(dyn tokio_postgres::types::ToSql + Sync)],
    ) -> Result<Vec<String>> {
        let data = self.metadata(sql, params)?;
        data.rows
            .into_iter()
            .map(|row| match row.into_iter().next() {
                Some(Cell::Text(value)) => Ok(value),
                _ => anyhow::bail!("数据库目录返回了无效名称"),
            })
            .collect()
    }
    pub(super) fn browse_request(&mut self, request: &BrowseRequest) -> Result<BrowseReply> {
        match request {
            BrowseRequest::Databases => Ok(BrowseReply::Names(self.names("SELECT datname FROM pg_catalog.pg_database WHERE datallowconn AND NOT datistemplate AND has_database_privilege(oid, 'CONNECT') ORDER BY datname", &[])?)),
            BrowseRequest::Schemas { .. } => Ok(BrowseReply::Names(self.names("SELECT nspname FROM pg_catalog.pg_namespace WHERE left(nspname, 3) <> 'pg_' AND nspname <> 'information_schema' AND has_schema_privilege(oid, 'USAGE') ORDER BY nspname", &[])?)),
            BrowseRequest::Tables { database, schema } => {
                let schema = schema.as_ref().context("请选择 PostgreSQL schema")?;
                let names = self.names("SELECT c.relname FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relkind IN ('r','p') ORDER BY c.relname", &[schema])?;
                Ok(BrowseReply::Tables(names.into_iter().map(|name| TableRef { database: database.clone(), schema: Some(schema.clone()), name }).collect()))
            }
            BrowseRequest::Data { table, page } => {
                let editing = self.edit_metadata(table)?;
                data_page(self, DriverKind::Postgres, table, *page, editing)
            }
            BrowseRequest::Commit { table, columns, changes } => Ok(BrowseReply::Commit(self.commit_edits(table, columns, changes))),
            BrowseRequest::Structure { table } => {
                let schema = table.schema.as_ref().context("请选择 PostgreSQL schema")?;
                let columns = self.metadata("SELECT a.attname AS \"字段\", pg_catalog.format_type(a.atttypid, a.atttypmod) AS \"类型\", CASE WHEN a.attnotnull THEN 'NO' ELSE 'YES' END AS \"允许NULL\", CASE WHEN EXISTS (SELECT 1 FROM pg_catalog.pg_index i CROSS JOIN LATERAL unnest(i.indkey) WITH ORDINALITY k(attnum, pos) WHERE i.indrelid = c.oid AND i.indisprimary AND k.pos <= i.indnkeyatts AND a.attnum = k.attnum) THEN 'PRI' ELSE '' END AS \"键\", pg_catalog.pg_get_expr(d.adbin, d.adrelid) AS \"默认值\", CASE a.attidentity WHEN 'a' THEN 'GENERATED ALWAYS' WHEN 'd' THEN 'GENERATED BY DEFAULT' ELSE '' END AS \"扩展\", pg_catalog.col_description(c.oid, a.attnum) AS \"注释\" FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c ON c.oid = a.attrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid = c.oid AND d.adnum = a.attnum WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum", &[schema, &table.name])?;
                ensure!(!columns.rows.is_empty(), "表不存在或无权读取其结构");
                let indexes = self.metadata("SELECT ix.relname AS \"索引\", CASE WHEN i.indisunique THEN '是' ELSE '否' END AS \"唯一\", CASE WHEN i.indisprimary THEN '是' ELSE '否' END AS \"主键\", pg_catalog.pg_get_indexdef(i.indexrelid) AS \"定义\" FROM pg_catalog.pg_index i JOIN pg_catalog.pg_class c ON c.oid = i.indrelid JOIN pg_catalog.pg_class ix ON ix.oid = i.indexrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relname = $2 ORDER BY ix.relname", &[schema, &table.name])?;
                Ok(BrowseReply::Structure { columns, indexes })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table_identifiers_are_quoted_without_changing_their_names() {
        let table = TableRef {
            database: "库`名".into(),
            schema: Some("schema\"name".into()),
            name: "表`\"名; SELECT 1".into(),
        };
        assert_eq!(
            table.qualified_name(DriverKind::Mysql).unwrap(),
            "`库``名`.`表``\"名; SELECT 1`"
        );
        assert_eq!(
            table.qualified_name(DriverKind::Postgres).unwrap(),
            "\"schema\"\"name\".\"表`\"\"名; SELECT 1\""
        );
    }
}
