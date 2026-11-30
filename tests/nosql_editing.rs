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
fn mongo_collection_catalog_shows_stats_and_keeps_entries_when_stats_are_denied() {
    use devkit::database::catalog::mongo::Operation;
    let fixture = MongoFixture::new();
    let browser = browser(fixture.config());
    let load = |request| block_on(browser.load(request).unwrap()).unwrap().unwrap();
    let table = table("test");
    load(BrowseRequest::Mongo(Operation::Create(TableRef {
        name: "denied_stats".into(),
        ..table.clone()
    })));
    let BrowseReply::Tables(entries) = load(BrowseRequest::Tables {
        database: table.database,
        schema: None,
    }) else {
        panic!()
    };
    assert_eq!(entries[0].table.name, "denied_stats");
    assert_eq!(entries[0].details, ["collection"]);
    assert_eq!(entries[1].table.name, "items");
    assert_eq!(
        entries[1].details,
        [
            "collection",
            "1",
            "否",
            "256 B",
            "4.00 KiB",
            "1",
            "2.00 KiB"
        ]
    );
}

#[test]
fn mongo_catalog_operations_keep_types_indexes_and_existing_destinations() {
    use devkit::database::catalog::{
        TableChange,
        mongo::{Find, Format, Operation},
    };
    let fixture = MongoFixture::new();
    let browser = browser(fixture.config());
    let load = |request| block_on(browser.load(request).unwrap()).unwrap();
    let run = |operation| load(BrowseRequest::Mongo(operation));
    let change = |table: &TableRef, change| {
        load(BrowseRequest::ChangeTable {
            table: table.clone(),
            change,
        })
    };
    let table = table("disposable");
    assert!(matches!(
        run(Operation::CreateDatabase(table.clone())).unwrap(),
        BrowseReply::TableChanged
    ));
    let another = TableRef {
        name: "another".into(),
        ..table.clone()
    };
    assert!(
        run(Operation::CreateDatabase(another.clone()))
            .unwrap_err()
            .to_string()
            .contains("数据库已存在")
    );
    run(Operation::Create(another.clone())).unwrap();

    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("input.jsonl");
    std::fs::write(&input, concat!(
        "{\"_id\":{\"$oid\":\"507f1f77bcf86cd799439011\"},\"counter\":{\"$numberLong\":\"9007199254740993\"},\"kind\":\"match\"}\n",
        "{\"_id\":2,\"counter\":{\"$numberLong\":\"9\"},\"kind\":\"match\"}\n",
        "{\"_id\":3,\"kind\":\"skip\"}\n"
    )).unwrap();
    assert!(matches!(
        run(Operation::Import {
            table: table.clone(),
            path: input,
            format: Format::Json,
        })
        .unwrap(),
        BrowseReply::MongoTransferred(3)
    ));
    let invalid = directory.path().join("invalid.jsonl");
    std::fs::write(&invalid, "{\"_id\":4}\n{malformed}").unwrap();
    assert!(
        run(Operation::Import {
            table: table.clone(),
            path: invalid,
            format: Format::Json,
        })
        .is_err()
    );
    assert_eq!(data(&browser, &table).rows.len(), 3);
    let BrowseReply::Data { result, .. } = load(BrowseRequest::MongoFind {
        table: table.clone(),
        page: 0,
        find: Find {
            filter: r#"{"kind":"match"}"#.into(),
            sort: r#"{"counter":-1}"#.into(),
        },
    })
    .unwrap() else {
        panic!()
    };
    assert_eq!(result.rows.len(), 2);
    assert!(result.rows[0][0].text().contains("9007199254740993"));
    assert!(result.rows[0][0].text().contains("$oid"));
    let output = directory.path().join("output.json");
    std::fs::write(&output, "old file").unwrap();
    assert!(matches!(
        run(Operation::Export {
            table: table.clone(),
            path: output.clone(),
            format: Format::Json,
        })
        .unwrap(),
        BrowseReply::MongoTransferred(3)
    ));
    let exported: Value = serde_json::from_slice(&std::fs::read(output).unwrap()).unwrap();
    assert_eq!(exported[0]["counter"]["$numberLong"], "9007199254740993");

    let indexes = |table: &TableRef| {
        let BrowseReply::Structure { indexes, .. } = load(BrowseRequest::Structure {
            table: table.clone(),
        })
        .unwrap() else {
            panic!()
        };
        indexes
    };
    run(Operation::CreateIndex {
        table: table.clone(),
        name: "by_kind".into(),
        keys: r#"{"kind":1,"counter":-1}"#.into(),
        unique: true,
    })
    .unwrap();
    assert!(change(&table, TableChange::Copy(another.name.clone())).is_err());
    assert!(data(&browser, &another).rows.is_empty());
    let BrowseReply::Tables(entries) = load(BrowseRequest::Tables {
        database: table.database.clone(),
        schema: None,
    })
    .unwrap() else {
        panic!()
    };
    assert_eq!(entries.len(), 2, "failed copy leaves no staging collection");
    let copy = TableRef {
        name: "copy".into(),
        ..table.clone()
    };
    change(&table, TableChange::Copy(copy.name.clone())).unwrap();
    assert_eq!(data(&browser, &copy).rows, data(&browser, &table).rows);
    assert!(indexes(&copy).tsv().contains("by_kind"));
    let definition = TableRef {
        name: "definition".into(),
        ..table.clone()
    };
    change(
        &table,
        TableChange::CopyCollectionStructure(definition.name.clone()),
    )
    .unwrap();
    assert!(data(&browser, &definition).rows.is_empty());
    assert!(indexes(&definition).tsv().contains("by_kind"));
    let renamed = TableRef {
        name: "renamed".into(),
        ..table.clone()
    };
    change(&copy, TableChange::Rename(renamed.name.clone())).unwrap();
    change(&renamed, TableChange::Truncate).unwrap();
    assert!(data(&browser, &renamed).rows.is_empty());
    assert!(indexes(&renamed).tsv().contains("by_kind"));
    run(Operation::DropIndex {
        table: renamed.clone(),
        name: "by_kind".into(),
    })
    .unwrap();
    assert!(!indexes(&renamed).tsv().contains("by_kind"));
    change(&renamed, TableChange::Drop).unwrap();
    run(Operation::DropDatabase(table.database.clone())).unwrap();
    let BrowseReply::Names(names) = load(BrowseRequest::Databases).unwrap() else {
        panic!()
    };
    assert_eq!(names, ["test", "archive"]);
}

#[test]
fn mongo_csv_round_trips_sparse_bson_and_validates_before_writing() {
    use devkit::database::catalog::mongo::{Format, Operation};
    use mongodb::bson::{Binary, Bson, DateTime, doc, oid::ObjectId, spec::BinarySubtype};
    use std::fs;

    let fixture = MongoFixture::new();
    let original = vec![
        doc! {
            "_id": ObjectId::parse_str("507f1f77bcf86cd799439011").unwrap(),
            "amount": 9007199254740993i64, "small_long": 2i64,
            "date": DateTime::from_millis(1735689600000),
            "payload": Binary { subtype: BinarySubtype::Generic, bytes: vec![0, 255] },
            "text": "中文, \"引号\"\r\n第二行", "empty": "", "nothing": Bson::Null,
            "array": [1, 2], "nested": { "c": 1, "a": "value" },
            "numeric_text": "123", "null_text": "null", "formula_text": "=1+1",
        },
        doc! { "_id": 2, "only_later": true, "=field": "data" },
    ];
    *fixture.documents.lock().unwrap() = original.clone();
    let browser = browser(fixture.config());
    let source = table("test");
    let target = table("archive");
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("transfer.csv");
    let run = |operation| block_on(browser.load(BrowseRequest::Mongo(operation)).unwrap()).unwrap();
    let export = |table: &TableRef, path: &std::path::Path| {
        run(Operation::Export {
            table: table.clone(),
            path: path.into(),
            format: Format::Csv,
        })
        .unwrap()
    };
    let import = |path: &std::path::Path| {
        run(Operation::Import {
            table: target.clone(),
            path: path.into(),
            format: Format::Csv,
        })
    };
    run(Operation::Create(target.clone())).unwrap();
    assert!(matches!(
        export(&target, &path),
        BrowseReply::MongoTransferred(0)
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), "_id\n");
    assert!(matches!(
        export(&source, &path),
        BrowseReply::MongoTransferred(2)
    ));
    let mut reader = csv::Reader::from_path(&path).unwrap();
    let header = reader.headers().unwrap().clone();
    assert_eq!(&header[0], "_id");
    assert!(header.iter().any(|key| key == "only_later"));
    assert!(header.iter().all(|key| !key.starts_with('=')));
    let records = reader.records().collect::<Result<Vec<_>, _>>().unwrap();
    let column = |name| header.iter().position(|key| key == name).unwrap();
    assert_eq!(&records[0][column("formula_text")], r#""=1+1""#);
    assert_eq!(&records[0][column("only_later")], "");

    assert!(matches!(
        import(&path).unwrap(),
        BrowseReply::MongoTransferred(2)
    ));
    let received: Vec<_> = data(&browser, &target)
        .rows
        .iter()
        .map(|row| serde_json::from_str::<Value>(&row[0].text()).unwrap())
        .collect();
    let expected: Vec<_> = original
        .into_iter()
        .map(|doc| Bson::Document(doc).into_canonical_extjson())
        .collect();
    assert_eq!(received, expected);

    let insert_count = || {
        fixture
            .server
            .trace
            .lock()
            .unwrap()
            .iter()
            .filter(|name| *name == "insert")
            .count()
    };
    let before = insert_count();
    fs::write(&path, "_id,name\n3,valid\n4\n").unwrap();
    let error = import(&path).unwrap_err().to_string();
    assert!(error.contains("第 2 条记录"), "{error}");
    fs::write(&path, "_id,_id\n3,3\n").unwrap();
    assert!(
        import(&path)
            .unwrap_err()
            .to_string()
            .contains("字段名重复")
    );
    assert_eq!(insert_count(), before);

    fs::write(&path, "_id,name\n3,已写入\n2,重复\n4,未写入\n").unwrap();
    let error = import(&path).unwrap_err().to_string();
    assert!(
        error.contains("第 2 个文档的唯一键重复") && error.contains("11000"),
        "{error}"
    );
    assert_eq!(insert_count(), before + 1);
    let received = data(&browser, &target);
    assert_eq!(received.rows.len(), 3);
    assert!(received.rows[2][0].text().contains("已写入"));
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
#[ignore = "requires an administrator on a disposable authenticated MongoDB via DEVKIT_TEST_MONGODB_*"]
fn real_mongo_create_collection_and_indexes_with_only_creation_permissions() {
    use devkit::database::catalog::mongo::{CollectionIndex, NewCollectionDesign, Operation};
    let config = env_config("MONGODB");
    let admin_password = std::env::var("DEVKIT_TEST_MONGODB_PASSWORD").unwrap_or_default();
    let (admin, ready) =
        devkit::database::Session::connect(config.clone(), admin_password.clone()).unwrap();
    block_on(ready).unwrap().unwrap();
    let exec = |command: Value| {
        let result = block_on(admin.execute(command.to_string()).unwrap()).unwrap();
        assert!(result.error.is_none(), "{:?}", result.error);
    };

    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let database = config.database();
    let role = format!("collection_creator_{suffix}");
    let user = format!("creator_{suffix}");
    let password = uuid::Uuid::new_v4().simple().to_string();
    exec(json!({
        "createRole": role,
        "privileges": [{"resource": {"db": database, "collection": ""}, "actions": ["createCollection", "createIndex"]}],
        "roles": [],
    }));
    exec(json!({"createUser": user, "pwd": password, "roles": [role]}));
    let admin_browse = Browser::new(config.clone(), admin_password).unwrap();
    let ConnectionConfig::Mongodb(mut restricted) = config else {
        unreachable!()
    };
    restricted.auth_database = database.clone();
    restricted.user = user.clone();
    let limited = Browser::new(
        ConnectionConfig::Mongodb(restricted.clone()),
        password.clone(),
    )
    .unwrap();
    let second = Browser::new(ConnectionConfig::Mongodb(restricted), password).unwrap();
    let table = |prefix| TableRef {
        database: database.clone(),
        schema: None,
        name: format!("{prefix}_{suffix}"),
    };
    let created = table("created");
    let failed = table("failed_indexes");
    let view = table("existing_view");
    let request = |table: &TableRef, index: &str, keys: &str| {
        BrowseRequest::Mongo(Operation::CreateCollectionDesign {
            table: table.clone(),
            design: NewCollectionDesign {
                options: json!({}),
                indexes: vec![CollectionIndex {
                    name: index.into(),
                    keys: keys.into(),
                    unique: false,
                    sparse: false,
                    background: false,
                    expire_after: String::new(),
                }],
            },
        })
    };
    let create = |table: &TableRef, index: &str, keys: &str| {
        block_on(limited.load(request(table, index, keys)).unwrap()).unwrap()
    };
    let indexes = |table: &TableRef| {
        let response = admin_browse
            .load(BrowseRequest::Mongo(Operation::DesignCollection(
                table.clone(),
            )))
            .unwrap();
        let BrowseReply::MongoCollectionDesign { structure, .. } =
            block_on(response).unwrap().unwrap()
        else {
            panic!("expected collection design")
        };
        structure.unwrap().1.tsv()
    };

    assert!(matches!(
        create(&created, "by_label", r#"{"label":1}"#).unwrap(),
        BrowseReply::TableChanged
    ));
    assert!(indexes(&created).contains("by_label"));
    exec(json!({"insert": created.name, "documents": [{"_id":1, "label":"original"}]}));
    let original = data(&admin_browse, &created).tsv();
    let original_indexes = indexes(&created);
    exec(json!({"create": view.name, "viewOn": created.name, "pipeline": []}));
    for target in [&created, &view] {
        let error = create(target, "would_change_existing", r#"{"other":1}"#).unwrap_err();
        assert!(
            error.to_string().contains("同名集合或视图")
                && error.to_string().contains(&target.name),
            "{error:#}"
        );
    }
    assert_eq!(data(&admin_browse, &created).tsv(), original);
    assert_eq!(indexes(&created), original_indexes);

    let BrowseReply::MongoCollectionIndexFailed(message) =
        create(&failed, "bad_index", r#"{"label":"unsupportedIndexType"}"#).unwrap()
    else {
        panic!("expected a confirmed collection with failed indexes")
    };
    for text in [
        &failed.name,
        "已创建并保留",
        "索引创建失败",
        "unsupportedIndexType",
    ] {
        assert!(message.contains(text), "{message}");
    }
    assert!(data(&admin_browse, &failed).rows.is_empty());
    let remaining = indexes(&failed);
    assert!(remaining.contains("_id_") && !remaining.contains("bad_index"));

    for attempt in 0..8 {
        let race = TableRef {
            name: format!("race_{attempt}_{suffix}"),
            ..created.clone()
        };
        let simultaneous = std::sync::Barrier::new(2);
        let run = |connection: &Browser, index, keys| {
            simultaneous.wait();
            block_on(connection.load(request(&race, index, keys)).unwrap()).unwrap()
        };
        let (left, right) = std::thread::scope(|scope| {
            let left = scope.spawn(|| run(&limited, "only_first", r#"{"first":1}"#));
            let right = scope.spawn(|| run(&second, "only_second", r#"{"second":1}"#));
            (left.join().unwrap(), right.join().unwrap())
        });
        let (winner, loser, error) = match (left, right) {
            (Ok(BrowseReply::TableChanged), Err(error)) => ("only_first", "only_second", error),
            (Err(error), Ok(BrowseReply::TableChanged)) => ("only_second", "only_first", error),
            (left, right) => panic!("a single save must win: {left:?} / {right:?}"),
        };
        let message = error.to_string();
        assert!(
            message.contains(&race.name)
                && (message.contains("已存在") || message.contains("冲突")),
            "{error:#}"
        );
        let stored = indexes(&race);
        assert!(
            stored.contains(winner) && !stored.contains(loser),
            "{stored}"
        );
        exec(json!({"drop":race.name}));
    }

    for target in [view, failed, created] {
        exec(json!({"drop":target.name}));
    }
    exec(json!({"dropUser":user}));
    exec(json!({"dropRole":role}));
}

#[test]
#[ignore = "requires a disposable MongoDB database via DEVKIT_TEST_MONGODB_*"]
fn real_mongo_collection_design_round_trip() {
    use devkit::database::catalog::mongo::{
        CollectionDesignChanges, CollectionIndex, CollectionValidation, NewCollectionDesign,
        Operation,
    };
    let config = env_config("MONGODB");
    let password = std::env::var("DEVKIT_TEST_MONGODB_PASSWORD").unwrap_or_default();
    let table = TableRef {
        database: config.database(),
        schema: None,
        name: format!("devkit_design_{}", uuid::Uuid::new_v4().simple()),
    };
    let browser = Browser::new(config, password).unwrap();
    let run = |operation| block_on(browser.load(BrowseRequest::Mongo(operation)).unwrap()).unwrap();
    let design = NewCollectionDesign {
        options: serde_json::json!({
            "storageEngine": {"wiredTiger":{"configString":"block_compressor=zlib"}},
            "indexOptionDefaults": {"storageEngine":{"wiredTiger":{"configString":"prefix_compression=false"}}},
            "capped": true,
            "size": {"$numberLong":"65536"},
            "max": {"$numberLong":"200"},
            "collation": {"locale":"en","numericOrdering":true},
            "validator": {"$jsonSchema":{"bsonType":"object","required":["label"]}},
        }),
        indexes: vec![CollectionIndex {
            name: "by_label".into(),
            keys: r#"{"label":1}"#.into(),
            unique: false,
            sparse: false,
            background: false,
            expire_after: String::new(),
        }],
    };
    let create = Operation::CreateCollectionDesign {
        table: table.clone(),
        design,
    };
    assert!(matches!(
        run(create.clone()).unwrap(),
        BrowseReply::TableChanged
    ));
    assert!(run(create).unwrap_err().to_string().contains("已存在"));
    let read = || {
        let BrowseReply::MongoCollectionDesign {
            options,
            structure,
            preimages_supported,
        } = run(Operation::DesignCollection(table.clone())).unwrap()
        else {
            panic!("collection design expected")
        };
        assert!(preimages_supported);
        (options.unwrap(), structure.unwrap().1)
    };
    let (options, indexes) = read();
    assert_eq!(
        options["storageEngine"]["wiredTiger"]["configString"],
        "block_compressor=zlib"
    );
    assert_eq!(
        options["indexOptionDefaults"]["storageEngine"]["wiredTiger"]["configString"],
        "prefix_compression=false"
    );
    assert_eq!(options["capped"], true);
    let as_integer = |field: &str| {
        let value = &options[field];
        value["$numberLong"]
            .as_str()
            .or_else(|| value["$numberInt"].as_str())
            .and_then(|text| text.parse::<i64>().ok())
            .or_else(|| value.as_i64())
    };
    assert_eq!(as_integer("size"), Some(65536), "{options}");
    assert_eq!(as_integer("max"), Some(200), "{options}");
    assert_eq!(options["collation"]["locale"], "en");
    assert_eq!(options["collation"]["numericOrdering"], true);
    assert_eq!(options["validator"]["$jsonSchema"]["required"][0], "label");
    assert!(indexes.tsv().contains("by_label"));
    let original = CollectionValidation::from_options(&options);
    let edited = CollectionValidation {
        action: "warn".into(),
        ..original.clone()
    };
    run(Operation::SaveCollectionDesign {
        table: table.clone(),
        changes: CollectionDesignChanges {
            validation: Some((original, edited)),
            preimages: Some((false, true)),
            drop_indexes: ["by_label".into()].into(),
            ..Default::default()
        },
    })
    .unwrap();
    let (options, indexes) = read();
    assert_eq!(options["validationAction"], "warn");
    assert_eq!(options["changeStreamPreAndPostImages"]["enabled"], true);
    assert!(!indexes.tsv().contains("by_label"));
    let response = browser
        .load(BrowseRequest::ChangeTable {
            table,
            change: devkit::database::catalog::TableChange::Drop,
        })
        .unwrap();
    assert!(matches!(
        block_on(response).unwrap().unwrap(),
        BrowseReply::TableChanged
    ));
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
