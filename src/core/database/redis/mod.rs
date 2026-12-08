mod connection;
mod edit;
mod scan;
pub use edit::validate_redis_key_edit;

use crate::database::catalog::{BrowseReply, BrowseRequest, CatalogEntry, TABLE_PAGE_SIZE};
use crate::database::nosql::editing::bounded_commit;
use crate::database::nosql::{
    editable_data, execution, interruptible, json_rows, no_cancel_connection, runtime, syntax_error,
};
use crate::database::{
    CancelAction, Cell, DatabaseDriver, Execution, QUERY_TIMEOUT, RedisConfig, ResultSet,
};
use anyhow::{Context, Result, ensure};
use connection::RedisConnection;
use redis::Value as RedisValue;
use scan::KeyScan;
use serde_json::Value;
use std::sync::atomic::AtomicBool;

pub(super) fn connect(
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
            key_scan: None,
        }),
        "Redis".into(),
        no_cancel_connection(),
    ))
}

struct RedisDriver {
    runtime: tokio::runtime::Runtime,
    connection: RedisConnection,
    database: u32,
    key_scan: Option<KeyScan>,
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

fn editor_command(text: &str) -> Result<Vec<String>> {
    let args = parse_command(text)?;
    ensure!(
        !matches!(
            args[0].to_ascii_uppercase().as_str(),
            "SUBSCRIBE" | "PSUBSCRIBE" | "SSUBSCRIBE" | "MONITOR" | "AUTH" | "HELLO"
        ),
        "该编辑器不支持订阅/监视或认证命令；认证请编辑连接配置"
    );
    Ok(args)
}

pub(crate) fn validate_chat_command(text: &str) -> Result<()> {
    editor_command(text).map(drop)
}

pub fn is_simple_read_query(text: &str) -> bool {
    let Ok(args) = parse_command(text) else {
        return false;
    };
    matches!(
        args[0].to_ascii_uppercase().as_str(),
        "PING"
            | "DBSIZE"
            | "SCAN"
            | "EXISTS"
            | "TYPE"
            | "TTL"
            | "PTTL"
            | "GET"
            | "MGET"
            | "GETRANGE"
            | "STRLEN"
            | "HGET"
            | "HMGET"
            | "HGETALL"
            | "HEXISTS"
            | "HKEYS"
            | "HLEN"
            | "HSCAN"
            | "HVALS"
            | "LINDEX"
            | "LLEN"
            | "LRANGE"
            | "SCARD"
            | "SISMEMBER"
            | "SMISMEMBER"
            | "SMEMBERS"
            | "SSCAN"
            | "ZCARD"
            | "ZCOUNT"
            | "ZRANGE"
            | "ZREVRANGE"
            | "ZRANGEBYSCORE"
            | "ZSCAN"
            | "ZSCORE"
            | "XLEN"
            | "XRANGE"
            | "XREVRANGE"
    )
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
        let args = match editor_command(text) {
            Ok(value) => value,
            Err(error) => return syntax_error(error),
        };
        let outcome = self.runtime.block_on(interruptible(cancel, async {
            let value: RedisValue = self
                .connection
                .query(redis::cmd(&args[0]).arg(&args[1..]))
                .await?;
            Ok(result(value))
        }));
        execution(outcome, cancel)
    }
    fn browse(&mut self, request: &BrowseRequest) -> Result<BrowseReply> {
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
                self.key_scan = None;
            }
        }
        if let BrowseRequest::Commit {
            columns, changes, ..
        } = request
        {
            self.key_scan = None;
            return Ok(BrowseReply::Commit(self.runtime.block_on(bounded_commit(
                edit::commit(&mut self.connection, columns, changes),
            ))));
        }
        self.runtime.block_on(interruptible(&AtomicBool::new(false), async {
            match request {
                BrowseRequest::Databases => Ok(BrowseReply::Names(self.connection.database_names(self.database).await?)),
                BrowseRequest::RedisDatabases { only } => Ok(BrowseReply::RedisDatabases(self.connection.databases_with_key_counts(self.database, only.as_deref()).await?)),
                BrowseRequest::Tables { database, .. } => Ok(BrowseReply::Tables(vec![CatalogEntry::new(database, None, "keys".into(), vec![database.clone()])])),
                BrowseRequest::Data { page, .. } | BrowseRequest::RedisScan { page, .. } => {
                    let (pattern, kind, restart) = match request {
                        BrowseRequest::RedisScan { pattern, kind, restart, .. } => (pattern.as_str(), kind.as_deref(), *restart),
                        _ => ("", None, true),
                    };
                    key_page(&mut self.connection, &mut self.key_scan, *page, pattern, kind, restart).await
                }
                BrowseRequest::Structure { .. } => Ok(BrowseReply::Structure { columns: json_rows(&[serde_json::json!({"字段":"key", "说明":"键名；已有键不可改名"}), serde_json::json!({"字段":"type", "说明":"string/list/hash/set/zset/stream；已有键类型不可修改"}), serde_json::json!({"字段":"value", "说明":"完整值；集合使用 JSON 数组；二进制集合成员使用 $binary 十六进制对象"}), serde_json::json!({"字段":"ttl", "说明":"正整数秒；-1 永久；未编辑时保留原过期时间"})]), indexes: ResultSet::default() }),
                _ => anyhow::bail!("Redis 浏览视图不支持此操作，请使用 Redis 命令"),
            }
        }))
    }
}

async fn key_page(
    connection: &mut RedisConnection,
    cache: &mut Option<KeyScan>,
    page: u64,
    pattern: &str,
    kind: Option<&str>,
    restart: bool,
) -> Result<BrowseReply> {
    const SNAPSHOT_BATCH: usize = 16;
    let offset = usize::try_from(page)
        .ok()
        .and_then(|page| page.checked_mul(TABLE_PAGE_SIZE))
        .context("分页位置超出范围")?;
    let end = offset
        .checked_add(TABLE_PAGE_SIZE + 1)
        .context("分页位置超出范围")?;
    let cached = cache
        .take()
        .filter(|scan| !restart && scan.matches(pattern, kind));
    let mut from_cache = cached.is_some();
    let mut scan = cached.unwrap_or_else(|| KeyScan::new(pattern, kind));
    let editing = edit::metadata();
    loop {
        let keys = scan.keys(connection, offset, end).await?;
        let mut data = ResultSet {
            columns: editing
                .columns
                .iter()
                .map(|column| column.name.clone())
                .collect(),
            ..Default::default()
        };
        for keys in keys.chunks(SNAPSHOT_BATCH) {
            for (key, snapshot) in keys.iter().zip(connection.snapshots(keys).await?) {
                if let Some(row) = edit::snapshot_row(key.to_vec(), snapshot)? {
                    data.push(row);
                }
            }
        }
        if !from_cache || data.rows.len() == keys.len() {
            *cache = scan.cacheable().then_some(scan);
            return Ok(editable_data(data, page, editing));
        }
        // A cached key can expire between pages. Retry once with fresh page boundaries.
        from_cache = false;
        scan = KeyScan::new(pattern, kind);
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

    #[test]
    fn chat2db_checks_redis_commands_with_the_editor_parser() {
        for command in [
            r#"["get","有空格的 键"]"#,
            "SCAN 0 MATCH item:* COUNT 50",
            "HGETALL profile",
        ] {
            assert!(is_simple_read_query(command), "{command}");
            assert!(validate_chat_command(command).is_ok(), "{command}");
        }
        for command in [
            "SET key value",
            r#"["GETEX","key","PERSIST"]"#,
            "SORT key STORE other",
            "SELECT 2",
            "EVAL script 0",
        ] {
            assert!(!is_simple_read_query(command), "{command}");
        }
        for command in [
            "GET key\nDEL key",
            r#"["SCAN",0]"#,
            "AUTH placeholder",
            r#"["SUBSCRIBE","channel"]"#,
        ] {
            assert!(!is_simple_read_query(command), "{command}");
            assert!(validate_chat_command(command).is_err(), "{command}");
        }
    }
}
