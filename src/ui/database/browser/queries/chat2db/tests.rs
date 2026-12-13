use super::Reply;
use crate::ui::{
    Module, SettingsCategory, Workbench, Workspace,
    database::{
        DatabaseConnection,
        test_support::{choose_connection_menu, nosql_server},
    },
    test_support::Harness,
};
use chrono::Timelike;
use devkit::database::{
    Cell, ConnectionConfig, ConnectionProfile, ElasticsearchConfig, MongoConfig, RedisConfig,
    RedisTopology, SqliteConfig,
};
use devkit::models::{RemoteConfig, RemoteEdit};
use gpui_kit::{AppContext, Focusable, TestAppContext, point, px, size, test::TestWindowExt};
use std::time::{Duration, Instant};

#[allow(dead_code)]
#[path = "../../../../../../tests/support/api_server.rs"]
mod api_server;

fn wait_for(h: &Harness, cx: &mut TestAppContext, check: impl Fn(&Workbench) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        h.settle(cx);
        if h.update(cx, |view, _, _| check(view)) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "Chat2DB test condition did not become true"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn send_question(h: &Harness, cx: &mut TestAppContext, query: usize, question: &str, turn: usize) {
    h.update(cx, |view, window, cx| {
        view.database.connections[0].query_tabs[&query]
            .chat2db
            .as_ref()
            .unwrap()
            .question
            .update(cx, |input, cx| {
                input.set_value(question.to_owned(), window, cx)
            });
    });
    h.click(cx, "chat2db-send");
    wait_for(h, cx, |view| {
        let chat = view.database.connections[0].query_tabs[&query]
            .chat2db
            .as_ref()
            .unwrap();
        chat.turns.len() > turn && chat.pending.is_none()
    });
}

fn register_fixture_model(
    h: &Harness,
    cx: &mut TestAppContext,
    server: &api_server::Server,
) -> String {
    let edit = RemoteEdit {
        name: "SQL fixture".into(),
        config: RemoteConfig {
            base_url: server.url("/chat2db"),
            model: "sql-fixture".into(),
            ..Default::default()
        },
        api_key: zeroize::Zeroizing::new("synthetic-chat2db-key".into()),
        clear_key: false,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let receipt = runtime.block_on(edit.test(None)).unwrap();
    let model = edit.into_model(None, Some(&receipt)).unwrap();
    let id = model.id.clone();
    h.update(cx, |view, _, cx| {
        view.workspace.models.remote.push(model);
        view.persist(cx);
        cx.notify();
    });
    h.settle(cx);
    id
}

#[gpui_kit::test]
fn chat2db_sends_current_database_schema_without_selecting_tables(cx: &mut TestAppContext) {
    let server = api_server::Server::new();
    let h = Harness::with_workspace(cx, Workspace::default());
    let path = h.directory.path().join("chat2db.sqlite");
    let catalog = rusqlite::Connection::open(&path).unwrap();
    catalog
        .execute_batch(
            "CREATE TABLE orders (id INTEGER PRIMARY KEY, total INTEGER DEFAULT 90909,
                              customer_id INTEGER, product_id INTEGER, ordered_at TEXT);
         CREATE TABLE customers (id INTEGER, name TEXT);
         CREATE TABLE products (id INTEGER, kind TEXT);
         CREATE TABLE t_user (id INTEGER); INSERT INTO t_user VALUES (1), (2), (3);
         INSERT INTO customers VALUES (1, '李四');
         INSERT INTO products VALUES (1, '电脑');
         INSERT INTO orders VALUES (1, 881234, 1, 1, date('now', 'start of year')),
                                   (2, 785000, 1, 1, date('now', 'start of year'));
         CREATE VIEW private_view AS SELECT id AS secret_alias FROM t_user;",
        )
        .unwrap();
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "chat2db-test".into(),
                name: "Synthetic orders".into(),
                config: ConnectionConfig::Sqlite(SqliteConfig { path }),
                group: None,
                command: String::new(),
            },
            window,
            cx,
        ));
    });
    cx.simulate_window_resize(h.window.into(), size(px(1180.), px(780.)));
    h.click(cx, ("module", Module::Database as usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let query = h.update(cx, |view, window, cx| {
        view.database_actions()
            .open_query_text("chat2db-test", "main", None, "SELECT 42".into(), window, cx)
            .unwrap()
    });
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert!(window.try_find("query-chat2db").is_none())
    });
    h.click(cx, "query-toggle-chat2db");
    h.click(cx, "chat2db-manage-models");
    h.update(cx, |view, _, _| {
        assert_eq!(view.workspace.module, Module::Settings);
        assert!(view.settings.category == SettingsCategory::Models);
    });

    register_fixture_model(&h, cx, &server);
    h.click(cx, ("module", Module::Database as usize));
    h.click(cx, "chat2db-model");
    cx.update_window(h.window.into(), |_, window, cx| {
        let mut menu = window.within("popup-menu");
        let item = menu.find_by_label("SQL fixture · sql-fixture");
        menu.click(item.path().last().unwrap().clone(), cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert!(window.try_find("chat2db-tables").is_none());
        assert!(window.try_find("chat2db-table-search").is_none());
        let question = window.find("chat2db-question").bounds();
        let model = window.find("chat2db-model").bounds();
        let send = window.find("chat2db-send").bounds();
        assert_eq!(model.left(), question.left());
        assert_eq!(send.right(), question.right());
        assert!(model.right() < send.left());
        assert_eq!(model.center().y, send.center().y);
        assert!(question.bottom() <= model.top());
    });

    let question = h.update(cx, |view, window, cx| {
        let chat = view.database.connections[0].query_tabs[&query]
            .chat2db
            .as_ref()
            .unwrap();
        let question = chat.question.clone();
        question.update(cx, |question, cx| {
            question.set_value("Show order totals", window, cx);
            question.focus_handle(cx).focus(window, cx);
        });
        question
    });
    cx.update_window(h.window.into(), |_, window, cx| {
        window.press("end", cx);
        window.press("shift-enter", cx);
        window.input("by id", cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |_, _, cx| {
        assert_eq!(question.read(cx).value(), "Show order totals\nby id")
    });
    assert_eq!(server.requests.lock().unwrap().len(), 1);
    cx.update_window(h.window.into(), |_, window, cx| window.press("enter", cx))
        .unwrap();
    wait_for(&h, cx, |view| {
        let chat = view.database.connections[0].query_tabs[&query]
            .chat2db
            .as_ref()
            .unwrap();
        chat.turns.len() == 1 && chat.pending.is_none()
    });
    h.update(cx, |view, _, cx| {
        let pane = view.database.connections[0]
            .query_tabs
            .get_mut(&query)
            .unwrap();
        let turn = &mut pane.chat2db.as_mut().unwrap().turns[0];
        let Reply::Answered { elapsed, .. } = &mut turn.reply else {
            panic!("expected an answer");
        };
        assert!(!elapsed.is_zero());
        *elapsed = Duration::from_secs(133);
        cx.notify();
    });
    h.settle(cx);
    h.update(cx, |view, window, cx| {
        let pane = &view.database.connections[0].query_tabs[&query];
        assert_eq!(pane.editor.read(cx).value(), "SELECT 42");
        assert!(!pane.show_output && pane.execution.results.is_empty());
        assert!(window.find(("chat2db-sql", 0usize)).visible());
        let timestamp = window.find(("chat2db-sent-at", 0usize));
        let sent_at =
            chrono::NaiveDateTime::parse_from_str(timestamp.label().unwrap(), "%Y-%m-%d %H:%M:%S")
                .unwrap();
        let sent = pane.chat2db.as_ref().unwrap().turns[0]
            .sent_at
            .with_timezone(&chrono::Local);
        assert_eq!(sent_at, sent.naive_local().with_nanosecond(0).unwrap());
        let conversation = window.find("chat2db-conversation").bounds();
        assert!((timestamp.bounds().center().x - conversation.center().x).abs() <= px(1.));
        assert!(window.try_find(("chat2db-answered-at", 0usize)).is_none());
        assert_eq!(
            window.find(("chat2db-reply-duration", 0usize)).label(),
            Some("用时 2分钟 13秒")
        );
        assert!(window.find(("chat2db-user-avatar", 0usize)).visible());
        assert!(window.find(("chat2db-assistant-avatar", 0usize)).visible());
        assert_eq!(question.read(cx).value(), "");
    });

    cx.update_window(h.window.into(), |_, window, cx| {
        window.hover("chat2db-scope", cx)
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert!(
            window
                .try_find(("chat2db-copy-question", 0usize))
                .is_none_or(|copy| !copy.visible())
        );
    });
    cx.update_window(h.window.into(), |_, window, cx| {
        window.hover(("chat2db-sent-question", 0usize), cx)
    })
    .unwrap();
    h.settle(cx);
    h.click(cx, ("chat2db-copy-question", 0usize));
    cx.update(|cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            "Show order totals\nby id"
        );
    });
    h.click(cx, ("chat2db-copy-sql", 0usize));
    h.update(cx, |_, window, _| {
        assert!(
            window
                .try_find(("chat2db-copy-question", 0usize))
                .is_none_or(|copy| !copy.visible())
        );
    });
    cx.update(|cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            "SELECT total FROM orders ORDER BY id;"
        );
    });
    h.click(cx, ("chat2db-execute", 0usize));
    h.update(cx, |view, _, cx| {
        let connection = &view.database.connections[0];
        let pane = &connection.query_tabs[&query];
        assert_eq!(pane.editor.read(cx).value(), "SELECT 42");
        assert_eq!(connection.queries.current[&query].command, "SELECT 42");
        let execution = &pane.execution;
        assert!(execution.error.is_none(), "{:?}", execution.error);
        assert_eq!(execution.results.len(), 1);
        let data = &execution.results[0];
        assert_eq!(data.rows[0][0].text(), "881234");
    });

    catalog
        .execute_batch("ALTER TABLE t_user ADD COLUMN created_at TEXT;")
        .unwrap();
    h.update(cx, |_, window, cx| {
        question.update(cx, |question, cx| {
            question.set_value("Add the order count", window, cx);
        })
    });
    h.click(cx, "chat2db-send");
    wait_for(&h, cx, |view| {
        let chat = view.database.connections[0].query_tabs[&query]
            .chat2db
            .as_ref()
            .unwrap();
        chat.turns.len() == 2 && chat.pending.is_none()
    });

    {
        let requests = server.requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        let parse = |raw: &[u8]| {
            let raw = std::str::from_utf8(raw).unwrap();
            let (headers, body) = raw.split_once("\r\n\r\n").unwrap();
            assert!(headers.contains("authorization: Bearer synthetic-chat2db-key"));
            serde_json::from_str::<serde_json::Value>(body).unwrap()
        };
        let first = parse(&requests[1]);
        let system = first["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("SQL dialect: SQLite"));
        let schema = request_tables(&first);
        let names: Vec<_> = schema
            .as_array()
            .unwrap()
            .iter()
            .map(|table| table["table"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                r#""main"."customers""#,
                r#""main"."orders""#,
                r#""main"."products""#,
                r#""main"."t_user""#
            ]
        );
        assert_eq!(
            schema[1]["columns"][1],
            serde_json::json!({"name": "total", "data_type": "INTEGER"})
        );
        assert_eq!(schema[3]["columns"].as_array().unwrap().len(), 1);
        for excluded in [
            "private_view",
            "secret_alias",
            "90909",
            "881234",
            "李四",
            "SELECT 42",
            "chat2db.sqlite",
        ] {
            assert!(!first.to_string().contains(excluded));
        }
        assert_eq!(first["model"], "sql-fixture");
        assert_eq!(first["store"], false);
        let followup = parse(&requests[2]);
        assert_eq!(
            followup["messages"][1]["content"],
            "Show order totals\nby id"
        );
        assert_eq!(followup["messages"][2]["role"], "assistant");
        assert_eq!(followup["messages"][3]["content"], "Add the order count");
        assert!(!followup.to_string().contains("881234"));
        assert_eq!(
            request_tables(&followup)[3]["columns"][1]["name"],
            "created_at"
        );
    }

    h.update(cx, |_, window, cx| {
        question.update(cx, |question, cx| {
            question.set_value("Cancel this request", window, cx);
        })
    });
    h.click(cx, "chat2db-send");
    wait_for(&h, cx, |_| server.requests.lock().unwrap().len() == 4);
    h.update(cx, |view, window, cx| {
        let chat = view.database.connections[0].query_tabs[&query]
            .chat2db
            .as_ref()
            .unwrap();
        assert!(matches!(chat.turns[2].reply, Reply::Waiting));
        assert!(window.find(("chat2db-sent-question", 2usize)).visible());
        assert!(window.find(("chat2db-waiting", 2usize)).visible());
        assert!(window.try_find(("chat2db-sql", 2usize)).is_none());
        assert_eq!(question.read(cx).value(), "");
        let input = window.find("chat2db-question").bounds();
        let model = window.find("chat2db-model").bounds();
        let cancel = window.find("chat2db-cancel").bounds();
        assert_eq!(model.left(), input.left());
        assert_eq!(cancel.right(), input.right());
        assert!(model.right() < cancel.left());
        assert_eq!(model.center().y, cancel.center().y);
    });
    h.click(cx, "chat2db-cancel");
    wait_for(&h, cx, |_| {
        server.closed.load(std::sync::atomic::Ordering::Relaxed)
    });
    h.update(cx, |view, _, cx| {
        let chat = view.database.connections[0].query_tabs[&query]
            .chat2db
            .as_ref()
            .unwrap();
        assert!(chat.pending.is_none());
        assert_eq!(chat.turns.len(), 3);
        assert!(matches!(chat.turns[2].reply, Reply::Cancelled));
        assert_eq!(chat.turns[2].question, "Cancel this request");
        assert_eq!(question.read(cx).value(), "");
    });

    h.click(cx, "chat2db-close");
    h.update(cx, |_, window, _| {
        assert!(window.try_find("query-chat2db").is_none());
        assert!(window.find("query-snippets").visible());
    });
    h.click(cx, "query-toggle-chat2db");
    h.update(cx, |view, _, _| {
        assert_eq!(
            view.database.connections[0].query_tabs[&query]
                .chat2db
                .as_ref()
                .unwrap()
                .turns
                .len(),
            3
        );
    });
    let second = h.update(cx, |view, window, cx| {
        view.database_actions()
            .open_query_text("chat2db-test", "main", None, String::new(), window, cx)
            .unwrap()
    });
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert!(window.try_find("query-chat2db").is_none())
    });
    assert_ne!(query, second);
    h.click(cx, "query-toggle-chat2db");
    check_database_questions_and_preferences(&h, cx, &server, second);
    h.click(cx, ("sql-query-tab", query));
    h.update(cx, |view, _, _| {
        let chat = view.database.connections[0].query_tabs[&query]
            .chat2db
            .as_ref()
            .unwrap();
        assert_eq!(chat.turns.len(), 3);
    });
}

#[gpui_kit::test]
fn chat2db_mongo_uses_catalog_metadata_and_confirms_writes(cx: &mut TestAppContext) {
    let server = api_server::Server::new();
    let mongo = nosql_server::Server::new(nosql_server::mongo);
    let h = Harness::with_workspace(cx, Workspace::default());
    let model = register_fixture_model(&h, cx, &server);
    let source = r#"{"ping":1}"#;
    h.update(cx, |view, window, cx| {
        view.workspace.chat2db_model_id = Some(model);
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "mongo-chat2db-test".into(),
                name: "Synthetic collections".into(),
                config: ConnectionConfig::Mongodb(MongoConfig {
                    host: "127.0.0.1".into(),
                    port: mongo.port,
                    database: "chat2db".into(),
                    auth_database: "admin".into(),
                    user: String::new(),
                    tls: false,
                }),
                group: None,
                command: String::new(),
            },
            window,
            cx,
        ));
    });
    cx.simulate_window_resize(h.window.into(), size(px(1180.), px(780.)));
    h.click(cx, ("module", Module::Database as usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let query = h.update(cx, |view, window, cx| {
        view.database_actions()
            .open_query_text(
                "mongo-chat2db-test",
                "chat2db",
                None,
                source.into(),
                window,
                cx,
            )
            .unwrap()
    });
    h.settle(cx);
    h.click(cx, "query-toggle-chat2db");

    send_question(&h, cx, query, "Find available Mongo items", 0);
    {
        let requests = server.requests.lock().unwrap();
        let raw = std::str::from_utf8(&requests[1]).unwrap();
        let payload: serde_json::Value =
            serde_json::from_str(raw.split_once("\r\n\r\n").unwrap().1).unwrap();
        let system = payload["messages"][0]["content"].as_str().unwrap();
        let (instructions, metadata) = system
            .split_once("\nMongoDB collection metadata: ")
            .unwrap();
        assert!(instructions.contains("read-only MongoDB command object in Extended JSON"));
        assert!(instructions.contains("small local sample"));
        assert_eq!(payload["store"], false);
        for excluded in [
            "sample-private@example.invalid",
            "fixture-private-state",
            "fixture-private-sample-failure",
            "507f1f77bcf86cd799439011",
            "1700123456789",
            "1928374657",
            "82941.75",
            "83479",
            "fixture-outside-the-limit",
        ] {
            assert!(
                !raw.contains(excluded),
                "sample value was sent to the model"
            );
        }
        let metadata: serde_json::Value = serde_json::from_str(metadata).unwrap();
        assert_eq!(
            metadata,
            serde_json::json!([
                {"collection": "denied", "fields": []},
                {"collection": "empty", "fields": []},
                {"collection": "items", "fields": [
                    {"path": ["stock"], "types": ["int"]},
                    {"path": ["details"], "types": ["object"]},
                    {"path": ["details", "active"], "types": ["bool"]}
                ]},
                {"collection": "items_view", "fields": []},
                {"collection": "unvalidated", "fields": [
                    {"path": ["_id"], "types": ["objectId"]},
                    {"path": ["contact"], "types": ["object"]},
                    {"path": ["contact", "email"], "types": ["string"]},
                    {"path": ["createdAt"], "types": ["date"]},
                    {"path": ["last_field"], "types": ["bool"]},
                    {"path": ["lines"], "types": ["array"]},
                    {"path": ["lines", "amount"], "types": ["double", "int", "long"]},
                    {"path": ["state"], "types": ["null", "string"]}
                ]}
            ])
        );
    }
    let trace = &mongo.trace;
    {
        let trace = trace.lock().unwrap();
        assert!(!trace.iter().any(|name| name == "find" || name == "getMore"));
        let mut samples: Vec<_> = trace
            .iter()
            .filter_map(|name| name.strip_prefix("find:sample:"))
            .collect();
        samples.sort_unstable();
        assert_eq!(samples, ["denied", "empty", "unvalidated"]);
    }
    h.click(cx, ("chat2db-copy-sql", 0usize));
    cx.update(|cx| {
        let text = cx.read_from_clipboard().unwrap().text().unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).unwrap(),
            serde_json::json!({"find": "items", "filter": {"stock": {"$gt": 0}}})
        );
    });
    h.click(cx, ("chat2db-execute", 0usize));
    assert!(h.confirmation(cx).is_none());
    h.update(cx, |view, _, cx| {
        let connection = &view.database.connections[0];
        let pane = &connection.query_tabs[&query];
        assert_eq!(pane.editor.read(cx).value(), source);
        assert_eq!(connection.queries.current[&query].command, source);
        assert!(pane.execution.error.is_none(), "{:?}", pane.execution.error);
        assert_eq!(pane.execution.results[0].row_count, 2);
    });

    let catalog_before_followup = trace
        .lock()
        .unwrap()
        .iter()
        .filter(|name| name.as_str() == "listCollections")
        .count();
    send_question(&h, cx, query, "Review Mongo write", 1);
    {
        let requests = server.requests.lock().unwrap();
        let system_message = |index: usize| {
            let raw = std::str::from_utf8(&requests[index]).unwrap();
            let payload: serde_json::Value =
                serde_json::from_str(raw.split_once("\r\n\r\n").unwrap().1).unwrap();
            payload["messages"][0]["content"].clone()
        };
        assert_eq!(system_message(1), system_message(2));
    }
    {
        let trace = trace.lock().unwrap();
        assert_eq!(
            trace
                .iter()
                .filter(|name| name.starts_with("find:sample:"))
                .count(),
            3
        );
        // The catalog is still checked for each turn, including cache hits.
        assert_eq!(
            trace
                .iter()
                .filter(|name| name.as_str() == "listCollections")
                .count(),
            catalog_before_followup + 1
        );
    }
    h.click(cx, ("chat2db-execute", 1usize));
    let (title, details) = h.confirmation(cx).unwrap();
    assert_eq!(title, "执行生成的 MongoDB 命令？");
    assert!(details.contains("\"$merge\": \"archive\""));
    h.click(cx, "confirm-cancel");
    assert!(!trace.lock().unwrap().iter().any(|name| name == "aggregate"));
}

#[gpui_kit::test]
fn chat2db_elasticsearch_uses_index_mappings_and_confirms_writes(cx: &mut TestAppContext) {
    let server = api_server::Server::new();
    let es = nosql_server::Server::new(nosql_server::elasticsearch);
    let h = Harness::with_workspace(cx, Workspace::default());
    let model = register_fixture_model(&h, cx, &server);
    let source = "GET /";
    h.update(cx, |view, window, cx| {
        view.workspace.chat2db_model_id = Some(model);
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "es-chat2db-test".into(),
                name: "Synthetic indices".into(),
                config: ConnectionConfig::Elasticsearch(ElasticsearchConfig {
                    host: "127.0.0.1".into(),
                    port: es.port,
                    user: String::new(),
                    tls: false,
                }),
                group: None,
                command: String::new(),
            },
            window,
            cx,
        ));
    });
    cx.simulate_window_resize(h.window.into(), size(px(1180.), px(780.)));
    h.click(cx, ("module", Module::Database as usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let query = h.update(cx, |view, window, cx| {
        view.database_actions()
            .open_query_text("es-chat2db-test", "", None, source.into(), window, cx)
            .unwrap()
    });
    h.settle(cx);
    h.click(cx, "query-toggle-chat2db");

    send_question(&h, cx, query, "Search Elasticsearch items", 0);
    {
        let requests = server.requests.lock().unwrap();
        let raw = std::str::from_utf8(&requests[1]).unwrap();
        let payload: serde_json::Value =
            serde_json::from_str(raw.split_once("\r\n\r\n").unwrap().1).unwrap();
        let (instructions, metadata) = payload["messages"][0]["content"]
            .as_str()
            .unwrap()
            .split_once("\nElasticsearch index metadata: ")
            .unwrap();
        assert!(instructions.contains("POST /<index>/_search"));
        assert!(instructions.contains("using Query DSL"));
        assert!(!raw.contains("private-mapping-note") && !raw.contains("private-runtime-script"));
        assert_eq!(payload["store"], false);
        let metadata: serde_json::Value = serde_json::from_str(metadata).unwrap();
        assert_eq!(
            metadata,
            serde_json::json!([
                {"index": "empty", "fields": []},
                {"index": "items", "fields": [
                    {"path": ["details"], "types": ["nested"]},
                    {"path": ["details", "active"], "types": ["boolean"]},
                    {"path": ["name"], "types": ["text"]},
                    {"path": ["name", "raw"], "types": ["keyword"]},
                    {"path": ["score"], "types": ["long"]}
                ]}
            ])
        );
    }
    assert!(
        !es.trace
            .lock()
            .unwrap()
            .iter()
            .any(|request| request.contains("/_search"))
    );
    h.click(cx, ("chat2db-copy-sql", 0usize));
    cx.update(|cx| {
        let command = cx.read_from_clipboard().unwrap().text().unwrap();
        assert_eq!(
            command,
            "POST /items/_search\n{\"query\":{\"match\":{\"name\":\"中文\"}}}"
        );
    });
    h.click(cx, ("chat2db-execute", 0usize));
    assert!(h.confirmation(cx).is_none());
    h.update(cx, |view, _, cx| {
        let connection = &view.database.connections[0];
        let pane = &connection.query_tabs[&query];
        assert_eq!(pane.editor.read(cx).value(), source);
        assert_eq!(connection.queries.current[&query].command, source);
        assert!(pane.execution.error.is_none(), "{:?}", pane.execution.error);
        assert_eq!(pane.execution.results[1].row_count, 1);
    });

    send_question(&h, cx, query, "Review Elasticsearch write", 1);
    h.click(cx, ("chat2db-execute", 1usize));
    let (title, details) = h.confirmation(cx).unwrap();
    assert_eq!(title, "执行生成的 Elasticsearch 请求？");
    assert!(details.contains("DELETE /items"));
    h.click(cx, "confirm-cancel");
    assert!(
        !es.trace
            .lock()
            .unwrap()
            .iter()
            .any(|request| request.starts_with("DELETE"))
    );
}

#[gpui_kit::test]
fn chat2db_redis_uses_selected_database_and_confirms_writes(cx: &mut TestAppContext) {
    let server = api_server::Server::new();
    let redis = nosql_server::Server::new(nosql_server::redis);
    let h = Harness::with_workspace(cx, Workspace::default());
    let model = register_fixture_model(&h, cx, &server);
    h.update(cx, |view, window, cx| {
        view.workspace.chat2db_model_id = Some(model);
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "redis-chat2db-test".into(),
                name: "Synthetic Redis".into(),
                config: ConnectionConfig::Redis(RedisConfig {
                    host: "127.0.0.1".into(),
                    port: redis.port,
                    user: String::new(),
                    database: 0,
                    topology: RedisTopology::Standalone,
                    tls: false,
                }),
                group: None,
                command: String::new(),
            },
            window,
            cx,
        ));
    });
    cx.simulate_window_resize(h.window.into(), size(px(1180.), px(780.)));
    h.click(cx, ("module", Module::Database as usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let source = "PING";
    let query = h.update(cx, |view, window, cx| {
        view.database_actions()
            .open_query_text("redis-chat2db-test", "2", None, source.into(), window, cx)
            .unwrap()
    });
    h.settle(cx);
    h.click(cx, "query-toggle-chat2db");
    let initial_commands = redis.trace.lock().unwrap().len();
    send_question(&h, cx, query, "Read the Redis key absent", 0);
    assert_eq!(redis.trace.lock().unwrap().len(), initial_commands);
    {
        let requests = server.requests.lock().unwrap();
        let raw = std::str::from_utf8(&requests[1]).unwrap();
        let payload: serde_json::Value =
            serde_json::from_str(raw.split_once("\r\n\r\n").unwrap().1).unwrap();
        let system = payload["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("read-only Redis command"));
        assert!(system.contains("JSON array of strings"));
        assert!(system.ends_with("Selected Redis logical database: 2"));
        assert_eq!(payload["store"], false);
    }
    h.click(cx, ("chat2db-copy-sql", 0usize));
    cx.update(|cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            r#"["GET","absent"]"#
        );
    });
    h.click(cx, ("chat2db-execute", 0usize));
    assert!(h.confirmation(cx).is_none());
    h.update(cx, |view, _, cx| {
        let connection = &view.database.connections[0];
        let pane = &connection.query_tabs[&query];
        assert_eq!(connection.queries.current[&query].database, "2");
        assert_eq!(connection.queries.current[&query].command, source);
        assert_eq!(pane.editor.read(cx).value(), source);
        assert!(pane.execution.error.is_none(), "{:?}", pane.execution.error);
        assert_eq!(pane.execution.results[0].rows, vec![vec![Cell::Null]]);
    });

    send_question(&h, cx, query, "Review Redis write", 1);
    h.click(cx, ("chat2db-execute", 1usize));
    let (title, details) = h.confirmation(cx).unwrap();
    assert_eq!(title, "执行生成的 Redis 命令？");
    assert!(details.contains(r#"["SET","sample key","中文"]"#));
    h.click(cx, "confirm-cancel");
    assert!(
        !redis
            .trace
            .lock()
            .unwrap()
            .iter()
            .any(|command| command.starts_with("SET|"))
    );
    h.click(cx, ("chat2db-execute", 1usize));
    h.click(cx, "confirm-action");
    let trace = redis.trace.lock().unwrap();
    assert!(trace.iter().any(|command| command == "SELECT|2"));
    assert_eq!(
        trace
            .iter()
            .filter(|command| command.as_str() == "SET|sample key|中文")
            .count(),
        1
    );
}

fn request_tables(payload: &serde_json::Value) -> serde_json::Value {
    let system = payload["messages"][0]["content"].as_str().unwrap();
    serde_json::from_str(system.split_once("\nDatabase table metadata: ").unwrap().1).unwrap()
}

fn check_database_questions_and_preferences(
    h: &Harness,
    cx: &mut TestAppContext,
    server: &api_server::Server,
    second: usize,
) {
    let (question, model_id, original) = h.update(cx, |view, window, cx| {
        let chat = view.database.connections[0].query_tabs[&second]
            .chat2db
            .as_ref()
            .unwrap();
        let model = chat.model.as_ref().unwrap();
        assert_eq!(model.name, "SQL fixture");
        chat.question.update(cx, |input, cx| {
            input.set_value("t_user表有多少数据", window, cx)
        });
        (
            chat.question.clone(),
            model.id.clone(),
            window.find("query-chat2db").bounds().size.width,
        )
    });
    h.click(cx, "chat2db-send");
    wait_for(h, cx, |view| {
        let chat = view.database.connections[0].query_tabs[&second]
            .chat2db
            .as_ref()
            .unwrap();
        chat.turns.len() == 1 && chat.pending.is_none()
    });
    {
        let requests = server.requests.lock().unwrap();
        let request = std::str::from_utf8(&requests[4]).unwrap();
        let body: serde_json::Value =
            serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(request_tables(&body)[3]["table"], r#""main"."t_user""#);
        assert_eq!(body["messages"][1]["content"], "t_user表有多少数据");
    }
    h.click(cx, ("chat2db-execute", 0usize));
    h.update(cx, |view, _, _| {
        let pane = &view.database.connections[0].query_tabs[&second];
        assert_eq!(pane.execution.results[0].rows[0][0].text(), "3");
    });
    h.update(cx, |_, window, cx| {
        question.update(cx, |input, cx| {
            input.set_value("Review risky SQL", window, cx)
        })
    });
    h.click(cx, "chat2db-send");
    wait_for(h, cx, |view| {
        let chat = view.database.connections[0].query_tabs[&second]
            .chat2db
            .as_ref()
            .unwrap();
        chat.turns.len() == 2 && chat.pending.is_none()
    });
    h.click(cx, ("chat2db-execute", 1usize));
    assert!(
        h.confirmation(cx)
            .unwrap()
            .1
            .contains("DELETE FROM t_user;")
    );
    h.click(cx, "confirm-cancel");
    h.update(cx, |view, _, _| {
        let pane = &view.database.connections[0].query_tabs[&second];
        assert_eq!(pane.execution.results[0].rows[0][0].text(), "3");
    });

    h.update(cx, |_, window, cx| {
        question.update(cx, |input, cx| {
            input.set_value("李四今年买了几台电脑，分别多少钱", window, cx)
        })
    });
    h.click(cx, "chat2db-send");
    wait_for(h, cx, |view| {
        let chat = view.database.connections[0].query_tabs[&second]
            .chat2db
            .as_ref()
            .unwrap();
        chat.turns.len() == 3 && chat.pending.is_none()
    });
    h.click(cx, ("chat2db-execute", 2usize));
    h.update(cx, |view, _, _| {
        let execution = &view.database.connections[0].query_tabs[&second].execution;
        let rows = &execution.results[0].rows;
        assert_eq!(rows.len(), 2);
        assert_eq!([rows[0][0].text(), rows[1][0].text()], ["881234", "785000"]);
    });

    cx.update_window(h.window.into(), |_, window, cx| {
        let chat = window.find("query-chat2db").bounds();
        let start = point(chat.left(), chat.center().y);
        window.drag(start, start - point(px(43.), px(0.)), cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |view, window, _| {
        let new_width = window.find("query-chat2db").bounds().size.width;
        assert!(new_width > original + px(15.));
        let stored = devkit::workspace::Store::at(view.store.path().to_owned())
            .load()
            .unwrap();
        assert_eq!(stored.chat2db_model_id.as_deref(), Some(model_id.as_str()));
        assert!((px(f32::from(stored.chat2db_width)) - new_width).abs() <= px(1.));
    });
}
