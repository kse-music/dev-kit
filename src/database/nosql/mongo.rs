use super::*;
use catalog::{
    TableChange,
    mongo::{self, Find, Operation},
};
use futures::{StreamExt, TryStreamExt, stream};
use mongodb::{
    Client,
    bson::{Bson, Document, doc},
    options::{ClientOptions, Credential, ServerAddress, Tls, TlsOptions},
};
use std::{
    fs::File,
    io::{BufReader, BufWriter, Write},
    path::Path,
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
        if let catalog::BrowseRequest::ChangeTable {
            table,
            change: change @ (TableChange::Copy(_) | TableChange::CopyCollectionStructure(_)),
        } = request
        {
            return self
                .runtime
                .block_on(change_collection(&self.client, table, change));
        }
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
                catalog::BrowseRequest::Tables { database, .. } => collection_entries(&self.client, database).await,
                catalog::BrowseRequest::Data { table, page } => find_page(&self.client, table, *page, &Find::default()).await,
                catalog::BrowseRequest::MongoFind { table, page, find } => find_page(&self.client, table, *page, find).await,
                catalog::BrowseRequest::ChangeTable { table, change } => change_collection(&self.client, table, change).await,
                catalog::BrowseRequest::Mongo(operation) => operate(&self.client, operation).await,
                catalog::BrowseRequest::Structure { table } => {
                    let sample = command(&self.client, &table.database, doc! { "find": &table.name, "limit": 1 }, 1).await?;
                    let indexes = match command(&self.client, &table.database, doc! { "listIndexes": &table.name }, usize::MAX).await {
                        Err(error) if error.downcast_ref::<mongodb::error::Error>().is_some_and(|error| matches!(error.kind.as_ref(), mongodb::error::ErrorKind::Command(command) if command.code == 166)) => Vec::new(),
                        result => result?,
                    };
                    let fields: Vec<Value> = sample.first().and_then(Value::as_object).into_iter().flat_map(|object| object.iter()).map(|(name, value)| serde_json::json!({"字段": name, "样本值": value})).collect();
                    Ok(BrowseReply::Structure { columns: json_rows(&fields), indexes: json_rows(&indexes) })
                }
                _ => anyhow::bail!("MongoDB 浏览视图不支持此操作，请使用 JSON 命令"),
            }
        }))
    }
}

async fn collection_entries(client: &Client, database: &str) -> Result<BrowseReply> {
    let definitions = command(
        client,
        database,
        doc! { "listCollections": 1, "nameOnly": true, "authorizedCollections": true },
        usize::MAX,
    )
    .await?;
    let mut entries: Vec<_> = definitions
        .iter()
        .filter_map(|value| {
            let name = value["name"].as_str()?;
            Some(CatalogEntry::new(
                database,
                None,
                name.into(),
                vec![value["type"].as_str().unwrap_or_default().into()],
            ))
        })
        .collect();
    entries.sort_by(|a, b| a.table.name.cmp(&b.table.name));
    let candidates: Vec<_> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.details[0] != "view" && !entry.table.name.starts_with("system."))
        .map(|(index, entry)| (index, entry.table.name.clone()))
        .collect();
    let mut stats = stream::iter(candidates.into_iter().map(|(index, name)| async move {
        (index, collection_stats(client, database, &name).await)
    }))
    .buffer_unordered(8);
    let deadline = tokio::time::sleep(Duration::from_secs(3));
    tokio::pin!(deadline);
    let mut logged = false;
    loop {
        tokio::select! {
            _ = &mut deadline => {
                log::debug!("MongoDB 集合统计超时，保留已读取的目录和统计");
                break;
            }
            item = stats.next() => match item {
                Some((index, Ok(values))) => entries[index].details.extend(values),
                Some((_, Err(error))) if !logged => {
                    log::debug!("部分 MongoDB 集合统计不可用：{error:#}");
                    logged = true;
                }
                Some((_, Err(_))) => {}
                None => break,
            }
        }
    }
    Ok(BrowseReply::Tables(entries))
}

async fn collection_stats(client: &Client, database: &str, name: &str) -> Result<Vec<String>> {
    let rows = raw_command(client, database, doc! {
        "aggregate": name,
        "pipeline": [
            { "$collStats": { "storageStats": {} } },
            { "$project": { "_id": 0, "count": "$storageStats.count", "capped": "$storageStats.capped", "size": "$storageStats.size", "storageSize": "$storageStats.storageSize", "nindexes": "$storageStats.nindexes", "totalIndexSize": "$storageStats.totalIndexSize" } },
        ],
        "cursor": {},
        "maxTimeMS": 1500,
    }, usize::MAX).await?;
    let rows: Vec<_> = rows.iter().filter_map(Bson::as_document).collect();
    let sum = |key: &str| collection_stat_values(&rows, key).reduce(u64::saturating_add);
    let number = |value: Option<u64>| value.map_or_else(String::new, |value| value.to_string());
    let bytes = |key: &str| sum(key).map_or_else(String::new, format_collection_size);
    let capped = rows.iter().find_map(|row| row.get_bool("capped").ok());
    Ok(vec![
        number(sum("count")),
        capped
            .map_or("", |value| if value { "是" } else { "否" })
            .into(),
        bytes("size"),
        bytes("storageSize"),
        number(collection_stat_values(&rows, "nindexes").max()),
        bytes("totalIndexSize"),
    ])
}

fn collection_stat_values<'a>(
    rows: &'a [&Document],
    key: &'a str,
) -> impl Iterator<Item = u64> + 'a {
    rows.iter().filter_map(move |row| match row.get(key)? {
        Bson::Int32(n) => u64::try_from(*n).ok(),
        Bson::Int64(n) => u64::try_from(*n).ok(),
        _ => None,
    })
}

fn format_collection_size(bytes: u64) -> String {
    let mut size = bytes as f64;
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    for unit in ["KiB", "MiB", "GiB"] {
        size /= 1024.;
        if size < 1024. {
            return format!("{size:.2} {unit}");
        }
    }
    format!("{:.2} TiB", size / 1024.)
}

async fn find_page(
    client: &Client,
    table: &TableRef,
    page: u64,
    find: &Find,
) -> Result<BrowseReply> {
    let (filter, sort) = find.documents()?;
    let offset = page
        .checked_mul(catalog::TABLE_PAGE_SIZE as u64)
        .and_then(|value| i64::try_from(value).ok())
        .context("分页位置超出范围")?;
    let rows = raw_command(client, &table.database, doc! { "find": &table.name, "filter": filter, "sort": sort, "skip": offset, "limit": (catalog::TABLE_PAGE_SIZE + 1) as i64 }, catalog::TABLE_PAGE_SIZE + 1).await?;
    let mut result = ResultSet {
        columns: vec!["document".into()],
        ..Default::default()
    };
    for row in rows {
        result.push(vec![Cell::Text(serde_json::to_string_pretty(
            &row.into_canonical_extjson(),
        )?)]);
    }
    Ok(editable_data(result, page, mongo_metadata()))
}

async fn catalog_write(client: &Client, database: &str, command: Document) -> Result<Document> {
    let reply = client
        .database(database)
        .run_command(command)
        .await
        .map_err(|error| match mongo_write_error(error) {
            WriteFailure::Rejected(error) => error,
            WriteFailure::Unknown(error) => error.context("MongoDB 写入结果未确认，请刷新核对"),
        })?;
    check_write_reply(&reply)?;
    Ok(reply)
}

async fn rename_collection(client: &Client, table: &TableRef, name: &str) -> Result<Document> {
    catalog_write(
        client,
        "admin",
        doc! {
            "renameCollection": format!("{}.{}", table.database, table.name),
            "to": format!("{}.{name}", table.database),
            "dropTarget": false,
        },
    )
    .await
}

async fn change_collection(
    client: &Client,
    table: &TableRef,
    change: &TableChange,
) -> Result<BrowseReply> {
    change.validate(DriverKind::Mongodb, table)?;
    match change {
        TableChange::Rename(name) => {
            rename_collection(client, table, name).await?;
        }
        TableChange::Drop => {
            catalog_write(client, &table.database, doc! { "drop": &table.name }).await?;
        }
        TableChange::Truncate => {
            catalog_write(
                client,
                &table.database,
                doc! { "delete": &table.name, "deletes": [{ "q": {}, "limit": 0 }] },
            )
            .await?;
        }
        TableChange::Copy(name) | TableChange::CopyCollectionStructure(name) => {
            copy_collection(client, table, name, matches!(change, TableChange::Copy(_))).await?;
        }
        _ => anyhow::bail!("集合不支持此表操作"),
    }
    Ok(BrowseReply::TableChanged)
}

async fn copy_collection(
    client: &Client,
    source: &TableRef,
    name: &str,
    with_data: bool,
) -> Result<()> {
    let database = &source.database;
    let rows = tokio::time::timeout(
        QUERY_TIMEOUT,
        raw_command(
            client,
            database,
            doc! { "listCollections": 1, "filter": {"name": &source.name} },
            1,
        ),
    )
    .await
    .context("读取源集合定义超时")??;
    let definition = rows
        .first()
        .and_then(Bson::as_document)
        .context("源集合已不存在或无权读取定义")?;
    ensure!(
        definition.get_str("type").ok() == Some("collection"),
        "仅支持复制普通集合"
    );
    let stage = TableRef {
        name: format!("devkit_copy_{}", uuid::Uuid::new_v4().simple()),
        ..source.clone()
    };
    let mut create = doc! { "create": &stage.name };
    if let Ok(options) = definition.get_document("options") {
        create.extend(options.clone());
    }
    tokio::time::timeout(QUERY_TIMEOUT, catalog_write(client, database, create))
        .await
        .with_context(|| format!("创建临时集合 {} 未获确认，请刷新目录核对", stage.name))?
        .with_context(|| format!("创建临时集合 {} 失败", stage.name))?;
    let result = tokio::time::timeout(QUERY_TIMEOUT, async {
        let db = client.database(database);
        if with_data {
            let mut cursor = db
                .collection::<Document>(&source.name)
                .find(doc! {})
                .await?;
            let target = db.collection::<Document>(&stage.name);
            let mut batch = Vec::with_capacity(100);
            while let Some(document) = cursor.try_next().await? {
                batch.push(document);
                if batch.len() == 100 {
                    target.insert_many(batch.drain(..)).await?;
                }
            }
            if !batch.is_empty() {
                target.insert_many(batch).await?;
            }
        }
        let definitions = raw_command(
            client,
            database,
            doc! { "listIndexes": &source.name },
            usize::MAX,
        )
        .await?;
        let indexes = definitions
            .into_iter()
            .map(|index| {
                let mut index = index.as_document().cloned().context("索引定义格式错误")?;
                index.remove("v");
                index.remove("ns");
                ensure!(
                    !index.contains_key("buildUUID"),
                    "请等待源集合的索引创建完成"
                );
                Ok(index)
            })
            .collect::<Result<Vec<_>>>()?;
        let indexes: Vec<_> = indexes
            .into_iter()
            .filter(|index| index.get_str("name").ok() != Some("_id_"))
            .collect();
        if !indexes.is_empty() {
            catalog_write(
                client,
                database,
                doc! { "createIndexes": &stage.name, "indexes": indexes },
            )
            .await?;
        }
        rename_collection(client, &stage, name).await?;
        Ok::<_, anyhow::Error>(())
    })
    .await
    .context("复制集合超时，请刷新目录核对目标集合")
    .and_then(|result| result);
    if let Err(error) = result {
        let cleanup = tokio::time::timeout(
            Duration::from_secs(5),
            catalog_write(client, database, doc! { "drop": &stage.name }),
        )
        .await
        .context("清理临时集合超时")
        .and_then(|result| result);
        return match cleanup {
            Ok(_) => Err(error),
            Err(cleanup) => {
                Err(error.context(format!("无法清理临时集合 {}：{cleanup:#}", stage.name)))
            }
        };
    }
    Ok(())
}

async fn operate(client: &Client, operation: &Operation) -> Result<BrowseReply> {
    match operation {
        Operation::Create(table) | Operation::CreateDatabase(table) => {
            mongo::database_name(&table.database)?;
            mongo::collection_name(&table.name)?;
            if matches!(operation, Operation::CreateDatabase(_)) {
                let reply = client.database("admin").run_command(doc! {
                    "listDatabases": 1, "nameOnly": true, "authorizedDatabases": true, "filter": { "name": &table.database }
                }).await?;
                ensure!(reply.get_array("databases")?.is_empty(), "数据库已存在");
            }
            catalog_write(client, &table.database, doc! { "create": &table.name }).await?;
        }
        Operation::DropDatabase(database) => {
            ensure!(
                !matches!(database.as_str(), "admin" | "config" | "local"),
                "此处仅能删除业务数据库"
            );
            catalog_write(client, database, doc! { "dropDatabase": 1 }).await?;
        }
        Operation::CreateIndex {
            table,
            name,
            keys,
            unique,
        } => {
            let keys = mongo::document(keys)?;
            ensure!(
                !keys.is_empty() && !name.trim().is_empty() && !name.contains('\0') && name != "*",
                "请填写索引名称和键"
            );
            catalog_write(client, &table.database, doc! { "createIndexes": &table.name, "indexes": [{ "key": keys, "name": name, "unique": unique }] }).await?;
        }
        Operation::DropIndex { table, name } => {
            ensure!(
                !name.trim().is_empty() && !matches!(name.as_str(), "*" | "_id_"),
                "请选择可删除的索引"
            );
            catalog_write(
                client,
                &table.database,
                doc! { "dropIndexes": &table.name, "index": name },
            )
            .await?;
        }
        Operation::Import { table, path } => {
            let path = path.clone();
            let documents = tokio::task::spawn_blocking(move || read_import(&path))
                .await
                .context("读取导入文件的任务意外结束")??;
            let collection = client
                .database(&table.database)
                .collection::<Document>(&table.name);
            let result = collection
                .insert_many(documents)
                .await
                .context("导入未全部确认，可能已有文档写入，请刷新集合核对")?;
            return Ok(BrowseReply::MongoTransferred(
                result.inserted_ids.len() as u64
            ));
        }
        Operation::Export { table, path } => {
            return Ok(BrowseReply::MongoTransferred(
                export_json(client, table, path).await?,
            ));
        }
    }
    Ok(BrowseReply::TableChanged)
}

fn read_import(path: &Path) -> Result<Vec<Document>> {
    let file = BufReader::new(File::open(path).context("无法打开待导入文件")?);
    let mut values = serde_json::Deserializer::from_reader(file).into_iter::<Value>();
    let first = values
        .next()
        .context("导入文件为空")?
        .context("导入文件 JSON 格式错误")?;
    let documents = if let Value::Array(documents) = first {
        ensure!(values.next().is_none(), "JSON 数组后存在额外内容");
        documents
            .into_iter()
            .map(mongo::from_json)
            .collect::<Result<Vec<_>>>()?
    } else {
        std::iter::once(Ok(first))
            .chain(values)
            .enumerate()
            .map(|(i, value)| {
                mongo::from_json(value?).with_context(|| format!("第 {} 个文档格式错误", i + 1))
            })
            .collect::<Result<Vec<_>>>()?
    };
    ensure!(!documents.is_empty(), "导入文件没有文档");
    Ok(documents)
}

async fn export_json(client: &Client, table: &TableRef, path: &Path) -> Result<u64> {
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(directory).context("无法创建导出文件")?;
    let collection = client
        .database(&table.database)
        .collection::<Document>(&table.name);
    let mut cursor = collection.find(doc! {}).sort(doc! { "_id": 1 }).await?;
    let mut count = 0;
    {
        let mut writer = BufWriter::new(file.as_file_mut());
        writer.write_all(b"[")?;
        while let Some(document) = cursor.try_next().await? {
            writer.write_all(if count == 0 { b"\n" } else { b",\n" })?;
            serde_json::to_writer(
                &mut writer,
                &Bson::Document(document).into_canonical_extjson(),
            )?;
            count += 1;
        }
        writer.write_all(b"\n]\n")?;
        writer.flush()?;
    }
    file.persist(path).context("无法保存导出的 JSON 文件")?;
    Ok(count)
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
