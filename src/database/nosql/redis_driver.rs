use super::*;
use redis::{
    AsyncConnectionConfig, Client, ConnectionAddr, IntoConnectionInfo, RedisConnectionInfo,
    Value as RedisValue, aio::MultiplexedConnection,
};
#[path = "redis_edit.rs"]
mod edit;

pub(in crate::database) fn connect_redis(
    config: &RedisConfig,
    password: &str,
) -> Result<(Box<dyn DatabaseDriver>, String, CancelAction)> {
    let runtime = runtime()?;
    let mut settings = RedisConnectionInfo::default().set_db(config.database.into());
    if !config.user.is_empty() {
        settings = settings.set_username(&config.user);
    }
    if !password.is_empty() {
        settings = settings.set_password(password);
    }
    let address = if config.tls {
        ConnectionAddr::TcpTls {
            host: config.host.clone(),
            port: config.port,
            insecure: false,
            tls_params: None,
        }
    } else {
        ConnectionAddr::Tcp(config.host.clone(), config.port)
    };
    let info = (config.host.as_str(), config.port)
        .into_connection_info()?
        .set_addr(address)
        .set_redis_settings(settings);
    let client = Client::open(info)?;
    let mut connection = runtime
        .block_on(
            client.get_multiplexed_async_connection_with_config(
                &AsyncConnectionConfig::new()
                    .set_connection_timeout(Some(Duration::from_secs(8)))
                    .set_response_timeout(Some(QUERY_TIMEOUT)),
            ),
        )
        .context("Redis 连接失败")?;
    let pong: String = runtime
        .block_on(redis::cmd("PING").query_async(&mut connection))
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
struct RedisDriver {
    runtime: tokio::runtime::Runtime,
    connection: MultiplexedConnection,
    database: u32,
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
            let value: RedisValue = redis::cmd(&args[0])
                .arg(&args[1..])
                .query_async(&mut self.connection)
                .await?;
            Ok(result(value))
        }));
        execution(outcome, cancel)
    }
    fn browse(&mut self, request: &catalog::BrowseRequest) -> Result<BrowseReply> {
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
                catalog::BrowseRequest::Databases => Ok(BrowseReply::Names(vec![self.database.to_string()])),
                catalog::BrowseRequest::Tables { database, .. } => Ok(tables(database, vec!["keys".into()])),
                catalog::BrowseRequest::Data { page, .. } => {
                    let offset = usize::try_from(*page).ok().and_then(|page| page.checked_mul(catalog::TABLE_PAGE_SIZE)).context("分页位置超出范围")?;
                    let end = offset.checked_add(catalog::TABLE_PAGE_SIZE + 1).context("分页位置超出范围")?;
                    let mut keys = Vec::<Vec<u8>>::new();
                    let mut seen = std::collections::HashSet::new();
                    let mut cursor = 0u64;
                    loop {
                        let (next, batch): (u64, Vec<Vec<u8>>) = redis::cmd("SCAN").arg(cursor).arg("COUNT").arg(100).query_async(&mut self.connection).await?;
                        for key in batch { if seen.insert(key.clone()) { keys.push(key); } }
                        cursor = next;
                        if cursor == 0 || keys.len() >= end { break; }
                    }
                    let mut data = ResultSet { columns: edit::metadata().columns.iter().map(|column| column.name.clone()).collect(), ..Default::default() };
                    for key in keys.into_iter().skip(offset).take(catalog::TABLE_PAGE_SIZE + 1) {
                        let snapshot = redis::cmd("EVAL").arg(edit::SNAPSHOT).arg(1).arg(&key).query_async(&mut self.connection).await?;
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
