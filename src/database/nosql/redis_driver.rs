use super::*;
use redis::{
    AsyncConnectionConfig, Client, ConnectionAddr, FromRedisValue, IntoConnectionInfo,
    RedisConnectionInfo, Value as RedisValue,
    aio::MultiplexedConnection,
    cluster::ClusterClient,
    cluster_async::ClusterConnection,
    cluster_routing::{MultipleNodeRoutingInfo, RoutingInfo, SingleNodeRoutingInfo},
    sentinel::{Sentinel, SentinelNodeConnectionInfo},
};
use std::collections::{BTreeMap, HashSet};
#[path = "redis_edit.rs"]
mod edit;

pub(in crate::database) fn connect_redis(
    config: &RedisConfig,
    password: &str,
) -> Result<(Box<dyn DatabaseDriver>, String, CancelAction)> {
    let runtime = runtime()?;
    let mut connection = runtime
        .block_on(async {
            tokio::time::timeout(QUERY_TIMEOUT, RedisConnection::open(config, password)).await
        })
        .context("Redis 连接超时")??;
    let pong: String = runtime
        .block_on(connection.query(&redis::cmd("PING")))
        .context("Redis PING 失败")?;
    ensure!(pong == "PONG", "Redis 返回了无效的 PING 响应");
    Ok((
        Box::new(RedisDriver {
            runtime,
            connection,
            database: config.database,
        }),
        "Redis".into(),
        no_cancel_connection(),
    ))
}

enum RedisConnection {
    Direct(MultiplexedConnection),
    Cluster(ClusterConnection),
}

impl RedisConnection {
    async fn open(config: &RedisConfig, password: &str) -> Result<Self> {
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

    async fn query<T: FromRedisValue>(&mut self, cmd: &redis::Cmd) -> redis::RedisResult<T> {
        match self {
            Self::Direct(conn) => cmd.query_async(conn).await,
            Self::Cluster(conn) => cmd.query_async(conn).await,
        }
    }

    async fn database_names(&mut self, selected: u32) -> Result<Vec<String>> {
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

    async fn scan_keys(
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
struct RedisDriver {
    runtime: tokio::runtime::Runtime,
    connection: RedisConnection,
    database: u32,
}

fn command_unavailable(error: &redis::RedisError) -> bool {
    error.code() == Some("NOPERM")
        || (error.code() == Some("ERR")
            && error.detail().is_some_and(|detail| {
                let detail = detail.to_ascii_lowercase();
                detail.starts_with("unknown command") || detail.starts_with("unknown subcommand")
            }))
}

fn parse_command(text: &str) -> Result<Vec<String>> {
    if text.trim_start().starts_with('[') {
        let values: Vec<String> =
            serde_json::from_str(text).context("Redis JSON 命令必须是字符串数组")?;
        ensure!(
            !values.is_empty() && !values[0].is_empty(),
            "Redis 命令不能为空"
        );
        return Ok(values);
    }
    let mut args = Vec::new();
    let mut token = String::new();
    let mut quote = None;
    let mut started = false;
    let mut chars = text.trim().chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let next = chars.next().context("Redis 命令末尾不能是转义符")?;
                token.push(match next {
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    c => c,
                });
                started = true;
            }
            '\'' | '"' if quote == Some(c) => quote = None,
            '\'' | '"' if quote.is_none() => {
                quote = Some(c);
                started = true;
            }
            c if c.is_whitespace() && quote.is_none() => {
                ensure!(c != '\n' && c != '\r', "每次只执行一条 Redis 命令");
                if started {
                    args.push(std::mem::take(&mut token));
                    started = false;
                }
            }
            c => {
                token.push(c);
                started = true;
            }
        }
    }
    ensure!(quote.is_none(), "Redis 命令引号未闭合");
    if started {
        args.push(token);
    }
    ensure!(
        !args.is_empty() && !args[0].is_empty(),
        "Redis 命令不能为空"
    );
    Ok(args)
}
fn value_cell(value: &RedisValue) -> Cell {
    match value {
        RedisValue::Nil => Cell::Null,
        RedisValue::BulkString(bytes) => match String::from_utf8(bytes.clone()) {
            Ok(text) => Cell::Text(text),
            Err(_) => Cell::Binary(bytes.clone()),
        },
        RedisValue::Int(value) => Cell::Text(value.to_string()),
        RedisValue::SimpleString(text) => Cell::Text(text.clone()),
        RedisValue::Okay => Cell::Text("OK".into()),
        RedisValue::Array(values) | RedisValue::Set(values) => Cell::Text(
            Value::Array(
                values
                    .iter()
                    .map(|value| match value_cell(value) {
                        Cell::Null => Value::Null,
                        cell => Value::String(cell.text()),
                    })
                    .collect(),
            )
            .to_string(),
        ),
        value => Cell::Text(format!("{value:?}")),
    }
}
fn result(value: RedisValue) -> ResultSet {
    let values = match value {
        RedisValue::Array(values) | RedisValue::Set(values) => values,
        value => vec![value],
    };
    let mut result = ResultSet {
        columns: vec!["value".into()],
        ..Default::default()
    };
    for value in values {
        result.push(vec![value_cell(&value)]);
    }
    result
}
impl DatabaseDriver for RedisDriver {
    fn execute(&mut self, text: &str, cancel: &AtomicBool) -> Execution {
        let args = match parse_command(text) {
            Ok(value) => value,
            Err(error) => return syntax_error(error),
        };
        if [
            "SUBSCRIBE",
            "PSUBSCRIBE",
            "SSUBSCRIBE",
            "MONITOR",
            "AUTH",
            "HELLO",
        ]
        .iter()
        .any(|name| args[0].eq_ignore_ascii_case(name))
        {
            return syntax_error(anyhow::anyhow!(
                "该编辑器不支持订阅/监视或认证命令；认证请编辑连接配置"
            ));
        }
        let outcome = self.runtime.block_on(interruptible(cancel, async {
            let value: RedisValue = self
                .connection
                .query(redis::cmd(&args[0]).arg(&args[1..]))
                .await?;
            Ok(result(value))
        }));
        execution(outcome, cancel)
    }
    fn browse(&mut self, request: &catalog::BrowseRequest) -> Result<BrowseReply> {
        if let Some(name) = request.database() {
            let db = name.parse::<u32>().context("无效的 Redis 库号")?;
            if db != self.database {
                ensure!(
                    matches!(self.connection, RedisConnection::Direct(_)),
                    "Redis 集群连接使用 0 号库"
                );
                self.runtime
                    .block_on(self.connection.query::<()>(redis::cmd("SELECT").arg(db)))
                    .with_context(|| format!("无法切换到 Redis {db} 号库"))?;
                self.database = db;
            }
        }
        if let catalog::BrowseRequest::Commit {
            columns, changes, ..
        } = request
        {
            return Ok(BrowseReply::Commit(self.runtime.block_on(bounded_commit(
                edit::commit(&mut self.connection, columns, changes),
            ))));
        }
        self.runtime.block_on(interruptible(&AtomicBool::new(false), async {
            match request {
                catalog::BrowseRequest::Databases => Ok(BrowseReply::Names(self.connection.database_names(self.database).await?)),
                catalog::BrowseRequest::Tables { database, .. } => Ok(BrowseReply::Tables(vec![CatalogEntry::new(database, None, "keys".into(), vec![database.clone()])])),
                catalog::BrowseRequest::Data { page, .. } | catalog::BrowseRequest::RedisScan { page, .. } => {
                    let offset = usize::try_from(*page).ok().and_then(|page| page.checked_mul(catalog::TABLE_PAGE_SIZE)).context("分页位置超出范围")?;
                    let end = offset.checked_add(catalog::TABLE_PAGE_SIZE + 1).context("分页位置超出范围")?;
                    let (pattern, kind) = match request {
                        catalog::BrowseRequest::RedisScan { pattern, kind, .. } => (pattern.as_str(), kind.as_deref()),
                        _ => ("", None),
                    };
                    let keys = self.connection.scan_keys(end, pattern, kind).await?;
                    let mut data = ResultSet { columns: edit::metadata().columns.iter().map(|column| column.name.clone()).collect(), ..Default::default() };
                    for key in keys.into_iter().skip(offset).take(catalog::TABLE_PAGE_SIZE + 1) {
                        let snapshot = self.connection.query(redis::cmd("EVAL").arg(edit::SNAPSHOT).arg(1).arg(&key)).await?;
                        if let Some(row) = edit::snapshot_row(key, snapshot)? { data.push(row); }
                    }
                    Ok(editable_data(data, *page, edit::metadata()))
                }
                catalog::BrowseRequest::Structure { .. } => Ok(BrowseReply::Structure { columns: json_rows(&[serde_json::json!({"字段":"key", "说明":"键名；已有键不可改名"}), serde_json::json!({"字段":"type", "说明":"string/list/hash/set/zset/stream；已有键类型不可修改"}), serde_json::json!({"字段":"value", "说明":"完整值；集合使用 JSON 数组；二进制集合成员使用 $binary 十六进制对象"}), serde_json::json!({"字段":"ttl", "说明":"正整数秒；-1 永久；未编辑时保留原过期时间"})]), indexes: ResultSet::default() }),
                _ => anyhow::bail!("Redis 浏览视图不支持此操作，请使用 Redis 命令"),
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quoted_commands_keep_empty_unicode_and_escaped_arguments() {
        assert_eq!(
            parse_command("SET key \"中文 value\"").unwrap(),
            ["SET", "key", "中文 value"]
        );
        assert_eq!(parse_command("SET key ''").unwrap(), ["SET", "key", ""]);
        assert_eq!(
            parse_command(r#"["SET","key","a\nb"]"#).unwrap(),
            ["SET", "key", "a\nb"]
        );
        assert!(parse_command("GET 'key").is_err());
        assert!(parse_command("SET a 1\nDEL a").is_err());
        assert_eq!(
            value_cell(&RedisValue::BulkString(vec![0xff])),
            Cell::Binary(vec![0xff])
        );
        assert_eq!(value_cell(&RedisValue::Nil), Cell::Null);
    }
}
