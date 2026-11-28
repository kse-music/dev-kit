use devkit::database::catalog::{
    BrowseReply, BrowseRequest, Browser, TableRef,
    edit::{CommitOutcome, EditValue, RowChange},
};
use devkit::database::{Cell, ConnectionConfig, ResultSet};
use futures::executor::block_on;
use serde_json::{Value, json};
#[path = "support/nosql_crud_server.rs"]
#[allow(dead_code)]
mod nosql_crud_server;
#[path = "support/nosql_server.rs"]
#[allow(dead_code)]
mod nosql_server;
#[path = "support/redis_config.rs"]
mod redis_config;
use nosql_crud_server::*;
fn table(database: &str) -> TableRef {
    TableRef {
        database: database.into(),
        schema: None,
        name: if database == "0" { "keys" } else { "items" }.into(),
    }
}
fn browser(config: ConnectionConfig) -> Browser {
    Browser::new(config, "".into()).unwrap()
}
fn data(browser: &Browser, table: &TableRef) -> ResultSet {
    let BrowseReply::Data {
        result, editing, ..
    } = block_on(
        browser
            .load(BrowseRequest::Data {
                table: table.clone(),
                page: 0,
            })
            .unwrap(),
    )
    .unwrap()
    .unwrap()
    else {
        panic!()
    };
    assert!(editing.read_only_reason.is_none());
    result
}
fn commit(
    browser: &Browser,
    table: &TableRef,
    data: &ResultSet,
    changes: Vec<RowChange>,
) -> CommitOutcome {
    let BrowseReply::Commit(outcome) = block_on(
        browser
            .load(BrowseRequest::Commit {
                table: table.clone(),
                columns: data.columns.clone(),
                changes,
            })
            .unwrap(),
    )
    .unwrap()
    .unwrap() else {
        panic!()
    };
    outcome
}
fn values(row: &[Cell]) -> Vec<EditValue> {
    row.iter().cloned().map(EditValue::Value).collect()
}
fn text(value: impl Into<String>) -> EditValue {
    EditValue::Value(Cell::Text(value.into()))
}
fn updated(row: &[Cell], column: usize, value: &str) -> RowChange {
    let mut values = values(row);
    values[column] = text(value);
    RowChange::Update {
        original: row.to_vec(),
        values,
    }
}
fn success(outcome: CommitOutcome, count: usize) {
    assert!(
        matches!(outcome,CommitOutcome::Committed{rows} if rows==count),
        "{outcome:?}"
    );
}

#[test]
fn mongo_interface_crud_preserves_bson_types_checks_conflicts_and_reports_partial_writes() {
    let fixture = MongoFixture::new();
    let browser = browser(fixture.config());
    let table = table("test");
    let original = data(&browser, &table);
    std::thread::sleep(std::time::Duration::from_secs(6));
    assert_eq!(data(&browser, &table).rows.len(), original.rows.len());
    let mut document: Value = serde_json::from_str(&original.rows[0][0].text()).unwrap();
    document["name"] = json!("edited");
    success(
        commit(
            &browser,
            &table,
            &original,
            vec![updated(&original.rows[0], 0, &document.to_string())],
        ),
        1,
    );
    assert_eq!(
        fixture.documents.lock().unwrap()[0]
            .get_i64("counter")
            .unwrap(),
        1
    );
    assert_eq!(
        fixture.documents.lock().unwrap()[0]
            .get_str("name")
            .unwrap(),
        "edited"
    );
    let before = fixture.documents.lock().unwrap().len();
    let invalid = vec![
        RowChange::Insert {
            values: vec![text(r#"{"name":"would-write"}"#)],
        },
        RowChange::Insert {
            values: vec![text("not JSON")],
        },
    ];
    assert!(matches!(
        commit(&browser, &table, &original, invalid),
        CommitOutcome::Rejected { .. }
    ));
    assert_eq!(fixture.documents.lock().unwrap().len(), before);
    let latest = data(&browser, &table);
    fixture.documents.lock().unwrap()[0].insert("extra", true);
    assert!(matches!(
        commit(
            &browser,
            &table,
            &latest,
            vec![RowChange::Delete {
                original: latest.rows[0].clone()
            }]
        ),
        CommitOutcome::Rejected { .. }
    ));
    let partial = commit(
        &browser,
        &table,
        &latest,
        vec![
            RowChange::Insert {
                values: vec![text(r#"{"name":"new"}"#)],
            },
            RowChange::Insert {
                values: vec![text(r#"{"name":"REJECT"}"#)],
            },
        ],
    );
    assert!(matches!(partial, CommitOutcome::Partial { rows: 1, .. }));
    assert_eq!(fixture.documents.lock().unwrap().len(), 2);
    let latest = data(&browser, &table);
    success(
        commit(
            &browser,
            &table,
            &latest,
            vec![RowChange::Delete {
                original: latest.rows[1].clone(),
            }],
        ),
        1,
    );
    let lost = commit(
        &browser,
        &table,
        &latest,
        vec![RowChange::Insert {
            values: vec![text(r#"{"name":"DROP_RESPONSE"}"#)],
        }],
    );
    assert!(matches!(lost, CommitOutcome::Unknown { .. }));
    assert_eq!(
        fixture
            .documents
            .lock()
            .unwrap()
            .iter()
            .filter(|doc| doc.get_str("name").ok() == Some("DROP_RESPONSE"))
            .count(),
        1
    );
}
#[test]
fn elasticsearch_interface_crud_uses_versions_encoded_ids_and_never_replays_lost_writes() {
    let fixture = EsFixture::new();
    let browser = browser(fixture.config());
    let table = table("indices");
    let original = data(&browser, &table);
    success(
        commit(
            &browser,
            &table,
            &original,
            vec![updated(
                &original.rows[0],
                1,
                r#"{"name":"edited","large":9223372036854775807}"#,
            )],
        ),
        1,
    );
    assert_eq!(
        fixture.documents.lock().unwrap()["1"].0["large"].to_string(),
        "9223372036854775807"
    );
    let id = "new/+中文";
    success(
        commit(
            &browser,
            &table,
            &original,
            vec![RowChange::Insert {
                values: vec![
                    text(id),
                    text(r#"{"name":"created"}"#),
                    EditValue::Default,
                    EditValue::Default,
                ],
            }],
        ),
        1,
    );
    assert!(fixture.documents.lock().unwrap().contains_key(id));
    assert!(matches!(
        commit(
            &browser,
            &table,
            &original,
            vec![RowChange::Delete {
                original: original.rows[0].clone()
            }]
        ),
        CommitOutcome::Rejected { .. }
    ));
    let latest = data(&browser, &table);
    let row = latest.rows.iter().find(|row| row[0].text() == id).unwrap();
    success(
        commit(
            &browser,
            &table,
            &latest,
            vec![RowChange::Delete {
                original: row.clone(),
            }],
        ),
        1,
    );
    let partial = commit(
        &browser,
        &table,
        &latest,
        vec![
            RowChange::Insert {
                values: vec![
                    text("first"),
                    text(r#"{"name":"new"}"#),
                    EditValue::Default,
                    EditValue::Default,
                ],
            },
            RowChange::Insert {
                values: vec![
                    text("second"),
                    text(r#"{"name":"REJECT"}"#),
                    EditValue::Default,
                    EditValue::Default,
                ],
            },
        ],
    );
    assert!(matches!(partial, CommitOutcome::Partial { rows: 1, .. }));
    let lost = commit(
        &browser,
        &table,
        &latest,
        vec![RowChange::Insert {
            values: vec![
                text("lost"),
                text(r#"{"name":"DROP_RESPONSE"}"#),
                EditValue::Default,
                EditValue::Default,
            ],
        }],
    );
    assert!(matches!(lost, CommitOutcome::Unknown { .. }));
    assert_eq!(
        fixture
            .server
            .trace
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.starts_with("PUT /items/_create/lost?"))
            .count(),
        1
    );
}
#[test]
fn redis_browsing_and_committing_use_the_database_of_each_tab() {
    let fixture = RedisFixture::new();
    let browser = browser(fixture.config());
    check_redis_database_isolation(&browser, "0", "15");
    let trace = fixture.server.trace.lock().unwrap().len();
    let request = BrowseRequest::Commit {
        table: TableRef {
            database: "16".into(),
            ..table("0")
        },
        columns: vec![],
        changes: vec![],
    };
    let err = block_on(browser.load(request).unwrap())
        .unwrap()
        .unwrap_err();
    assert!(format!("{err:#}").contains("DB index is out of range"));
    assert!(
        !fixture.server.trace.lock().unwrap()[trace..]
            .iter()
            .any(|cmd| cmd.starts_with("EVAL|"))
    );
}

fn check_redis_database_isolation(browser: &Browser, first: &str, second: &str) {
    let BrowseReply::Names(names) = block_on(browser.load(BrowseRequest::Databases).unwrap())
        .unwrap()
        .unwrap()
    else {
        panic!()
    };
    assert!(names.iter().any(|name| name == first) && names.iter().any(|name| name == second));
    assert_ne!(first, second);
    let first = TableRef {
        database: first.into(),
        ..table("0")
    };
    let second = TableRef {
        database: second.into(),
        ..table("0")
    };
    let key = format!("devkit:db-isolation:{}", uuid::Uuid::new_v4());
    for (tab, payload) in [(&first, "first"), (&second, "second")] {
        let schema = data(browser, tab);
        success(
            commit(
                browser,
                tab,
                &schema,
                vec![RowChange::Insert {
                    values: vec![
                        text(&key),
                        text("string"),
                        text(payload),
                        text("60"),
                        EditValue::Default,
                    ],
                }],
            ),
            1,
        );
    }
    let (schema, original) = redis_row(browser, &second, &key);
    assert_eq!(original[2].text(), "second");
    assert_eq!(redis_row(browser, &first, &key).1[2].text(), "first");
    success(
        commit(
            browser,
            &second,
            &schema,
            vec![updated(&original, 2, "updated")],
        ),
        1,
    );
    for (tab, payload) in [(&first, "first"), (&second, "updated")] {
        let (schema, row) = redis_row(browser, tab, &key);
        assert_eq!(row[2].text(), payload);
        success(
            commit(
                browser,
                tab,
                &schema,
                vec![RowChange::Delete { original: row }],
            ),
            1,
        );
    }
}

#[test]
fn redis_interface_edits_complete_values_all_six_types_ttl_conflicts_partial_and_unknown() {
    let fixture = RedisFixture::new();
    let browser = browser(fixture.config());
    let table = table("0");
    let original = data(&browser, &table);
    let cases = [
        ("string", "hello", "edited"),
        ("list", r#"["a",{"$binary":"00ff"}]"#, r#"["a","b","c"]"#),
        ("hash", r#"[["a","b"]]"#, r#"[["x","y"],["z","q"]]"#),
        ("set", r#"["a","b"]"#, r#"["c","d"]"#),
        ("zset", r#"[["a",1.5]]"#, r#"[["b",2.5]]"#),
        (
            "stream",
            r#"[{"id":"*","fields":[["name","first"]]}]"#,
            r#"[{"id":"*","fields":[["name","next"]]}]"#,
        ),
    ];
    for (kind, value, next) in cases {
        success(
            commit(
                &browser,
                &table,
                &original,
                vec![RowChange::Insert {
                    values: vec![
                        text(kind),
                        text(kind),
                        text(value),
                        text("30"),
                        EditValue::Default,
                    ],
                }],
            ),
            1,
        );
        let latest = data(&browser, &table);
        let row = latest
            .rows
            .iter()
            .find(|row| row[0].text() == kind)
            .unwrap();
        fixture
            .keys
            .lock()
            .unwrap()
            .get_mut(kind.as_bytes())
            .unwrap()
            .ttl = 12345;
        success(
            commit(&browser, &table, &latest, vec![updated(row, 2, next)]),
            1,
        );
        assert_eq!(fixture.keys.lock().unwrap()[kind.as_bytes()].ttl, 12345);
        assert!(matches!(
            commit(
                &browser,
                &table,
                &latest,
                vec![RowChange::Delete {
                    original: row.clone()
                }]
            ),
            CommitOutcome::Rejected { .. }
        ));
        let latest = data(&browser, &table);
        let row = latest
            .rows
            .iter()
            .find(|row| row[0].text() == kind)
            .unwrap();
        success(
            commit(
                &browser,
                &table,
                &latest,
                vec![RowChange::Delete {
                    original: row.clone(),
                }],
            ),
            1,
        );
    }
    let insert = |key: &str, value: &str| RowChange::Insert {
        values: vec![
            text(key),
            text("string"),
            text(value),
            text("-1"),
            EditValue::Default,
        ],
    };
    let partial = commit(
        &browser,
        &table,
        &original,
        vec![insert("first", "ok"), insert("second", "REJECT")],
    );
    assert!(matches!(partial, CommitOutcome::Partial { rows: 1, .. }));
    let lost = commit(
        &browser,
        &table,
        &original,
        vec![insert("DROP_RESPONSE", "once")],
    );
    assert!(matches!(lost, CommitOutcome::Unknown { .. }));
    assert!(
        fixture
            .keys
            .lock()
            .unwrap()
            .contains_key(b"DROP_RESPONSE".as_slice())
    );
}

#[test]
#[ignore = "requires a disposable Redis database via DEVKIT_TEST_REDIS_*"]
fn real_redis_gui_commits_execute_lua_for_all_types() {
    let (config, password) = redis_config::disposable_redis();
    let table = TableRef {
        database: config.database(),
        schema: None,
        name: "keys".into(),
    };
    let browser = Browser::new(config, password).unwrap();
    if let Ok(second) = std::env::var("DEVKIT_TEST_REDIS_OTHER_DATABASE") {
        check_redis_database_isolation(&browser, &table.database, &second);
    }
    let schema = data(&browser, &table);
    let prefix = format!("devkit:gui:{}:", uuid::Uuid::new_v4());
    for (kind, value, next) in [
        ("string", "hello", "changed"),
        ("list", r#"["a",{"$binary":"00ff"}]"#, r#"["b","c"]"#),
        ("hash", r#"[["a","b"]]"#, r#"[["c","d"]]"#),
        ("set", r#"["a","b"]"#, r#"["c","d"]"#),
        ("zset", r#"[["a",1.5]]"#, r#"[["b",2.5]]"#),
        (
            "stream",
            r#"[{"id":"*","fields":[["name","first"]]}]"#,
            r#"[{"id":"*","fields":[["name","next"]]}]"#,
        ),
    ] {
        let key = format!("{prefix}{kind}");
        success(
            commit(
                &browser,
                &table,
                &schema,
                vec![RowChange::Insert {
                    values: vec![
                        text(&key),
                        text(kind),
                        text(value),
                        text("60"),
                        EditValue::Default,
                    ],
                }],
            ),
            1,
        );
        let (latest, row) = redis_row(&browser, &table, &key);
        assert_real_redis_value(&row, kind, value);
        success(
            commit(&browser, &table, &latest, vec![updated(&row, 2, next)]),
            1,
        );
        assert!(matches!(
            commit(
                &browser,
                &table,
                &latest,
                vec![RowChange::Delete { original: row }]
            ),
            CommitOutcome::Rejected { .. }
        ));
        let (latest, row) = redis_row(&browser, &table, &key);
        assert_real_redis_value(&row, kind, next);
        success(
            commit(
                &browser,
                &table,
                &latest,
                vec![RowChange::Delete { original: row }],
            ),
            1,
        );
        let BrowseReply::Data { result, .. } = block_on(
            browser
                .load(BrowseRequest::Data {
                    table: table.clone(),
                    page: 0,
                })
                .unwrap(),
        )
        .unwrap()
        .unwrap() else {
            panic!()
        };
        assert!(!result.rows.iter().any(|row| row[0].text() == key));
    }
}
fn assert_real_redis_value(row: &[Cell], kind: &str, expected: &str) {
    assert_eq!(row[1].text(), kind);
    let ttl: i64 = row[3].text().parse().unwrap();
    assert!((1..=60).contains(&ttl));
    if kind == "string" {
        assert_eq!(row[2].text(), expected);
        return;
    }
    let actual: Value = serde_json::from_str(&row[2].text()).unwrap();
    let expected: Value = serde_json::from_str(expected).unwrap();
    match kind {
        "set" => {
            let sorted = |value: &Value| {
                let mut items: Vec<_> = value
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(Value::to_string)
                    .collect();
                items.sort();
                items
            };
            assert_eq!(sorted(&actual), sorted(&expected));
        }
        "zset" => {
            let pair = &actual[0];
            assert_eq!(actual.as_array().unwrap().len(), 1);
            assert_eq!(pair[0], expected[0][0]);
            assert_eq!(
                pair[1].as_str().unwrap().parse::<f64>().unwrap(),
                expected[0][1].as_f64().unwrap()
            );
        }
        "stream" => {
            assert_eq!(actual.as_array().unwrap().len(), 1);
            assert_ne!(actual[0]["id"], "*");
            assert_eq!(actual[0]["fields"], expected[0]["fields"]);
        }
        _ => assert_eq!(actual, expected),
    }
}
fn redis_row(browser: &Browser, table: &TableRef, key: &str) -> (ResultSet, Vec<Cell>) {
    let mut page = 0;
    loop {
        let BrowseReply::Data {
            result, has_more, ..
        } = block_on(
            browser
                .load(BrowseRequest::Data {
                    table: table.clone(),
                    page,
                })
                .unwrap(),
        )
        .unwrap()
        .unwrap()
        else {
            panic!()
        };
        if let Some(row) = result.rows.iter().find(|row| row[0].text() == key) {
            let row = row.clone();
            return (result, row);
        }
        assert!(has_more, "created test key not found");
        page += 1;
    }
}

fn env_config(prefix: &str) -> ConnectionConfig {
    use devkit::database::{ElasticsearchConfig, MongoConfig};
    let get = |field: &str| {
        std::env::var(format!("DEVKIT_TEST_{prefix}_{field}"))
            .expect("missing disposable server configuration")
    };
    let user = std::env::var(format!("DEVKIT_TEST_{prefix}_USER")).unwrap_or_default();
    if prefix == "MONGODB" {
        ConnectionConfig::Mongodb(MongoConfig {
            host: get("HOST"),
            port: get("PORT").parse().unwrap(),
            user,
            database: get("DATABASE"),
            auth_database: get("AUTH_DATABASE"),
            tls: get("TLS").parse().unwrap(),
        })
    } else {
        ConnectionConfig::Elasticsearch(ElasticsearchConfig {
            host: get("HOST"),
            port: get("PORT").parse().unwrap(),
            user,
            tls: get("TLS").parse().unwrap(),
        })
    }
}
#[test]
#[ignore = "requires a disposable MongoDB database via DEVKIT_TEST_MONGODB_*"]
fn real_mongo_idle_session_and_browser_remain_usable() {
    let config = env_config("MONGODB");
    let password = std::env::var("DEVKIT_TEST_MONGODB_PASSWORD").unwrap_or_default();
    let object = TableRef {
        database: config.database(),
        schema: None,
        name: format!("devkit_idle_{}", uuid::Uuid::new_v4().simple()),
    };
    let (session, ready) =
        devkit::database::Session::connect(config.clone(), password.clone()).unwrap();
    block_on(ready).unwrap().unwrap();
    let browser = Browser::new(config, password).unwrap();
    assert!(data(&browser, &object).rows.is_empty());
    std::thread::sleep(std::time::Duration::from_secs(20));
    let ping = block_on(session.execute(r#"{"ping":1}"#.into()).unwrap()).unwrap();
    assert!(ping.error.is_none(), "{:?}", ping.error);
    assert!(!ping.disconnected);
    assert!(data(&browser, &object).rows.is_empty());
}

#[test]
#[ignore = "requires a disposable MongoDB database via DEVKIT_TEST_MONGODB_*"]
fn real_mongo_gui_commits_insert_replace_delete() {
    let config = env_config("MONGODB");
    let password = std::env::var("DEVKIT_TEST_MONGODB_PASSWORD").unwrap_or_default();
    let object = TableRef {
        database: config.database(),
        schema: None,
        name: format!("devkit_gui_{}", uuid::Uuid::new_v4().simple()),
    };
    eprintln!("MongoDB acceptance collection: {}", object.name);
    let (session, ready) =
        devkit::database::Session::connect(config.clone(), password.clone()).unwrap();
    block_on(ready).unwrap().unwrap();
    let browser = Browser::new(config, password).unwrap();
    let schema = data(&browser, &object);
    success(
        commit(
            &browser,
            &object,
            &schema,
            vec![RowChange::Insert {
                values: vec![text(
                    r#"{"name":"gui","counter":{"$numberLong":"9223372036854775807"},"nested":{"enabled":true}}"#,
                )],
            }],
        ),
        1,
    );
    let latest = data(&browser, &object);
    assert_eq!(latest.rows.len(), 1);
    let mut document: Value = serde_json::from_str(&latest.rows[0][0].text()).unwrap();
    assert_eq!(document["name"], "gui");
    assert_eq!(document["counter"]["$numberLong"], "9223372036854775807");
    assert!(document.get("_id").is_some());
    document["name"] = json!("edited");
    success(
        commit(
            &browser,
            &object,
            &latest,
            vec![updated(&latest.rows[0], 0, &document.to_string())],
        ),
        1,
    );
    let latest = data(&browser, &object);
    assert_eq!(
        serde_json::from_str::<Value>(&latest.rows[0][0].text()).unwrap(),
        document
    );
    success(
        commit(
            &browser,
            &object,
            &latest,
            vec![RowChange::Delete {
                original: latest.rows[0].clone(),
            }],
        ),
        1,
    );
    assert!(data(&browser, &object).rows.is_empty());
    let dropped = block_on(
        session
            .execute(json!({"drop":object.name}).to_string())
            .unwrap(),
    )
    .unwrap();
    assert!(dropped.error.is_none(), "{:?}", dropped.error);
}
#[test]
#[ignore = "requires a disposable Elasticsearch server via DEVKIT_TEST_ES_*"]
fn real_es_gui_commits_insert_replace_delete() {
    let config = env_config("ES");
    let password = std::env::var("DEVKIT_TEST_ES_PASSWORD").unwrap_or_default();
    let object = TableRef {
        database: "indices".into(),
        schema: None,
        name: format!("devkit-gui-{}", uuid::Uuid::new_v4().simple()),
    };
    eprintln!("Elasticsearch acceptance index: {}", object.name);
    let (session, ready) =
        devkit::database::Session::connect(config.clone(), password.clone()).unwrap();
    block_on(ready).unwrap().unwrap();
    let create = block_on(session.execute(format!("PUT /{}", object.name)).unwrap()).unwrap();
    assert!(create.error.is_none(), "{:?}", create.error);
    let browser = Browser::new(config, password).unwrap();
    let schema = data(&browser, &object);
    success(
        commit(
            &browser,
            &object,
            &schema,
            vec![RowChange::Insert {
                values: vec![
                    EditValue::Default,
                    text(r#"{"name":"gui"}"#),
                    EditValue::Default,
                    EditValue::Default,
                ],
            }],
        ),
        1,
    );
    let latest = data(&browser, &object);
    assert_eq!(latest.rows.len(), 1);
    assert!(!latest.rows[0][0].text().is_empty());
    assert_eq!(
        serde_json::from_str::<Value>(&latest.rows[0][1].text()).unwrap(),
        json!({"name":"gui"})
    );
    success(
        commit(
            &browser,
            &object,
            &latest,
            vec![updated(&latest.rows[0], 1, r#"{"name":"edited"}"#)],
        ),
        1,
    );
    let latest = data(&browser, &object);
    assert_eq!(
        serde_json::from_str::<Value>(&latest.rows[0][1].text()).unwrap(),
        json!({"name":"edited"})
    );
    success(
        commit(
            &browser,
            &object,
            &latest,
            vec![RowChange::Delete {
                original: latest.rows[0].clone(),
            }],
        ),
        1,
    );
    assert!(data(&browser, &object).rows.is_empty());
    let dropped = block_on(session.execute(format!("DELETE /{}", object.name)).unwrap()).unwrap();
    assert!(dropped.error.is_none(), "{:?}", dropped.error);
}
