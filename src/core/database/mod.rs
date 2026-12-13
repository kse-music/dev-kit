use anyhow::Result;
use std::{
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

mod capabilities;
pub mod catalog;
mod config;
mod dameng;
pub mod data_transfer;
mod elasticsearch;
mod mongodb;
mod mysql;
mod nosql;
mod oracle;
mod password;
mod postgres;
mod query;
mod redis;
mod result;
mod server_catalog;
mod session;
mod sql_server;
mod sqlite;

pub use capabilities::{DatabaseSwitchMode, ExplainFormat, SqlTransferKind};
pub use config::{
    ConnectionConfig, ConnectionGroup, ConnectionProfile, ConnectionType, DriverKind,
    ElasticsearchConfig, MongoConfig, RedisConfig, RedisNode, RedisTopology, SavedDatabase,
    ServerConfig, SqliteConfig, TableColumnWidths,
};
pub use elasticsearch::is_simple_read_query as is_simple_elasticsearch_read_query;
pub(crate) use elasticsearch::validate_chat_request as validate_elasticsearch_chat_request;
pub use mongodb::script as mongo_script;
pub use mongodb::validate_mongo_document_edit;
pub use password::SavedPassword;
pub use query::{DatabaseSwitch, SqlDraft};
pub use redis::is_simple_read_query as is_simple_redis_read_query;
pub(crate) use redis::validate_chat_command as validate_redis_chat_command;
pub use redis::validate_redis_key_edit;
use result::QueryPreview;
pub use result::{Cell, Execution, ROW_LIMIT, ResultSet};
pub use session::Session;

const QUERY_TIMEOUT: Duration = Duration::from_secs(30);

type CancelAction = Arc<dyn Fn() -> Result<()> + Send + Sync>;
// Each provider owns its native session and interprets its command language.
// The UI and worker lifecycle do not depend on a particular SQL client library.
trait DatabaseDriver: Send {
    fn execute(&mut self, command: &str, cancel: &AtomicBool) -> Execution;
    fn execute_with_preview(
        &mut self,
        command: &str,
        cancel: &AtomicBool,
        _preview: &mut QueryPreview,
    ) -> Execution {
        self.execute(command, cancel)
    }
    fn explain(&mut self, _command: &str, _cancel: &AtomicBool) -> Execution {
        Execution {
            error: Some("当前驱动不支持解释查询".into()),
            ..Default::default()
        }
    }
    fn browse(&mut self, request: &catalog::BrowseRequest) -> Result<catalog::BrowseReply>;
    fn read_transfer(&mut self, _sql: &mut data_transfer::TableSql<'_>) -> Result<()> {
        anyhow::bail!("此驱动不支持表传输")
    }
    fn commit_open_table_transaction(
        &mut self,
        _table: &catalog::TableRef,
        _columns: &[String],
        _changes: &[catalog::edit::RowChange],
    ) -> catalog::edit::CommitOutcome {
        catalog::edit::rejected(anyhow::anyhow!("此驱动不支持表事务"))
    }
}

fn connect_driver(
    config: &ConnectionConfig,
    password: &str,
) -> Result<(Box<dyn DatabaseDriver>, String, CancelAction)> {
    match config {
        ConnectionConfig::Sqlite(config) => sqlite::connect(config),
        ConnectionConfig::Mysql { server: config, .. }
        | ConnectionConfig::Mariadb { server: config, .. } => mysql::connect(config, password),
        ConnectionConfig::Postgres { server, .. } | ConnectionConfig::Kingbase { server, .. } => {
            postgres::connect(server, password, config.connection_type())
        }
        ConnectionConfig::Dameng { server: config, .. } => dameng::connect(config, password),
        ConnectionConfig::SqlServer {
            server,
            trust_server_certificate,
            ..
        } => sql_server::connect(server, password, *trust_server_certificate),
        ConnectionConfig::Oracle { server: config, .. } => oracle::connect(config, password),
        ConnectionConfig::Mongodb(config) => mongodb::connect(config, password),
        ConnectionConfig::Redis(config) => redis::connect(config, password),
        ConnectionConfig::Elasticsearch(config) => elasticsearch::connect(config, password),
    }
}
