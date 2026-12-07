use devkit::database::catalog::{BrowseReply, BrowseRequest, Browser, TableRef};
use devkit::database::{
    Cell, ConnectionConfig, ElasticsearchConfig, Execution, MongoConfig, RedisConfig,
    RedisTopology, Session,
};
use futures::executor::block_on;
use std::time::{Duration, Instant};
#[path = "support/nosql_server.rs"]
mod fixture;
#[path = "support/redis_config.rs"]
mod redis_config;

#[test]
fn idle_fixture_connections_stop_without_waiting_for_the_client() {
    use std::{io::Read, net::TcpStream, sync::mpsc};
    let server = fixture::Server::new(|mut socket, trace| {
        trace.lock().unwrap().push("connected".into());
        let mut byte = [0];
        assert_eq!(socket.read(&mut byte).unwrap(), 0);
    });
    let _client = TcpStream::connect(("127.0.0.1", server.port)).unwrap();
    server.wait_for(|entry| entry == "connected");
    let (done, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        drop(server);
        done.send(()).unwrap();
    });
    receiver.recv_timeout(Duration::from_secs(2)).unwrap();
}

fn connect(config: ConnectionConfig, password: &str) -> Session {
    let (session, ready) = Session::connect(config, password.into()).unwrap();
    assert!(!block_on(ready).unwrap().unwrap().is_empty());
    session
}
fn query(session: &Session, text: &str) -> Execution {
    let result = block_on(session.execute(text.into()).unwrap()).unwrap();
    assert!(result.error.is_none(), "{:?}", result.error);
    assert!(!result.disconnected);
    result
}
fn browse(browser: &Browser, request: BrowseRequest) -> BrowseReply {
    block_on(browser.load(request).unwrap()).unwrap().unwrap()
}
fn catalog(browser: &Browser, database: &str) -> TableRef {
    let BrowseReply::Names(names) = browse(browser, BrowseRequest::Databases) else {
        panic!()
    };
    assert!(names.contains(&database.into()));
    let BrowseReply::Tables(tables) = browse(
        browser,
        BrowseRequest::Tables {
            database: database.into(),
            schema: None,
        },
    ) else {
        panic!()
    };
    let table = tables[0].table.clone();
    let BrowseReply::Data {
        result,
        editing,
        page,
        ..
    } = browse(
        browser,
        BrowseRequest::Data {
            table: table.clone(),
            page: 0,
        },
    )
    else {
        panic!()
    };
    assert_eq!(page, 0);
    assert!(!result.rows.is_empty());
    assert!(editing.read_only_reason.is_none());
    assert_eq!(editing.columns.len(), result.columns.len());
    let BrowseReply::Structure { columns, .. } = browse(
        browser,
        BrowseRequest::Structure {
            table: table.clone(),
        },
    ) else {
        panic!()
    };
    assert!(!columns.rows.is_empty());
    table
}

#[test]
fn mongodb_wire_commands_cursor_batches_catalog_and_no_write_replay() {
    let server = fixture::Server::new(fixture::mongo);
    let config = ConnectionConfig::Mongodb(MongoConfig {
        host: "127.0.0.1".into(),
        port: server.port,
        user: "".into(),
        database: "test".into(),
        auth_database: "admin".into(),
        tls: false,
    });
    let session = connect(config.clone(), "");
    let invalid = block_on(
        session
            .execute("db.items.find({}); db.items.find({})".into())
            .unwrap(),
    )
    .unwrap();
    assert!(invalid.error.is_some() && !invalid.disconnected);
    assert!(
        !server
            .trace
            .lock()
            .unwrap()
            .iter()
            .any(|name| name == "find")
    );
    let result = query(&session, r#"{"find":"items","filter":{}}"#);
    assert_eq!(result.results[0].row_count, 2);
    assert_eq!(result.results[0].rows[0][1].text(), "中文");
    assert_eq!(result.results[0].rows[0][2].text(), "9223372036854775807");
    assert_eq!(result.results[0].rows[1][1], Cell::Null);
    let script = query(&session, "db.items.find({}).sort({_id: 1})");
    assert_eq!(script.results[0].rows, result.results[0].rows);
    query(
        &session,
        r#"{"insert":"items","documents":[{"name":"synthetic"}]}"#,
    );
    assert_eq!(
        server
            .trace
            .lock()
            .unwrap()
            .iter()
            .filter(|name| name.as_str() == "insert")
            .count(),
        1
    );
    let browser = Browser::new(config.clone(), "".into()).unwrap();
    assert_eq!(catalog(&browser, "test").name, "items");
    let chat_schema = |database: &str| {
        let BrowseReply::ChatSchema(devkit::database::catalog::ChatSchema::Collections(
            collections,
        )) = browse(
            &browser,
            BrowseRequest::ChatSchema {
                database: database.into(),
            },
        )
        else {
            panic!("expected authorized MongoDB collection metadata");
        };
        serde_json::to_value(collections).unwrap()
    };
    let limited = chat_schema("chat2db-limited");
    assert_eq!(
        limited,
        serde_json::json!([{"collection": "unvalidated", "fields": [
            {"path": ["name"], "types": ["string"]}
        ]}])
    );
    let full = chat_schema("chat2db");
    let unvalidated = full
        .as_array()
        .unwrap()
        .iter()
        .find(|collection| collection["collection"] == "unvalidated")
        .unwrap();
    assert_eq!(
        unvalidated["fields"][0],
        serde_json::json!({"path": ["_id"], "types": ["objectId"]})
    );
    assert_eq!(chat_schema("chat2db-limited"), limited);
    assert_eq!(chat_schema("chat2db"), full);
    assert_eq!(
        server
            .trace
            .lock()
            .unwrap()
            .iter()
            .filter(|name| name.as_str() == "find:sample:unvalidated")
            .count(),
        2
    );
    assert!(
        server
            .trace
            .lock()
            .unwrap()
            .iter()
            .any(|name| name == "killCursors")
    );
    let failed = block_on(session.execute(r#"{"missing":1}"#.into()).unwrap()).unwrap();
    assert!(failed.error.is_some() && !failed.disconnected);
    let failed_write = block_on(
        session
            .execute(r#"{"insert":"duplicate","documents":[{"_id":1}]}"#.into())
            .unwrap(),
    )
    .unwrap();
    assert!(
        failed_write
            .error
            .unwrap()
            .contains("synthetic duplicate key")
    );
    assert!(!failed_write.disconnected);
    query(&session, r#"{"ping":1}"#);
    let pending = session.execute(r#"{"wait":1}"#.into()).unwrap();
    server.wait_for(|name| name == "wait");
    block_on(session.cancel().unwrap()).unwrap().unwrap();
    let cancelled = block_on(pending).unwrap();
    assert!(cancelled.cancelled && cancelled.disconnected);
    let session = connect(config, "");
    let before = server
        .trace
        .lock()
        .unwrap()
        .iter()
        .filter(|name| name.as_str() == "insert")
        .count();
    let lost = block_on(
        session
            .execute(r#"{"insert":"drop-response","documents":[{"name":"synthetic"}]}"#.into())
            .unwrap(),
    )
    .unwrap();
    assert!(lost.error.is_some() && lost.disconnected);
    assert_eq!(
        server
            .trace
            .lock()
            .unwrap()
            .iter()
            .filter(|name| name.as_str() == "insert")
            .count(),
        before + 1
    );
}

#[test]
fn redis_wire_auth_database_quoted_values_binary_catalog_and_cancellation() {
    let server = fixture::Server::new(fixture::redis);
    let config = ConnectionConfig::Redis(RedisConfig {
        topology: Default::default(),
        host: "127.0.0.1".into(),
        port: server.port,
        user: "synthetic-user".into(),
        database: 2,
        tls: false,
    });
    let session = connect(config.clone(), "synthetic-password");
    query(&session, "SET key \"中文 value\"");
    assert_eq!(
        query(&session, "GET key").results[0].rows[0][0].text(),
        "中文 value"
    );
    assert_eq!(
        query(&session, "GET absent").results[0].rows[0][0],
        Cell::Null
    );
    assert_eq!(
        query(&session, "GET binary").results[0].rows[0][0],
        Cell::Binary(vec![0, 255])
    );
    let trace = server.trace.lock().unwrap().clone();
    assert!(
        trace
            .iter()
            .any(|value| value == "AUTH|synthetic-user|synthetic-password")
    );
    assert!(trace.iter().any(|value| value == "SELECT|2"));
    let browser = Browser::new(config.clone(), "synthetic-password".into()).unwrap();
    assert!(matches!(browse(&browser, BrowseRequest::Databases),
        BrowseReply::Names(names) if names == ["0", "1", "2", "3"]));
    assert_eq!(catalog(&browser, "2").name, "keys");
    let failed = block_on(session.execute("MISSING key".into()).unwrap()).unwrap();
    assert!(failed.error.is_some() && !failed.disconnected);
    query(&session, "PING");
    let pending = session.execute("BLPOP key 0".into()).unwrap();
    server.wait_for(|line| line.starts_with("BLPOP|"));
    let started = Instant::now();
    block_on(session.cancel().unwrap()).unwrap().unwrap();
    let cancelled = block_on(pending).unwrap();
    assert!(cancelled.cancelled && cancelled.disconnected);
    assert!(cancelled.error.unwrap().contains("写入可能已生效"));
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(
        server
            .trace
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("BLPOP|"))
            .count(),
        1
    );
    let session = connect(config, "synthetic-password");
    let lost = block_on(session.execute("SET drop-response value".into()).unwrap()).unwrap();
    assert!(lost.error.is_some() && lost.disconnected);
    assert_eq!(
        server
            .trace
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("SET|drop-response|"))
            .count(),
        1
    );
}

#[test]
fn redis_catalog_discovers_empty_databases_without_config_access() {
    for allow_select in [true, false] {
        let server = fixture::Server::new(move |socket, trace| {
            let mut selected = 0;
            fixture::redis_connection(socket, trace, |args| {
                Some(match args[0].as_slice() {
                    b"CLIENT" => b"+OK\r\n".to_vec(),
                    b"PING" => b"+PONG\r\n".to_vec(),
                    b"CONFIG" => b"-NOPERM CONFIG is restricted\r\n".to_vec(),
                    b"INFO" if args[1] == b"keyspace" => {
                        if allow_select {
                            let stats = "# Keyspace\r\ndb1:keys=23,expires=3,avg_ttl=144\r\n";
                            format!("${}\r\n{stats}\r\n", stats.len()).into_bytes()
                        } else {
                            b"-NOPERM INFO is restricted\r\n".to_vec()
                        }
                    }
                    b"SELECT" if !allow_select => b"-NOPERM SELECT is restricted\r\n".to_vec(),
                    b"SELECT" => {
                        let db = std::str::from_utf8(&args[1])
                            .unwrap()
                            .parse::<u32>()
                            .unwrap();
                        if db < 3 {
                            selected = db;
                            b"+OK\r\n".to_vec()
                        } else {
                            b"-ERR DB index is out of range\r\n".to_vec()
                        }
                    }
                    b"SCAN" if selected == 0 => b"*2\r\n:0\r\n*0\r\n".to_vec(),
                    _ => b"-ERR unexpected database or command\r\n".to_vec(),
                })
            })
        });
        let config = ConnectionConfig::Redis(RedisConfig {
            host: "127.0.0.1".into(),
            port: server.port,
            user: "".into(),
            tls: false,
            database: 0,
            topology: RedisTopology::Standalone,
        });
        let browser = Browser::new(config, "".into()).unwrap();
        let BrowseReply::Names(names) = browse(&browser, BrowseRequest::Databases) else {
            panic!()
        };
        assert_eq!(
            names,
            if allow_select {
                vec!["0", "1", "2"]
            } else {
                vec!["0"]
            }
        );
        let BrowseReply::RedisDatabases(databases) =
            browse(&browser, BrowseRequest::RedisDatabases { only: None })
        else {
            panic!()
        };
        let counts: Vec<_> = databases
            .iter()
            .map(|(name, count)| (name.as_str(), *count))
            .collect();
        assert_eq!(
            counts,
            if allow_select {
                vec![("0", Some(0)), ("1", Some(23)), ("2", Some(0))]
            } else {
                vec![("0", None)]
            }
        );
        let table = TableRef {
            database: "0".into(),
            schema: None,
            name: "keys".into(),
        };
        assert!(
            matches!(browse(&browser, BrowseRequest::Data {table, page: 0}), BrowseReply::Data {result, ..} if result.rows.is_empty())
        );
    }
}

#[test]
fn redis_pages_batch_snapshots_reuse_cursors_and_refresh_expired_keys() {
    use std::fmt::Write;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let expired = Arc::new(AtomicBool::new(false));
    let expire_key = expired.clone();
    let server = fixture::Server::new(move |socket, trace| {
        fixture::redis_connection(socket, trace, |args| {
            let expired = expire_key.load(Ordering::Relaxed);
            let reply = match args[0].as_slice() {
                b"CLIENT" | b"SELECT" => b"+OK\r\n".to_vec(),
                b"PING" => b"+PONG\r\n".to_vec(),
                b"SCAN" => {
                    let offset = str::from_utf8(&args[1]).unwrap().parse::<usize>().unwrap();
                    let keys = (0..350)
                        .filter(|i| !expired || *i != 100)
                        .collect::<Vec<_>>();
                    let end = (offset + 100).min(keys.len());
                    let start = offset.saturating_sub(1);
                    let next = if end == keys.len() { 0 } else { end };
                    let mut reply = format!("*2\r\n:{next}\r\n*{}\r\n", end - start);
                    // The first key in each continuation repeats from the preceding batch.
                    for i in &keys[start..end] {
                        write!(reply, "$7\r\nkey-{i:03}\r\n").unwrap();
                    }
                    reply.into_bytes()
                }
                b"EVAL" => {
                    let keys = &args[3..];
                    assert_eq!(
                        str::from_utf8(&args[2]).unwrap().parse::<usize>().unwrap(),
                        keys.len()
                    );
                    assert!((1..=16).contains(&keys.len()));
                    let mut reply = if keys.len() > 1 {
                        format!("*{}\r\n", keys.len())
                    } else {
                        String::new()
                    };
                    for key in keys {
                        if expired && key == b"key-100" {
                            reply.push_str("$-1\r\n");
                        } else {
                            write!(
                                reply,
                                "*4\r\n+string\r\n:1234\r\n+version\r\n+{}\r\n",
                                str::from_utf8(key).unwrap()
                            )
                            .unwrap();
                        }
                    }
                    reply.into_bytes()
                }
                _ => panic!("unexpected Redis fixture command: {:?}", args[0]),
            };
            Some(reply)
        });
    });
    let browser = Browser::new(
        ConnectionConfig::Redis(RedisConfig {
            host: "127.0.0.1".into(),
            port: server.port,
            topology: RedisTopology::Standalone,
            user: String::new(),
            database: 0,
            tls: false,
        }),
        String::new(),
    )
    .unwrap();
    let table = TableRef {
        database: "0".into(),
        schema: None,
        name: "keys".into(),
    };
    let page = |number, restart, pattern: &str| {
        server.trace.lock().unwrap().clear();
        let BrowseReply::Data {
            result, has_more, ..
        } = browse(
            &browser,
            BrowseRequest::RedisScan {
                table: table.clone(),
                page: number,
                pattern: pattern.into(),
                kind: (!pattern.is_empty()).then(|| "string".into()),
                restart,
            },
        )
        else {
            panic!("expected Redis page")
        };
        assert!(has_more);
        assert_eq!(result.rows.len(), 100);
        for row in &result.rows {
            assert_eq!(row[0], row[2]);
            assert_eq!(row[3].text(), "2");
            assert_eq!(row[4].text(), "version");
        }
        let trace = server.trace.lock().unwrap();
        let scans = trace
            .iter()
            .filter(|entry| entry.starts_with("SCAN|"))
            .cloned()
            .collect::<Vec<_>>();
        let snapshots = trace
            .iter()
            .filter(|entry| entry.starts_with("EVAL|"))
            .count();
        (result.rows[0][0].text().to_string(), scans, snapshots)
    };
    let (first, scans, snapshots) = page(0, false, "");
    assert_eq!((first.as_str(), scans.len(), snapshots), ("key-000", 2, 7));
    let (second, scans, snapshots) = page(1, false, "");
    assert_eq!(
        (second.as_str(), scans.as_slice(), snapshots),
        ("key-100", &["SCAN|200|COUNT|100".to_owned()][..], 7)
    );
    let (first, scans, snapshots) = page(0, false, "");
    assert_eq!((first.as_str(), scans.len(), snapshots), ("key-000", 0, 7));

    expired.store(true, Ordering::Relaxed);
    let (second, scans, snapshots) = page(1, false, "");
    assert_eq!(
        (second.as_str(), scans.len(), snapshots),
        ("key-101", 3, 14)
    );
    assert_eq!(scans[0], "SCAN|0|COUNT|100");
    let (_, scans, _) = page(1, true, "");
    assert_eq!(scans[0], "SCAN|0|COUNT|100");
    let (_, scans, _) = page(0, false, "key-*");
    assert_eq!(scans[0], "SCAN|0|COUNT|100|MATCH|key-*|TYPE|string");
}

#[test]
fn redis_sentinel_discovers_named_primary_and_keeps_auth_at_its_destination() {
    let primary = fixture::Server::new(|socket, trace| {
        fixture::redis_connection(socket, trace, |args| {
            Some(match args[0].as_slice() {
                b"AUTH" | b"CLIENT" => b"+OK\r\n".to_vec(),
                b"PING" => b"+PONG\r\n".to_vec(),
                b"ROLE" => b"*3\r\n$6\r\nmaster\r\n:0\r\n*0\r\n".to_vec(),
                b"GET" => b"+from-primary\r\n".to_vec(),
                _ => b"-ERR unknown command\r\n".to_vec(),
            })
        })
    });
    let port = primary.port;
    let sentinel = fixture::Server::new(move |socket, trace| {
        fixture::redis_connection(socket, trace, |args| {
            Some(match args[0].as_slice() {
            b"CLIENT" | b"AUTH" => b"+OK\r\n".to_vec(),
            b"ROLE" => b"*2\r\n$8\r\nsentinel\r\n*1\r\n$5\r\ncache\r\n".to_vec(),
            b"SENTINEL" if args[1] == b"MASTERS" => format!("*1\r\n*8\r\n+name\r\n+cache\r\n+ip\r\n+127.0.0.1\r\n+port\r\n+{port}\r\n+flags\r\n+master\r\n").into_bytes(),
            _ => b"-ERR unknown command\r\n".to_vec(),
        })
        })
    });
    for authenticate_sentinel in [false, true] {
        sentinel.trace.lock().unwrap().clear();
        let config = ConnectionConfig::Redis(RedisConfig {
            host: "127.0.0.1".into(),
            port: sentinel.port,
            user: "synthetic".into(),
            database: 0,
            tls: false,
            topology: RedisTopology::Sentinel {
                service: "cache".into(),
                nodes: vec![],
                authenticate_sentinel,
            },
        });
        let session = connect(config, "synthetic-password");
        assert_eq!(
            query(&session, "GET item").results[0].rows[0][0].text(),
            "from-primary"
        );
        let trace = sentinel.trace.lock().unwrap();
        assert_eq!(
            trace.iter().any(|cmd| cmd.starts_with("AUTH|")),
            authenticate_sentinel
        );
        assert!(!trace.iter().any(|cmd| cmd.starts_with("GET|")));
        assert!(
            primary
                .trace
                .lock()
                .unwrap()
                .iter()
                .any(|cmd| cmd == "AUTH|synthetic|synthetic-password")
        );
    }
}

#[test]
fn redis_cluster_routes_keys_scans_each_primary_and_never_replays_a_lost_write() {
    use devkit::database::catalog::edit::{CommitOutcome, RowChange};
    use std::sync::{Arc, OnceLock};
    let slots = Arc::new(OnceLock::<String>::new());
    let node = |key: &'static str| {
        let slots = slots.clone();
        fixture::Server::new(move |socket, trace| {
            fixture::redis_connection(socket, trace, |args| {
                Some(match args[0].as_slice() {
                    b"CLIENT" => b"+OK\r\n".to_vec(),
                    b"PING" => b"+PONG\r\n".to_vec(),
                    b"CLUSTER" if args[1] == b"SLOTS" => slots.get().unwrap().as_bytes().to_vec(),
                    b"DBSIZE" if key == "bar" => b":12\r\n".to_vec(),
                    b"DBSIZE" => b":30\r\n".to_vec(),
                    b"GET" => format!("+{key}\r\n").into_bytes(),
                    b"SCAN" if args[1] == b"0" => b"*2\r\n:17\r\n*0\r\n".to_vec(),
                    b"SCAN" if args[1] == b"17" => {
                        format!("*2\r\n:0\r\n*1\r\n${}\r\n{key}\r\n", key.len()).into_bytes()
                    }
                    b"EVAL" if args[3] == key.as_bytes() && args[2] == b"1" => {
                        b"*4\r\n+string\r\n:-1\r\n+version\r\n+value\r\n".to_vec()
                    }
                    b"EVAL" if args[3] == key.as_bytes() && args[2] == b"2" => {
                        assert_eq!(
                            redis::cluster_routing::Slot::for_key(&args[3]),
                            redis::cluster_routing::Slot::for_key(&args[4])
                        );
                        b"*2\r\n:1\r\n+OK\r\n".to_vec()
                    }
                    _ => b"-ERR unexpected command or key on this node\r\n".to_vec(),
                })
            })
        })
    };
    let low = node("bar");
    let high = node("foo");
    let range = |start, end, port| {
        format!("*3\r\n:{start}\r\n:{end}\r\n*2\r\n$9\r\n127.0.0.1\r\n:{port}\r\n")
    };
    slots
        .set(format!(
            "*2\r\n{}{}",
            range(0, 8191, low.port),
            range(8192, 16383, high.port)
        ))
        .unwrap();
    let config = ConnectionConfig::Redis(RedisConfig {
        host: "127.0.0.1".into(),
        port: low.port,
        user: "".into(),
        database: 0,
        tls: false,
        topology: RedisTopology::Cluster { nodes: vec![] },
    });
    let session = connect(config.clone(), "");
    for key in ["bar", "foo"] {
        assert_eq!(
            query(&session, &format!("GET {key}")).results[0].rows[0][0].text(),
            key
        );
    }
    let browser = Browser::new(config, "".into()).unwrap();
    let table = TableRef {
        database: "0".into(),
        schema: None,
        name: "keys".into(),
    };
    assert!(
        matches!(browse(&browser, BrowseRequest::RedisDatabases { only: None }), BrowseReply::RedisDatabases(databases) if databases == [("0".into(), Some(42))])
    );
    let BrowseReply::Data { result, .. } = browse(
        &browser,
        BrowseRequest::Data {
            table: table.clone(),
            page: 0,
        },
    ) else {
        panic!()
    };
    let mut keys = result
        .rows
        .iter()
        .map(|row| row[0].text())
        .collect::<Vec<_>>();
    keys.sort();
    assert_eq!(keys, ["bar", "foo"]);
    let changes = result
        .rows
        .into_iter()
        .map(|original| RowChange::Delete { original })
        .collect();
    assert!(matches!(
        browse(
            &browser,
            BrowseRequest::Commit {
                table,
                columns: result.columns,
                changes
            }
        ),
        BrowseReply::Commit(CommitOutcome::Committed { rows: 2 })
    ));
    let lost = block_on(session.execute("SET drop-response value".into()).unwrap()).unwrap();
    assert!(lost.error.is_some() && lost.disconnected, "{lost:?}");
    let writes: usize = [&low, &high]
        .iter()
        .map(|node| {
            node.trace
                .lock()
                .unwrap()
                .iter()
                .filter(|line| line.starts_with("SET|"))
                .count()
        })
        .sum();
    assert_eq!(writes, 1);
}

#[test]
fn elasticsearch_paging_reuses_the_latest_pit_and_walks_back_without_offset() {
    use devkit::database::catalog::ElasticsearchIndexRequest;
    let server = fixture::Server::new(fixture::elasticsearch);
    let browser = Browser::new(
        ConnectionConfig::Elasticsearch(ElasticsearchConfig {
            host: "127.0.0.1".into(),
            port: server.port,
            user: String::new(),
            tls: false,
        }),
        String::new(),
    )
    .unwrap();
    let table = TableRef {
        database: "indices".into(),
        schema: None,
        name: "pit-items".into(),
    };
    let request = |request| {
        browse(
            &browser,
            BrowseRequest::ElasticsearchIndex {
                table: table.clone(),
                request,
            },
        )
    };
    for (page, restart, first) in [
        (98, true, "9800"),
        (99, false, "9900"),
        (100, false, "10000"),
        (99, false, "9900"),
    ] {
        let BrowseReply::Data { result, .. } =
            request(ElasticsearchIndexRequest::BrowsePage { page, restart })
        else {
            panic!()
        };
        assert_eq!(result.rows.len(), 100);
        assert_eq!(result.rows[0][0].text(), first);
    }
    request(ElasticsearchIndexRequest::ReleasePaging);
    assert!(matches!(
        request(ElasticsearchIndexRequest::BrowsePage {
            page: 100,
            restart: true
        }),
        BrowseReply::Data { page: 0, .. }
    ));
    request(ElasticsearchIndexRequest::ReleasePaging);
    let trace = server.trace.lock().unwrap();
    let searches = trace
        .iter()
        .filter(|line| line.starts_with("POST /_search "))
        .collect::<Vec<_>>();
    assert!(searches[0].contains("\"id\":\"opened-fixture-pit\""));
    assert!(searches[1].contains("\"id\":\"pit-for-9800\""));
    assert!(searches[1].contains("\"search_after\":[9899]"));
    assert!(!searches[1].contains("\"from\""));
    assert!(searches[2].contains("\"search_after\":[9999]"));
    assert!(searches[3].contains("\"id\":\"pit-for-10000\""));
    assert!(searches[3].contains("\"search_after\":[9899]"));
    assert!(!searches[3].contains("\"from\""));
    assert!(
        trace
            .iter()
            .any(|line| line.starts_with("DELETE /_pit ")
                && line.contains("\"id\":\"pit-for-9900\""))
    );
}

#[test]
fn elasticsearch_http_auth_search_metadata_catalog_errors_and_cancellation() {
    let server = fixture::Server::new(fixture::elasticsearch);
    let config = ConnectionConfig::Elasticsearch(ElasticsearchConfig {
        host: "127.0.0.1".into(),
        port: server.port,
        user: "synthetic-user".into(),
        tls: false,
    });
    let session = connect(config.clone(), "synthetic-password");
    let result = query(
        &session,
        "POST /items/_search\n{\"query\":{\"match_all\":{}}}",
    );
    assert_eq!(result.results.len(), 2);
    assert!(result.results[0].rows[0][0].text().contains("aggregations"));
    assert_eq!(result.results[1].row_count, 1);
    assert!(
        result.results[1].rows[0][1]
            .text()
            .contains("9223372036854775807")
    );
    use base64::Engine;
    let authorization = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode("synthetic-user:synthetic-password")
    );
    assert!(
        server
            .trace
            .lock()
            .unwrap()
            .iter()
            .all(|line| line.contains(&authorization))
    );
    let browser = Browser::new(config.clone(), "synthetic-password".into()).unwrap();
    assert_eq!(catalog(&browser, "indices").name, "items");
    let pending = session.execute("GET /slow".into()).unwrap();
    server.wait_for(|line| line.starts_with("GET /slow"));
    block_on(session.cancel().unwrap()).unwrap().unwrap();
    let cancelled = block_on(pending).unwrap();
    assert!(cancelled.cancelled && cancelled.disconnected);
    for (path, message) in [("/missing", "HTTP 404"), ("/redirect", "HTTP 302")] {
        let session = connect(config.clone(), "synthetic-password");
        let result = block_on(session.execute(format!("GET {path}")).unwrap()).unwrap();
        assert!(result.error.unwrap().contains(message));
        assert!(!result.disconnected);
        query(&session, "GET /");
    }
    let session = connect(config, "synthetic-password");
    let before = server.trace.lock().unwrap().len();
    let rejected = block_on(session.execute("GET /\\example.com/path".into()).unwrap()).unwrap();
    assert!(rejected.error.unwrap().contains("当前连接"));
    assert_eq!(server.trace.lock().unwrap().len(), before);
    let lost = block_on(
        session
            .execute("POST /drop-response\n{\"synthetic\":true}".into())
            .unwrap(),
    )
    .unwrap();
    assert!(lost.error.is_some() && lost.disconnected);
    assert_eq!(
        server
            .trace
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("POST /drop-response"))
            .count(),
        1
    );
}

fn environment(prefix: &str, field: &str) -> String {
    std::env::var(format!("DEVKIT_TEST_{prefix}_{field}"))
        .expect("missing disposable test-server configuration")
}
#[test]
#[ignore = "requires a disposable MongoDB database via DEVKIT_TEST_MONGODB_*"]
fn real_mongodb_crud() {
    use devkit::database::catalog::mongo::Operation;

    let config = ConnectionConfig::Mongodb(MongoConfig {
        host: environment("MONGODB", "HOST"),
        port: environment("MONGODB", "PORT").parse().unwrap(),
        user: environment("MONGODB", "USER"),
        database: environment("MONGODB", "DATABASE"),
        auth_database: environment("MONGODB", "AUTH_DATABASE"),
        tls: environment("MONGODB", "TLS").parse().unwrap(),
    });
    let password = environment("MONGODB", "PASSWORD");
    let database = config.database();
    let session = connect(config.clone(), &password);
    let collection = format!("devkit_acceptance_{}", uuid::Uuid::new_v4().simple());
    query(
        &session,
        &serde_json::json!({"insert":collection,"documents":[{"name":"中文"}]}).to_string(),
    );
    let result = query(
        &session,
        &serde_json::json!({"find":collection,"filter":{"name":"中文"}}).to_string(),
    );
    assert_eq!(result.results[0].row_count, 1);
    for command in [
        serde_json::json!({"find":collection,"filter":{"name":"中文"}}),
        serde_json::json!({"aggregate":collection,"pipeline":[{"$match":{"name":"中文"}}],"cursor":{}}),
    ] {
        let result = block_on(session.explain(command.to_string()).unwrap()).unwrap();
        assert!(result.error.is_none(), "{:?}", result.error);
        let plan = &result.results[0];
        assert_eq!(plan.row_count, 1);
        let text = plan.rows[0][0].text();
        assert!(text.lines().count() > 1);
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(json.get("queryPlanner").is_some() || json.get("stages").is_some());
        assert!(json.get("executionStats").is_none());
    }
    let browser = Browser::new(config, password).unwrap();
    let view = TableRef {
        database: database.clone(),
        schema: None,
        name: format!("{collection}_view"),
    };
    let operation = |op| browse(&browser, BrowseRequest::Mongo(op));
    assert!(matches!(
        operation(Operation::SaveView {
            table: view.clone(),
            source: collection.clone(),
            pipeline: r#"[{"$project":{"_id":0,"name":1}}]"#.into(),
            replace: false,
        }),
        BrowseReply::TableChanged
    ));
    let BrowseReply::MongoViewDefinition { source, pipeline } =
        operation(Operation::ViewDefinition(view.clone()))
    else {
        panic!("expected view definition")
    };
    assert_eq!(source, collection);
    assert!(pipeline.contains("$project"));
    let BrowseReply::ViewPreview(result) = operation(Operation::PreviewView {
        table: view.clone(),
        source,
        pipeline,
        explain: false,
    }) else {
        panic!("expected view preview")
    };
    assert_eq!(result.row_count, 1);
    assert!(matches!(
        browse(
            &browser,
            BrowseRequest::DropView {
                table: view,
                materialized: false
            }
        ),
        BrowseReply::TableChanged
    ));

    let function = TableRef {
        database: database.clone(),
        schema: None,
        name: format!("{collection}_function"),
    };
    let code = "function () { return 17; }";
    operation(Operation::SaveFunction {
        table: function.clone(),
        code: code.into(),
        replace: false,
    });
    let BrowseReply::Names(names) = operation(Operation::ListFunctions(database)) else {
        panic!("expected function catalog");
    };
    assert!(names.contains(&function.name));
    let BrowseReply::Definition(definition) =
        operation(Operation::FunctionDefinition(function.clone()))
    else {
        panic!("expected function definition")
    };
    assert_eq!(definition, code);
    assert!(matches!(
        operation(Operation::DropFunction(function)),
        BrowseReply::TableChanged
    ));
    query(
        &session,
        &serde_json::json!({"drop":collection}).to_string(),
    );
}
#[test]
#[ignore = "requires a disposable Redis database via DEVKIT_TEST_REDIS_*"]
fn real_redis_crud() {
    let (config, password) = redis_config::disposable_redis();
    let session = connect(config, &password);
    let key = format!("devkit:acceptance:{}", uuid::Uuid::new_v4());
    query(&session, &format!("SET {key} \"中文 value\" EX 60"));
    assert_eq!(
        query(&session, &format!("GET {key}")).results[0].rows[0][0].text(),
        "中文 value"
    );
    query(&session, &format!("DEL {key}"));
}
#[test]
#[ignore = "requires a disposable Elasticsearch server via DEVKIT_TEST_ES_*"]
fn real_elasticsearch_crud() {
    let config = ConnectionConfig::Elasticsearch(ElasticsearchConfig {
        host: environment("ES", "HOST"),
        port: environment("ES", "PORT").parse().unwrap(),
        user: environment("ES", "USER"),
        tls: environment("ES", "TLS").parse().unwrap(),
    });
    let session = connect(config, &environment("ES", "PASSWORD"));
    let index = format!("devkit-acceptance-{}", uuid::Uuid::new_v4().simple());
    query(
        &session,
        &format!("PUT /{index}/_doc/1?refresh=true\n{{\"name\":\"中文\"}}"),
    );
    let result = query(&session, &format!("GET /{index}/_search"));
    assert_eq!(result.results.last().unwrap().row_count, 1);
    query(&session, &format!("DELETE /{index}"));
}
