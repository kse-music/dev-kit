use anyhow::{Context, Result, ensure};
use futures::{StreamExt, channel::oneshot};
use mysql::prelude::Queryable;
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

pub const ROW_LIMIT: usize = 1000;
const QUERY_TIMEOUT: Duration = Duration::from_secs(30);

pub mod catalog;
mod nosql;
mod password;
pub use password::ProtectedPassword;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DriverKind {
    #[default]
    Mysql,
    Postgres,
    Mongodb,
    Redis,
    Elasticsearch,
}
impl DriverKind {
    pub const ALL: [Self; 5] = [
        Self::Mysql,
        Self::Postgres,
        Self::Mongodb,
        Self::Redis,
        Self::Elasticsearch,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Mysql => "MySQL / MariaDB",
            Self::Postgres => "PostgreSQL",
            Self::Mongodb => "MongoDB",
            Self::Redis => "Redis",
            Self::Elasticsearch => "Elasticsearch",
        }
    }
    pub fn port(self) -> u16 {
        match self {
            Self::Mysql => 3306,
            Self::Postgres => 5432,
            Self::Mongodb => 27017,
            Self::Redis => 6379,
            Self::Elasticsearch => 9200,
        }
    }
    pub fn language(self) -> &'static str {
        match self {
            Self::Mysql | Self::Postgres => "sql",
            Self::Mongodb => "json",
            Self::Redis | Self::Elasticsearch => "plaintext",
        }
    }
    pub fn command_label(self) -> &'static str {
        match self {
            Self::Mysql | Self::Postgres => "SQL 查询",
            Self::Mongodb => "JSON 命令",
            Self::Redis => "Redis 命令",
            Self::Elasticsearch => "HTTP 请求",
        }
    }
    pub fn command_hint(self) -> &'static str {
        match self {
            Self::Mysql | Self::Postgres => "执行编辑器全部内容 · 更改按 SQL 和事务生效",
            Self::Mongodb => "JSON 数据库命令，例如 {\"find\":\"users\",\"filter\":{}}",
            Self::Redis => "单条命令，例如 GET key 或 SET key \"hello world\"",
            Self::Elasticsearch => "请求行 + JSON 正文，例如 GET /_search",
        }
    }
    pub fn default_user(self) -> &'static str {
        match self {
            Self::Mysql => "root",
            Self::Postgres => "postgres",
            _ => "",
        }
    }
    pub fn default_database(self) -> &'static str {
        match self {
            Self::Postgres => "postgres",
            Self::Mongodb => "test",
            _ => "",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub database: String,
    #[serde(default)]
    pub tls: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MongoConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub database: String,
    pub auth_database: String,
    #[serde(default)]
    pub tls: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RedisConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    #[serde(default)]
    pub database: u32,
    #[serde(default)]
    pub topology: RedisTopology,
    #[serde(default)]
    pub tls: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "kebab-case")]
pub enum RedisTopology {
    #[default]
    Standalone,
    Cluster {
        nodes: Vec<RedisNode>,
    },
    Sentinel {
        nodes: Vec<RedisNode>,
        service: String,
        authenticate_sentinel: bool,
    },
}

impl RedisTopology {
    pub fn nodes(&self) -> &[RedisNode] {
        match self {
            Self::Standalone => &[],
            Self::Cluster { nodes } | Self::Sentinel { nodes, .. } => nodes,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedisNode {
    pub host: String,
    pub port: u16,
}

impl RedisNode {
    fn validate(host: &str, port: u16) -> Result<()> {
        ensure!(port > 0, "Redis 节点端口必须在 1–65535 之间");
        ensure!(
            !host.is_empty()
                && !host.contains(char::is_whitespace)
                && !host.contains(['/', '?', '#', '@', ',', '[', ']'])
                && (!host.contains(':') || host.parse::<std::net::Ipv6Addr>().is_ok()),
            "Redis 节点主机必须是主机名或 IP 地址"
        );
        Ok(())
    }
}

impl std::str::FromStr for RedisNode {
    type Err = anyhow::Error;
    fn from_str(value: &str) -> Result<Self> {
        let (host, port) = value
            .trim()
            .rsplit_once(':')
            .context("Redis 节点格式应为 主机:端口")?;
        let host = host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(host);
        let port = port.parse().context("Redis 节点端口必须在 1–65535 之间")?;
        Self::validate(host, port)?;
        Ok(Self {
            host: host.into(),
            port,
        })
    }
}

impl std::fmt::Display for RedisNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.host.contains(':') {
            write!(f, "[{}]:{}", self.host, self.port)
        } else {
            write!(f, "{}:{}", self.host, self.port)
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ElasticsearchConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    #[serde(default)]
    pub tls: bool,
}
// Provider-specific tagged configurations allow file, URI and other non-SQL
// connections to introduce their own fields without changing existing profiles.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "driver", content = "settings", rename_all = "kebab-case")]
pub enum ConnectionConfig {
    Mysql(ServerConfig),
    Postgres(ServerConfig),
    Mongodb(MongoConfig),
    Redis(RedisConfig),
    Elasticsearch(ElasticsearchConfig),
}
impl ConnectionConfig {
    pub fn kind(&self) -> DriverKind {
        match self {
            Self::Mysql(_) => DriverKind::Mysql,
            Self::Postgres(_) => DriverKind::Postgres,
            Self::Mongodb(_) => DriverKind::Mongodb,
            Self::Redis(_) => DriverKind::Redis,
            Self::Elasticsearch(_) => DriverKind::Elasticsearch,
        }
    }
    pub fn endpoint(&self) -> (&str, u16, &str, bool) {
        match self {
            Self::Mysql(s) | Self::Postgres(s) => (&s.host, s.port, &s.user, s.tls),
            Self::Mongodb(s) => (&s.host, s.port, &s.user, s.tls),
            Self::Redis(s) => (&s.host, s.port, &s.user, s.tls),
            Self::Elasticsearch(s) => (&s.host, s.port, &s.user, s.tls),
        }
    }
    pub fn database(&self) -> String {
        match self {
            Self::Mysql(s) | Self::Postgres(s) => s.database.clone(),
            Self::Mongodb(s) => s.database.clone(),
            Self::Redis(s) => s.database.to_string(),
            Self::Elasticsearch(_) => String::new(),
        }
    }
    pub fn validate(&self) -> Result<()> {
        let (host, port, _, _) = self.endpoint();
        ensure!(!host.trim().is_empty(), "主机不能为空");
        ensure!(port > 0, "端口必须在 1–65535 之间");
        ensure!(
            !host.contains(['/', '?', '#', '@']),
            "主机只能填写主机名或 IP 地址"
        );
        match self {
            Self::Mysql(s) | Self::Postgres(s) => {
                ensure!(!s.user.trim().is_empty(), "用户名不能为空");
                if self.kind() == DriverKind::Postgres {
                    ensure!(!s.database.trim().is_empty(), "PostgreSQL 数据库名不能为空");
                }
            }
            Self::Mongodb(s) => {
                ensure!(!s.database.trim().is_empty(), "MongoDB 数据库名不能为空");
                ensure!(
                    s.user.is_empty() || !s.auth_database.trim().is_empty(),
                    "认证数据库不能为空"
                );
            }
            Self::Redis(s) => {
                RedisNode::validate(&s.host, s.port)?;
                for node in s.topology.nodes() {
                    RedisNode::validate(&node.host, node.port)?;
                }
                if let RedisTopology::Sentinel { service, .. } = &s.topology {
                    ensure!(!service.trim().is_empty(), "请填写哨兵监控的主服务名");
                }
                ensure!(
                    !matches!(s.topology, RedisTopology::Cluster { .. }) || s.database == 0,
                    "Redis 集群连接使用 0 号库"
                );
            }
            _ => {}
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConnectionProfile {
    pub id: String,
    pub name: String,
    pub config: ConnectionConfig,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub group: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConnectionGroup {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub collapsed: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SavedDatabase {
    #[serde(default)]
    pub connections: Vec<ConnectionProfile>,
    #[serde(default)]
    pub active_connection: Option<String>,
    #[serde(default)]
    pub groups: Vec<ConnectionGroup>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub queries: std::collections::BTreeMap<String, Vec<SqlDraft>>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub protected_passwords: std::collections::BTreeMap<String, ProtectedPassword>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SqlDraft {
    pub database: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    pub command: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cell {
    Null,
    Text(String),
    Binary(Vec<u8>),
}
impl Cell {
    pub fn text(&self) -> String {
        match self {
            Self::Null => "NULL".into(),
            Self::Text(value) => value.clone(),
            Self::Binary(value) => format!("0x{}", hex::encode(value)),
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct ResultSet {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
    pub row_count: u64,
    pub affected_rows: Option<u64>,
    pub last_insert_id: Option<u64>,
}
impl ResultSet {
    fn push(&mut self, row: Vec<Cell>) {
        self.row_count += 1;
        if self.rows.len() < ROW_LIMIT {
            self.rows.push(row);
        }
    }
    pub fn truncated(&self) -> bool {
        self.row_count > self.rows.len() as u64
    }
    pub fn tsv(&self) -> String {
        let quote = |value: &str| {
            if value.contains(['\t', '\r', '\n', '"']) {
                format!("\"{}\"", value.replace('"', "\"\""))
            } else {
                value.to_string()
            }
        };
        let mut lines = vec![
            self.columns
                .iter()
                .map(|s| quote(s))
                .collect::<Vec<_>>()
                .join("\t"),
        ];
        for row in &self.rows {
            lines.push(
                row.iter()
                    .map(|cell| quote(&cell.text()))
                    .collect::<Vec<_>>()
                    .join("\t"),
            );
        }
        lines.join("\r\n")
    }
}
#[derive(Clone, Debug, Default)]
pub struct Execution {
    pub results: Vec<ResultSet>,
    pub error: Option<String>,
    pub elapsed: Duration,
    pub cancelled: bool,
    pub disconnected: bool,
}

type CancelAction = Arc<dyn Fn() -> Result<()> + Send + Sync>;
// Each provider owns its native session and interprets its command language.
// The UI and worker lifecycle do not depend on a particular SQL client library.
trait DatabaseDriver: Send {
    fn execute(&mut self, command: &str, cancel: &AtomicBool) -> Execution;
    fn browse(&mut self, request: &catalog::BrowseRequest) -> Result<catalog::BrowseReply>;
}
struct Query {
    command: String,
    response: oneshot::Sender<Execution>,
}
pub struct Session {
    sender: mpsc::Sender<Query>,
    cancel_action: Arc<Mutex<Option<CancelAction>>>,
    cancel: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
}
impl Session {
    pub fn connect(
        config: ConnectionConfig,
        password: String,
    ) -> Result<(Self, oneshot::Receiver<Result<String>>)> {
        Self::connect_in_schema(config, password, None)
    }

    pub fn connect_in_schema(
        config: ConnectionConfig,
        password: String,
        schema: Option<String>,
    ) -> Result<(Self, oneshot::Receiver<Result<String>>)> {
        config.validate()?;
        ensure!(
            schema.is_none() || config.kind() == DriverKind::Postgres,
            "查询模式仅用于 PostgreSQL"
        );
        let (sender, receiver) = mpsc::channel::<Query>();
        let (ready, response) = oneshot::channel();
        let cancel_action = Arc::new(Mutex::new(None));
        let cancel = Arc::new(AtomicBool::new(false));
        let running = Arc::new(AtomicBool::new(false));
        let action = cancel_action.clone();
        let cancelled = cancel.clone();
        let busy = running.clone();
        std::thread::Builder::new()
            .name("devkit-database".into())
            .spawn(move || {
                let (mut driver, description, cancel_query) =
                    match connect_driver(&config, &password) {
                        Ok(connection) => connection,
                        Err(error) => {
                            let _ = ready.send(Err(error));
                            return;
                        }
                    };
                if let Some(schema) = schema {
                    let command = format!(
                        "SET search_path TO {}; SELECT current_schema()",
                        catalog::quote_identifier(DriverKind::Postgres, &schema)
                    );
                    let result = driver.execute(&command, &cancelled);
                    let active = result
                        .results
                        .last()
                        .and_then(|result| result.rows.first())
                        .and_then(|row| row.first());
                    if let Some(error) = result.error {
                        let _ = ready.send(Err(anyhow::anyhow!("无法设置查询模式：{error}")));
                        return;
                    }
                    if !matches!(active, Some(Cell::Text(name)) if name == &schema) {
                        let _ = ready.send(Err(anyhow::anyhow!("查询模式不存在或没有访问权限")));
                        return;
                    }
                }
                *action.lock().expect("database cancellation lock poisoned") = Some(cancel_query);
                if ready.send(Ok(description)).is_err() {
                    return;
                }
                for request in receiver {
                    let started = Instant::now();
                    let mut result = if cancelled.load(Ordering::Relaxed) {
                        Execution {
                            cancelled: true,
                            ..Default::default()
                        }
                    } else {
                        driver.execute(&request.command, &cancelled)
                    };
                    result.elapsed = started.elapsed();
                    result.cancelled |= cancelled.load(Ordering::Relaxed);
                    let disconnected = result.disconnected;
                    busy.store(false, Ordering::Release);
                    if request.response.send(result).is_err() || disconnected {
                        break;
                    }
                }
            })
            .context("无法启动数据库后台线程")?;
        Ok((
            Self {
                sender,
                cancel_action,
                cancel,
                running,
            },
            response,
        ))
    }
    pub fn execute(&self, command: String) -> Result<oneshot::Receiver<Execution>> {
        ensure!(!command.trim().is_empty(), "请输入命令");
        ensure!(
            !self.running.swap(true, Ordering::AcqRel),
            "当前连接正在执行查询"
        );
        self.cancel.store(false, Ordering::Relaxed);
        let (response, receiver) = oneshot::channel();
        if self.sender.send(Query { command, response }).is_err() {
            self.running.store(false, Ordering::Release);
            anyhow::bail!("数据库连接已关闭，请重新连接");
        }
        Ok(receiver)
    }
    pub fn cancel(&self) -> Result<oneshot::Receiver<Result<()>>> {
        self.cancel.store(true, Ordering::Relaxed);
        let action = self
            .cancel_action
            .lock()
            .map_err(|_| anyhow::anyhow!("无法获取查询取消句柄"))?
            .clone();
        let (response, receiver) = oneshot::channel();
        std::thread::Builder::new()
            .name("devkit-database-cancel".into())
            .spawn(move || {
                let result = action.context("连接尚未就绪").and_then(|action| action());
                let _ = response.send(result);
            })
            .context("无法启动查询取消线程")?;
        Ok(receiver)
    }
}

fn connect_driver(
    config: &ConnectionConfig,
    password: &str,
) -> Result<(Box<dyn DatabaseDriver>, String, CancelAction)> {
    match config {
        ConnectionConfig::Mysql(server) => {
            let opts = mysql::Opts::from(
                mysql::OptsBuilder::default()
                    .ip_or_hostname(Some(server.host.trim()))
                    .tcp_port(server.port)
                    .user(Some(server.user.clone()))
                    .pass(Some(password.to_string()))
                    .db_name((!server.database.is_empty()).then(|| server.database.clone()))
                    .prefer_socket(false)
                    .tcp_connect_timeout(Some(Duration::from_secs(8)))
                    .read_timeout(Some(QUERY_TIMEOUT))
                    .write_timeout(Some(QUERY_TIMEOUT))
                    .ssl_opts(server.tls.then(mysql::SslOpts::default)),
            );
            let mut connection = mysql::Conn::new(opts.clone()).context("MySQL 连接失败")?;
            let id = connection.connection_id();
            let version: String = connection
                .query_first("SELECT VERSION()")?
                .context("缺少 MySQL 服务器版本")?;
            let vendor = if version.to_ascii_lowercase().contains("mariadb") {
                "MariaDB"
            } else {
                "MySQL"
            };
            let cancel: CancelAction = Arc::new(move || {
                let mut control = mysql::Conn::new(opts.clone()).context("无法创建查询取消连接")?;
                control
                    .query_drop(format!("KILL QUERY {id}"))
                    .context("取消 MySQL 查询失败")
            });
            Ok((
                Box::new(MysqlDriver(connection)),
                format!("{vendor} {version}"),
                cancel,
            ))
        }
        ConnectionConfig::Postgres(server) => {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let mut config = tokio_postgres::Config::new();
            config
                .host(server.host.trim())
                .port(server.port)
                .user(&server.user)
                .password(password)
                .dbname(&server.database)
                .connect_timeout(Duration::from_secs(8))
                .ssl_mode(if server.tls {
                    tokio_postgres::config::SslMode::Require
                } else {
                    tokio_postgres::config::SslMode::Disable
                });
            let tls = postgres_native_tls::MakeTlsConnector::new(native_tls::TlsConnector::new()?);
            let (client, connection) = runtime
                .block_on(async {
                    tokio::time::timeout(Duration::from_secs(10), config.connect(tls.clone())).await
                })
                .context("PostgreSQL 连接超时")?
                .context("PostgreSQL 连接失败")?;
            let connection_error = Arc::new(Mutex::new(None));
            let error = connection_error.clone();
            runtime.spawn(async move {
                if let Err(cause) = connection.await {
                    *error.lock().expect("database error lock poisoned") = Some(format!("{cause}"));
                }
            });
            let version = runtime
                .block_on(async {
                    tokio::time::timeout(QUERY_TIMEOUT, client.simple_query("SHOW server_version"))
                        .await
                })
                .context("读取 PostgreSQL 版本超时")??;
            let description = version
                .iter()
                .find_map(|message| match message {
                    tokio_postgres::SimpleQueryMessage::Row(row) => row.get(0),
                    _ => None,
                })
                .unwrap_or("")
                .to_string();
            let token = client.cancel_token();
            let cancel: CancelAction = Arc::new(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                runtime
                    .block_on(async {
                        tokio::time::timeout(
                            Duration::from_secs(10),
                            token.cancel_query(tls.clone()),
                        )
                        .await
                    })
                    .context("取消 PostgreSQL 查询超时")?
                    .context("取消 PostgreSQL 查询失败")
            });
            Ok((
                Box::new(PostgresDriver {
                    runtime,
                    client,
                    connection_error,
                }),
                format!("PostgreSQL {description}"),
                cancel,
            ))
        }
        ConnectionConfig::Mongodb(config) => nosql::connect_mongo(config, password),
        ConnectionConfig::Redis(config) => nosql::connect_redis(config, password),
        ConnectionConfig::Elasticsearch(config) => nosql::connect_elasticsearch(config, password),
    }
}

struct MysqlDriver(mysql::Conn);
impl DatabaseDriver for MysqlDriver {
    fn browse(&mut self, request: &catalog::BrowseRequest) -> Result<catalog::BrowseReply> {
        self.browse_request(request)
    }
    fn execute(&mut self, command: &str, _: &AtomicBool) -> Execution {
        let mut execution = Execution::default();
        let result: Result<()> = (|| {
            let mut query = self.0.query_iter(command)?;
            while let Some(mut result) = query.iter() {
                let columns = result.columns().as_ref().to_vec();
                let mut data = ResultSet {
                    columns: columns
                        .iter()
                        .map(|column| column.name_str().into_owned())
                        .collect(),
                    affected_rows: columns.is_empty().then(|| result.affected_rows()),
                    last_insert_id: result.last_insert_id(),
                    ..Default::default()
                };
                for row in &mut result {
                    let row = row?;
                    if data.rows.len() < ROW_LIMIT {
                        data.push(
                            row.unwrap()
                                .into_iter()
                                .zip(&columns)
                                .map(|(value, column)| mysql_cell(value, column))
                                .collect(),
                        );
                    } else {
                        data.row_count += 1;
                    }
                }
                execution.results.push(data);
            }
            Ok(())
        })();
        if let Err(error) = result {
            execution.disconnected = error
                .downcast_ref::<mysql::Error>()
                .is_some_and(|error| error.is_connectivity_error());
            execution.error = Some(format!("{error:#}"));
        }
        execution
    }
}
fn mysql_cell(value: mysql::Value, column: &mysql::Column) -> Cell {
    use mysql::{Value, consts::ColumnType};
    match value {
        Value::NULL => Cell::Null,
        Value::Bytes(value) => {
            let binary = column.character_set() == 63
                && matches!(
                    column.column_type(),
                    ColumnType::MYSQL_TYPE_BLOB
                        | ColumnType::MYSQL_TYPE_TINY_BLOB
                        | ColumnType::MYSQL_TYPE_MEDIUM_BLOB
                        | ColumnType::MYSQL_TYPE_LONG_BLOB
                        | ColumnType::MYSQL_TYPE_VAR_STRING
                        | ColumnType::MYSQL_TYPE_STRING
                        | ColumnType::MYSQL_TYPE_VARCHAR
                        | ColumnType::MYSQL_TYPE_BIT
                        | ColumnType::MYSQL_TYPE_GEOMETRY
                );
            if binary {
                Cell::Binary(value)
            } else {
                match String::from_utf8(value) {
                    Ok(value) => Cell::Text(value),
                    Err(error) => Cell::Binary(error.into_bytes()),
                }
            }
        }
        value @ (Value::Date(..) | Value::Time(..)) => {
            Cell::Text(value.as_sql(true).trim_matches('\'').to_string())
        }
        other => Cell::Text(other.as_sql(true)),
    }
}
struct PostgresDriver {
    runtime: tokio::runtime::Runtime,
    client: tokio_postgres::Client,
    connection_error: Arc<Mutex<Option<String>>>,
}
impl DatabaseDriver for PostgresDriver {
    fn browse(&mut self, request: &catalog::BrowseRequest) -> Result<catalog::BrowseReply> {
        self.browse_request(request)
    }
    fn execute(&mut self, command: &str, _: &AtomicBool) -> Execution {
        let mut execution = Execution::default();
        let result = self.runtime.block_on(async {
            tokio::time::timeout(QUERY_TIMEOUT, async {
                let stream = self.client.simple_query_raw(command).await?;
                futures::pin_mut!(stream);
                let mut data = ResultSet::default();
                while let Some(message) = stream.next().await {
                    match message? {
                        tokio_postgres::SimpleQueryMessage::RowDescription(columns) => {
                            data = ResultSet {
                                columns: columns
                                    .iter()
                                    .map(|column| column.name().into())
                                    .collect(),
                                ..Default::default()
                            };
                        }
                        tokio_postgres::SimpleQueryMessage::Row(row) => {
                            if data.rows.len() < ROW_LIMIT {
                                data.push(
                                    (0..row.len())
                                        .map(|i| {
                                            row.get(i)
                                                .map(|value| Cell::Text(value.into()))
                                                .unwrap_or(Cell::Null)
                                        })
                                        .collect(),
                                );
                            } else {
                                data.row_count += 1;
                            }
                        }
                        tokio_postgres::SimpleQueryMessage::CommandComplete(count) => {
                            if data.columns.is_empty() {
                                data.affected_rows = Some(count);
                            }
                            execution.results.push(std::mem::take(&mut data));
                        }
                        _ => {}
                    }
                }
                Ok::<_, tokio_postgres::Error>(())
            })
            .await
        });
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                let message = if let Some(error) = error.as_db_error() {
                    format!(
                        "{}（SQLSTATE {}）{}",
                        error.message(),
                        error.code().code(),
                        error
                            .detail()
                            .map(|detail| format!("\n{detail}"))
                            .unwrap_or_default()
                    )
                } else {
                    let cause = self
                        .connection_error
                        .lock()
                        .expect("database error lock poisoned")
                        .clone();
                    format!(
                        "{error}{}",
                        cause.map(|cause| format!("：{cause}")).unwrap_or_default()
                    )
                };
                execution.error = Some(message);
                execution.disconnected = error.as_db_error().is_none() || self.client.is_closed();
            }
            Err(_) => {
                // Discard this session: a timed-out command can still be running
                // on the server, so it must never receive a subsequent query.
                execution.error =
                    Some("查询超过 30 秒，已关闭连接；请检查事务状态后重新连接".into());
                execution.disconnected = true;
            }
        }
        execution
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn result_copy_preserves_null_empty_binary_and_delimiters() {
        let result = ResultSet {
            columns: vec!["a".into(), "b".into(), "c".into(), "d".into()],
            rows: vec![vec![
                Cell::Null,
                Cell::Text("".into()),
                Cell::Binary(vec![0, 255]),
                Cell::Text("中文\t\"值\"\n".into()),
            ]],
            row_count: 1,
            ..Default::default()
        };
        assert_eq!(
            result.tsv(),
            "a\tb\tc\td\r\nNULL\t\t0x00ff\t\"中文\t\"\"值\"\"\n\""
        );
    }
    #[test]
    fn result_row_limit_keeps_true_count() {
        let mut result = ResultSet::default();
        for _ in 0..ROW_LIMIT + 5 {
            result.push(vec![Cell::Text("value".into())]);
        }
        assert_eq!(result.rows.len(), ROW_LIMIT);
        assert_eq!(result.row_count, (ROW_LIMIT + 5) as u64);
        assert!(result.truncated());
    }
}
