use super::*;

#[path = "table_design.rs"]
pub mod design;
#[path = "catalog_edit.rs"]
pub mod edit;
#[path = "mongo_catalog.rs"]
pub mod mongo;
#[path = "mysql_catalog.rs"]
pub mod mysql_catalog;
#[path = "mysql_transfer.rs"]
mod mysql_transfer;
#[path = "postgres_transfer.rs"]
pub mod postgres_transfer;
#[path = "table_change.rs"]
mod table_change;
use edit::{CommitOutcome, EditMetadata, RowChange};
pub use table_change::{NewColumn, TableChange};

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
pub fn quote_identifier(kind: DriverKind, name: &str) -> String {
    match kind {
        DriverKind::Mysql => format!("`{}`", name.replace('`', "``")),
        _ => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SqlObjectKind {
    View,
    Function,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PgObjectKind {
    View,
    MaterializedView,
    Function,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PgCatalogChange {
    Create { name: String },
    Rename { name: String, new_name: String },
    Drop { name: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BrowseRequest {
    Mysql(mysql_catalog::Request),
    Databases,
    Schemas {
        database: String,
    },
    SqlObjects {
        database: String,
        kind: SqlObjectKind,
    },
    PgObjects {
        database: String,
        schema: String,
        kind: PgObjectKind,
    },
    PgRelation {
        table: TableRef,
        page: u64,
    },
    PgFunction {
        database: String,
        signature: String,
    },
    PgChange {
        // None runs database DDL on the configured database. Some runs schema DDL in that database.
        database: Option<String>,
        change: PgCatalogChange,
    },
    PgTransfer {
        table: TableRef,
        transfer: postgres_transfer::Transfer,
    },
    MysqlTransfer {
        table: TableRef,
        transfer: postgres_transfer::Transfer,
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
    ColumnNames {
        table: TableRef,
    },
    Design {
        table: TableRef,
    },
    ChangeTable {
        table: TableRef,
        change: TableChange,
    },
    MongoFind {
        table: TableRef,
        page: u64,
        find: mongo::Find,
    },
    RedisScan {
        table: TableRef,
        page: u64,
        pattern: String,
        kind: Option<String>,
    },
    Mongo(mongo::Operation),
    Commit {
        table: TableRef,
        columns: Vec<String>,
        changes: Vec<RowChange>,
    },
}
impl BrowseRequest {
    pub(super) fn database(&self) -> Option<&str> {
        match self {
            Self::Databases | Self::Mysql(_) => None,
            Self::PgChange { database, .. } => database.as_deref(),
            Self::Schemas { database }
            | Self::Tables { database, .. }
            | Self::PgObjects { database, .. }
            | Self::PgFunction { database, .. }
            | Self::SqlObjects { database, .. } => Some(database),
            Self::Data { table, .. }
            | Self::Structure { table }
            | Self::ColumnNames { table }
            | Self::Design { table }
            | Self::Commit { table, .. }
            | Self::MongoFind { table, .. }
            | Self::RedisScan { table, .. }
            | Self::PgRelation { table, .. }
            | Self::PgTransfer { table, .. }
            | Self::MysqlTransfer { table, .. }
            | Self::ChangeTable { table, .. } => Some(&table.database),
            Self::Mongo(operation) => Some(operation.database()),
        }
    }
}
#[derive(Clone, Debug)]
pub struct CatalogEntry {
    pub table: TableRef,
    /// Values following the name, in the order defined by `object_columns`.
    pub details: Vec<String>,
}
impl CatalogEntry {
    pub(super) fn new(
        database: &str,
        schema: Option<&str>,
        name: String,
        details: Vec<String>,
    ) -> Self {
        Self {
            table: TableRef {
                database: database.into(),
                schema: schema.map(str::to_owned),
                name,
            },
            details,
        }
    }
    fn from_rows(database: &str, schema: Option<&str>, data: ResultSet) -> Result<Vec<Self>> {
        data.rows
            .into_iter()
            .map(|row| {
                let mut cells = row.into_iter();
                let Some(Cell::Text(name)) = cells.next() else {
                    anyhow::bail!("数据库目录返回了无效名称")
                };
                let details = cells
                    .map(|cell| {
                        if matches!(cell, Cell::Null) {
                            String::new()
                        } else {
                            cell.text()
                        }
                    })
                    .collect();
                Ok(Self::new(database, schema, name, details))
            })
            .collect()
    }
}
impl DriverKind {
    pub fn object_columns(self) -> &'static [&'static str] {
        match self {
            Self::Mysql => &["名称", "行", "数据长度", "引擎", "修改日期", "注释"],
            Self::Postgres => &["名称", "模式", "类型", "注释"],
            Self::Mongodb => &[
                "名称",
                "类型",
                "文档数",
                "封顶",
                "数据大小",
                "存储大小",
                "索引数",
                "索引大小",
            ],
            Self::Redis => &["名称", "数据库"],
            Self::Elasticsearch => &["名称", "健康状态", "文档数", "存储大小"],
        }
    }
}
#[derive(Clone, Debug)]
pub enum BrowseReply {
    MysqlRoutines(Vec<(String, bool)>),
    Names(Vec<String>),
    Tables(Vec<CatalogEntry>),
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
    TableChanged,
    Definition(String),
    PgImported(u64),
    PgExported,
    MysqlImported(u64),
    MysqlExported,
    MongoTransferred(u64),
    Design(Box<design::DesignCatalog>),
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
                        if let BrowseRequest::Mysql(mysql_catalog::Request::DropDatabase(name)) =
                            &job.request
                        {
                            ensure!(
                                !name.eq_ignore_ascii_case(&config.database()),
                                "连接的默认数据库受保护"
                            );
                        }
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
                        connection
                            .as_mut()
                            .unwrap()
                            .1
                            .browse(&job.request)
                            .map_err(|error| {
                                let lost = error
                                    .downcast_ref::<mysql::Error>()
                                    .is_some_and(mysql::Error::is_connectivity_error)
                                    || error
                                        .downcast_ref::<tokio_postgres::Error>()
                                        .is_some_and(|e| e.is_closed());
                                if lost
                                    && matches!(
                                        job.request,
                                        BrowseRequest::ChangeTable { .. }
                                            | BrowseRequest::PgChange { .. }
                                            | BrowseRequest::Mysql(
                                                mysql_catalog::Request::SaveDatabase { .. }
                                                    | mysql_catalog::Request::DropDatabase(_)
                                            )
                                    )
                                {
                                    error.context("连接中断，表操作结果未确认，请刷新目录核对")
                                } else {
                                    error
                                }
                            })
                    })();
                    if result.is_err()
                        || matches!(
                            job.request,
                            BrowseRequest::Commit { .. }
                                | BrowseRequest::ChangeTable { .. }
                                | BrowseRequest::PgChange { .. }
                                | BrowseRequest::PgTransfer { .. }
                                | BrowseRequest::MysqlTransfer { .. }
                        )
                    {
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
    let result = execution.results.pop().context("表数据查询未返回结果集")?;
    Ok(finish_data_page(result, page, editing))
}

fn finish_data_page(mut result: ResultSet, page: u64, mut editing: EditMetadata) -> BrowseReply {
    let has_more = result.rows.len() > TABLE_PAGE_SIZE;
    result.rows.truncate(TABLE_PAGE_SIZE);
    result.row_count = result.rows.len() as u64;
    if editing.columns.is_empty() && editing.read_only_reason.is_some() {
        editing.columns = result
            .columns
            .iter()
            .map(|name| edit::EditColumn {
                name: name.clone(),
                generated: false,
                binary: false,
                json_type: None,
            })
            .collect();
    }
    BrowseReply::Data {
        result,
        page,
        has_more,
        editing,
    }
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
            BrowseRequest::Mysql(request) => self.mysql_catalog(request),
            BrowseRequest::MysqlTransfer { table, transfer } => self.transfer_table(table, transfer),
            BrowseRequest::PgTransfer { .. } => anyhow::bail!("此操作仅支持 PostgreSQL"),
            BrowseRequest::Design { table } => {
                Ok(BrowseReply::Design(Box::new(self.table_design(table)?)))
            }
            BrowseRequest::Databases => Ok(BrowseReply::Names(self.0.query("SHOW DATABASES")?)),
            BrowseRequest::ColumnNames { table } => Ok(BrowseReply::Names(self.0.exec(
                "SELECT COLUMN_NAME FROM information_schema.COLUMNS WHERE TABLE_SCHEMA=? AND TABLE_NAME=? ORDER BY ORDINAL_POSITION",
                (&table.database, &table.name),
            )?)),
            BrowseRequest::ChangeTable { table, change } => self.change_table(table, change),
            BrowseRequest::Mongo(_) | BrowseRequest::MongoFind { .. } => anyhow::bail!("此操作仅支持 MongoDB"),
            BrowseRequest::RedisScan { .. } => anyhow::bail!("此操作仅支持 Redis"),
            BrowseRequest::PgObjects { .. } | BrowseRequest::PgRelation { .. } | BrowseRequest::PgFunction { .. } | BrowseRequest::PgChange { .. } => anyhow::bail!("此操作仅支持 PostgreSQL"),
            BrowseRequest::Schemas { .. } => anyhow::bail!("MySQL 数据库下直接展示表"),
            BrowseRequest::SqlObjects { database, kind } => {
                let sql = match kind {
                    SqlObjectKind::View => {
                        "SELECT TABLE_NAME FROM information_schema.VIEWS WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME"
                    }
                    SqlObjectKind::Function => {
                        "SELECT ROUTINE_NAME FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = ? AND ROUTINE_TYPE = 'FUNCTION' ORDER BY ROUTINE_NAME"
                    }
                };
                Ok(BrowseReply::Names(self.0.exec(sql, (database,))?))
            }
            BrowseRequest::Tables { database, .. } => {
                let rows = self.metadata(
                    "SELECT TABLE_NAME, TABLE_ROWS, CONCAT(DATA_LENGTH, ' B'), ENGINE, CAST(UPDATE_TIME AS CHAR), TABLE_COMMENT FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_TYPE = 'BASE TABLE' ORDER BY TABLE_NAME",
                    (database,).into(),
                )?;
                Ok(BrowseReply::Tables(CatalogEntry::from_rows(
                    database, None, rows,
                )?))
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
            BrowseRequest::Mysql(_) => anyhow::bail!("此操作仅支持 MySQL"),
            BrowseRequest::PgTransfer { table, transfer } => self.transfer_table(table, transfer),
            BrowseRequest::MysqlTransfer { .. } => anyhow::bail!("此操作仅支持 MySQL"),
            BrowseRequest::Design { table } => Ok(BrowseReply::Design(Box::new(self.table_design(table)?))),
            BrowseRequest::ColumnNames { table } => {
                let schema = table.schema.as_ref().context("请选择 PostgreSQL schema")?;
                Ok(BrowseReply::Names(self.names(
                    "SELECT a.attname::text FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c ON c.oid=a.attrelid
                     JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname=$1 AND c.relname=$2
                     AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum", &[schema, &table.name])?))
            }
            BrowseRequest::Databases => Ok(BrowseReply::Names(self.names("SELECT datname FROM pg_catalog.pg_database WHERE datallowconn AND NOT datistemplate AND has_database_privilege(oid, 'CONNECT') ORDER BY datname", &[])?)),
            BrowseRequest::ChangeTable { table, change } => self.change_table(table, change),
            BrowseRequest::Mongo(_) | BrowseRequest::MongoFind { .. } => anyhow::bail!("此操作仅支持 MongoDB"),
            BrowseRequest::RedisScan { .. } => anyhow::bail!("此操作仅支持 Redis"),
            BrowseRequest::Schemas { .. } => Ok(BrowseReply::Names(self.names("SELECT nspname FROM pg_catalog.pg_namespace WHERE left(nspname, 3) <> 'pg_' AND nspname <> 'information_schema' AND has_schema_privilege(oid, 'USAGE') ORDER BY nspname", &[])?)),
            BrowseRequest::PgObjects { database, schema, kind } => {
                if *kind == PgObjectKind::Function {
                    return Ok(BrowseReply::Names(self.names(
                        "SELECT pg_catalog.format('%I.%I(%s)', n.nspname, p.proname,
                            pg_catalog.oidvectortypes(p.proargtypes))
                         FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace
                         WHERE n.nspname = $1 AND p.prokind IN ('f','w') AND has_function_privilege(p.oid, 'EXECUTE') ORDER BY 1",
                        &[schema],
                    )?));
                }
                let kind = if *kind == PgObjectKind::View { "v" } else { "m" };
                let names = self.names(
                    "SELECT c.relname::text FROM pg_catalog.pg_class c
                     JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
                     WHERE n.nspname = $1 AND c.relkind::text = $2 AND has_table_privilege(c.oid, 'SELECT') ORDER BY 1",
                    &[schema, &kind],
                )?;
                Ok(BrowseReply::Tables(names.into_iter().map(|name| CatalogEntry::new(database, Some(schema), name, vec![])).collect()))
            }
            BrowseRequest::PgRelation { table, page } => {
                let editing = EditMetadata {
                    read_only_reason: Some("PostgreSQL 视图为只读".into()),
                    ..EditMetadata::default()
                };
                data_page(self, DriverKind::Postgres, table, *page, editing)
            }
            BrowseRequest::PgFunction { signature, .. } => {
                let mut definitions = self.names(
                    "SELECT pg_catalog.pg_get_functiondef(p.oid) FROM pg_catalog.pg_proc p
                     WHERE p.oid = pg_catalog.to_regprocedure($1) AND p.prokind IN ('f','w')
                     AND has_function_privilege(p.oid, 'EXECUTE')",
                    &[signature],
                )?;
                Ok(BrowseReply::Definition(definitions.pop().context("找不到函数或没有查看权限")?))
            }
            BrowseRequest::PgChange { database, change } => {
                let target = if database.is_some() { "SCHEMA" } else { "DATABASE" };
                let identifier = |name: &str| -> Result<String> {
                    ensure!(!name.trim().is_empty() && !name.contains('\0'), "请输入有效的 PostgreSQL 对象名称");
                    Ok(quote_identifier(DriverKind::Postgres, name))
                };
                let new_identifier = |name: &str| -> Result<String> {
                    ensure!(name.len() <= 63, "PostgreSQL 名称最多 63 个 UTF-8 字节");
                    identifier(name)
                };
                let sql = match change {
                    PgCatalogChange::Create { name } => format!("CREATE {target} {}", new_identifier(name)?),
                    PgCatalogChange::Rename { name, new_name } => format!("ALTER {target} {} RENAME TO {}", identifier(name)?, new_identifier(new_name)?),
                    PgCatalogChange::Drop { name } => format!("DROP {target} {}", identifier(name)?),
                };
                self.runtime.block_on(async {
                    tokio::time::timeout(QUERY_TIMEOUT, self.client.batch_execute(&sql)).await
                }).context("PostgreSQL 操作超时，执行结果未确认，请刷新目录核对")?
                    .map_err(|error| {
                        if let Some(db_error) = error.as_db_error() {
                            let message = format!("{}（SQLSTATE {}）", db_error.message(), db_error.code().code());
                            anyhow::Error::new(error).context(message)
                        } else {
                            anyhow::Error::new(error)
                        }
                    })?;
                Ok(BrowseReply::TableChanged)
            }
            BrowseRequest::SqlObjects { kind, .. } => {
                let sql = match kind {
                    SqlObjectKind::View => "SELECT format('%I.%I', n.nspname, c.relname) FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind IN ('v','m') AND left(n.nspname, 3) <> 'pg_' AND n.nspname <> 'information_schema' AND has_schema_privilege(n.oid, 'USAGE') AND has_table_privilege(c.oid, 'SELECT') ORDER BY 1",
                    SqlObjectKind::Function => "SELECT format('%I.%I(%s)', n.nspname, p.proname, pg_catalog.pg_get_function_identity_arguments(p.oid)) FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace WHERE p.prokind IN ('f','w') AND left(n.nspname, 3) <> 'pg_' AND n.nspname <> 'information_schema' AND has_schema_privilege(n.oid, 'USAGE') AND has_function_privilege(p.oid, 'EXECUTE') ORDER BY 1",
                };
                Ok(BrowseReply::Names(self.names(sql, &[])?))
            }
            BrowseRequest::Tables { database, schema } => {
                let schema = schema.as_ref().context("请选择 PostgreSQL schema")?;
                let rows = self.metadata("SELECT c.relname::text, n.nspname::text, CASE c.relkind WHEN 'p' THEN '分区表' ELSE '表' END, pg_catalog.obj_description(c.oid, 'pg_class') FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relkind IN ('r','p') ORDER BY c.relname", &[schema])?;
                Ok(BrowseReply::Tables(CatalogEntry::from_rows(database, Some(schema), rows)?))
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
