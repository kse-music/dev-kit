//! Stateful, disposable loopback fixtures shared by GUI and transport acceptance.
use super::nosql_server::{Server, Socket, Trace, mongo_connection, redis_connection};
use devkit::database::{ConnectionConfig, ElasticsearchConfig, MongoConfig, RedisConfig};
use mongodb::bson::{Bson, Document, doc};
use redis::Value as R;
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::Shutdown,
    sync::{Arc, Mutex},
};

pub struct MongoFixture {
    pub server: Server,
    pub documents: Arc<Mutex<Vec<Document>>>,
}

type MongoCatalog = BTreeMap<String, BTreeMap<String, MongoCollection>>;

struct MongoCollection {
    documents: Arc<Mutex<Vec<Document>>>,
    indexes: Vec<Document>,
    options: Document,
}

impl MongoCollection {
    fn new(documents: Arc<Mutex<Vec<Document>>>, options: Document) -> Self {
        Self {
            documents,
            options,
            indexes: vec![doc! {"name":"_id_", "key":{"_id":1}, "v":2}],
        }
    }
}

fn mongo_cursor(database: &str, collection: &str, documents: Vec<Document>) -> Document {
    doc! {"ok":1.0,"cursor":{"id":0i64,"ns":format!("{database}.{collection}"),"firstBatch":documents}}
}

fn mongo_error(code: i32, message: &str) -> Document {
    doc! {"ok":0.0,"code":code,"errmsg":message}
}

fn mongo_catalog_command(
    catalog: &mut MongoCatalog,
    command: &Document,
    name: &str,
) -> Option<Document> {
    let database = command.get_str("$db").unwrap_or("admin");
    let reply = match name {
        "hello" | "ismaster" => {
            doc! {"ok":1.0,"isWritablePrimary":true,"ismaster":true,"minWireVersion":0,"maxWireVersion":25,"maxBsonObjectSize":16777216,"maxMessageSizeBytes":48000000,"maxWriteBatchSize":100000}
        }
        "ping" | "killcursors" => doc! {"ok":1.0, "database":database},
        "listdatabases" => {
            let filter = command
                .get_document("filter")
                .ok()
                .and_then(|filter| filter.get_str("name").ok());
            let mut names: Vec<_> = catalog
                .keys()
                .filter(|name| filter.is_none_or(|filter| *name == filter))
                .collect();
            names.sort_by_key(|name| (name.as_str() != "test", name.as_str()));
            doc! {"ok":1.0,"databases":names.into_iter().map(|name| doc! {"name":name}).collect::<Vec<_>>()}
        }
        "listcollections" => {
            let filter = command.get_document("filter").ok();
            let collections = catalog
                .get(database)
                .into_iter()
                .flat_map(|collections| collections.iter())
                .filter_map(|(name, collection)| {
                    let kind = if collection.options.contains_key("viewOn") {
                        "view"
                    } else {
                        "collection"
                    };
                    (filter
                        .and_then(|f| f.get_str("name").ok())
                        .is_none_or(|f| name == f)
                        && filter
                            .and_then(|f| f.get_str("type").ok())
                            .is_none_or(|f| kind == f))
                    .then(|| doc! {"name":name,"type":kind,"options":&collection.options})
                })
                .collect();
            mongo_cursor(database, "$cmd.listCollections", collections)
        }
        "create" => {
            let collection = command.get_str("create").unwrap();
            let collections = catalog.entry(database.into()).or_default();
            if collections.contains_key(collection) {
                return Some(mongo_error(48, "collection already exists"));
            }
            let mut options: Document = [
                "validator",
                "validationLevel",
                "validationAction",
                "storageEngine",
                "indexOptionDefaults",
                "capped",
                "size",
                "max",
                "collation",
                "clusteredIndex",
                "expireAfterSeconds",
                "changeStreamPreAndPostImages",
            ]
            .into_iter()
            .filter_map(|field| {
                command
                    .get(field)
                    .map(|value| (field.into(), value.clone()))
            })
            .collect();
            if let Ok(source) = command.get_str("viewOn") {
                options.insert("viewOn", source);
                options.insert("pipeline", command.get_array("pipeline").unwrap().clone());
            }
            collections.insert(
                collection.into(),
                MongoCollection::new(Default::default(), options),
            );
            doc! {"ok":1.0}
        }
        "collmod" => {
            let collection = command.get_str("collMod").unwrap();
            let Some(collection) = catalog
                .get_mut(database)
                .and_then(|db| db.get_mut(collection))
            else {
                return Some(mongo_error(26, "collection or view does not exist"));
            };
            if collection.options.contains_key("viewOn") {
                collection
                    .options
                    .insert("viewOn", command.get_str("viewOn").unwrap());
                collection
                    .options
                    .insert("pipeline", command.get_array("pipeline").unwrap().clone());
            } else {
                for field in [
                    "validator",
                    "validationLevel",
                    "validationAction",
                    "changeStreamPreAndPostImages",
                ] {
                    if let Some(value) = command.get(field) {
                        collection.options.insert(field, value.clone());
                    }
                }
            }
            doc! {"ok":1.0}
        }
        "dropdatabase" => {
            catalog.remove(database);
            doc! {"ok":1.0,"dropped":database}
        }
        "renamecollection" => {
            assert_eq!(database, "admin");
            assert!(!command.get_bool("dropTarget").unwrap());
            let (database, source) = command
                .get_str("renameCollection")
                .unwrap()
                .split_once('.')
                .unwrap();
            let (target_database, target) = command.get_str("to").unwrap().split_once('.').unwrap();
            assert_eq!(database, target_database);
            let collections = catalog.get_mut(database).unwrap();
            if collections.contains_key(target) {
                return Some(mongo_error(48, "collection already exists"));
            }
            let Some(collection) = collections.remove(source) else {
                return Some(mongo_error(26, "collection does not exist"));
            };
            collections.insert(target.into(), collection);
            doc! {"ok":1.0}
        }
        "drop" => {
            if catalog
                .get_mut(database)
                .and_then(|collections| collections.remove(command.get_str("drop").unwrap()))
                .is_none()
            {
                return Some(mongo_error(26, "collection does not exist"));
            }
            doc! {"ok":1.0}
        }
        _ => {
            let collection = command.iter().next().unwrap().1.as_str().unwrap_or("");
            if collection == "system.js" && name == "insert" {
                catalog
                    .entry(database.into())
                    .or_default()
                    .entry(collection.into())
                    .or_insert_with(|| MongoCollection::new(Default::default(), Document::new()));
            }
            let Some(state) = catalog
                .get_mut(database)
                .and_then(|collections| collections.get_mut(collection))
            else {
                return Some(if name == "find" {
                    mongo_cursor(database, collection, vec![])
                } else {
                    mongo_error(26, "collection does not exist")
                });
            };
            let mut documents = state.documents.lock().unwrap();
            match name {
                "aggregate" => {
                    let pipeline = command.get_array("pipeline").unwrap();
                    if !pipeline[0]
                        .as_document()
                        .unwrap()
                        .contains_key("$collStats")
                    {
                        return Some(mongo_cursor(database, collection, documents.clone()));
                    }
                    assert!(pipeline[1].as_document().unwrap().contains_key("$project"));
                    if collection == "denied_stats" {
                        mongo_error(13, "synthetic collection statistics denied")
                    } else {
                        mongo_cursor(
                            database,
                            collection,
                            vec![doc! {
                                "count": documents.len() as i64,
                                "capped": false,
                                "size": 256i64,
                                "storageSize": 4096i64,
                                "nindexes": state.indexes.len() as i32,
                                "totalIndexSize": 2048i64,
                            }],
                        )
                    }
                }
                "listindexes" => mongo_cursor(database, collection, state.indexes.clone()),
                "createindexes" => {
                    let indexes = command.get_array("indexes").unwrap();
                    if indexes.iter().any(|index| {
                        index
                            .as_document()
                            .unwrap()
                            .get_document("key")
                            .unwrap()
                            .values()
                            .any(|key| key.as_str() == Some("unsupportedIndexType"))
                    }) {
                        return Some(mongo_error(
                            67,
                            "Unknown index plugin 'unsupportedIndexType'",
                        ));
                    }
                    state.indexes.extend(
                        indexes
                            .iter()
                            .map(|index| index.as_document().unwrap().clone()),
                    );
                    doc! {"ok":1.0}
                }
                "dropindexes" => {
                    let name = command.get_str("index").unwrap();
                    state
                        .indexes
                        .retain(|index| index.get_str("name").unwrap() != name);
                    doc! {"ok":1.0}
                }
                "find" => {
                    let skip = command.get_i64("skip").unwrap_or(0) as usize;
                    let limit = command.get_i64("limit").unwrap_or(i64::MAX) as usize;
                    let filter = command.get_document("filter").cloned().unwrap_or_default();
                    let mut matching: Vec<_> = documents
                        .iter()
                        .filter(|document| {
                            filter.iter().all(|(key, expected)| {
                                let actual = document.get(key);
                                if let Some(operators) = expected.as_document() {
                                    if operators.get_str("$type").ok() == Some("javascript") {
                                        return matches!(actual, Some(Bson::JavaScriptCode(_)));
                                    }
                                    let exists = operators.get_bool("$exists").ok();
                                    if exists.is_some() || operators.contains_key("$eq") {
                                        return exists
                                            .is_none_or(|value| actual.is_some() == value)
                                            && operators
                                                .get("$eq")
                                                .is_none_or(|value| actual == Some(value));
                                    }
                                }
                                actual == Some(expected)
                            })
                        })
                        .cloned()
                        .collect();
                    if let Ok(sort) = command.get_document("sort")
                        && let Some((key, order)) = sort.iter().next()
                        && key == "counter"
                    {
                        matching.sort_by_key(|document| {
                            document.get_i64(key).unwrap_or(0) * i64::from(order.as_i32().unwrap())
                        });
                    }
                    mongo_cursor(
                        database,
                        collection,
                        matching.into_iter().skip(skip).take(limit).collect(),
                    )
                }
                "delete" => {
                    let delete = command.get_array("deletes").unwrap()[0]
                        .as_document()
                        .unwrap();
                    if collection == "system.js" {
                        let id = delete.get_document("q").unwrap().get("_id");
                        let count = documents.len();
                        documents.retain(|doc| doc.get("_id") != id);
                        return Some(doc! {"ok":1.0,"n":(count - documents.len()) as i32});
                    }
                    assert!(delete.get_document("q").unwrap().is_empty());
                    assert_eq!(delete.get_i32("limit").unwrap(), 0);
                    let count = documents.len() as i64;
                    documents.clear();
                    doc! {"ok":1.0,"n":count}
                }
                "insert" => {
                    let mut added = 0;
                    for value in command.get_array("documents").unwrap() {
                        let value = value.as_document().unwrap().clone();
                        if value.get_str("name").ok() == Some("REJECT")
                            || documents
                                .iter()
                                .any(|document| document.get("_id") == value.get("_id"))
                        {
                            return Some(
                                doc! {"ok":1.0,"n":added,"writeErrors":[{"index":added,"code":11000,"errmsg":"synthetic rejected document"}]},
                            );
                        }
                        let drop_reply = value.get_str("name").ok() == Some("DROP_RESPONSE");
                        documents.push(value);
                        if drop_reply {
                            return None;
                        }
                        added += 1;
                    }
                    doc! {"ok":1.0,"n":added}
                }
                "findandmodify" => {
                    let original = command
                        .get_document("query")
                        .unwrap()
                        .get_document("$expr")
                        .unwrap()
                        .get_array("$eq")
                        .unwrap()[1]
                        .as_document()
                        .unwrap()
                        .get_document("$literal")
                        .unwrap();
                    let Some(index) = documents.iter().position(|document| document == original)
                    else {
                        return Some(doc! {"ok":1.0,"value":Bson::Null});
                    };
                    let old = if command.get_bool("remove").unwrap_or(false) {
                        documents.remove(index)
                    } else {
                        std::mem::replace(
                            &mut documents[index],
                            command.get_document("update").unwrap().clone(),
                        )
                    };
                    doc! {"ok":1.0,"value":old}
                }
                _ => mongo_error(59, "unsupported fixture command"),
            }
        }
    };
    Some(reply)
}

impl MongoFixture {
    pub fn new() -> Self {
        let documents = Arc::new(Mutex::new(vec![
            doc! {"_id": 1, "name":"hello", "counter":1i64, "nested":{"enabled":true}},
        ]));
        let state = Arc::new(Mutex::new(BTreeMap::from([
            (
                "test".into(),
                BTreeMap::from([(
                    "items".into(),
                    MongoCollection::new(documents.clone(), Document::new()),
                )]),
            ),
            ("archive".into(), BTreeMap::new()),
        ])));
        let server = Server::new(move |socket, trace| {
            let state = state.clone();
            mongo_connection(socket, trace, |request| {
                let name = request.keys().next().unwrap().to_ascii_lowercase();
                mongo_catalog_command(&mut state.lock().unwrap(), request, &name)
            });
        });
        Self { server, documents }
    }
    pub fn config(&self) -> ConnectionConfig {
        ConnectionConfig::Mongodb(MongoConfig {
            host: "127.0.0.1".into(),
            port: self.server.port,
            user: "".into(),
            database: "test".into(),
            auth_database: "admin".into(),
            tls: false,
        })
    }
}

pub struct EsFixture {
    pub server: Server,
    pub documents: Arc<Mutex<BTreeMap<String, (Value, u64)>>>,
    pub searches: Arc<Mutex<Vec<Value>>>,
}
impl EsFixture {
    pub fn new() -> Self {
        let documents = Arc::new(Mutex::new(BTreeMap::from([(
            "1".into(),
            (json!({"name":"hello","counter":1}), 1),
        )])));
        let state = documents.clone();
        let searches = Arc::new(Mutex::new(Vec::new()));
        let requests = searches.clone();
        let aliases = Arc::new(Mutex::new(std::collections::BTreeSet::new()));
        let server = Server::new(move |socket, trace| {
            let state = state.clone();
            let aliases = aliases.clone();
            let requests = requests.clone();
            http_connection(socket, trace, |method, url, body| {
                let mut documents = state.lock().unwrap();
                if url.path() == "/" {
                    return Some((200, json!({"version":{"number":"9.0.0"}})));
                }
                if url.path() == "/_cat/indices" {
                    return Some((
                        200,
                        json!([{"index":"items","health":"green","docs.count":documents.len().to_string(),"store.size":"2kb","status":"open"}]),
                    ));
                }
                if url.path() == "/_cluster/health/items" {
                    return Some((
                        200,
                        json!({"number_of_nodes":3,"number_of_data_nodes":2,
                        "active_shards":17, "indices":{"items":{"status":"green","active_primary_shards":1,
                        "active_shards":2,"relocating_shards":0,"initializing_shards":0,"unassigned_shards":1}}}),
                    ));
                }
                if url.path() == "/items/_alias" {
                    let aliases: serde_json::Map<String, Value> = aliases
                        .lock()
                        .unwrap()
                        .iter()
                        .map(|name: &String| (name.clone(), json!({})))
                        .collect();
                    return Some((200, json!({"items":{"aliases":aliases}})));
                }
                if url.path() == "/_aliases" && method == "POST" {
                    let add = &body["actions"][0]["add"];
                    if add["index"] != "items" || add["alias"].as_str().is_none() {
                        return Some((400, json!({"error":"invalid synthetic alias target"})));
                    }
                    aliases
                        .lock()
                        .unwrap()
                        .insert(add["alias"].as_str().unwrap().to_owned());
                    return Some((200, json!({"acknowledged":true})));
                }
                if url.path() == "/items/_stats" {
                    return Some((
                        200,
                        json!({"indices":{"items":{"total":{"docs":{"count":documents.len()}}}}}),
                    ));
                }
                if url.path().ends_with("/_search") {
                    requests.lock().unwrap().push(body.clone());
                    if body["sort"][0].get("not_sortable").is_some() {
                        return Some((400, json!({"error":"synthetic unsortable field"})));
                    }
                    let skip = body["from"].as_u64().unwrap_or(0) as usize;
                    let limit = body["size"].as_u64().unwrap_or(1000) as usize;
                    let hits: Vec<_> = documents.iter().skip(skip).take(limit).map(|(id,(source,seq))| json!({"_id":id,"_source":source,"_seq_no":seq,"_primary_term":1})).collect();
                    return Some((
                        200,
                        json!({"hits":{"hits":hits,"total":{"value":documents.len()}}}),
                    ));
                }
                if url.path().ends_with("/_mapping") {
                    return Some((
                        200,
                        json!({"items":{"mappings":{"properties":{"name":{"type":"keyword"}}}}}),
                    ));
                }
                if url.path().ends_with("/_settings") {
                    return Some((
                        200,
                        json!({"items":{"settings":{"index":{"number_of_shards":"1"}}}}),
                    ));
                }
                let parts: Vec<_> = url.path().split('/').collect();
                if parts.len() != 4 {
                    return Some((404, json!({"error":"missing endpoint"})));
                }
                let id = decode_path(parts[3]);
                let query: BTreeMap<_, _> = url.query_pairs().into_owned().collect();
                let current = documents.get(&id).cloned();
                if parts[2] == "_create" {
                    if current.is_some() || body["name"] == "REJECT" {
                        return Some((409, json!({"error":"synthetic version conflict"})));
                    }
                } else if current.as_ref().is_none_or(|(_, seq)| {
                    query.get("if_seq_no") != Some(&seq.to_string())
                        || query.get("if_primary_term").map(String::as_str) != Some("1")
                }) {
                    return Some((409, json!({"error":"document changed"})));
                }
                if method == "DELETE" {
                    documents.remove(&id);
                    return Some((200, json!({"result":"deleted"})));
                }
                let result = if current.is_some() {
                    "updated"
                } else {
                    "created"
                };
                let seq = current.map(|(_, seq)| seq + 1).unwrap_or(1);
                documents.insert(id, (body.clone(), seq));
                if body["name"] == "DROP_RESPONSE" {
                    return None;
                }
                Some((200, json!({"result":result})))
            });
        });
        Self {
            server,
            documents,
            searches,
        }
    }
    pub fn config(&self) -> ConnectionConfig {
        ConnectionConfig::Elasticsearch(ElasticsearchConfig {
            host: "127.0.0.1".into(),
            port: self.server.port,
            user: "".into(),
            tls: false,
        })
    }
}
fn decode_path(value: &str) -> String {
    let mut bytes = Vec::new();
    let mut pos = 0;
    while pos < value.len() {
        if value.as_bytes()[pos] == b'%' && pos + 2 < value.len() {
            bytes.push(u8::from_str_radix(&value[pos + 1..pos + 3], 16).unwrap());
            pos += 3;
        } else {
            bytes.push(value.as_bytes()[pos]);
            pos += 1;
        }
    }
    String::from_utf8(bytes).unwrap()
}
fn http_connection(
    socket: Socket,
    trace: Trace,
    response: impl FnOnce(&str, url::Url, Value) -> Option<(u16, Value)>,
) {
    let mut socket = BufReader::new(socket);
    let mut first = String::new();
    if socket.read_line(&mut first).unwrap_or(0) == 0 {
        return;
    }
    let mut length = 0;
    loop {
        let mut line = String::new();
        if socket.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap();
            }
        }
    }
    let mut body = vec![0; length];
    if socket.read_exact(&mut body).is_err() {
        return;
    }
    trace.lock().unwrap().push(first.clone());
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap();
    let path = parts.next().unwrap();
    let body = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body).unwrap()
    };
    let Some((status, body)) = response(
        method,
        url::Url::parse(&format!("http://localhost{path}")).unwrap(),
        body,
    ) else {
        let _ = socket.get_mut().shutdown(Shutdown::Both);
        return;
    };
    let body = body.to_string();
    let reply = format!(
        "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = socket.get_mut().write_all(reply.as_bytes());
}

#[derive(Clone)]
pub struct RedisEntry {
    pub kind: String,
    pub value: R,
    pub ttl: i64,
}
pub struct RedisFixture {
    pub server: Server,
    pub keys: Arc<Mutex<BTreeMap<Vec<u8>, RedisEntry>>>,
}
fn encoded(value: R) -> Vec<u8> {
    match value {
        R::Nil => b"$-1\r\n".to_vec(),
        R::Int(value) => format!(":{value}\r\n").into_bytes(),
        R::BulkString(value) => [
            format!("${}\r\n", value.len()).into_bytes(),
            value,
            b"\r\n".to_vec(),
        ]
        .concat(),
        R::SimpleString(value) => format!("+{value}\r\n").into_bytes(),
        R::Array(values) => {
            let mut bytes = format!("*{}\r\n", values.len()).into_bytes();
            for value in values {
                bytes.extend(encoded(value));
            }
            bytes
        }
        _ => panic!("unsupported fixture RESP value"),
    }
}
fn bulk(value: impl AsRef<[u8]>) -> R {
    R::BulkString(value.as_ref().to_vec())
}
fn version(value: &R) -> String {
    hex::encode(Sha1::digest(format!("{value:?}").as_bytes()))
}
impl RedisFixture {
    pub fn new() -> Self {
        let keys = Arc::new(Mutex::new(BTreeMap::from([(
            b"greeting".to_vec(),
            RedisEntry {
                kind: "string".into(),
                value: bulk("hello"),
                ttl: -1,
            },
        )])));
        let mut databases = vec![keys.clone()];
        databases.resize_with(16, Default::default);
        let server = Server::new(move |socket, trace| {
            let mut db = 0usize;
            redis_connection(socket, trace, |args| {
                let name = String::from_utf8_lossy(&args[0]).to_ascii_uppercase();
                if name == "INFO" && args.get(1).is_some_and(|section| section == b"keyspace") {
                    use std::fmt::Write as _;
                    let mut stats = String::from("# Keyspace\r\n");
                    for (db, keys) in databases.iter().enumerate() {
                        let count = keys.lock().unwrap().len();
                        if count > 0 {
                            write!(stats, "db{db}:keys={count},expires=0,avg_ttl=0\r\n").unwrap();
                        }
                    }
                    return Some(encoded(bulk(stats)));
                }
                let mut keys = databases[db].lock().unwrap();
                let reply = match name.as_str() {
                    "AUTH" | "CLIENT" => R::SimpleString("OK".into()),
                    "CONFIG" if args[1] == b"GET" && args[2] == b"databases" => {
                        R::Array(vec![bulk("databases"), bulk(databases.len().to_string())])
                    }
                    "SELECT" => {
                        let index = std::str::from_utf8(&args[1])
                            .unwrap()
                            .parse::<usize>()
                            .unwrap();
                        if index >= databases.len() {
                            return Some(b"-ERR DB index is out of range\r\n".to_vec());
                        }
                        db = index;
                        R::SimpleString("OK".into())
                    }
                    "PING" => R::SimpleString("PONG".into()),
                    "SCAN" => {
                        let option = |name: &[u8]| {
                            args[2..]
                                .chunks_exact(2)
                                .find(|pair| pair[0] == name)
                                .map(|pair| pair[1].as_slice())
                        };
                        let pattern = option(b"MATCH");
                        let kind = option(b"TYPE");
                        let matching = keys
                            .iter()
                            .filter(|(key, entry)| {
                                pattern.is_none_or(|pattern| {
                                    pattern
                                        .strip_suffix(b"*")
                                        .map_or(key.as_slice() == pattern, |prefix| {
                                            key.starts_with(prefix)
                                        })
                                }) && kind.is_none_or(|kind| entry.kind.as_bytes() == kind)
                            })
                            .map(|(key, _)| bulk(key))
                            .collect();
                        R::Array(vec![bulk("0"), R::Array(matching)])
                    }
                    "DBSIZE" => R::Int(keys.len() as i64),
                    "EVAL"
                        if std::str::from_utf8(&args[2])
                            .unwrap()
                            .parse::<usize>()
                            .unwrap()
                            == args.len() - 3 =>
                    {
                        let mut snapshots = args[3..].iter().map(|key| match keys.get(key) {
                            None => R::Nil,
                            Some(entry) => R::Array(vec![
                                bulk(&entry.kind),
                                R::Int(entry.ttl),
                                bulk(version(&entry.value)),
                                entry.value.clone(),
                            ]),
                        });
                        if args.len() == 4 {
                            snapshots.next().unwrap()
                        } else {
                            R::Array(snapshots.collect())
                        }
                    }
                    "EVAL" => {
                        let key = &args[3];
                        let mode = &args[5];
                        let current = keys.get(key).cloned();
                        let expected = String::from_utf8_lossy(&args[6]);
                        if (mode == b"insert" && current.is_some())
                            || (mode != b"insert"
                                && current
                                    .as_ref()
                                    .is_none_or(|entry| version(&entry.value) != expected))
                        {
                            return Some(encoded(R::Array(vec![
                                R::Int(0),
                                bulk("键已被修改或已经存在"),
                            ])));
                        }
                        if mode == b"delete" {
                            keys.remove(key);
                            return Some(encoded(R::Array(vec![R::Int(1), bulk("")])));
                        }
                        let kind = String::from_utf8(args[8].clone()).unwrap();
                        let ttl = if args[7] == b"keep" {
                            current.as_ref().unwrap().ttl
                        } else {
                            String::from_utf8_lossy(&args[7]).parse().unwrap()
                        };
                        let mut value = if kind == "stream" {
                            current.map(|entry| entry.value).unwrap_or(R::Array(vec![]))
                        } else {
                            R::Array(vec![])
                        };
                        let count: usize = String::from_utf8_lossy(&args[9]).parse().unwrap();
                        let mut pos = 10;
                        for _ in 0..count {
                            let size: usize = String::from_utf8_lossy(&args[pos]).parse().unwrap();
                            pos += 1;
                            let command = &args[pos..pos + size];
                            pos += size;
                            if command.iter().any(|value| value == b"REJECT") {
                                return Some(encoded(R::Array(vec![
                                    R::Int(0),
                                    bulk("synthetic rejected value"),
                                ])));
                            }
                            apply_command(&mut value, command);
                        }
                        let lost = key == b"DROP_RESPONSE";
                        keys.insert(key.clone(), RedisEntry { kind, value, ttl });
                        if lost {
                            return None;
                        }
                        R::Array(vec![R::Int(1), bulk("")])
                    }
                    _ => return Some(b"-ERR unsupported fixture command\r\n".to_vec()),
                };
                Some(encoded(reply))
            });
        });
        Self { server, keys }
    }
    pub fn config(&self) -> ConnectionConfig {
        ConnectionConfig::Redis(RedisConfig {
            topology: Default::default(),
            host: "127.0.0.1".into(),
            port: self.server.port,
            user: "".into(),
            database: 0,
            tls: false,
        })
    }
}
fn apply_command(value: &mut R, command: &[Vec<u8>]) {
    if command[0] == b"SET" {
        *value = bulk(&command[1]);
        return;
    }
    let R::Array(values) = value else { panic!() };
    match command[0].as_slice() {
        b"RPUSH" => values.extend(command[1..].iter().map(bulk)),
        b"SADD" => {
            for item in &command[1..] {
                let item = bulk(item);
                if !values.contains(&item) {
                    values.push(item);
                }
            }
        }
        b"HSET" => values.extend(command[1..].iter().map(bulk)),
        b"ZADD" => {
            for pair in command[1..].chunks_exact(2) {
                values.extend([bulk(&pair[1]), bulk(&pair[0])]);
            }
        }
        b"XDEL" => values.retain(|entry| {
            let R::Array(entry) = entry else { panic!() };
            entry[0] != bulk(&command[1])
        }),
        b"XADD" => {
            let id = if command[1] == b"*" {
                format!("{}-0", values.len() + 100)
            } else {
                String::from_utf8(command[1].clone()).unwrap()
            };
            values.push(R::Array(vec![
                bulk(id),
                R::Array(command[2..].iter().map(bulk).collect()),
            ]));
        }
        _ => panic!("unexpected fixture mutation"),
    }
}
