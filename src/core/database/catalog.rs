use super::{Cell, ConnectionConfig, DatabaseDriver, DriverKind, ResultSet, connect_driver};
use anyhow::{Context, Result, ensure};
use futures::channel::oneshot;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

mod chat_schema;
pub use chat_schema::ChatTable;
pub mod design;
pub mod edit;
mod table_change;
pub mod transaction;
pub mod transfer;
pub mod view_editor;
pub use super::elasticsearch::find::ElasticsearchFind;
pub use super::mongodb::catalog as mongo;
pub use super::mysql::catalog as mysql_catalog;
pub use super::sqlite::ObjectKind as SqliteObjectKind;
use edit::{CommitOutcome, EditMetadata, RowChange};
pub(super) use table_change::validate_name;
pub use table_change::{NewColumn, TableChange};
pub use transfer as postgres_transfer;

pub const TABLE_PAGE_SIZE: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ElasticsearchIndexRequest {
    Overview,
    Settings,
    Mapping,
    Statistics,
    AddAlias(String),
    Find { page: u64, find: ElasticsearchFind },
}

#[derive(Clone, Debug)]
pub struct ElasticsearchIndexOverview {
    pub health: std::result::Result<serde_json::Value, String>,
    pub aliases: std::result::Result<Vec<String>, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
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
            DriverKind::Mysql | DriverKind::Sqlite => &self.database,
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
    SqliteObjects(SqliteObjectKind),
    SqliteDump {
        table: Option<String>,
        path: std::path::PathBuf,
        data: bool,
    },
    SqliteDefinition {
        kind: SqliteObjectKind,
        name: String,
    },
    SqliteDesignTables {
        object: Option<(SqliteObjectKind, String)>,
    },
    SqliteFind {
        table: TableRef,
        page: u64,
        find: mysql_catalog::Find,
    },
    SqliteTransfer {
        table: TableRef,
        transfer: transfer::Transfer,
    },
    Mysql(mysql_catalog::Request),
    Databases,
    RedisDatabases {
        only: Option<String>,
    },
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
    PgFind {
        table: TableRef,
        page: u64,
        find: mysql_catalog::Find,
        view: bool,
    },
    PgViewDefinition {
        table: TableRef,
        materialized: bool,
    },
    DropView {
        table: TableRef,
        materialized: bool,
    },
    CreateSqlView {
        table: TableRef,
        view: view_editor::SqlView,
        replace: bool,
    },
    PreviewSqlView {
        table: TableRef,
        view: view_editor::SqlView,
        explain: bool,
    },
    PgFunction {
        database: String,
        signature: String,
    },
    PgRoutineCall {
        database: String,
        signature: String,
    },
    PgDropFunction {
        database: String,
        signature: String,
    },
    PgChange {
        // None runs database DDL on the configured database. Some runs schema DDL in that database.
        database: Option<String>,
        change: PgCatalogChange,
    },
    PgDump {
        table: TableRef,
        path: std::path::PathBuf,
        data: bool,
    },
    PgTransfer {
        table: TableRef,
        transfer: transfer::Transfer,
    },
    MysqlTransfer {
        table: TableRef,
        transfer: transfer::Transfer,
    },
    Tables {
        database: String,
        schema: Option<String>,
    },
    ChatSchema {
        database: String,
    },
    Data {
        table: TableRef,
        page: u64,
    },
    Structure {
        table: TableRef,
    },
    ElasticsearchIndex {
        table: TableRef,
        request: ElasticsearchIndexRequest,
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
            Self::Databases
            | Self::RedisDatabases { .. }
            | Self::Mysql(_)
            | Self::SqliteObjects(_)
            | Self::SqliteDefinition { .. }
            | Self::SqliteDesignTables { .. }
            | Self::SqliteDump { .. } => None,
            Self::SqliteFind { table, .. } | Self::SqliteTransfer { table, .. } => {
                Some(&table.database)
            }
            Self::PgChange { database, .. } => database.as_deref(),
            Self::Schemas { database }
            | Self::Tables { database, .. }
            | Self::ChatSchema { database }
            | Self::PgObjects { database, .. }
            | Self::PgFunction { database, .. }
            | Self::PgRoutineCall { database, .. }
            | Self::PgDropFunction { database, .. }
            | Self::SqlObjects { database, .. } => Some(database),
            Self::Data { table, .. }
            | Self::Structure { table }
            | Self::ElasticsearchIndex { table, .. }
            | Self::ColumnNames { table }
            | Self::Design { table }
            | Self::Commit { table, .. }
            | Self::MongoFind { table, .. }
            | Self::RedisScan { table, .. }
            | Self::PgRelation { table, .. }
            | Self::PgFind { table, .. }
            | Self::PgViewDefinition { table, .. }
            | Self::DropView { table, .. }
            | Self::CreateSqlView { table, .. }
            | Self::PreviewSqlView { table, .. }
            | Self::PgDump { table, .. }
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
    pub(super) fn from_rows(
        database: &str,
        schema: Option<&str>,
        data: ResultSet,
    ) -> Result<Vec<Self>> {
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
            Self::Sqlite => &["名称", "有索引", "有触发器", "根页面"],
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
    ElasticsearchIndexOverview(ElasticsearchIndexOverview),
    ElasticsearchIndexJson(serde_json::Value),
    ElasticsearchAliasAdded,
    ViewPreview(ResultSet),
    MongoViewDefinition {
        source: String,
        pipeline: String,
    },
    MongoCollectionDesign {
        preimages_supported: bool,
        options: std::result::Result<serde_json::Value, String>,
        structure: std::result::Result<(ResultSet, ResultSet), String>,
    },
    MongoCollectionIndexFailed(String),
    MysqlViews(Vec<(String, String)>),
    MysqlRoutines(Vec<(String, bool, String, String, String)>),
    Names(Vec<String>),
    RedisDatabases(Vec<(String, Option<u64>)>),
    Tables(Vec<CatalogEntry>),
    ChatSchema(Vec<ChatTable>),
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
    SqliteDesign {
        catalog: Box<design::DesignCatalog>,
        columns: ResultSet,
        indexes: ResultSet,
        writable: bool,
    },
    Commit(CommitOutcome),
    TableChanged,
    Definition(String),
    PgImported(u64),
    PgExported,
    MysqlImported(u64),
    MysqlExported,
    SqliteExported,
    SqliteImported(u64),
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
                    let target = if config.kind() == DriverKind::Postgres
                        || (config.kind() == DriverKind::Mysql
                            && matches!(
                                &job.request,
                                BrowseRequest::CreateSqlView { .. }
                                    | BrowseRequest::PreviewSqlView { .. }
                            )) {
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
                            if let ConnectionConfig::Postgres(server)
                            | ConnectionConfig::Mysql(server) = &mut selected
                            {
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
                                            | BrowseRequest::CreateSqlView { .. }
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
                                | BrowseRequest::SqliteTransfer { .. }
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

pub(super) fn data_page(
    driver: &mut dyn DatabaseDriver,
    kind: DriverKind,
    table: &TableRef,
    page: u64,
    editing: EditMetadata,
) -> Result<BrowseReply> {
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
    let sql = format!("SELECT * FROM {}{order}", table.qualified_name(kind)?);
    select_page(driver, &sql, page, editing)
}

pub(super) fn select_page(
    driver: &mut dyn DatabaseDriver,
    sql: &str,
    page: u64,
    editing: EditMetadata,
) -> Result<BrowseReply> {
    let offset = page
        .checked_mul(TABLE_PAGE_SIZE as u64)
        .context("分页位置超出范围")?;
    let sql = format!("{sql} LIMIT {} OFFSET {offset}", TABLE_PAGE_SIZE + 1);
    let mut execution = driver.execute(&sql, &AtomicBool::new(false));
    if let Some(error) = execution.error {
        anyhow::bail!("{error}");
    }
    let result = execution.results.pop().context("表数据查询未返回结果集")?;
    Ok(finish_data_page(result, page, editing))
}

pub(super) fn finish_data_page(
    mut result: ResultSet,
    page: u64,
    mut editing: EditMetadata,
) -> BrowseReply {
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
