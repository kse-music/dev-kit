use super::*;
use mongodb::{
    Client,
    bson::{Bson, Document, doc},
    options::{ClientOptions, Credential, ServerAddress, Tls, TlsOptions},
};

pub(in crate::database) fn connect_mongo(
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
        }),
        "MongoDB".into(),
        no_cancel_connection(),
    ))
}
struct MongoDriver {
    runtime: tokio::runtime::Runtime,
    client: Client,
    database: String,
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
        let reply = db.run_command(doc! { "getMore": id, "collection": collection, "batchSize": (limit - values.len()) as i64 }).await?;
        cursor = reply.get_document("cursor")?.clone();
    }
    Ok(values)
}
impl DatabaseDriver for MongoDriver {
    fn execute(&mut self, text: &str, cancel: &AtomicBool) -> Execution {
        let input = match parse_command(text) {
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
    fn browse(&mut self, request: &catalog::BrowseRequest) -> Result<BrowseReply> {
        if let catalog::BrowseRequest::Commit {
            table,
            columns,
            changes,
        } = request
        {
            let plan = mongo_plan(columns, changes);
            return Ok(BrowseReply::Commit(match plan {
                Ok(plan) => {
                    self.runtime
                        .block_on(bounded_commit(mongo_commit(&self.client, table, plan)))
                }
                Err(error) => write_failure(WriteFailure::Rejected(error), 0),
            }));
        }
        self.runtime.block_on(interruptible(&AtomicBool::new(false), async {
            match request {
                catalog::BrowseRequest::Databases => {
                    let reply = self.client.database("admin").run_command(doc! { "listDatabases": 1, "nameOnly": true, "authorizedDatabases": true }).await?;
                    Ok(BrowseReply::Names(reply.get_array("databases")?.iter().filter_map(|value| value.as_document()?.get_str("name").ok().map(str::to_string)).collect()))
                }
                catalog::BrowseRequest::Tables { database, .. } => {
                    let names = command(&self.client, database, doc! { "listCollections": 1, "nameOnly": true, "authorizedCollections": true }, ROW_LIMIT).await?;
                    Ok(BrowseReply::Tables(names.iter().filter_map(|value| {
                        let name = value["name"].as_str()?;
                        Some(CatalogEntry::new(database, None, name.into(), vec![value["type"].as_str().unwrap_or_default().into()]))
                    }).collect()))
                }
                catalog::BrowseRequest::Data { table, page } => {
                    let offset = page.checked_mul(catalog::TABLE_PAGE_SIZE as u64).and_then(|value| i64::try_from(value).ok()).context("分页位置超出范围")?;
                    let rows = raw_command(&self.client, &table.database, doc! { "find": &table.name, "filter": {}, "sort": { "_id": 1 }, "skip": offset, "limit": (catalog::TABLE_PAGE_SIZE + 1) as i64 }, catalog::TABLE_PAGE_SIZE + 1).await?;
                    let mut result = ResultSet { columns: vec!["document".into()], ..Default::default() };
                    for row in rows { result.push(vec![Cell::Text(serde_json::to_string_pretty(&row.into_canonical_extjson())?)]); }
                    Ok(editable_data(result, *page, mongo_metadata()))
                }
                catalog::BrowseRequest::Structure { table } => {
                    let sample = command(&self.client, &table.database, doc! { "find": &table.name, "limit": 1 }, 1).await?;
                    let indexes = command(&self.client, &table.database, doc! { "listIndexes": &table.name }, ROW_LIMIT).await?;
                    let fields: Vec<Value> = sample.first().and_then(Value::as_object).into_iter().flat_map(|object| object.iter()).map(|(name, value)| serde_json::json!({"字段": name, "样本值": value})).collect();
                    Ok(BrowseReply::Structure { columns: json_rows(&fields), indexes: json_rows(&indexes) })
                }
                _ => anyhow::bail!("MongoDB 浏览视图不支持此操作，请使用 JSON 命令"),
            }
        }))
    }
}

fn mongo_metadata() -> EditMetadata {
    edit_metadata(&[("document", false, true)], 0, vec![])
}
fn mongo_document(text: &str) -> Result<Document> {
    Ok(
        Document::try_from(json_object(text)?.as_object().unwrap().clone())
            .context("MongoDB Extended JSON 格式错误")?,
    )
}
enum MongoEdit {
    Insert(Document),
    Replace {
        original: Document,
        document: Document,
    },
    Delete(Document),
}
fn mongo_plan(columns: &[String], changes: &[RowChange]) -> Result<Vec<MongoEdit>> {
    mongo_metadata().validate(columns, changes)?;
    changes
        .iter()
        .map(|change| {
            Ok(match change {
                RowChange::Insert { values } => {
                    let mut document = mongo_document(edit_text(&values[0])?)?;
                    if !document.contains_key("_id") {
                        document.insert("_id", mongodb::bson::oid::ObjectId::new());
                    }
                    MongoEdit::Insert(document)
                }
                RowChange::Update { original, values } => {
                    let original = mongo_document(cell_text(&original[0])?)?;
                    let document = mongo_document(edit_text(&values[0])?)?;
                    ensure!(
                        original.contains_key("_id") && original.get("_id") == document.get("_id"),
                        "已有文档的 _id 不能修改或删除"
                    );
                    MongoEdit::Replace { original, document }
                }
                RowChange::Delete { original } => {
                    let document = mongo_document(cell_text(&original[0])?)?;
                    ensure!(
                        document.contains_key("_id"),
                        "原始文档缺少 _id，无法安全删除"
                    );
                    MongoEdit::Delete(document)
                }
            })
        })
        .collect()
}
fn mongo_write_error(error: mongodb::error::Error) -> WriteFailure {
    if matches!(error.kind.as_ref(), mongodb::error::ErrorKind::Command(_)) {
        WriteFailure::Rejected(error.into())
    } else {
        WriteFailure::Unknown(error.into())
    }
}
async fn mongo_commit(client: &Client, table: &TableRef, plan: Vec<MongoEdit>) -> CommitOutcome {
    let database = client.database(&table.database);
    let total = plan.len();
    for (done, edit) in plan.into_iter().enumerate() {
        let (request, inserting) = match edit {
            MongoEdit::Insert(document) => (
                doc! { "insert": &table.name, "documents": [document], "ordered": true },
                true,
            ),
            edit => {
                let (original, document) = match edit {
                    MongoEdit::Replace { original, document } => (original, Some(document)),
                    MongoEdit::Delete(original) => (original, None),
                    _ => unreachable!(),
                };
                let mut request = doc! { "findAndModify": &table.name, "query": { "_id": original.get("_id").unwrap().clone(), "$expr": { "$eq": ["$$ROOT", { "$literal": original }] } }, "upsert": false };
                if let Some(document) = document {
                    request.insert("update", document);
                } else {
                    request.insert("remove", true);
                }
                (request, false)
            }
        };
        let reply = match database.run_command(request).await {
            Ok(reply) => reply,
            Err(error) => return write_failure(mongo_write_error(error), done),
        };
        if let Ok(error) = reply.get_document("writeConcernError") {
            return write_failure(
                WriteFailure::Unknown(anyhow::anyhow!(
                    "写入未获确认：{}",
                    error.get_str("errmsg").unwrap_or("服务端确认失败")
                )),
                done,
            );
        }
        if let Ok(errors) = reply.get_array("writeErrors") {
            if let Some(error) = errors.first().and_then(Bson::as_document) {
                return write_failure(
                    WriteFailure::Rejected(anyhow::anyhow!(
                        "{}",
                        error.get_str("errmsg").unwrap_or("写入被拒绝")
                    )),
                    done,
                );
            }
        }
        if inserting
            && reply
                .get_i32("n")
                .map(i64::from)
                .or_else(|_| reply.get_i64("n"))
                .ok()
                != Some(1)
        {
            return write_failure(
                WriteFailure::Unknown(anyhow::anyhow!("服务端未确认新增文档数量，请核对集合")),
                done,
            );
        }
        let applied = inserting || matches!(reply.get("value"), Some(Bson::Document(_)));
        if !applied {
            return write_failure(
                WriteFailure::Rejected(anyhow::anyhow!(
                    "文档已被其他客户端修改或删除，请刷新后重试"
                )),
                done,
            );
        }
    }
    CommitOutcome::Committed { rows: total }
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
