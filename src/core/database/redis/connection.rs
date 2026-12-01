use crate::database::{QUERY_TIMEOUT, RedisConfig, RedisNode, RedisTopology};
use anyhow::{Context, Result, ensure};
use redis::{
    AsyncConnectionConfig, Client, ConnectionAddr, FromRedisValue, IntoConnectionInfo,
    RedisConnectionInfo,
    aio::MultiplexedConnection,
    cluster::ClusterClient,
    cluster_async::ClusterConnection,
    cluster_routing::{MultipleNodeRoutingInfo, RoutingInfo, SingleNodeRoutingInfo},
    sentinel::{Sentinel, SentinelNodeConnectionInfo},
};
use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

pub(super) enum RedisConnection {
    Direct(MultiplexedConnection),
    Cluster(ClusterConnection),
}

impl RedisConnection {
    pub(super) async fn open(config: &RedisConfig, password: &str) -> Result<Self> {
        let mut settings = RedisConnectionInfo::default().set_db(config.database.into());
        if !config.user.is_empty() {
            settings = settings.set_username(&config.user);
        }
        if !password.is_empty() {
            settings = settings.set_password(password);
        }
        let node_settings = match config.topology {
            RedisTopology::Sentinel {
                authenticate_sentinel: false,
                ..
            } => RedisConnectionInfo::default(),
            _ => settings.clone(),
        };
        let nodes = std::iter::once((config.host.as_str(), config.port))
            .chain(
                config
                    .topology
                    .nodes()
                    .iter()
                    .map(|node| (node.host.as_str(), node.port)),
            )
            .map(|(host, port)| {
                let address = if config.tls {
                    ConnectionAddr::TcpTls {
                        host: host.into(),
                        port,
                        insecure: false,
                        tls_params: None,
                    }
                } else {
                    ConnectionAddr::Tcp(host.into(), port)
                };
                Ok(address
                    .into_connection_info()?
                    .set_redis_settings(node_settings.clone()))
            })
            .collect::<redis::RedisResult<Vec<_>>>()?;
        let timeout = Duration::from_secs(8);
        let client = match &config.topology {
            RedisTopology::Standalone => Client::open(nodes.into_iter().next().unwrap())?,
            RedisTopology::Cluster { .. } => {
                let cluster = ClusterClient::builder(nodes)
                    // A lost reply must never cause a write to be sent a second time.
                    .retries(0)
                    .connection_timeout(timeout)
                    .response_timeout(QUERY_TIMEOUT)
                    .build()?;
                return Ok(Self::Cluster(
                    cluster
                        .get_async_connection()
                        .await
                        .context("Redis 集群连接失败")?,
                ));
            }
            RedisTopology::Sentinel { service, .. } => {
                let mut primary =
                    SentinelNodeConnectionInfo::default().set_redis_connection_info(settings);
                if config.tls {
                    primary = primary.set_tls_mode(redis::TlsMode::Secure);
                }
                Sentinel::build(nodes)?
                    .async_master_for(service, Some(&primary))
                    .await
                    .context("Redis 哨兵查找主节点失败")?
            }
        };
        let connection = client
            .get_multiplexed_async_connection_with_config(
                &AsyncConnectionConfig::new()
                    .set_connection_timeout(Some(timeout))
                    .set_response_timeout(Some(QUERY_TIMEOUT)),
            )
            .await
            .context("Redis 连接失败")?;
        Ok(Self::Direct(connection))
    }

    pub(super) async fn query<T: FromRedisValue>(
        &mut self,
        cmd: &redis::Cmd,
    ) -> redis::RedisResult<T> {
        match self {
            Self::Direct(conn) => cmd.query_async(conn).await,
            Self::Cluster(conn) => cmd.query_async(conn).await,
        }
    }

    pub(super) async fn database_names(&mut self, selected: u32) -> Result<Vec<String>> {
        let Self::Direct(conn) = self else {
            return Ok(vec!["0".into()]);
        };
        let result = redis::cmd("CONFIG")
            .arg("GET")
            .arg("databases")
            .query_async::<BTreeMap<String, u32>>(conn)
            .await;
        match result {
            Ok(settings) => {
                if let Some(&count) = settings.get("databases") {
                    ensure!(count > selected, "Redis 返回的数据库数量与当前库号不匹配");
                    return Ok((0..count).map(|db| db.to_string()).collect());
                }
            }
            Err(err) if command_unavailable(&err) => {}
            Err(err) => return Err(err).context("无法获取 Redis 数据库数量"),
        }

        // Restricted servers can hide CONFIG. SELECT changes only this private browser
        // connection. A failed discovery drops the connection in the browser worker.
        let mut last = selected;
        loop {
            let next = last.checked_add(1).context("Redis 库号超出范围")?;
            match redis::cmd("SELECT").arg(next).query_async::<()>(conn).await {
                Ok(()) => last = next,
                Err(err)
                    if err.code() == Some("ERR")
                        && matches!(
                            err.detail(),
                            Some(
                                "DB index is out of range"
                                    | "SELECT is not allowed in cluster mode"
                            )
                        ) =>
                {
                    break;
                }
                Err(err) if last == selected && command_unavailable(&err) => {
                    log::warn!("Redis 无法枚举逻辑库，仅显示当前库：{err}");
                    return Ok(vec![selected.to_string()]);
                }
                Err(err) => return Err(err).context("无法确认 Redis 逻辑库范围"),
            }
        }
        if last != selected {
            redis::cmd("SELECT")
                .arg(selected)
                .query_async::<()>(conn)
                .await
                .context("无法恢复 Redis 浏览连接的库号")?;
        }
        Ok((0..=last).map(|db| db.to_string()).collect())
    }

    pub(super) async fn databases_with_key_counts(
        &mut self,
        selected: u32,
        only: Option<&str>,
    ) -> Result<Vec<(String, Option<u64>)>> {
        if matches!(self, Self::Cluster(_)) {
            ensure!(
                only.is_none_or(|name| name == "0"),
                "Redis 集群连接使用 0 号库"
            );
            // The cluster client routes DBSIZE to each primary and sums the replies.
            let count = optional_key_stats(self.query(&redis::cmd("DBSIZE")).await)?;
            return Ok(vec![("0".into(), count)]);
        }

        let names = match only {
            Some(name) => vec![name.to_owned()],
            None => self.database_names(selected).await?,
        };
        let stats: Option<redis::InfoDict> =
            optional_key_stats(self.query(redis::cmd("INFO").arg("keyspace")).await)?;
        Ok(names
            .into_iter()
            .map(|name| {
                let count = stats.as_ref().and_then(|stats| {
                    let Some(fields) = stats.get::<String>(&format!("db{name}")) else {
                        return Some(0);
                    };
                    let count = fields
                        .split(',')
                        .find_map(|field| field.strip_prefix("keys="))
                        .and_then(|count| count.parse().ok());
                    if count.is_none() {
                        log::warn!("Redis {name} 号库返回的键数无效");
                    }
                    count
                });
                (name, count)
            })
            .collect())
    }

    pub(super) async fn scan_keys(
        &mut self,
        end: usize,
        pattern: &str,
        kind: Option<&str>,
    ) -> Result<Vec<Vec<u8>>> {
        type Batch = (u64, Vec<Vec<u8>>);
        let scan = |cursor: u64| {
            let mut cmd = redis::cmd("SCAN");
            cmd.arg(cursor).arg("COUNT").arg(100);
            if !pattern.is_empty() {
                cmd.arg("MATCH").arg(pattern);
            }
            if let Some(kind) = kind {
                cmd.arg("TYPE").arg(kind);
            }
            cmd
        };
        // Cursors belong to one node. Stable node order keeps page offsets consistent.
        let batches: Vec<(Option<RoutingInfo>, Batch)> = match self {
            Self::Direct(conn) => vec![(None, scan(0).query_async(conn).await?)],
            Self::Cluster(conn) => {
                let response = conn
                    .route_command(
                        scan(0),
                        RoutingInfo::MultiNode((MultipleNodeRoutingInfo::AllMasters, None)),
                    )
                    .await?;
                BTreeMap::<String, Batch>::from_redis_value(response)?
                    .into_iter()
                    .map(|(address, batch)| {
                        let RedisNode { host, port } = address.parse()?;
                        Ok((
                            Some(RoutingInfo::SingleNode(SingleNodeRoutingInfo::ByAddress {
                                host,
                                port,
                            })),
                            batch,
                        ))
                    })
                    .collect::<Result<_>>()?
            }
        };
        let mut keys = Vec::new();
        let mut seen = HashSet::new();
        for (route, mut batch) in batches {
            loop {
                for key in batch.1 {
                    if seen.insert(key.clone()) {
                        keys.push(key);
                        if keys.len() == end {
                            return Ok(keys);
                        }
                    }
                }
                if batch.0 == 0 {
                    break;
                }
                let cmd = scan(batch.0);
                batch = match (&mut *self, &route) {
                    (Self::Cluster(conn), Some(route)) => {
                        Batch::from_redis_value(conn.route_command(cmd, route.clone()).await?)?
                    }
                    _ => self.query(&cmd).await?,
                };
            }
        }
        Ok(keys)
    }
}

fn optional_key_stats<T>(result: redis::RedisResult<T>) -> Result<Option<T>> {
    match result {
        Ok(stats) => Ok(Some(stats)),
        Err(error) if command_unavailable(&error) => {
            log::warn!("Redis 无法读取键数：{error}");
            Ok(None)
        }
        Err(error) => Err(error).context("无法获取 Redis 键数"),
    }
}

fn command_unavailable(error: &redis::RedisError) -> bool {
    error.code() == Some("NOPERM")
        || (error.code() == Some("ERR")
            && error.detail().is_some_and(|detail| {
                let detail = detail.to_ascii_lowercase();
                detail.starts_with("unknown command") || detail.starts_with("unknown subcommand")
            }))
}
