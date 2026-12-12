use super::{SavedPassword, SqlDraft};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DriverKind {
    #[default]
    Mysql,
    Postgres,
    Mongodb,
    Redis,
    Elasticsearch,
    Sqlite,
    Dameng,
    SqlServer,
    Oracle,
}
impl DriverKind {
    pub const ALL: [Self; 9] = [
        Self::Mysql,
        Self::Postgres,
        Self::Mongodb,
        Self::Redis,
        Self::Elasticsearch,
        Self::Sqlite,
        Self::Dameng,
        Self::SqlServer,
        Self::Oracle,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Mysql => "MySQL / MariaDB",
            Self::Postgres => "PostgreSQL",
            Self::Dameng => "达梦 DM8",
            Self::SqlServer => "SQL Server",
            Self::Oracle => "Oracle",
            Self::Mongodb => "MongoDB",
            Self::Redis => "Redis",
            Self::Elasticsearch => "Elasticsearch",
            Self::Sqlite => "SQLite",
        }
    }
    pub fn port(self) -> u16 {
        match self {
            Self::Mysql => 3306,
            Self::Postgres => 5432,
            Self::Dameng => 5236,
            Self::SqlServer => 1433,
            Self::Oracle => 1521,
            Self::Mongodb => 27017,
            Self::Redis => 6379,
            Self::Elasticsearch => 9200,
            Self::Sqlite => 0,
        }
    }
    pub fn has_table_designer(self) -> bool {
        matches!(
            self,
            Self::Mysql | Self::Postgres | Self::Dameng | Self::Oracle | Self::Sqlite
        )
    }
    pub fn has_cell_filters(self) -> bool {
        matches!(
            self,
            Self::Mysql | Self::Postgres | Self::Dameng | Self::Oracle | Self::Sqlite
        )
    }
    pub fn supports_explain(self) -> bool {
        matches!(
            self,
            Self::Mysql
                | Self::Postgres
                | Self::Dameng
                | Self::Oracle
                | Self::Sqlite
                | Self::Mongodb
        )
    }
    pub fn language(self) -> &'static str {
        match self {
            Self::Mysql
            | Self::Postgres
            | Self::Sqlite
            | Self::Dameng
            | Self::SqlServer
            | Self::Oracle => "sql",
            Self::Mongodb => "json",
            Self::Redis | Self::Elasticsearch => "plaintext",
        }
    }
    pub fn command_label(self) -> &'static str {
        match self {
            Self::Mysql
            | Self::Postgres
            | Self::Sqlite
            | Self::Dameng
            | Self::SqlServer
            | Self::Oracle => "SQL 查询",
            Self::Mongodb => "JSON 命令",
            Self::Redis => "Redis 命令",
            Self::Elasticsearch => "HTTP 请求",
        }
    }
    pub fn command_hint(self) -> &'static str {
        match self {
            Self::Mysql | Self::Sqlite | Self::Dameng | Self::SqlServer => {
                "执行选中的 SQL，无选区时执行全部内容"
            }
            Self::Oracle => "执行一条 SQL 或一个 PL/SQL 块 · DML 使用 COMMIT 或 ROLLBACK 结束事务",
            Self::Postgres => "执行编辑器全部内容 · 更改按 SQL 和事务生效",
            Self::Mongodb => "MongoDB 脚本或 Extended JSON 命令，例如 db.users.find({})",
            Self::Redis => "单条命令，例如 GET key 或 SET key \"hello world\"",
            Self::Elasticsearch => "请求行 + JSON 正文，例如 GET /_search",
        }
    }
    pub fn default_user(self) -> &'static str {
        match self {
            Self::Mysql => "root",
            Self::Postgres => "postgres",
            Self::Dameng => "SYSDBA",
            _ => "",
        }
    }
    pub fn default_database(self) -> &'static str {
        match self {
            Self::Mongodb => "test",
            Self::Sqlite => "main",
            _ => "",
        }
    }
}

/// The type saved on a connection profile, including products that share a driver.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConnectionType {
    #[default]
    Mysql,
    Mariadb,
    Postgres,
    Kingbase,
    Dameng,
    SqlServer,
    Oracle,
    Sqlite,
    Mongodb,
    Redis,
    Elasticsearch,
}

impl ConnectionType {
    pub const ALL: [Self; 11] = [
        Self::Mysql,
        Self::Mariadb,
        Self::Postgres,
        Self::Kingbase,
        Self::Dameng,
        Self::SqlServer,
        Self::Oracle,
        Self::Sqlite,
        Self::Mongodb,
        Self::Redis,
        Self::Elasticsearch,
    ];

    pub fn driver(self) -> DriverKind {
        match self {
            Self::Mysql | Self::Mariadb => DriverKind::Mysql,
            Self::Postgres | Self::Kingbase => DriverKind::Postgres,
            Self::Dameng => DriverKind::Dameng,
            Self::SqlServer => DriverKind::SqlServer,
            Self::Oracle => DriverKind::Oracle,
            Self::Mongodb => DriverKind::Mongodb,
            Self::Redis => DriverKind::Redis,
            Self::Elasticsearch => DriverKind::Elasticsearch,
            Self::Sqlite => DriverKind::Sqlite,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Mysql => "MySQL",
            Self::Mariadb => "MariaDB",
            Self::Kingbase => "KingbaseES",
            _ => self.driver().name(),
        }
    }

    pub fn port(self) -> u16 {
        match self {
            Self::Kingbase => 54321,
            _ => self.driver().port(),
        }
    }

    pub fn default_user(self) -> &'static str {
        match self {
            Self::Kingbase => "system",
            _ => self.driver().default_user(),
        }
    }
}

impl From<DriverKind> for ConnectionType {
    fn from(driver: DriverKind) -> Self {
        match driver {
            DriverKind::Mysql => Self::Mysql,
            DriverKind::Postgres => Self::Postgres,
            DriverKind::Dameng => Self::Dameng,
            DriverKind::SqlServer => Self::SqlServer,
            DriverKind::Oracle => Self::Oracle,
            DriverKind::Mongodb => Self::Mongodb,
            DriverKind::Redis => Self::Redis,
            DriverKind::Elasticsearch => Self::Elasticsearch,
            DriverKind::Sqlite => Self::Sqlite,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub database: String,
    pub tls: bool,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MongoConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub database: String,
    pub auth_database: String,
    pub tls: bool,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RedisConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub database: u32,
    pub topology: RedisTopology,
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
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElasticsearchConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub tls: bool,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SqliteConfig {
    pub path: std::path::PathBuf,
}
// Provider-specific tagged configurations allow file, URI and other non-SQL
// connections to introduce their own fields without changing existing profiles.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "driver", content = "settings", rename_all = "kebab-case")]
pub enum ConnectionConfig {
    Mysql {
        #[serde(flatten)]
        server: ServerConfig,
        show_system_objects: bool,
    },
    Mariadb {
        #[serde(flatten)]
        server: ServerConfig,
        show_system_objects: bool,
    },
    Postgres {
        #[serde(flatten)]
        server: ServerConfig,
        show_system_objects: bool,
    },
    Kingbase {
        #[serde(flatten)]
        server: ServerConfig,
        show_system_objects: bool,
    },
    Dameng {
        #[serde(flatten)]
        server: ServerConfig,
        show_system_objects: bool,
    },
    SqlServer {
        server: ServerConfig,
        trust_server_certificate: bool,
        show_system_objects: bool,
    },
    Oracle {
        #[serde(flatten)]
        server: ServerConfig,
        show_system_objects: bool,
    },
    Mongodb(MongoConfig),
    Redis(RedisConfig),
    Elasticsearch(ElasticsearchConfig),
    Sqlite(SqliteConfig),
}
impl ConnectionConfig {
    pub fn mysql(server: ServerConfig) -> Self {
        Self::Mysql {
            server,
            show_system_objects: false,
        }
    }
    pub fn postgres(server: ServerConfig) -> Self {
        Self::Postgres {
            server,
            show_system_objects: false,
        }
    }

    pub fn mariadb(server: ServerConfig) -> Self {
        Self::Mariadb {
            server,
            show_system_objects: false,
        }
    }
    pub fn kingbase(server: ServerConfig) -> Self {
        Self::Kingbase {
            server,
            show_system_objects: false,
        }
    }

    pub fn system_objects_visibility(&self) -> Option<bool> {
        match self {
            Self::Mysql {
                show_system_objects,
                ..
            }
            | Self::Postgres {
                show_system_objects,
                ..
            }
            | Self::Mariadb {
                show_system_objects,
                ..
            }
            | Self::Kingbase {
                show_system_objects,
                ..
            }
            | Self::Dameng {
                show_system_objects,
                ..
            }
            | Self::Oracle {
                show_system_objects,
                ..
            }
            | Self::SqlServer {
                show_system_objects,
                ..
            } => Some(*show_system_objects),
            _ => None,
        }
    }

    pub fn set_system_objects_visibility(&mut self, show: bool) {
        match self {
            Self::Mysql {
                show_system_objects,
                ..
            }
            | Self::Postgres {
                show_system_objects,
                ..
            }
            | Self::Mariadb {
                show_system_objects,
                ..
            }
            | Self::Kingbase {
                show_system_objects,
                ..
            }
            | Self::Dameng {
                show_system_objects,
                ..
            }
            | Self::Oracle {
                show_system_objects,
                ..
            }
            | Self::SqlServer {
                show_system_objects,
                ..
            } => *show_system_objects = show,
            _ => {}
        }
    }

    pub fn kind(&self) -> DriverKind {
        self.connection_type().driver()
    }
    pub fn connection_type(&self) -> ConnectionType {
        match self {
            Self::Mysql { .. } => ConnectionType::Mysql,
            Self::Mariadb { .. } => ConnectionType::Mariadb,
            Self::Postgres { .. } => ConnectionType::Postgres,
            Self::Kingbase { .. } => ConnectionType::Kingbase,
            Self::Dameng { .. } => ConnectionType::Dameng,
            Self::SqlServer { .. } => ConnectionType::SqlServer,
            Self::Oracle { .. } => ConnectionType::Oracle,
            Self::Mongodb(_) => ConnectionType::Mongodb,
            Self::Redis(_) => ConnectionType::Redis,
            Self::Elasticsearch(_) => ConnectionType::Elasticsearch,
            Self::Sqlite(_) => ConnectionType::Sqlite,
        }
    }
    pub fn endpoint(&self) -> (&str, u16, &str, bool) {
        match self {
            Self::Mysql { server: s, .. }
            | Self::Mariadb { server: s, .. }
            | Self::Postgres { server: s, .. }
            | Self::Kingbase { server: s, .. }
            | Self::Dameng { server: s, .. }
            | Self::SqlServer { server: s, .. }
            | Self::Oracle { server: s, .. } => (&s.host, s.port, &s.user, s.tls),
            Self::Mongodb(s) => (&s.host, s.port, &s.user, s.tls),
            Self::Redis(s) => (&s.host, s.port, &s.user, s.tls),
            Self::Elasticsearch(s) => (&s.host, s.port, &s.user, s.tls),
            Self::Sqlite(_) => ("", 0, "", false),
        }
    }
    /// Initial database used by sessions and catalog operations.
    pub fn database(&self) -> String {
        match self {
            Self::Postgres { server: s, .. } | Self::Kingbase { server: s, .. }
                if s.database.is_empty() =>
            {
                s.user.clone()
            }
            Self::Mysql { server: s, .. }
            | Self::Mariadb { server: s, .. }
            | Self::Postgres { server: s, .. }
            | Self::Kingbase { server: s, .. }
            | Self::Dameng { server: s, .. }
            | Self::SqlServer { server: s, .. }
            | Self::Oracle { server: s, .. } => s.database.clone(),
            Self::Mongodb(s) => s.database.clone(),
            Self::Redis(s) => s.database.to_string(),
            Self::Elasticsearch(_) => String::new(),
            Self::Sqlite(_) => "main".into(),
        }
    }
    pub fn validate(&self) -> Result<()> {
        if let Self::Sqlite(s) = self {
            ensure!(s.path.is_absolute(), "请选择本地数据库文件或填写绝对路径");
            return Ok(());
        }
        if let Self::SqlServer {
            server,
            trust_server_certificate: true,
            ..
        } = self
        {
            ensure!(server.tls, "信任服务器证书时必须启用全程 TLS 加密");
        }
        let (host, port, _, _) = self.endpoint();
        ensure!(!host.trim().is_empty(), "主机不能为空");
        ensure!(port > 0, "端口必须在 1–65535 之间");
        ensure!(
            !host.contains(['/', '?', '#', '@']),
            "主机只能填写主机名或 IP 地址"
        );
        match self {
            Self::Mysql { server: s, .. }
            | Self::Mariadb { server: s, .. }
            | Self::Postgres { server: s, .. }
            | Self::Kingbase { server: s, .. }
            | Self::Dameng { server: s, .. }
            | Self::SqlServer { server: s, .. }
            | Self::Oracle { server: s, .. } => {
                ensure!(!s.user.trim().is_empty(), "用户名不能为空");
                if self.kind() == DriverKind::Oracle {
                    ensure!(
                        !s.database.is_empty()
                            && s.database
                                .chars()
                                .all(|c| c.is_alphanumeric() || "._$#-".contains(c)),
                        "请填写 Oracle 服务名（Service Name）"
                    );
                    ensure!(
                        s.host.parse::<std::net::IpAddr>().is_ok()
                            || s.host
                                .chars()
                                .all(|c| c.is_alphanumeric() || ".-_".contains(c)),
                        "Oracle 主机必须为主机名或 IP 地址"
                    );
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

#[derive(Clone, Debug, PartialEq)]
pub struct ConnectionProfile {
    pub id: String,
    pub name: String,
    pub config: ConnectionConfig,
    /// Elasticsearch requests are edited in the connection's HTTP tab.
    pub command: String,
    pub group: Option<String>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ConnectionGroup {
    pub id: String,
    pub name: String,
    pub collapsed: bool,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedDatabase {
    pub sidebar_auto_hide: bool,
    pub connections: Vec<ConnectionProfile>,
    pub active_connection: Option<String>,
    pub groups: Vec<ConnectionGroup>,
    pub queries: std::collections::BTreeMap<String, Vec<SqlDraft>>,
    pub passwords: BTreeMap<String, SavedPassword>,
    pub object_column_widths: BTreeMap<String, BTreeMap<String, u16>>,
    pub table_widths: std::collections::BTreeMap<String, Vec<TableColumnWidths>>,
}
impl SavedDatabase {
    pub fn save_connection(
        &mut self,
        mut profile: ConnectionProfile,
        password: Option<SavedPassword>,
    ) -> ConnectionProfile {
        if let Some(password) = password {
            self.passwords.insert(profile.id.clone(), password);
        } else {
            self.passwords.remove(&profile.id);
        }
        if let Some(existing) = self.connections.iter_mut().find(|c| c.id == profile.id) {
            profile.group.clone_from(&existing.group);
            if profile.config.kind() == existing.config.kind() {
                if let Some(show) = existing.config.system_objects_visibility() {
                    profile.config.set_system_objects_visibility(show);
                }
                if profile.config.kind() == DriverKind::Elasticsearch {
                    profile.command.clone_from(&existing.command);
                }
            }
            *existing = profile.clone();
        } else {
            self.connections.push(profile.clone());
        }
        profile
    }

    pub fn remove_connections(&mut self, ids: &BTreeSet<String>) {
        self.connections.retain(|c| !ids.contains(&c.id));
        for id in ids {
            self.queries.remove(id);
            self.passwords.remove(id);
            self.object_column_widths.remove(id);
            self.table_widths.remove(id);
        }
        if self
            .active_connection
            .as_ref()
            .is_some_and(|id| ids.contains(id))
        {
            self.active_connection = self.connections.first().map(|c| c.id.clone());
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        let drivers: BTreeMap<_, _> = self
            .connections
            .iter()
            .map(|c| (&c.id, c.config.kind()))
            .collect();
        for connection in &self.connections {
            ensure!(
                connection.config.kind() == DriverKind::Elasticsearch
                    || connection.command.is_empty(),
                "连接中的请求草稿与驱动类型不符"
            );
        }
        ensure!(
            self.passwords.keys().all(|id| drivers.contains_key(id)),
            "连接凭据缺少对应连接"
        );
        for (id, queries) in &self.queries {
            let driver = drivers.get(id).context("查询缺少对应连接")?;
            for query in queries {
                query.validate_scope(*driver)?;
            }
            ensure!(
                SqlDraft::name_conflicts(queries).is_empty(),
                "此目录已有同名查询"
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TableColumnWidths {
    pub table: super::catalog::TableRef,
    pub widths: std::collections::BTreeMap<String, u16>,
}
