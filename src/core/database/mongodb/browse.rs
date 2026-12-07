use super::{
    MongoDriver,
    catalog::{self, Find, Operation},
    check_write_reply, command, edit, raw_command, transfer,
};
use crate::database::catalog::{
    BrowseReply, BrowseRequest, CatalogEntry, ChatCollection, ChatSchema, PageCursor, PageCursors,
    PageKey, TABLE_PAGE_SIZE, TableChange, TableRef,
};
use crate::database::nosql::{
    editable_data,
    editing::{WriteFailure, bounded_commit, write_failure},
    interruptible, json_rows,
};
use crate::database::{Cell, DriverKind, QUERY_TIMEOUT, ResultSet};
use anyhow::{Context, Result, ensure};
use futures::{StreamExt, TryStreamExt, stream};
use mongodb::{
    Client,
    bson::{Bson, Document, doc},
    options::ReadConcern,
};
use serde_json::Value;
use std::time::{Duration, Instant};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, Weak, atomic::AtomicBool},
};

const CHAT_SAMPLE_TTL: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
pub(super) struct ChatSampleCache {
    databases: HashMap<String, HashMap<String, CachedChatSample>>,
}

struct CachedChatSample {
    sampled_at: Instant,
    collection: ChatCollection,
}

impl ChatSampleCache {
    fn expire(&mut self, now: Instant) {
        self.databases.retain(|_, samples| {
            samples.retain(|_, sample| now.duration_since(sample.sampled_at) < CHAT_SAMPLE_TTL);
            !samples.is_empty()
        });
    }
}

impl MongoDriver {
    pub(super) fn browse_request(&mut self, request: &BrowseRequest) -> Result<BrowseReply> {
        if matches!(request, BrowseRequest::MongoSeek { .. }) && self.sharded.is_none() {
            let reply = self
                .runtime
                .block_on(interruptible(&AtomicBool::new(false), async {
                    Ok(self
                        .client
                        .database("admin")
                        .run_command(doc! { "hello": 1 })
                        .await?)
                }))?;
            self.sharded = Some(reply.get_str("msg").ok() == Some("isdbgrid"));
        }
        if let BrowseRequest::Mongo(operation @ Operation::CreateCollectionDesign { .. }) = request
        {
            return self.runtime.block_on(operate(&self.client, operation));
        }
        if let BrowseRequest::ChangeTable {
            table,
            change: change @ (TableChange::Copy(_) | TableChange::CopyCollectionStructure(_)),
        } = request
        {
            return self
                .runtime
                .block_on(change_collection(&self.client, table, change));
        }
        if let BrowseRequest::Commit {
            table,
            columns,
            changes,
        } = request
        {
            let plan = edit::plan(columns, changes);
            return Ok(BrowseReply::Commit(match plan {
                Ok(plan) => {
                    self.runtime
                        .block_on(bounded_commit(edit::commit(&self.client, table, plan)))
                }
                Err(error) => write_failure(WriteFailure::Rejected(error), 0),
            }));
        }
        let chat_samples = &mut self.chat_samples;
        self.runtime.block_on(interruptible(&AtomicBool::new(false), async {
            match request {
                BrowseRequest::Databases => {
                    let reply = self.client.database("admin").run_command(doc! { "listDatabases": 1, "nameOnly": true, "authorizedDatabases": true }).await?;
                    Ok(BrowseReply::Names(reply.get_array("databases")?.iter().filter_map(|value| value.as_document()?.get_str("name").ok().map(str::to_string)).collect()))
                }
                BrowseRequest::Tables { database, .. } => collection_entries(&self.client, database).await,
                BrowseRequest::ChatSchema { database } => chat_schema(&self.client, database, chat_samples).await,
                BrowseRequest::Data { table, page } => find_page(&self.client, table, *page, &Find::default(), None).await,
                BrowseRequest::MongoFind { table, page, find } => find_page(&self.client, table, *page, find, None).await,
                BrowseRequest::MongoSeek { table, page, find, boundary, backwards } => {
                    let seek = (self.sharded != Some(true)).then_some((boundary, *backwards));
                    find_page(&self.client, table, *page, find, seek).await
                }
                BrowseRequest::ChangeTable { table, change } => change_collection(&self.client, table, change).await,
                BrowseRequest::Mongo(operation) => operate(&self.client, operation).await,
                BrowseRequest::DropView { table, materialized: false } => {
                    view_options(&self.client, table).await?;
                    catalog_write(&self.client, &table.database, doc! { "drop": &table.name }).await?;
                    Ok(BrowseReply::TableChanged)
                }
                BrowseRequest::Structure { table } => {
                    let (columns, indexes) = collection_structure(&self.client, table).await?;
                    Ok(BrowseReply::Structure { columns, indexes })
                }
                _ => anyhow::bail!("MongoDB 浏览视图不支持此操作，请使用 JSON 命令"),
            }
        }))
    }
}

async fn collection_structure(client: &Client, table: &TableRef) -> Result<(ResultSet, ResultSet)> {
    let sample = command(
        client,
        &table.database,
        doc! { "find": &table.name, "limit": 1 },
        1,
    )
    .await?;
    let indexes = match command(client, &table.database, doc! { "listIndexes": &table.name }, usize::MAX).await {
        Err(error) if error.downcast_ref::<mongodb::error::Error>().is_some_and(|error| matches!(error.kind.as_ref(), mongodb::error::ErrorKind::Command(command) if command.code == 166)) => Vec::new(),
        result => result?,
    };
    let fields: Vec<_> = sample
        .first()
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|object| object.iter())
        .map(|(name, value)| serde_json::json!({"字段": name, "样本值": value}))
        .collect();
    Ok((json_rows(&fields), json_rows(&indexes)))
}

async fn collection_names(client: &Client, database: &str) -> Result<Vec<Value>> {
    command(
        client,
        database,
        doc! { "listCollections": 1, "nameOnly": true, "authorizedCollections": true },
        usize::MAX,
    )
    .await
}

async fn chat_schema(
    client: &Client,
    database: &str,
    cache: &mut ChatSampleCache,
) -> Result<BrowseReply> {
    const SAMPLE_SIZE: i32 = 5;
    let entries = match command(client, database, doc! { "listCollections": 1 }, usize::MAX).await {
        Err(error) if command_error(&error) == Some(13) => {
            collection_names(client, database).await?
        }
        result => result?,
    };
    let mut collections = ChatCollection::from_catalog(entries)?;

    cache.expire(Instant::now());
    let mut previous = cache.databases.remove(database).unwrap_or_default();
    let current = cache.databases.entry(database.to_owned()).or_default();
    let mut targets = Vec::new();
    for collection in &mut collections {
        let Some(name) = collection.sample_target().map(str::to_owned) else {
            continue;
        };
        if let Some(sample) = previous.remove(&name)
            && collection.reuse_sample(&sample.collection)
        {
            current.insert(name, sample);
        } else {
            targets.push((collection, name));
        }
    }
    let mut samples = stream::iter(targets)
        .map(|(collection, name)| async move {
            let result = raw_command(
                client,
                database,
                doc! {
                    "find": &name, "limit": SAMPLE_SIZE, "singleBatch": true, "maxTimeMS": 1500,
                },
                SAMPLE_SIZE as usize,
            )
            .await;
            match result {
                Ok(samples) => collection.infer_fields(&samples),
                Err(error) => {
                    let code = command_error(&error);
                    log::debug!("Chat2DB 无法读取 MongoDB 集合样本（错误码：{code:?}）");
                    if code != Some(13) {
                        return None;
                    }
                }
            }
            Some((
                name,
                CachedChatSample {
                    collection: collection.clone(),
                    sampled_at: Instant::now(),
                },
            ))
        })
        .buffer_unordered(8);
    let refresh = async move {
        while let Some(sample) = samples.next().await {
            if let Some((name, sample)) = sample {
                current.insert(name, sample);
            }
        }
    };
    if tokio::time::timeout(Duration::from_secs(3), refresh)
        .await
        .is_err()
    {
        log::debug!("Chat2DB MongoDB 集合抽样超时，保留已读取的字段结构");
    }
    Ok(BrowseReply::ChatSchema(ChatSchema::Collections(
        collections,
    )))
}

#[cfg(test)]
mod chat_sample_tests {
    use super::*;
    use serde_json::json;

    fn collection(uuid: &str) -> ChatCollection {
        ChatCollection::from_catalog(vec![json!({
            "name": "items",
            "type": "collection",
            "info": {
                "uuid": {"$binary": {"base64": uuid, "subType": "04"}}
            }
        })])
        .unwrap()
        .pop()
        .unwrap()
    }

    #[test]
    fn mongo_chat_samples_expire_at_their_original_deadline() {
        let started = Instant::now();
        let mut cache = ChatSampleCache::default();
        for (database, sampled_at) in [("old", started), ("recent", started + CHAT_SAMPLE_TTL / 2)]
        {
            cache
                .databases
                .entry(database.to_owned())
                .or_default()
                .insert(
                    "items".into(),
                    CachedChatSample {
                        sampled_at,
                        collection: collection("MDEyMzQ1Njc4OWFiY2RlZg=="),
                    },
                );
        }
        cache.expire(started + CHAT_SAMPLE_TTL / 2);
        assert!(cache.databases.contains_key("old"));
        cache.expire(started + CHAT_SAMPLE_TTL);
        assert!(!cache.databases.contains_key("old"));
        assert!(cache.databases.contains_key("recent"));
        cache.expire(started + CHAT_SAMPLE_TTL + CHAT_SAMPLE_TTL / 2);
        assert!(cache.databases.is_empty());
    }

    #[test]
    fn mongo_chat_sample_is_reused_only_for_the_same_catalog_identity() {
        let mut original = collection("MDEyMzQ1Njc4OWFiY2RlZg==");
        original.infer_fields(&[Bson::Document(doc! { "count": 1 })]);
        let mut same = collection("MDEyMzQ1Njc4OWFiY2RlZg==");
        assert!(same.reuse_sample(&original));
        assert_eq!(
            serde_json::to_value(&same).unwrap(),
            json!({"collection": "items", "fields": [{"path": ["count"], "types": ["int"]}]})
        );
        let mut replacement = collection("ZmVkY2JhOTg3NjU0MzIxMA==");
        assert!(!replacement.reuse_sample(&original));
        assert_eq!(replacement.sample_target(), Some("items"));
    }
}

async fn collection_entries(client: &Client, database: &str) -> Result<BrowseReply> {
    let mut entries: Vec<_> = collection_names(client, database)
        .await?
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
    if entries.iter().any(|entry| entry.details[0] == "view") {
        let metadata = command(
            client,
            database,
            doc! { "listCollections": 1, "filter": { "type": "view" }, "maxTimeMS": 1500 },
            usize::MAX,
        );
        match tokio::time::timeout(Duration::from_secs(2), metadata).await {
            Ok(Ok(views)) => {
                let sources: std::collections::HashMap<_, _> = views
                    .iter()
                    .filter_map(|view| {
                        Some((view["name"].as_str()?, view["options"]["viewOn"].as_str()?))
                    })
                    .collect();
                for entry in &mut entries {
                    if entry.details[0] == "view"
                        && let Some(source) = sources.get(entry.table.name.as_str())
                    {
                        entry.details.push((*source).to_owned());
                    }
                }
            }
            Ok(Err(error)) => log::debug!("MongoDB 视图源集合不可用：{error:#}"),
            Err(_) => log::debug!("读取 MongoDB 视图源集合超时"),
        }
    }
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
    seek: Option<(&PageCursor, bool)>,
) -> Result<BrowseReply> {
    let (filter, sort) = find.documents()?;
    let id_order = match sort.get("_id") {
        Some(Bson::Int32(1) | Bson::Int64(1)) if sort.len() == 1 => Some(false),
        Some(Bson::Int32(-1) | Bson::Int64(-1)) if sort.len() == 1 => Some(true),
        _ => None,
    };
    let mut bounded = None;
    let mut backwards = false;
    if let (Some((cursor, previous)), Some(descending)) = (seek, id_order)
        && cursor.driver == DriverKind::Mongodb
        && &cursor.table == table
        && cursor.order == [("_id".into(), descending)]
        && let [PageKey::Text(source)] = cursor.values.as_slice()
    {
        let id = catalog::document(source)?
            .remove("_id")
            .context("分页游标缺少 _id")?;
        let reverse = previous ^ descending;
        let mut command = doc! {
            "find": &table.name,
            "sort": { "_id": if reverse { -1 } else { 1 } },
            "hint": { "_id": 1 },
            "limit": (TABLE_PAGE_SIZE + 1) as i64,
        };
        // An index bound compares in BSON sort order, across different _id types.
        if reverse {
            command.insert("max", doc! { "_id": id });
            command.insert("filter", filter.clone());
        } else {
            command.insert("min", doc! { "_id": id.clone() });
            command.insert(
                "filter",
                doc! { "$and": [filter.clone(), doc! { "_id": { "$ne": id } }] },
            );
        }
        match raw_command(client, &table.database, command, TABLE_PAGE_SIZE + 1).await {
            Ok(rows) if !rows.is_empty() && (!previous || rows.len() >= TABLE_PAGE_SIZE) => {
                bounded = Some(rows);
                backwards = previous;
            }
            Ok(_) => {}
            // Views and collections without a usable _id index keep their offset paging.
            Err(error) if matches!(command_error(&error), Some(2 | 27 | 166)) => {}
            Err(error) => return Err(error),
        }
    }
    let mut rows = match bounded {
        Some(rows) => rows,
        None => {
            let offset = page
                .checked_mul(TABLE_PAGE_SIZE as u64)
                .and_then(|value| i64::try_from(value).ok())
                .context("分页位置超出范围")?;
            raw_command(
                client,
                &table.database,
                doc! { "find": &table.name, "filter": filter, "sort": sort,
                "skip": offset, "limit": (TABLE_PAGE_SIZE + 1) as i64 },
                TABLE_PAGE_SIZE + 1,
            )
            .await?
        }
    };
    if backwards {
        rows.truncate(TABLE_PAGE_SIZE);
        rows.reverse();
    }
    let cursor = |row: &Bson| {
        let descending = id_order?;
        let id = row.as_document()?.get("_id")?.clone();
        let source = Bson::Document(doc! { "_id": id })
            .into_canonical_extjson()
            .to_string();
        Some(PageCursor {
            driver: DriverKind::Mongodb,
            table: table.clone(),
            order: vec![("_id".into(), descending)],
            values: vec![PageKey::Text(source)],
        })
    };
    let cursors = rows
        .first()
        .and_then(cursor)
        .zip(rows.iter().take(TABLE_PAGE_SIZE).last().and_then(cursor));
    let mut result = ResultSet {
        columns: vec!["document".into()],
        ..Default::default()
    };
    for row in rows {
        result.push(vec![Cell::Text(serde_json::to_string_pretty(
            &row.into_canonical_extjson(),
        )?)]);
    }
    let mut reply = editable_data(result, page, edit::metadata());
    if let BrowseReply::Data {
        page_cursors,
        has_more,
        ..
    } = &mut reply
    {
        *page_cursors = cursors.map(|(first, last)| PageCursors { first, last });
        *has_more |= backwards;
    }
    Ok(reply)
}

async fn catalog_write(client: &Client, database: &str, command: Document) -> Result<Document> {
    let reply = client
        .database(database)
        .run_command(command)
        .await
        .map_err(|error| match edit::write_error(error) {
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

async fn create_designed_collection(
    client: &Client,
    table: &TableRef,
    design: &catalog::NewCollectionDesign,
) -> Result<BrowseReply> {
    let mut commands = design.commands(table)?.into_iter();
    let create = commands
        .next()
        .expect("collection design starts with create");
    let name = &table.name;
    let exists = || format!("同名集合或视图「{name}」已存在");
    tokio::time::timeout(QUERY_TIMEOUT, async {
        let transactional = can_create_in_transaction(client, table, &create).await?;
        let _guard = if transactional {
            None
        } else {
            Some(create_namespace_lock(table).lock_owned().await)
        };
        // The authorized name-only catalog is available to collection-scoped roles.
        let existing = raw_command(
            client,
            &table.database,
            doc! {
                "listCollections": 1,
                "filter": {"name": name},
                "nameOnly": true,
                "authorizedCollections": true,
            },
            1,
        )
        .await
        .context("无法核对集合名称")?;
        ensure!(existing.is_empty(), "{}", exists());
        let result = if transactional {
            create_in_transaction(client, &table.database, create).await
        } else {
            catalog_write(client, &table.database, create)
                .await
                .map(|_| ())
        };
        if let Err(error) = result {
            return Err(match command_error(&error) {
                Some(48) => error.context(exists()),
                Some(24 | 112) if transactional => error.context(format!(
                    "集合「{name}」的创建与其他操作冲突，请刷新目录核对"
                )),
                _ => error.context(format!("创建集合「{name}」失败")),
            });
        }
        Ok(())
    })
    .await
    .with_context(|| format!("创建集合「{name}」超时，请刷新核对是否已创建"))??;

    // Collection creation is confirmed. Keep the collection if index creation fails.
    if let Some(indexes) = commands.next() {
        let failure = match tokio::time::timeout(
            QUERY_TIMEOUT,
            catalog_write(client, &table.database, indexes),
        )
        .await
        {
            Ok(Ok(_)) => return Ok(BrowseReply::TableChanged),
            Ok(Err(error)) if command_error(&error).is_some() => {
                format!("索引创建失败。请核对索引后再操作。\n{error:#}")
            }
            Ok(Err(error)) => format!("索引创建结果未确认。请刷新核对索引。\n{error:#}"),
            Err(_) => "索引创建超时，结果未确认。请刷新核对索引。".into(),
        };
        return Ok(BrowseReply::MongoCollectionIndexFailed(format!(
            "集合「{name}」已创建并保留。{failure}"
        )));
    }
    Ok(BrowseReply::TableChanged)
}

type CreateLocks = HashMap<(String, String), Weak<tokio::sync::Mutex<()>>>;
static CREATE_LOCKS: LazyLock<Mutex<CreateLocks>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn create_namespace_lock(table: &TableRef) -> Arc<tokio::sync::Mutex<()>> {
    // Use the namespace alone so different connection addresses for one server share a lock.
    let mut locks = CREATE_LOCKS
        .lock()
        .expect("MongoDB collection creation lock poisoned");
    locks.retain(|_, lock| lock.strong_count() > 0);
    let key = (table.database.clone(), table.name.clone());
    if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    locks.insert(key, Arc::downgrade(&lock));
    lock
}

async fn can_create_in_transaction(
    client: &Client,
    table: &TableRef,
    create: &Document,
) -> Result<bool> {
    if create.get_bool("capped").unwrap_or(false)
        || matches!(table.database.as_str(), "admin" | "config" | "local")
    {
        return Ok(false);
    }
    let hello = client
        .database("admin")
        .run_command(doc! {"hello": 1})
        .await
        .context("无法确认 MongoDB 部署类型")?;
    Ok(hello.get_str("setName").is_ok() || hello.get_str("msg").ok() == Some("isdbgrid"))
}

async fn create_in_transaction(client: &Client, database: &str, create: Document) -> Result<()> {
    let mut session = client.start_session().await?;
    session
        .start_transaction()
        .read_concern(ReadConcern::local())
        .await?;
    let reply = client
        .database(database)
        .run_command(create)
        .session(&mut session)
        .await?;
    check_write_reply(&reply)?;
    session
        .commit_transaction()
        .await
        .context("集合创建事务未确认，请刷新核对")?;
    Ok(())
}

fn command_error(error: &anyhow::Error) -> Option<i32> {
    match error.downcast_ref::<mongodb::error::Error>()?.kind.as_ref() {
        mongodb::error::ErrorKind::Command(command) => Some(command.code),
        _ => None,
    }
}

async fn operate(client: &Client, operation: &Operation) -> Result<BrowseReply> {
    match operation {
        Operation::CollectionNames(database) => {
            let names = collection_names(client, database)
                .await?
                .into_iter()
                .filter_map(|entry| entry["name"].as_str().map(str::to_owned))
                .collect();
            return Ok(BrowseReply::Names(names));
        }
        Operation::CreateCollectionDesign { table, design } => {
            return create_designed_collection(client, table, design).await;
        }
        Operation::DesignCollection(table) => {
            let (options, structure, hello) = futures::join!(
                collection_options(client, table),
                collection_structure(client, table),
                async { client.database("admin").run_command(doc! {"hello":1}).await },
            );
            let preimages_supported = hello
                .ok()
                .and_then(|reply| reply.get_i32("maxWireVersion").ok())
                .is_some_and(|version| version >= 17);
            return Ok(BrowseReply::MongoCollectionDesign {
                preimages_supported,
                options: options.map_err(|error| format!("{error:#}")),
                structure: structure.map_err(|error| format!("{error:#}")),
            });
        }
        Operation::SaveCollectionDesign { table, changes } => {
            let commands = changes.commands(table)?;
            let options = collection_options(client, table).await?;
            if let Some((original, _)) = &changes.validation {
                ensure!(
                    catalog::CollectionValidation::from_options(&options) == *original,
                    "验证规则已在其他会话中更改"
                );
            }
            if let Some((original, _)) = changes.preimages {
                ensure!(
                    options["changeStreamPreAndPostImages"]["enabled"]
                        .as_bool()
                        .unwrap_or(false)
                        == original,
                    "变更流前后镜像已在其他会话中更改"
                );
            }
            if !changes.add_indexes.is_empty() || !changes.drop_indexes.is_empty() {
                let indexes = raw_command(
                    client,
                    &table.database,
                    doc! {"listIndexes": &table.name},
                    usize::MAX,
                )
                .await?;
                let names: std::collections::BTreeSet<_> = indexes
                    .iter()
                    .filter_map(|index| index.as_document()?.get_str("name").ok())
                    .collect();
                ensure!(
                    changes
                        .add_indexes
                        .iter()
                        .all(|index| !names.contains(index.name.as_str()))
                        && changes
                            .drop_indexes
                            .iter()
                            .all(|name| names.contains(name.as_str())),
                    "索引目录已更改"
                );
            }
            for (index, command) in commands.into_iter().enumerate() {
                catalog_write(client, &table.database, command)
                    .await
                    .with_context(|| {
                        format!("第 {} 步未完成，已确认完成 {} 步", index + 1, index)
                    })?;
            }
        }
        Operation::ViewDefinition(table) => {
            let options = view_options(client, table).await?;
            let source = options["viewOn"]
                .as_str()
                .context("缺少视图源集合")?
                .to_owned();
            let pipeline = serde_json::to_string_pretty(&options["pipeline"])?;
            return Ok(BrowseReply::MongoViewDefinition { source, pipeline });
        }
        Operation::SaveView {
            table,
            source,
            pipeline,
            replace,
        } => {
            catalog::collection_name(&table.name)?;
            catalog::collection_name(source)?;
            let pipeline = catalog::view_pipeline(pipeline)?;
            if *replace {
                view_options(client, table).await?;
            }
            let mut command = doc! { (if *replace { "collMod" } else { "create" }): &table.name };
            command.insert("viewOn", source.clone());
            command.insert("pipeline", pipeline);
            catalog_write(client, &table.database, command).await?;
        }
        Operation::PreviewView {
            table,
            source,
            pipeline,
            explain,
        } => {
            catalog::collection_name(source)?;
            let mut pipeline = catalog::view_pipeline(pipeline)?;
            pipeline.push(doc! { "$limit": 100 });
            let aggregation = doc! { "aggregate": source, "pipeline": pipeline, "cursor": {} };
            if *explain {
                let reply = client
                    .database(&table.database)
                    .run_command(doc! { "explain": aggregation })
                    .await?;
                return Ok(BrowseReply::ViewPreview(json_rows(&[Bson::Document(
                    reply,
                )
                .into_relaxed_extjson()])));
            }
            let rows = command(client, &table.database, aggregation, 100).await?;
            return Ok(BrowseReply::ViewPreview(json_rows(&rows)));
        }
        Operation::ListFunctions(database) => {
            let rows = command(
                client,
                database,
                doc! {
                    "find": "system.js", "filter": { "value": { "$type": "javascript" } },
                    "projection": { "_id": 1 }, "sort": { "_id": 1 }
                },
                usize::MAX,
            )
            .await?;
            let names = rows
                .iter()
                .filter_map(|row| row["_id"].as_str().map(str::to_owned))
                .collect();
            return Ok(BrowseReply::Names(names));
        }
        Operation::FunctionDefinition(table) => {
            let scripts = client
                .database(&table.database)
                .collection::<Document>("system.js");
            let row = scripts
                .find_one(doc! { "_id": &table.name })
                .await?
                .context("函数不存在")?;
            let code = match row.get("value") {
                Some(Bson::JavaScriptCode(code)) => code.clone(),
                _ => anyhow::bail!("此对象不是可编辑的 JavaScript 函数"),
            };
            return Ok(BrowseReply::Definition(code));
        }
        Operation::SaveFunction {
            table,
            code,
            replace,
        } => {
            ensure!(
                !table.name.trim().is_empty() && !table.name.contains('\0'),
                "请输入有效函数名"
            );
            ensure!(!code.trim().is_empty(), "请输入函数定义");
            let scripts = client
                .database(&table.database)
                .collection::<Document>("system.js");
            let value = Bson::JavaScriptCode(code.clone());
            if *replace {
                let changed = scripts
                    .update_one(
                        doc! { "_id": &table.name, "value": { "$type": "javascript" } },
                        doc! { "$set": { "value": value } },
                    )
                    .await?;
                ensure!(changed.matched_count == 1, "函数已被移除，请刷新目录");
            } else {
                scripts
                    .insert_one(doc! { "_id": &table.name, "value": value })
                    .await?;
            }
        }
        Operation::DropFunction(table) => {
            let scripts = client
                .database(&table.database)
                .collection::<Document>("system.js");
            let deleted = scripts
                .delete_one(doc! { "_id": &table.name, "value": { "$type": "javascript" } })
                .await?;
            ensure!(deleted.deleted_count == 1, "函数已被移除，请刷新目录");
        }
        Operation::Create(table) | Operation::CreateDatabase(table) => {
            catalog::database_name(&table.database)?;
            catalog::collection_name(&table.name)?;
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
            let keys = catalog::document(keys)?;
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
        Operation::Import {
            table,
            path,
            format,
        } => {
            let count = transfer::import(client, table, path.clone(), *format).await?;
            return Ok(BrowseReply::MongoTransferred(count));
        }
        Operation::Export {
            table,
            path,
            format,
        } => {
            let count = transfer::export(client, table, path, *format).await?;
            return Ok(BrowseReply::MongoTransferred(count));
        }
    }
    Ok(BrowseReply::TableChanged)
}

async fn collection_options(client: &Client, table: &TableRef) -> Result<Value> {
    let entries = raw_command(
        client,
        &table.database,
        doc! { "listCollections": 1, "filter": { "name": &table.name } },
        1,
    )
    .await?;
    let entry = entries
        .first()
        .and_then(Bson::as_document)
        .context("目标集合不存在或无权读取属性")?;
    ensure!(
        entry.get_str("type").ok() == Some("collection"),
        "仅支持普通集合设计"
    );
    let options = entry.get_document("options").context("集合属性格式错误")?;
    Ok(Bson::Document(options.clone()).into_canonical_extjson())
}

async fn view_options(client: &Client, table: &TableRef) -> Result<Value> {
    let entries = command(
        client,
        &table.database,
        doc! {
            "listCollections": 1, "filter": { "name": &table.name, "type": "view" }
        },
        1,
    )
    .await?;
    let entry = entries
        .into_iter()
        .find(|entry| entry["type"] == "view" && entry["name"] == table.name)
        .context("目标视图不存在或无权读取")?;
    Ok(entry["options"].clone())
}
