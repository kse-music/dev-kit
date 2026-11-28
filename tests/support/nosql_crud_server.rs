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
impl MongoFixture {
    pub fn new() -> Self {
        let documents = Arc::new(Mutex::new(vec![
            doc! {"_id": 1, "name":"hello", "counter":1i64, "nested":{"enabled":true}},
        ]));
        let state = documents.clone();
        let server = Server::new(move |socket, trace| {
            let state = state.clone();
            mongo_connection(socket, trace, |request| {
                let name = request.keys().next().unwrap().to_ascii_lowercase();
                let mut documents = state.lock().unwrap();
                Some(match name.as_str() {
                    "hello" | "ismaster" => {
                        doc! {"ok":1.0,"isWritablePrimary":true,"ismaster":true,"minWireVersion":0,"maxWireVersion":25,"maxBsonObjectSize":16777216,"maxMessageSizeBytes":48000000,"maxWriteBatchSize":100000}
                    }
                    "ping" | "killcursors" => doc! {"ok":1.0},
                    "listdatabases" => {
                        doc! {"ok":1.0,"databases":[{"name":"test"}, {"name":"archive"}]}
                    }
                    "listcollections" => {
                        let database = request.get_str("$db").unwrap();
                        let collections = if database == "test" {
                            vec![doc! {"name":"items"}]
                        } else {
                            vec![]
                        };
                        doc! {"ok":1.0,"cursor":{"id":0i64,"ns":format!("{database}.$cmd.listCollections"),"firstBatch":collections}}
                    }
                    "listindexes" => {
                        doc! {"ok":1.0,"cursor":{"id":0i64,"ns":"test.items","firstBatch":[{"name":"_id_"}]}}
                    }
                    "find" => {
                        let skip = request.get_i64("skip").unwrap_or(0) as usize;
                        let limit = request.get_i64("limit").unwrap_or(1000) as usize;
                        doc! {"ok":1.0,"cursor":{"id":0i64,"ns":"test.items","firstBatch":documents.iter().skip(skip).take(limit).cloned().collect::<Vec<_>>()}}
                    }
                    "insert" => {
                        let value = request.get_array("documents").unwrap()[0]
                            .as_document()
                            .unwrap()
                            .clone();
                        if value.get_str("name").ok() == Some("REJECT")
                            || documents
                                .iter()
                                .any(|document| document.get("_id") == value.get("_id"))
                        {
                            doc! {"ok":1.0,"n":0,"writeErrors":[{"code":11000,"errmsg":"synthetic rejected document"}]}
                        } else {
                            let drop_reply = value.get_str("name").ok() == Some("DROP_RESPONSE");
                            documents.push(value);
                            if drop_reply {
                                return None;
                            }
                            doc! {"ok":1.0,"n":1}
                        }
                    }
                    "findandmodify" => {
                        let original = request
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
                        if let Some(index) =
                            documents.iter().position(|document| document == original)
                        {
                            let old = documents[index].clone();
                            if request.get_bool("remove").unwrap_or(false) {
                                documents.remove(index);
                            } else {
                                documents[index] = request.get_document("update").unwrap().clone();
                            }
                            doc! {"ok":1.0,"value":old}
                        } else {
                            doc! {"ok":1.0,"value":Bson::Null}
                        }
                    }
                    _ => doc! {"ok":0.0,"code":59,"errmsg":"unsupported fixture command"},
                })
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
}
impl EsFixture {
    pub fn new() -> Self {
        let documents = Arc::new(Mutex::new(BTreeMap::from([(
            "1".into(),
            (json!({"name":"hello","counter":1}), 1),
        )])));
        let state = documents.clone();
        let server = Server::new(move |socket, trace| {
            let state = state.clone();
            http_connection(socket, trace, |method, url, body| {
                let mut documents = state.lock().unwrap();
                if url.path() == "/" {
                    return Some((200, json!({"version":{"number":"9.0.0"}})));
                }
                if url.path() == "/_cat/indices" {
                    return Some((
                        200,
                        json!([{"index":"items","health":"green","docs.count":documents.len().to_string(),"store.size":"2kb"}]),
                    ));
                }
                if url.path().ends_with("/_search") {
                    let skip = body["from"].as_u64().unwrap_or(0) as usize;
                    let limit = body["size"].as_u64().unwrap_or(1000) as usize;
                    let hits: Vec<_> = documents.iter().skip(skip).take(limit).map(|(id,(source,seq))| json!({"_id":id,"_source":source,"_seq_no":seq,"_primary_term":1})).collect();
                    return Some((
                        200,
                        json!({"hits":{"hits":hits,"total":{"value":documents.len()}}}),
                    ));
                }
                if url.path().ends_with("/_mapping") || url.path().ends_with("/_settings") {
                    return Some((
                        200,
                        json!({"items":{"properties":{"name":{"type":"keyword"}}}}),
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
        Self { server, documents }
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
                let mut keys = databases[db].lock().unwrap();
                let name = String::from_utf8_lossy(&args[0]).to_ascii_uppercase();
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
                    "SCAN" => R::Array(vec![bulk("0"), R::Array(keys.keys().map(bulk).collect())]),
                    "EVAL" if args[2] == b"1" => match keys.get(&args[3]) {
                        None => R::Nil,
                        Some(entry) => R::Array(vec![
                            bulk(&entry.kind),
                            R::Int(entry.ttl),
                            bulk(version(&entry.value)),
                            entry.value.clone(),
                        ]),
                    },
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
