use anyhow::Result;
use std::{
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

pub mod catalog;
mod config;
mod elasticsearch;
mod mongodb;
mod mysql;
mod nosql;
mod password;
mod postgres;
mod redis;
mod result;
mod session;
mod sqlite;

pub use config::{
    ConnectionConfig, ConnectionGroup, ConnectionProfile, DriverKind, ElasticsearchConfig,
    MongoConfig, RedisConfig, RedisNode, RedisTopology, SavedDatabase, ServerConfig, SqlDraft,
    SqliteConfig,
};
pub use password::ProtectedPassword;
pub use result::{Cell, Execution, ROW_LIMIT, ResultSet};
pub use session::Session;

const QUERY_TIMEOUT: Duration = Duration::from_secs(30);

type CancelAction = Arc<dyn Fn() -> Result<()> + Send + Sync>;
// Each provider owns its native session and interprets its command language.
// The UI and worker lifecycle do not depend on a particular SQL client library.
trait DatabaseDriver: Send {
    fn execute(&mut self, command: &str, cancel: &AtomicBool) -> Execution;
    fn browse(&mut self, request: &catalog::BrowseRequest) -> Result<catalog::BrowseReply>;
}

fn connect_driver(
    config: &ConnectionConfig,
    password: &str,
) -> Result<(Box<dyn DatabaseDriver>, String, CancelAction)> {
    match config {
        ConnectionConfig::Sqlite(config) => sqlite::connect(config),
        ConnectionConfig::Mysql(config) => mysql::connect(config, password),
        ConnectionConfig::Postgres(config) => postgres::connect(config, password),
        ConnectionConfig::Mongodb(config) => mongodb::connect(config, password),
        ConnectionConfig::Redis(config) => redis::connect(config, password),
        ConnectionConfig::Elasticsearch(config) => elasticsearch::connect(config, password),
    }
}
