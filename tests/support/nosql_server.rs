//! Loopback-only protocol fixtures. All records contain synthetic test data.
use mongodb::bson::{Document, doc};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub type Trace = Arc<Mutex<Vec<String>>>;
pub struct Socket {
    inner: TcpStream,
    stopped: Arc<AtomicBool>,
}
impl Socket {
    pub fn shutdown(&self, how: Shutdown) -> std::io::Result<()> {
        self.inner.shutdown(how)
    }
}
impl Read for Socket {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        // Keep idle GUI sessions alive while allowing shutdown to wake Windows reads.
        loop {
            if self.stopped.load(Ordering::Relaxed) {
                return Ok(0);
            }
            match self.inner.read(buffer) {
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                result => return result,
            }
        }
    }
}
impl Write for Socket {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.inner.write(buffer)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}
pub struct Server {
    pub port: u16,
    pub trace: Trace,
    stopped: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl Server {
    pub fn new(handler: impl Fn(Socket, Trace) + Send + Sync + 'static) -> Self {
        let handler = Arc::new(handler);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stopped = Arc::new(AtomicBool::new(false));
        let trace = Trace::default();
        let (stop, records) = (stopped.clone(), trace.clone());
        let worker = thread::spawn(move || {
            let mut workers = Vec::new();
            while !stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((socket, _)) => {
                        socket.set_nonblocking(false).unwrap();
                        socket
                            .set_read_timeout(Some(Duration::from_millis(100)))
                            .unwrap();
                        socket
                            .set_write_timeout(Some(Duration::from_secs(5)))
                            .unwrap();
                        let socket = Socket {
                            inner: socket,
                            stopped: stop.clone(),
                        };
                        let records = records.clone();
                        let handler = handler.clone();
                        workers.push(thread::spawn(move || handler(socket, records)));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => panic!("loopback accept failed: {error}"),
                }
            }
            for worker in workers {
                worker.join().unwrap();
            }
        });
        Self {
            port,
            trace,
            stopped,
            worker: Some(worker),
        }
    }
    pub fn wait_for(&self, predicate: impl Fn(&str) -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if self
                .trace
                .lock()
                .unwrap()
                .iter()
                .any(|record| predicate(record))
            {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "fixture did not receive expected request"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        self.worker.take().unwrap().join().unwrap();
    }
}

pub fn elasticsearch(socket: Socket, trace: Trace) {
    let mut socket = BufReader::new(socket);
    let mut first = String::new();
    if socket.read_line(&mut first).unwrap_or(0) == 0 {
        return;
    }
    let mut headers = String::new();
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
        headers.push_str(&line);
    }
    let mut body = vec![0; length];
    if socket.read_exact(&mut body).is_err() {
        return;
    }
    trace.lock().unwrap().push(format!(
        "{first}{headers}{}",
        String::from_utf8_lossy(&body)
    ));
    if first.contains("/drop-response") {
        let _ = socket.get_mut().shutdown(Shutdown::Both);
        return;
    }
    if first.contains("/slow") {
        let mut byte = [0];
        let _ = socket.read(&mut byte);
        return;
    }
    let mut pit_fixture = String::new();
    let mut pit_status = 200;
    if first.starts_with("POST /_search ") {
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        if body.get("pit").is_some() {
            let start = body["search_after"][0]
                .as_u64()
                .map(|key| key + 1)
                .or_else(|| body["from"].as_u64())
                .unwrap_or(0);
            let hits = (start..(start + 101).min(100_500))
                .map(|id| {
                    serde_json::json!({
                        "_id": id.to_string(), "_source": {}, "_seq_no": id,
                        "_primary_term": 1, "sort": [id],
                    })
                })
                .collect::<Vec<_>>();
            pit_fixture = serde_json::json!({
                "pit_id": format!("pit-for-{start}"), "hits": {"hits": hits}
            })
            .to_string();
            if body["from"]
                .as_u64()
                .is_some_and(|offset| offset + 101 > 10_000)
            {
                pit_status = 400;
                pit_fixture = r#"{"error":"Result window is too large"}"#.into();
            }
        }
    }
    let (status, body) = if first.starts_with("POST /pit-items/_pit?") {
        (200, r#"{"id":"opened-fixture-pit"}"#)
    } else if first.starts_with("DELETE /_pit ") {
        (200, r#"{"succeeded":true}"#)
    } else if !pit_fixture.is_empty() {
        (pit_status, pit_fixture.as_str())
    } else if first.contains("/_cat/indices") {
        (200, r#"[{"index":"items"}]"#)
    } else if first.contains("/_search") {
        (
            200,
            r#"{"hits":{"total":{"value":20,"relation":"eq"},"hits":[{"_id":"1","_source":{"name":"中文","amount":9223372036854775807},"_seq_no":1,"_primary_term":1}]},"aggregations":{"count":{"value":20}}}"#,
        )
    } else if first.starts_with("GET /_mapping ") {
        (
            200,
            r#"{"items":{"mappings":{"_meta":{"note":"private-mapping-note"},
                "properties":{"name":{"type":"text","fields":{"raw":{"type":"keyword"}}},
                "details":{"type":"nested","properties":{"active":{"type":"boolean"}}}},
                "runtime":{"score":{"type":"long","script":{"source":"private-runtime-script"}}}}},
                "empty":{"mappings":{}}}"#,
        )
    } else if first.contains("/_mapping") {
        (
            200,
            r#"{"items":{"mappings":{"properties":{"name":{"type":"keyword"}}}}}"#,
        )
    } else if first.contains("/_settings") {
        (
            200,
            r#"{"items":{"settings":{"index":{"number_of_shards":"1"}}}}"#,
        )
    } else if first.contains("/redirect") {
        (302, r#"{"error":"redirect must not be followed"}"#)
    } else if first.contains("/missing") {
        (404, r#"{"error":{"reason":"synthetic missing index"}}"#)
    } else {
        (200, r#"{"version":{"number":"9.0.0"}}"#)
    };
    let reply = format!(
        "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nLocation: http://127.0.0.1:1/unexpected\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = socket.get_mut().write_all(reply.as_bytes());
}

pub fn redis(socket: Socket, trace: Trace) {
    let mut stored = Vec::new();
    redis_connection(socket, trace, |args| {
        let name = String::from_utf8_lossy(&args[0]).to_ascii_uppercase();
        Some(match name.as_str() {
            "AUTH" | "SELECT" | "CLIENT" => b"+OK\r\n".to_vec(),
            "CONFIG" if args[1] == b"GET" && args[2] == b"databases" => {
                b"*2\r\n+databases\r\n$1\r\n4\r\n".to_vec()
            }
            "PING" => b"+PONG\r\n".to_vec(),
            "SET" => {
                stored = args[2].clone();
                b"+OK\r\n".to_vec()
            }
            "GET" => {
                if args[1] == b"absent" {
                    b"$-1\r\n".to_vec()
                } else if args[1] == b"binary" {
                    b"$2\r\n\x00\xff\r\n".to_vec()
                } else {
                    [
                        format!("${}\r\n", stored.len()).as_bytes(),
                        &stored,
                        b"\r\n",
                    ]
                    .concat()
                }
            }
            "SCAN" => b"*2\r\n$1\r\n0\r\n*1\r\n$3\r\nkey\r\n".to_vec(),
            "TYPE" => b"+string\r\n".to_vec(),
            "TTL" => b":-1\r\n".to_vec(),
            "EVAL" if args[2] == b"1" => {
                b"*4\r\n$6\r\nstring\r\n:-1\r\n$7\r\nversion\r\n$5\r\nvalue\r\n".to_vec()
            }
            _ => b"-ERR synthetic command failure\r\n".to_vec(),
        })
    });
}

pub fn redis_connection(
    socket: Socket,
    trace: Trace,
    mut response: impl FnMut(&[Vec<u8>]) -> Option<Vec<u8>>,
) {
    let mut socket = BufReader::new(socket);
    loop {
        let mut line = String::new();
        if socket.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let count: usize = line.trim().strip_prefix('*').unwrap().parse().unwrap();
        let mut args = Vec::new();
        for _ in 0..count {
            line.clear();
            if socket.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            let length: usize = line.trim().strip_prefix('$').unwrap().parse().unwrap();
            let mut data = vec![0; length + 2];
            if socket.read_exact(&mut data).is_err() {
                return;
            }
            data.truncate(length);
            args.push(data);
        }
        let name = String::from_utf8_lossy(&args[0]).to_ascii_uppercase();
        trace.lock().unwrap().push(
            args.iter()
                .map(|value| String::from_utf8_lossy(value))
                .collect::<Vec<_>>()
                .join("|"),
        );
        if name == "SET" && args[1] == b"drop-response" {
            let _ = socket.get_mut().shutdown(Shutdown::Both);
            return;
        }
        if name == "BLPOP" {
            let mut byte = [0];
            let _ = socket.read(&mut byte);
            return;
        }
        let Some(reply) = response(&args) else {
            let _ = socket.get_mut().shutdown(Shutdown::Both);
            return;
        };
        if socket.get_mut().write_all(&reply).is_err() {
            return;
        }
    }
}

pub fn mongo(socket: Socket, trace: Trace) {
    mongo_connection(socket, trace, |command| {
        let name = command.keys().next().unwrap().clone();
        Some(match name.to_ascii_lowercase().as_str() {
            "hello" | "ismaster" => {
                doc! { "ok": 1.0, "isWritablePrimary": true, "ismaster": true, "minWireVersion": 0, "maxWireVersion": 25, "maxBsonObjectSize": 16777216, "maxMessageSizeBytes": 48000000, "maxWriteBatchSize": 100000 }
            }
            "ping" | "killcursors" => doc! { "ok": 1.0 },
            "explain"
                if command.get_str("$db").ok() == Some("test")
                    && command.get_str("verbosity").ok() == Some("queryPlanner")
                    && command.get_document("explain").is_ok_and(|query| {
                        query.keys().next().is_some_and(|name| name == "find")
                            && query.get_str("find").ok() == Some("items")
                            && query
                                .get_document("filter")
                                .is_ok_and(|filter| filter.get_object_id("_id").is_ok())
                    }) =>
            {
                doc! { "ok": 1.0, "queryPlanner": { "winningPlan": {
                    "stage": "FETCH", "inputStage": { "stage": "IXSCAN", "indexName": "_id_" }
                } } }
            }
            "find"
                if command.get_bool("singleBatch").ok() == Some(true)
                    && matches!(
                        command.get_str("$db").ok(),
                        Some("chat2db" | "chat2db-limited")
                    ) =>
            {
                assert_eq!(command.get_i32("limit").unwrap(), 5);
                assert_eq!(command.get_i32("maxTimeMS").unwrap(), 1500);
                let database = command.get_str("$db").unwrap();
                let samples = match (database, command.get_str("find").unwrap()) {
                    ("chat2db-limited", "unvalidated") => {
                        vec![doc! { "name": "fixture-private-limited" }]
                    }
                    (_, "unvalidated") => vec![
                        doc! {
                            "_id": mongodb::bson::oid::ObjectId::parse_str("507f1f77bcf86cd799439011").unwrap(),
                            "contact": {"email": "sample-private@example.invalid"},
                            "lines": [{"amount": 1928374657i64}],
                            "state": "fixture-private-state"
                        },
                        doc! { "lines": [{"amount": 82941.75}, {"amount": 83479}], "state": mongodb::bson::Bson::Null },
                        doc! { "createdAt": mongodb::bson::DateTime::from_millis(1700123456789) },
                        doc! {},
                        doc! { "last_field": false },
                        doc! { "beyond_sample": "fixture-outside-the-limit" },
                    ],
                    (_, "empty") => vec![],
                    (_, "denied") => {
                        return Some(doc! {
                            "ok": 0.0, "code": 13, "errmsg": "fixture-private-sample-failure"
                        });
                    }
                    (_, other) => panic!("unexpected Chat2DB sample target: {other}"),
                };
                doc! { "ok": 1.0, "cursor": {
                    "id": 0i64, "ns": format!("{database}.$cmd.find"), "firstBatch": samples
                } }
            }
            "find" => {
                doc! { "ok": 1.0, "cursor": { "id": 12i64, "ns": "test.items", "firstBatch": [{ "_id": 1, "name": "中文", "amount": 9223372036854775807i64 }] } }
            }
            "getmore" => {
                doc! { "ok": 1.0, "cursor": { "id": 0i64, "ns": "test.items", "nextBatch": [{ "_id": 2, "extra": true }] } }
            }
            "listdatabases" => doc! { "ok": 1.0, "databases": [{"name": "test"}] },
            "listcollections"
                if command.get_str("$db").ok() == Some("chat2db")
                    && command.get_bool("nameOnly").ok() != Some(true) =>
            {
                doc! { "ok": 1.0, "cursor": {
                    "id": 0i64, "ns": "chat2db.$cmd.listCollections", "firstBatch": [
                        {"name": "items", "type": "collection", "options": {"validator": {"$jsonSchema": {
                            "properties": {
                                "stock": {"bsonType": "int", "enum": [123456789]},
                                "details": {"bsonType": "object", "properties": {
                                    "active": {"bsonType": "bool", "description": "fixture private validator comment"}
                                }}
                            }
                        }}}},
                        {"name": "unvalidated", "type": "collection"},
                        {"name": "denied", "type": "collection"},
                        {"name": "empty", "type": "collection"},
                        {"name": "items_view", "type": "view"},
                        {"name": "system.profile", "type": "collection"}
                    ]
                } }
            }
            "listcollections" if command.get_str("$db").ok() == Some("chat2db-limited") => {
                if command.get_bool("nameOnly").ok() == Some(true)
                    && command.get_bool("authorizedCollections").ok() == Some(true)
                {
                    doc! { "ok": 1.0, "cursor": {
                        "id": 0i64, "ns": "chat2db-limited.$cmd.listCollections",
                        "firstBatch": [{"name": "unvalidated", "type": "collection"}]
                    } }
                } else {
                    doc! { "ok": 0.0, "code": 13, "errmsg": "synthetic limited permissions" }
                }
            }
            "listcollections" => {
                doc! { "ok": 1.0, "cursor": { "id": 0i64, "ns": "test.$cmd.listCollections", "firstBatch": [{"name": "items"}] } }
            }
            "listindexes" => {
                doc! { "ok": 1.0, "cursor": { "id": 0i64, "ns": "test.items", "firstBatch": [{"name": "_id_", "key": {"_id": 1}}] } }
            }
            "insert" if command.get_str("insert").ok() == Some("duplicate") => {
                doc! { "ok": 1.0, "n": 0, "writeErrors": [{"code":11000,"errmsg":"synthetic duplicate key"}] }
            }
            "insert" => doc! { "ok": 1.0, "n": 1 },
            _ => doc! { "ok": 0.0, "code": 59, "errmsg": "synthetic unknown command" },
        })
    });
}

pub fn mongo_connection(
    mut socket: Socket,
    trace: Trace,
    mut response: impl FnMut(&Document) -> Option<Document>,
) {
    loop {
        let mut header = [0u8; 16];
        if socket.read_exact(&mut header).is_err() {
            return;
        }
        let length = i32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
        let id = i32::from_le_bytes(header[4..8].try_into().unwrap());
        let opcode = i32::from_le_bytes(header[12..16].try_into().unwrap());
        assert!((16..1024 * 1024).contains(&length));
        let mut body = vec![0; length - 16];
        if socket.read_exact(&mut body).is_err() {
            return;
        }
        let offset = match opcode {
            2004 => 4 + body[4..].iter().position(|byte| *byte == 0).unwrap() + 1 + 8,
            2013 => {
                assert_eq!(body[4], 0);
                5
            }
            _ => panic!("unexpected MongoDB opcode {opcode}"),
        };
        let mut sections = &body[offset..];
        let mut command = Document::from_reader(&mut sections).unwrap();
        if opcode == 2013 {
            while let Some((&kind, remaining)) = sections.split_first() {
                assert_eq!(kind, 1);
                let size = i32::from_le_bytes(remaining[..4].try_into().unwrap()) as usize;
                let (sequence, rest) = remaining[..].split_at(size);
                let end = sequence[4..].iter().position(|&b| b == 0).unwrap() + 4;
                let name = std::str::from_utf8(&sequence[4..end]).unwrap();
                let mut documents = &sequence[end + 1..];
                let mut array = Vec::new();
                while !documents.is_empty() {
                    array.push(Document::from_reader(&mut documents).unwrap());
                }
                command.insert(name, array);
                sections = rest;
            }
        }
        let name = command.keys().next().unwrap().clone();
        let pending_explain = name == "explain"
            && command
                .get_document("explain")
                .is_ok_and(|query| query.get_str("find").ok() == Some("pending"));
        let sample = name == "find"
            && command.get_bool("singleBatch").ok() == Some(true)
            && matches!(
                command.get_str("$db").ok(),
                Some("chat2db" | "chat2db-limited")
            );
        trace.lock().unwrap().push(if pending_explain {
            "explain:pending".into()
        } else if sample {
            format!("find:sample:{}", command.get_str("find").unwrap())
        } else {
            name.clone()
        });
        if name == "wait" || pending_explain {
            let mut byte = [0];
            let _ = socket.read(&mut byte);
            return;
        }
        if name == "insert" && command.get_str("insert").ok() == Some("drop-response") {
            let _ = socket.shutdown(Shutdown::Both);
            return;
        }
        let Some(reply) = response(&command) else {
            let _ = socket.shutdown(Shutdown::Both);
            return;
        };
        let data = mongodb::bson::to_vec(&reply).unwrap();
        let mut response = Vec::new();
        let (reply_opcode, extra) = if opcode == 2004 {
            (1i32, 20)
        } else {
            (2013i32, 5)
        };
        response.extend(((16 + extra + data.len()) as i32).to_le_bytes());
        response.extend(1i32.to_le_bytes());
        response.extend(id.to_le_bytes());
        response.extend(reply_opcode.to_le_bytes());
        if opcode == 2004 {
            response.extend([0u8; 16]);
            response.extend(1i32.to_le_bytes());
        } else {
            response.extend([0u8; 5]);
        }
        response.extend(data);
        if socket.write_all(&response).is_err() {
            return;
        }
    }
}
