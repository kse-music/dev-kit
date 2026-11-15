use devkit::database::catalog::{BrowseReply, BrowseRequest, Browser, TableRef};
use devkit::database::{
    Cell, ConnectionConfig, ElasticsearchConfig, Execution, MongoConfig, RedisConfig, Session,
};
use futures::executor::block_on;
use std::time::{Duration, Instant};
#[path = "support/nosql_server.rs"]
mod fixture;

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
    let table = tables[0].clone();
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
    let invalid = block_on(session.execute("db.items.find({})".into()).unwrap()).unwrap();
    assert!(invalid.error.is_some() && !invalid.disconnected);
    let result = query(&session, r#"{"find":"items","filter":{}}"#);
    assert_eq!(result.results[0].row_count, 2);
    assert_eq!(result.results[0].rows[0][1].text(), "中文");
    assert_eq!(result.results[0].rows[0][2].text(), "9223372036854775807");
    assert_eq!(result.results[0].rows[1][1], Cell::Null);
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
    let config = ConnectionConfig::Mongodb(MongoConfig {
        host: environment("MONGODB", "HOST"),
        port: environment("MONGODB", "PORT").parse().unwrap(),
        user: environment("MONGODB", "USER"),
        database: environment("MONGODB", "DATABASE"),
        auth_database: environment("MONGODB", "AUTH_DATABASE"),
        tls: environment("MONGODB", "TLS").parse().unwrap(),
    });
    let session = connect(config, &environment("MONGODB", "PASSWORD"));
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
    query(
        &session,
        &serde_json::json!({"drop":collection}).to_string(),
    );
}
#[test]
#[ignore = "requires a disposable Redis database via DEVKIT_TEST_REDIS_*"]
fn real_redis_crud() {
    let config = ConnectionConfig::Redis(RedisConfig {
        host: environment("REDIS", "HOST"),
        port: environment("REDIS", "PORT").parse().unwrap(),
        user: environment("REDIS", "USER"),
        database: environment("REDIS", "DATABASE").parse().unwrap(),
        tls: environment("REDIS", "TLS").parse().unwrap(),
    });
    let session = connect(config, &environment("REDIS", "PASSWORD"));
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
