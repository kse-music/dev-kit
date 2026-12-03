mod browse;
pub mod catalog;
mod edit;
mod transfer;

pub use edit::validate_mongo_document_edit;

use crate::database::catalog::{BrowseReply, BrowseRequest};
use crate::database::nosql::{
    execution, interruptible, json_rows, no_cancel_connection, syntax_error,
};
use crate::database::{
    CancelAction, Cell, DatabaseDriver, Execution, MongoConfig, ROW_LIMIT, ResultSet,
};
use anyhow::{Context, Result, ensure};
use mongodb::{
    Client,
    bson::{Bson, Document, doc},
    options::{ClientOptions, Credential, ServerAddress, Tls, TlsOptions},
};
use serde_json::Value;
use std::{sync::atomic::AtomicBool, time::Duration};

pub(super) fn connect(
    config: &MongoConfig,
    password: &str,
) -> Result<(Box<dyn DatabaseDriver>, String, CancelAction)> {
    ensure!(
        !config.user.is_empty() || password.is_empty(),
        "使用 MongoDB 密码时请填写用户名"
    );
    // MongoDB monitors must keep running while the command worker waits for input.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("devkit-mongodb")
        .enable_all()
        .build()?;
    let mut options = ClientOptions::builder()
        .hosts(vec![ServerAddress::Tcp {
            host: config.host.clone(),
            port: Some(config.port),
        }])
        .connect_timeout(Duration::from_secs(8))
        .server_selection_timeout(Duration::from_secs(8))
        .retry_reads(false)
        .retry_writes(false)
        .app_name("DevKit".to_string())
        .build();
    if !config.user.is_empty() {
        options.credential = Some(
            Credential::builder()
                .username(config.user.clone())
                .password(password.to_string())
                .source(config.auth_database.clone())
                .build(),
        );
    }
    if config.tls {
        options.tls = Some(Tls::Enabled(TlsOptions::default()));
    }
    let client = {
        let _entered = runtime.enter();
        Client::with_options(options)?
    };
    runtime
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(10), async {
                client
                    .database(&config.database)
                    .run_command(doc! { "ping": 1 })
                    .await
            })
            .await
        })
        .context("MongoDB 连接测试超时")?
        .context("MongoDB 连接失败")?;
    Ok((
        Box::new(MongoDriver {
            runtime,
            client,
            database: config.database.clone(),
            sharded: None,
        }),
        "MongoDB".into(),
        no_cancel_connection(),
    ))
}
struct MongoDriver {
    runtime: tokio::runtime::Runtime,
    client: Client,
    database: String,
    sharded: Option<bool>,
}

fn parse_command(command: &str) -> Result<Document> {
    let value: Value =
        serde_json::from_str(command).context("请输入 JSON 对象形式的 MongoDB 命令")?;
    ensure!(value.is_object(), "MongoDB 命令必须是 JSON 对象");
    let document = Document::try_from(value.as_object().unwrap().clone())
        .context("MongoDB Extended JSON 格式错误")?;
    ensure!(!document.is_empty(), "MongoDB 命令不能为空");
    Ok(document)
}
async fn command(
    client: &Client,
    database: &str,
    command: Document,
    limit: usize,
) -> Result<Vec<Value>> {
    Ok(raw_command(client, database, command, limit)
        .await?
        .into_iter()
        .map(Bson::into_relaxed_extjson)
        .collect())
}
async fn raw_command(
    client: &Client,
    database: &str,
    command: Document,
    limit: usize,
) -> Result<Vec<Bson>> {
    let db = client.database(database);
    let reply = db.run_command(command).await?;
    check_write_reply(&reply)?;
    let Ok(cursor) = reply.get_document("cursor") else {
        return Ok(vec![Bson::Document(reply)]);
    };
    let mut cursor = cursor.clone();
    let mut values = Vec::new();
    loop {
        let batch = cursor
            .get_array("firstBatch")
            .or_else(|_| cursor.get_array("nextBatch"))?;
        values.extend(
            batch
                .iter()
                .take(limit.saturating_sub(values.len()))
                .cloned(),
        );
        let id = cursor.get_i64("id")?;
        if id == 0 {
            break;
        }
        let namespace = cursor.get_str("ns")?;
        let collection = namespace
            .split_once('.')
            .context("MongoDB 游标缺少集合名")?
            .1;
        if values.len() >= limit {
            db.run_command(doc! { "killCursors": collection, "cursors": [id] })
                .await?;
            break;
        }
        let mut next = doc! { "getMore": id, "collection": collection };
        if let Ok(batch_size) = i64::try_from(limit - values.len()) {
            next.insert("batchSize", batch_size);
        }
        let reply = db.run_command(next).await?;
        cursor = reply.get_document("cursor")?.clone();
    }
    Ok(values)
}

fn check_write_reply(reply: &Document) -> Result<()> {
    if let Ok(errors) = reply.get_array("writeErrors") {
        if let Some(error) = errors.first().and_then(Bson::as_document) {
            anyhow::bail!(
                "MongoDB 写入失败：{}；批量操作可能部分生效，请核对结果",
                error.get_str("errmsg").unwrap_or("服务端拒绝写入")
            );
        }
    }
    if let Ok(error) = reply.get_document("writeConcernError") {
        anyhow::bail!(
            "MongoDB 写入未获确认：{}；请核对服务端结果",
            error.get_str("errmsg").unwrap_or("写入确认失败")
        );
    }
    Ok(())
}
impl MongoDriver {
    fn execute_command(&self, input: Result<Document>, cancel: &AtomicBool) -> Execution {
        let input = match input {
            Ok(value) => value,
            Err(error) => return syntax_error(error),
        };
        let result = self.runtime.block_on(interruptible(cancel, async {
            Ok(json_rows(
                &command(&self.client, &self.database, input, ROW_LIMIT + 1).await?,
            ))
        }));
        execution(result, cancel)
    }
}

impl DatabaseDriver for MongoDriver {
    fn execute(&mut self, text: &str, cancel: &AtomicBool) -> Execution {
        self.execute_command(parse_command(text), cancel)
    }
    fn explain(&mut self, text: &str, cancel: &AtomicBool) -> Execution {
        let input = match parse_command(text) {
            Ok(value) => value,
            Err(error) => return syntax_error(error),
        };
        let result = self.runtime.block_on(interruptible(cancel, async {
            let plan = self
                .client
                .database(&self.database)
                .run_command(doc! { "explain": input, "verbosity": "queryPlanner" })
                .await?;
            let json = serde_json::to_string_pretty(&Bson::Document(plan).into_relaxed_extjson())?;
            let mut result = ResultSet {
                columns: vec!["EXPLAIN".into()],
                ..Default::default()
            };
            result.push(vec![Cell::Text(json)]);
            Ok(result)
        }));
        execution(result, cancel)
    }
    fn browse(&mut self, request: &BrowseRequest) -> Result<BrowseReply> {
        self.browse_request(request)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mongo_commands_preserve_order_and_extended_json() {
        let doc = parse_command(
            r#"{"find":"users","filter":{"_id":{"$oid":"507f1f77bcf86cd799439011"}}}"#,
        )
        .unwrap();
        assert_eq!(doc.keys().next().unwrap(), "find");
        assert!(matches!(
            doc.get_document("filter").unwrap().get("_id"),
            Some(Bson::ObjectId(_))
        ));
        assert!(parse_command("db.users.find({})").is_err());
        assert!(parse_command("[]").is_err());
    }
}
