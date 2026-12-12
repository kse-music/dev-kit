use super::{ConnectionConfig, DriverKind, Execution, SavedDatabase, Session};
use anyhow::{Context, Result, ensure};
use futures::channel::oneshot;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SqlDraft {
    pub id: usize,
    pub name: Option<String>,
    pub modified_at: Option<chrono::DateTime<chrono::Utc>>,
    pub database: String,
    pub schema: Option<String>,
    pub command: String,
}

impl SqlDraft {
    pub fn display_name(&self) -> String {
        self.name
            .clone()
            .unwrap_or_else(|| format!("查询 {}", self.id + 1))
    }

    pub fn same_scope(&self, other: &Self) -> bool {
        self.database == other.database && self.schema == other.schema
    }

    pub(crate) fn name_conflicts(records: &[Self]) -> BTreeSet<usize> {
        let mut names = BTreeMap::new();
        let mut conflicts = BTreeSet::new();
        for record in records {
            let key = (&record.database, &record.schema, record.display_name());
            if let Some(previous) = names.insert(key, record.id) {
                conflicts.extend([previous, record.id]);
            }
        }
        conflicts
    }

    pub(super) fn validate_scope(&self, driver: DriverKind) -> Result<()> {
        match driver {
            DriverKind::Oracle | DriverKind::SqlServer => ensure!(
                !self.database.is_empty() && self.schema.as_deref().is_some_and(|s| !s.is_empty()),
                "查询缺少数据库或模式"
            ),
            DriverKind::Dameng => ensure!(
                !self.database.is_empty() && self.schema.is_none(),
                "达梦查询的模式无效"
            ),
            _ => (),
        }
        Ok(())
    }
}

impl SavedDatabase {
    pub fn save_query(&mut self, connection: &str, record: SqlDraft) -> Result<()> {
        let config = &self
            .connections
            .iter()
            .find(|c| c.id == connection)
            .context("连接已移除")?
            .config;
        record.validate_scope(config.kind())?;
        let name = record.name.as_deref().unwrap_or_default();
        ensure!(
            !name.trim().is_empty() && !name.chars().any(char::is_control),
            "请输入有效的查询名称"
        );
        let records = self.queries.entry(connection.to_owned()).or_default();
        ensure!(
            !records.iter().any(|other| other.id != record.id
                && other.same_scope(&record)
                && other.display_name() == name),
            "此目录已有同名查询"
        );
        if let Some(existing) = records.iter_mut().find(|other| other.id == record.id) {
            *existing = record;
        } else {
            records.push(record);
        }
        Ok(())
    }

    pub fn remove_query(&mut self, connection: &str, query: usize) -> Result<()> {
        let records = self.queries.get_mut(connection).context("查询已删除")?;
        let index = records
            .iter()
            .position(|other| other.id == query)
            .context("查询已删除")?;
        records.remove(index);
        if records.is_empty() {
            self.queries.remove(connection);
        }
        Ok(())
    }
}

impl DriverKind {
    pub fn query_waits_for_database(self, database: &str) -> bool {
        database.is_empty()
            && matches!(
                self,
                DriverKind::Postgres | DriverKind::Mongodb | DriverKind::Redis
            )
    }
}

impl ConnectionConfig {
    pub fn for_query(&self, database: &str) -> Result<ConnectionConfig> {
        let mut config = self.clone();
        match &mut config {
            ConnectionConfig::Mysql { server, .. }
            | ConnectionConfig::Mariadb { server, .. }
            | ConnectionConfig::Postgres { server, .. }
            | ConnectionConfig::Kingbase { server, .. } => server.database = database.into(),
            ConnectionConfig::Mongodb(server) => server.database = database.into(),
            ConnectionConfig::Redis(server) => {
                server.database = database.parse().context("无效的 Redis 库号")?
            }
            ConnectionConfig::Sqlite(_) => {
                ensure!(matches!(database, "" | "main"), "无效的 SQLite 查询目标")
            }
            ConnectionConfig::Dameng { server, .. }
            | ConnectionConfig::SqlServer { server, .. }
            | ConnectionConfig::Oracle { server, .. } => {
                if !database.is_empty() {
                    server.database = database.to_owned();
                }
            }
            ConnectionConfig::Elasticsearch(_) => {
                ensure!(database.is_empty(), "无效的 Elasticsearch 查询目标")
            }
        }
        Ok(config)
    }
}

pub enum DatabaseSwitch {
    InSession(oneshot::Receiver<Execution>),
    Reconnect(Session, oneshot::Receiver<Result<String>>),
}

impl DatabaseSwitch {
    pub fn start(
        config: &ConnectionConfig,
        password: &str,
        session: Option<&Session>,
        target: &str,
    ) -> Result<Self> {
        match config {
            ConnectionConfig::Mysql { .. } | ConnectionConfig::Mariadb { .. } => {
                let command = format!(
                    "USE {}",
                    super::catalog::quote_identifier(DriverKind::Mysql, target)
                );
                let session = session.context("查询连接已关闭")?;
                Ok(Self::InSession(session.execute(command)?))
            }
            ConnectionConfig::Postgres { .. }
            | ConnectionConfig::Kingbase { .. }
            | ConnectionConfig::SqlServer { .. }
            | ConnectionConfig::Dameng { .. }
            | ConnectionConfig::Mongodb(_)
            | ConnectionConfig::Redis(_) => {
                let (session, ready) =
                    Session::connect(config.for_query(target)?, password.into())?;
                Ok(Self::Reconnect(session, ready))
            }
            _ => anyhow::bail!("当前驱动不支持切换数据库"),
        }
    }

    // A failed replacement leaves the original session usable. A lost in-session
    // reply leaves the selected database unknown and requires an explicit reconnect.
    pub async fn finish(self) -> (Result<Option<Session>>, bool) {
        match self {
            Self::Reconnect(session, ready) => (
                ready
                    .await
                    .context("查询后台线程退出")
                    .and_then(|r| r)
                    .map(|_| Some(session)),
                false,
            ),
            Self::InSession(reply) => match reply.await {
                Ok(result) => (
                    match result.error {
                        Some(error) => Err(anyhow::anyhow!(error)),
                        None => Ok(None),
                    },
                    result.disconnected,
                ),
                Err(error) => (
                    Err(anyhow::Error::new(error).context("查询后台线程退出")),
                    true,
                ),
            },
        }
    }
}
