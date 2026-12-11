//! Real-server acceptance. Only run against disposable databases configured by
//! DEVKIT_TEST_MYSQL_* / DEVKIT_TEST_POSTGRES_*; never uses application profiles.
use devkit::database::catalog::edit::{CommitOutcome, EditValue, RowChange};
use devkit::database::catalog::{BrowseReply, BrowseRequest, Browser, TABLE_PAGE_SIZE, TableRef};
use devkit::database::{Cell, ConnectionConfig, Execution, ROW_LIMIT, ServerConfig, Session};
use futures::executor::block_on;
use std::{env, thread, time::Duration};

fn config(prefix: &str, postgres: bool) -> (ConnectionConfig, String) {
    let value = |name| {
        env::var(format!("{prefix}_{name}"))
            .expect("missing disposable database test configuration")
    };
    let server = ServerConfig {
        host: value("HOST"),
        port: value("PORT").parse().unwrap(),
        user: value("USER"),
        database: value("DATABASE"),
        tls: false,
    };
    (
        if postgres {
            ConnectionConfig::postgres(server)
        } else {
            ConnectionConfig::mysql(server)
        },
        value("PASSWORD"),
    )
}
fn query(session: &Session, sql: &str) -> Execution {
    block_on(session.execute(sql.into()).unwrap()).expect("database worker exited")
}

#[test]
#[ignore = "requires disposable PostgreSQL and MySQL instances with access to system catalogs"]
fn postgres_and_mysql_system_objects_catalogs() {
    for (prefix, pg) in [("DEVKIT_TEST_POSTGRES", true), ("DEVKIT_TEST_MYSQL", false)] {
        let (config, password) = config(prefix, pg);
        let database = config.database();
        let browser = Browser::new(config, password).unwrap();
        let catalog = |scope| {
            let BrowseReply::Namespaces(items) =
                browse(&browser, BrowseRequest::Namespaces { database: scope })
            else {
                panic!("expected namespace metadata")
            };
            items
                .into_iter()
                .map(|n| (n.name, (n.system, n.can_open)))
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let databases = catalog(None);
        assert_eq!(databases[&database], (false, true));
        if pg {
            assert_eq!(databases["postgres"], (true, true));
            assert_eq!(databases["template1"], (true, true));
            assert_eq!(databases["template0"], (true, false));
            let schemas = catalog(Some(database));
            assert_eq!(schemas["public"], (false, true));
            assert_eq!(schemas["pg_catalog"], (true, true));
            assert_eq!(schemas["information_schema"], (true, true));
        } else {
            for name in ["mysql", "information_schema", "performance_schema"] {
                assert!(
                    databases
                        .iter()
                        .any(|(db, flags)| db.eq_ignore_ascii_case(name) && *flags == (true, true)),
                    "{name}"
                );
            }
            if let Some(flags) = databases.get("sys") {
                assert_eq!(*flags, (true, true));
            }
        }
    }
}
fn successful(session: &Session, sql: &str) -> Execution {
    let result = query(session, sql);
    assert!(result.error.is_none(), "query failed: {:?}", result.error);
    assert!(!result.disconnected);
    result
}
fn acceptance(prefix: &str, postgres: bool) {
    let (configuration, password) = config(prefix, postgres);
    let (session, ready) = Session::connect(configuration.clone(), password.clone()).unwrap();
    let description = block_on(ready).unwrap().unwrap();
    assert!(!description.is_empty());
    successful(
        &session,
        &format!(
            "CREATE TEMPORARY TABLE devkit_acceptance (id INTEGER PRIMARY KEY, name VARCHAR(100), amount DECIMAL(30,8), payload {}, optional_value TEXT)",
            if postgres { "BYTEA" } else { "BLOB" }
        ),
    );
    let binary = if postgres {
        "decode('00ff6162','hex')"
    } else {
        "UNHEX('00ff6162')"
    };
    let inserted = successful(
        &session,
        &format!(
            "INSERT INTO devkit_acceptance VALUES (1, '中文值', 12345678901234567890.12345678, {binary}, NULL), (2, '', 0, NULL, '')"
        ),
    );
    assert_eq!(inserted.results[0].affected_rows, Some(2));
    let explain = |statement: &str| block_on(session.explain(statement.into()).unwrap()).unwrap();
    let plan =
        explain("UPDATE devkit_acceptance SET name = 'changed; only a literal' WHERE id = 1;");
    assert!(plan.error.is_none(), "{:?}", plan.error);
    assert!(plan.results[0].tsv().contains("devkit_acceptance"));
    if !postgres {
        let plan = explain("SELECT * FROM devkit_acceptance WHERE id = 1;");
        assert!(plan.error.is_none(), "{:?}", plan.error);
        let json: serde_json::Value =
            serde_json::from_str(plan.plan_json.as_ref().unwrap().as_ref().unwrap()).unwrap();
        assert!(json.get("query_block").is_some());
        let plan = &plan.results[0];
        let cell = |name| {
            let column = plan
                .columns
                .iter()
                .position(|column| column == name)
                .unwrap();
            &plan.rows[0][column]
        };
        assert_eq!(cell("table").text(), "devkit_acceptance");
        assert_eq!(cell("type").text(), "const");
        assert_eq!(cell("possible_keys").text(), "PRIMARY");
        assert_eq!(cell("key").text(), "PRIMARY");
        assert_eq!(cell("rows").text(), "1");
        assert!(plan.columns.iter().any(|column| column == "Extra"));
        let scan = explain("SELECT * FROM devkit_acceptance WHERE name = '中文值';");
        assert!(scan.error.is_none(), "{:?}", scan.error);
        let scan = &scan.results[0];
        let key = scan
            .columns
            .iter()
            .position(|column| column == "key")
            .unwrap();
        assert_eq!(scan.rows[0][key], Cell::Null);
        let rejected = explain("ANALYZE UPDATE devkit_acceptance SET name = 'unexpected';");
        assert!(rejected.error.is_some() && rejected.results.is_empty());
    } else {
        let json: serde_json::Value =
            serde_json::from_str(&plan.results[0].rows[0][0].text()).unwrap();
        assert_eq!(json[0]["Plan"]["Relation Name"], "devkit_acceptance");
    }
    let rejected = explain("SELECT 1; DELETE FROM devkit_acceptance;");
    assert!(rejected.error.is_some() && rejected.results.is_empty());
    let result = successful(
        &session,
        "SELECT id, name, amount, payload, optional_value FROM devkit_acceptance ORDER BY id",
    );
    let table = &result.results[0];
    assert_eq!(
        table.columns,
        ["id", "name", "amount", "payload", "optional_value"]
    );
    assert_eq!(table.row_count, 2);
    assert_eq!(table.rows[0][0], Cell::Text("1".into()));
    assert_eq!(table.rows[0][1], Cell::Text("中文值".into()));
    assert_eq!(
        table.rows[0][2],
        Cell::Text("12345678901234567890.12345678".into())
    );
    assert_eq!(
        table.rows[0][3].text(),
        if postgres {
            "\\x00ff6162"
        } else {
            "0x00ff6162"
        }
    );
    assert_eq!(table.rows[0][4], Cell::Null);
    assert_eq!(table.rows[1][1], Cell::Text(String::new()));
    assert_eq!(table.rows[1][3], Cell::Null);
    assert_eq!(table.rows[1][4], Cell::Text(String::new()));
    assert!(table.tsv().contains("中文值"));
    let empty = successful(
        &session,
        "SELECT id, name FROM devkit_acceptance WHERE id = 99",
    );
    assert_eq!(empty.results[0].columns, ["id", "name"]);
    assert_eq!(empty.results[0].row_count, 0);
    let updates = successful(
        &session,
        "UPDATE devkit_acceptance SET name = 'updated' WHERE id = 1; SELECT name FROM devkit_acceptance WHERE id = 1;",
    );
    assert_eq!(updates.results.len(), 2);
    assert_eq!(updates.results[0].affected_rows, Some(1));
    assert_eq!(updates.results[1].rows[0][0], Cell::Text("updated".into()));
    successful(
        &session,
        "BEGIN; UPDATE devkit_acceptance SET name = 'rollback' WHERE id = 1; ROLLBACK;",
    );
    let rollback = successful(&session, "SELECT name FROM devkit_acceptance WHERE id = 1");
    assert_eq!(rollback.results[0].rows[0][0], Cell::Text("updated".into()));
    let error = query(
        &session,
        "SELECT definitely_missing_column FROM devkit_acceptance",
    );
    assert!(error.error.is_some());
    assert!(!error.disconnected);
    let recovered = successful(&session, "SELECT 42 AS answer");
    assert_eq!(recovered.results[0].rows[0][0], Cell::Text("42".into()));
    let partial = query(
        &session,
        "SELECT 1 AS completed; SELECT * FROM devkit_definitely_missing_table;",
    );
    assert!(partial.error.is_some());
    assert_eq!(partial.results[0].rows[0][0], Cell::Text("1".into()));
    let large_sql = if postgres {
        "SELECT generate_series(1, 1005) AS n".into()
    } else {
        let digits = "(SELECT 0 AS n UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9)";
        format!(
            "SELECT a.n + 10*b.n + 100*c.n + 1000*d.n AS n FROM {digits} a CROSS JOIN {digits} b CROSS JOIN {digits} c CROSS JOIN {digits} d LIMIT 1005"
        )
    };
    let large = successful(&session, &large_sql);
    assert_eq!(large.results[0].rows.len(), ROW_LIMIT);
    assert_eq!(large.results[0].row_count, 1005);
    assert!(large.results[0].truncated());
    let slow = session
        .execute(if postgres {
            "SELECT pg_sleep(10)".into()
        } else {
            "SELECT SLEEP(10)".into()
        })
        .unwrap();
    thread::sleep(Duration::from_millis(200));
    block_on(session.cancel().unwrap()).unwrap().unwrap();
    let cancelled = block_on(slow).unwrap();
    assert!(cancelled.cancelled);
    if cancelled.error.is_none() {
        // MySQL may return 1 for an interrupted standalone SLEEP instead of an error.
        assert!(!postgres);
        assert_eq!(cancelled.results.len(), 1);
        assert_eq!(cancelled.results[0].rows[0][0].text(), "1");
    }
    assert!(cancelled.elapsed < Duration::from_secs(5));
    successful(&session, "SELECT 1");
    let deleted = successful(&session, "DELETE FROM devkit_acceptance WHERE id = 2");
    assert_eq!(deleted.results[0].affected_rows, Some(1));
    drop(session);
    let mut secure_configuration = configuration.clone();
    match &mut secure_configuration {
        ConnectionConfig::Mysql { server, .. } | ConnectionConfig::Postgres { server, .. } => {
            server.tls = true
        }
        _ => unreachable!("SQL acceptance only"),
    }
    let (secure, ready) = Session::connect(secure_configuration, password.clone()).unwrap();
    assert!(
        block_on(ready).unwrap().is_err(),
        "disposable servers have no trusted TLS certificate; TLS must not silently downgrade"
    );
    drop(secure);
    let (invalid, ready) = Session::connect(configuration, format!("{password}-wrong")).unwrap();
    let error = block_on(ready).unwrap().unwrap_err();
    assert!(!format!("{error:#}").contains(&password));
    drop(invalid);
}

#[test]
#[ignore = "requires a disposable MySQL/MariaDB server"]
fn mysql_real_connection_queries_results_errors_and_cancellation() {
    acceptance("DEVKIT_TEST_MYSQL", false);
}

#[test]
#[ignore = "requires a disposable PostgreSQL server"]
fn postgres_real_connection_queries_results_errors_and_cancellation() {
    acceptance("DEVKIT_TEST_POSTGRES", true);
}

fn editing_acceptance(prefix: &str, postgres: bool) {
    let (configuration, password) = config(prefix, postgres);
    let kind = configuration.kind();
    let (setup, ready) = Session::connect(configuration.clone(), password.clone()).unwrap();
    block_on(ready).unwrap().unwrap();
    let table = TableRef {
        database: configuration.database(),
        schema: postgres.then(|| "public".into()),
        name: "edit `\";记录".into(),
    };
    let qualified = table.qualified_name(kind).unwrap();
    successful(&setup, &format!("DROP TABLE IF EXISTS {qualified}"));
    successful(
        &setup,
        &format!(
            "CREATE TABLE {qualified} (id INTEGER PRIMARY KEY, note VARCHAR(100) DEFAULT '默认', amount DECIMAL(30,8), payload {}, optional_value TEXT, calculated INTEGER GENERATED ALWAYS AS (id * 2) STORED)",
            if postgres { "BYTEA" } else { "BLOB" }
        ),
    );
    successful(
        &setup,
        &format!("INSERT INTO {qualified} (id,note) VALUES (1,'一'),(2,'二')"),
    );
    let browser = Browser::new(configuration.clone(), password).unwrap();
    let read = || match browse(
        &browser,
        BrowseRequest::Data {
            table: table.clone(),
            page: 0,
        },
    ) {
        BrowseReply::Data {
            result, editing, ..
        } => (result, editing),
        _ => panic!("expected data"),
    };
    let submit = |changes| match browse(
        &browser,
        BrowseRequest::Commit {
            table: table.clone(),
            columns: read().0.columns,
            changes,
        },
    ) {
        BrowseReply::Commit(outcome) => outcome,
        _ => panic!("expected commit"),
    };
    let values = |row: &[Cell]| {
        row.iter()
            .cloned()
            .map(EditValue::Value)
            .collect::<Vec<_>>()
    };
    let text = |value: &str| EditValue::Value(Cell::Text(value.into()));
    let (before, metadata) = read();
    assert_eq!(metadata.primary_key, [0]);
    assert!(metadata.columns[3].binary);
    assert!(metadata.columns[5].generated);
    let mut updated = values(&before.rows[0]);
    updated[1] = text("中文'; DROP TABLE nope; --\n下一行");
    updated[2] = text("1234567890123456789012.12345678");
    updated[3] = EditValue::Value(Cell::Binary(vec![0, 255, 39, 92]));
    updated[4] = text("");
    let inserted = vec![
        text("3"),
        EditValue::Default,
        EditValue::Default,
        EditValue::Default,
        EditValue::Value(Cell::Null),
        EditValue::Default,
    ];
    let changes = vec![
        RowChange::Update {
            original: before.rows[0].clone(),
            values: updated.clone(),
        },
        RowChange::Delete {
            original: before.rows[1].clone(),
        },
        RowChange::Insert { values: inserted },
    ];
    assert_eq!(read().0.rows, before.rows, "staging must not write");
    assert!(matches!(
        submit(changes),
        CommitOutcome::Committed { rows: 3 }
    ));
    let after = read().0;
    assert_eq!(after.rows.len(), 2);
    assert_eq!(
        after.rows[0][1].text(),
        "中文'; DROP TABLE nope; --\n下一行"
    );
    assert_eq!(after.rows[0][2].text(), "1234567890123456789012.12345678");
    assert_eq!(
        after.rows[0][3],
        if postgres {
            Cell::Text("\\x00ff275c".into())
        } else {
            Cell::Binary(vec![0, 255, 39, 92])
        }
    );
    assert_eq!(after.rows[0][4], Cell::Text(String::new()));
    assert_eq!(after.rows[1][1].text(), "默认");
    assert_eq!(after.rows[1][4], Cell::Null);
    assert_eq!(after.rows[1][5].text(), "6");
    let mut changed = values(&after.rows[0]);
    changed[1] = text("必须回滚");
    let duplicate = vec![
        text("3"),
        EditValue::Default,
        EditValue::Default,
        EditValue::Default,
        EditValue::Default,
        EditValue::Default,
    ];
    assert!(matches!(
        submit(vec![
            RowChange::Update {
                original: after.rows[0].clone(),
                values: changed.clone()
            },
            RowChange::Insert { values: duplicate }
        ]),
        CommitOutcome::Rejected { .. }
    ));
    assert_eq!(
        read().0.rows,
        after.rows,
        "a failed batch must roll back prior writes"
    );
    successful(
        &setup,
        &format!("UPDATE {qualified} SET note = '其他会话' WHERE id = 1"),
    );
    assert!(matches!(
        submit(vec![RowChange::Update {
            original: after.rows[0].clone(),
            values: changed
        }]),
        CommitOutcome::Rejected { .. }
    ));
    assert_eq!(read().0.rows[0][1].text(), "其他会话");
    let original = read().0.rows[0].clone();
    let mut defaults = values(&original);
    defaults[1] = EditValue::Default;
    defaults[0] = text("9");
    assert!(matches!(
        submit(vec![RowChange::Update {
            original,
            values: defaults
        }]),
        CommitOutcome::Committed { .. }
    ));
    let original = read().0.rows[0].clone();
    let mut invalid = values(&original);
    invalid[5] = text("99");
    assert!(matches!(
        submit(vec![RowChange::Update {
            original,
            values: invalid
        }]),
        CommitOutcome::Rejected { .. }
    ));
    let no_key = TableRef {
        name: "devkit_edit_no_key".into(),
        ..table.clone()
    };
    let no_key_sql = no_key.qualified_name(kind).unwrap();
    successful(
        &setup,
        &format!("DROP TABLE IF EXISTS {no_key_sql}; CREATE TABLE {no_key_sql} (note TEXT)"),
    );
    let no_key_commit = |changes| match browse(
        &browser,
        BrowseRequest::Commit {
            table: no_key.clone(),
            columns: vec!["note".into()],
            changes,
        },
    ) {
        BrowseReply::Commit(outcome) => outcome,
        _ => panic!("expected commit"),
    };
    assert!(matches!(
        no_key_commit(vec![RowChange::Insert {
            values: vec![text("无主键新增")]
        }]),
        CommitOutcome::Committed { .. }
    ));
    assert!(matches!(
        no_key_commit(vec![RowChange::Delete {
            original: vec![Cell::Text("无主键新增".into())]
        }]),
        CommitOutcome::Rejected { .. }
    ));
    // Composite keys and empty text keys must still identify exactly one row.
    let composite = TableRef {
        name: "devkit_edit_composite".into(),
        ..table.clone()
    };
    let composite_sql = composite.qualified_name(kind).unwrap();
    successful(
        &setup,
        &format!(
            "DROP TABLE IF EXISTS {composite_sql}; CREATE TABLE {composite_sql} (a INTEGER,b VARCHAR(50),note TEXT,PRIMARY KEY(a,b)); INSERT INTO {composite_sql} VALUES(1,'','first'),(1,'other','second')"
        ),
    );
    let original = vec![
        Cell::Text("1".into()),
        Cell::Text("".into()),
        Cell::Text("first".into()),
    ];
    let outcome = browse(
        &browser,
        BrowseRequest::Commit {
            table: composite,
            columns: vec!["a".into(), "b".into(), "note".into()],
            changes: vec![RowChange::Update {
                original,
                values: vec![text("1"), text(""), text("changed")],
            }],
        },
    );
    assert!(matches!(
        outcome,
        BrowseReply::Commit(CommitOutcome::Committed { rows: 1 })
    ));
    assert_eq!(
        successful(
            &setup,
            &format!("SELECT note FROM {composite_sql} ORDER BY b")
        )
        .results[0]
            .rows[1][0]
            .text(),
        "second"
    );
    let automatic = TableRef {
        name: "devkit_edit_automatic".into(),
        ..table.clone()
    };
    let automatic_sql = automatic.qualified_name(kind).unwrap();
    successful(
        &setup,
        &format!(
            "DROP TABLE IF EXISTS {automatic_sql}; CREATE TABLE {automatic_sql}(id {} PRIMARY KEY,note TEXT DEFAULT ('自动默认'))",
            if postgres {
                "INTEGER GENERATED ALWAYS AS IDENTITY"
            } else {
                "INTEGER AUTO_INCREMENT"
            }
        ),
    );
    assert!(matches!(
        browse(
            &browser,
            BrowseRequest::Commit {
                table: automatic.clone(),
                columns: vec!["id".into(), "note".into()],
                changes: vec![RowChange::Insert {
                    values: vec![EditValue::Default, EditValue::Default]
                }]
            }
        ),
        BrowseReply::Commit(CommitOutcome::Committed { rows: 1 })
    ));
    let generated = successful(&setup, &format!("SELECT * FROM {automatic_sql}"));
    assert_eq!(generated.results[0].rows[0][0].text(), "1");
    assert_eq!(generated.results[0].rows[0][1].text(), "自动默认");
    let dates = TableRef {
        name: "devkit_edit_dates".into(),
        ..table.clone()
    };
    let dates_sql = dates.qualified_name(kind).unwrap();
    successful(
        &setup,
        &format!(
            "DROP TABLE IF EXISTS {dates_sql}; CREATE TABLE {dates_sql}(day DATE PRIMARY KEY,note TEXT,flag BOOLEAN,code CHAR(5)); INSERT INTO {dates_sql} VALUES('2026-11-15','before',TRUE,'x')"
        ),
    );
    let original = match browse(
        &browser,
        BrowseRequest::Data {
            table: dates.clone(),
            page: 0,
        },
    ) {
        BrowseReply::Data { result, .. } => result.rows[0].clone(),
        _ => panic!("expected dates"),
    };
    assert_eq!(original[0].text(), "2026-11-15");
    let mut date_values = values(&original);
    date_values[1] = text("after");
    assert!(matches!(
        browse(
            &browser,
            BrowseRequest::Commit {
                table: dates,
                columns: vec!["day".into(), "note".into(), "flag".into(), "code".into()],
                changes: vec![RowChange::Update {
                    original,
                    values: date_values
                }]
            }
        ),
        BrowseReply::Commit(CommitOutcome::Committed { .. })
    ));
    if postgres {
        let json_table = TableRef {
            name: "devkit_edit_json_values".into(),
            ..table.clone()
        };
        let json_sql = json_table.qualified_name(kind).unwrap();
        successful(
            &setup,
            &format!(
                "DROP TABLE IF EXISTS {json_sql}; DROP DOMAIN IF EXISTS devkit_edit_json_domain; CREATE DOMAIN devkit_edit_json_domain AS JSON; CREATE TABLE {json_sql}(id INTEGER PRIMARY KEY,doc JSON,extra JSONB,domain_doc devkit_edit_json_domain)"
            ),
        );
        let columns = vec![
            "id".into(),
            "doc".into(),
            "extra".into(),
            "domain_doc".into(),
        ];
        let original_json = "{\"a\": 1, \"a\": 2}";
        let commit = |changes| {
            browse(
                &browser,
                BrowseRequest::Commit {
                    table: json_table.clone(),
                    columns: columns.clone(),
                    changes,
                },
            )
        };
        assert!(matches!(
            commit(vec![RowChange::Insert {
                values: vec![
                    text("1"),
                    text(original_json),
                    text("null"),
                    text("{\"domain\": true}")
                ]
            }]),
            BrowseReply::Commit(CommitOutcome::Committed { .. })
        ));
        let original = match browse(
            &browser,
            BrowseRequest::Data {
                table: json_table.clone(),
                page: 0,
            },
        ) {
            BrowseReply::Data { result, .. } => result.rows[0].clone(),
            _ => panic!("expected JSON row"),
        };
        assert_eq!(
            original[1].text(),
            original_json,
            "JSON text must retain duplicate keys and spaces"
        );
        assert_eq!(
            original[2],
            Cell::Text("null".into()),
            "JSON null must not become SQL NULL or a JSON string"
        );
        assert_eq!(original[3].text(), "{\"domain\": true}");
        let mut changed = values(&original);
        changed[1] = EditValue::Value(Cell::Null);
        changed[2] = text("{\"n\":12345678901234567890}");
        assert!(matches!(
            commit(vec![RowChange::Update {
                original,
                values: changed
            }]),
            BrowseReply::Commit(CommitOutcome::Committed { .. })
        ));
        let data = successful(&setup, &format!("SELECT doc,extra->>'n' FROM {json_sql}"));
        assert_eq!(data.results[0].rows[0][0], Cell::Null);
        assert_eq!(data.results[0].rows[0][1].text(), "12345678901234567890");
    }
    if !postgres {
        successful(
            &setup,
            &format!(
                "DROP TABLE {no_key_sql}; CREATE TABLE {no_key_sql} (note TEXT) ENGINE=MyISAM"
            ),
        );
        assert!(matches!(
            no_key_commit(vec![RowChange::Insert {
                values: vec![text("拒绝非事务表")]
            }]),
            CommitOutcome::Rejected { .. }
        ));
        assert_eq!(
            successful(&setup, &format!("SELECT COUNT(*) FROM {no_key_sql}")).results[0].rows[0][0]
                .text(),
            "0"
        );
    }
}
#[test]
#[ignore = "requires disposable MySQL server"]
fn mysql_staged_row_writes_are_atomic_and_detect_conflicts() {
    editing_acceptance("DEVKIT_TEST_MYSQL", false)
}
#[test]
#[ignore = "requires disposable PostgreSQL server"]
fn postgres_staged_row_writes_are_atomic_and_detect_conflicts() {
    editing_acceptance("DEVKIT_TEST_POSTGRES", true)
}

fn browse(browser: &Browser, request: BrowseRequest) -> BrowseReply {
    block_on(browser.load(request).unwrap()).unwrap().unwrap()
}
fn browser_acceptance(prefix: &str, postgres: bool) {
    let (configuration, password) = config(prefix, postgres);
    let other =
        env::var(format!("{prefix}_OTHER_DATABASE")).expect("missing second disposable database");
    let kind = configuration.kind();
    let (main, ready) = Session::connect(configuration.clone(), password.clone()).unwrap();
    block_on(ready).unwrap().unwrap();
    let mut other_config = configuration.clone();
    match &mut other_config {
        ConnectionConfig::Mysql { server, .. } | ConnectionConfig::Postgres { server, .. } => {
            server.database = other.clone()
        }
        _ => unreachable!("SQL acceptance only"),
    }
    let (setup, ready) = Session::connect(other_config, password.clone()).unwrap();
    block_on(ready).unwrap().unwrap();
    successful(
        &setup,
        "CREATE OR REPLACE VIEW devkit_catalog_view AS SELECT 1 AS fixture_value",
    );
    if postgres {
        successful(
            &setup,
            "CREATE OR REPLACE FUNCTION devkit_catalog_fn() RETURNS integer LANGUAGE sql AS 'SELECT 1'",
        );
    } else {
        successful(&setup, "DROP FUNCTION IF EXISTS devkit_catalog_fn");
        successful(
            &setup,
            "CREATE FUNCTION devkit_catalog_fn() RETURNS INTEGER DETERMINISTIC RETURN 1",
        );
    }
    let schema = "业务 \"schema";
    if postgres {
        successful(
            &setup,
            &format!(
                "CREATE SCHEMA IF NOT EXISTS \"{}\"",
                schema.replace('"', "\"\"")
            ),
        );
    }
    let table = TableRef {
        database: other.clone(),
        schema: postgres.then(|| schema.to_string()),
        name: "订单`\";记录".into(),
    };
    let qualified = table.qualified_name(kind).unwrap();
    successful(&setup, &format!("DROP TABLE IF EXISTS {qualified}"));
    successful(
        &setup,
        &format!(
            "CREATE TABLE {qualified} (id INTEGER PRIMARY KEY, note VARCHAR(100) DEFAULT '默认值' {})",
            if postgres { "" } else { "COMMENT '列注释'" }
        ),
    );
    if postgres {
        successful(
            &setup,
            &format!("COMMENT ON COLUMN {qualified}.note IS '列注释'"),
        );
    }
    successful(
        &setup,
        &format!(
            "CREATE INDEX {} ON {qualified} (note)",
            if postgres {
                "\"idx 备注\""
            } else {
                "`idx 备注`"
            }
        ),
    );
    let rows = (1..=205)
        .map(|id| format!("({id}, '行{id}')"))
        .collect::<Vec<_>>()
        .join(",");
    successful(
        &setup,
        &format!("INSERT INTO {qualified} (id, note) VALUES {rows}"),
    );
    successful(
        &main,
        "CREATE TEMPORARY TABLE devkit_browser_transaction (n INTEGER)",
    );
    successful(
        &main,
        "BEGIN; INSERT INTO devkit_browser_transaction VALUES (1)",
    );
    let browser = Browser::new(configuration.clone(), password).unwrap();
    match browse(&browser, BrowseRequest::Databases) {
        BrowseReply::Names(names) => {
            assert!(names.contains(&configuration.database()));
            assert!(names.contains(&other));
        }
        _ => panic!("expected database names"),
    }
    if postgres {
        match browse(
            &browser,
            BrowseRequest::Schemas {
                database: other.clone(),
            },
        ) {
            BrowseReply::Names(names) => assert!(names.contains(&schema.to_string())),
            _ => panic!("expected schema names"),
        }
    }
    match browse(
        &browser,
        BrowseRequest::Tables {
            database: other.clone(),
            schema: table.schema.clone(),
        },
    ) {
        BrowseReply::Tables(tables) => assert!(tables.iter().any(|entry| entry.table == table)),
        _ => panic!("expected tables"),
    }
    for (page, first, count, more) in [
        (0, 1, TABLE_PAGE_SIZE, true),
        (1, 101, TABLE_PAGE_SIZE, true),
        (2, 201, 5, false),
    ] {
        match browse(
            &browser,
            BrowseRequest::Data {
                table: table.clone(),
                page,
            },
        ) {
            BrowseReply::Data {
                result,
                page: returned,
                has_more,
                ..
            } => {
                assert_eq!(returned, page);
                assert_eq!(has_more, more);
                assert_eq!(result.rows.len(), count);
                assert_eq!(result.rows[0][0], Cell::Text(first.to_string()));
                assert_eq!(result.columns, ["id", "note"]);
            }
            _ => panic!("expected table data"),
        }
    }
    match browse(
        &browser,
        BrowseRequest::Structure {
            table: table.clone(),
        },
    ) {
        BrowseReply::Structure { columns, indexes } => {
            assert_eq!(columns.rows.len(), 2);
            assert_eq!(columns.rows[0][0], Cell::Text("id".into()));
            assert_eq!(columns.rows[0][3], Cell::Text("PRI".into()));
            assert!(columns.rows[1][4].text().contains("默认值"));
            assert_eq!(columns.rows[1][6], Cell::Text("列注释".into()));
            assert!(indexes.rows.iter().any(|row| row[0].text() == "idx 备注"));
            assert_eq!(indexes.rows.len(), 2);
        }
        _ => panic!("expected table structure"),
    }
    let current = successful(
        &main,
        if postgres {
            "SELECT current_database()"
        } else {
            "SELECT DATABASE()"
        },
    );
    assert_eq!(
        current.results[0].rows[0][0],
        Cell::Text(configuration.database())
    );
    successful(&main, "ROLLBACK");
    let rolled_back = successful(&main, "SELECT COUNT(*) FROM devkit_browser_transaction");
    assert_eq!(rolled_back.results[0].rows[0][0], Cell::Text("0".into()));
    let mut missing = table.clone();
    missing.name = "missing table".into();
    assert!(
        block_on(
            browser
                .load(BrowseRequest::Structure { table: missing })
                .unwrap()
        )
        .unwrap()
        .is_err()
    );
    assert!(
        block_on(
            browser
                .load(BrowseRequest::Data {
                    table: table.clone(),
                    page: u64::MAX
                })
                .unwrap()
        )
        .unwrap()
        .is_err()
    );
    assert!(matches!(
        browse(&browser, BrowseRequest::Data { table, page: 0 }),
        BrowseReply::Data { .. }
    ));
}

#[test]
#[ignore = "requires disposable MySQL databases including OTHER_DATABASE"]
fn mysql_catalog_browse_structure_paging_and_transaction_isolation() {
    browser_acceptance("DEVKIT_TEST_MYSQL", false);
}

#[test]
#[ignore = "requires a disposable MySQL server with database creation privileges"]
fn mysql_navicat_catalog_filters_copies_transfers_and_dumps() {
    use devkit::database::catalog::{
        TableChange,
        mysql_catalog::{DefinitionKind, Find, Operator, Request},
        transfer::{Format, Transfer},
    };
    let (config, password) = config("DEVKIT_TEST_MYSQL", false);
    let (session, ready) = Session::connect(config.clone(), password.clone()).unwrap();
    block_on(ready).unwrap().unwrap();
    let browser = Browser::new(config, password).unwrap();
    let name = format!("devkit_{}", uuid::Uuid::new_v4().simple());
    let table = |s: &str| TableRef {
        database: name.clone(),
        schema: None,
        name: s.into(),
    };
    let request = |r| browse(&browser, BrowseRequest::Mysql(r));
    request(Request::SaveDatabase {
        name: name.clone(),
        create: true,
        charset: "utf8mb4".into(),
        collation: "utf8mb4_bin".into(),
    });
    assert!(
        matches!(request(Request::DatabaseOptions(name.clone())),BrowseReply::Names(v) if v==["utf8mb4","utf8mb4_bin"])
    );
    request(Request::SaveDatabase {
        name: name.clone(),
        create: false,
        charset: "utf8mb4".into(),
        collation: "utf8mb4_general_ci".into(),
    });
    assert!(
        matches!(request(Request::DatabaseOptions(name.clone())),BrowseReply::Names(v) if v[1]=="utf8mb4_general_ci")
    );
    successful(
        &session,
        &format!(
            "USE `{name}`; CREATE TABLE sample (id INT AUTO_INCREMENT PRIMARY KEY,t TEXT,b BLOB,n DECIMAL(24,2),derived INT AS (LENGTH(t)) VIRTUAL) ENGINE=InnoDB"
        ),
    );
    successful(
        &session,
        "INSERT INTO sample(t,b,n) VALUES (NULL,X'00FF',12345678901234567890.12),('',NULL,0),('查%_!',X'',NULL),(CONCAT(CHAR(92),'N'),NULL,1),('查abc',NULL,1); CREATE VIEW vv AS SELECT id FROM sample; CREATE PROCEDURE rr() SELECT 1",
    );
    let ddl = request(Request::Definition {
        object: table("sample"),
        kind: DefinitionKind::Table,
    });
    assert!(
        matches!(ddl,BrowseReply::Definition(s) if s.contains("InnoDB") && s.contains("derived"))
    );
    assert!(
        matches!(request(Request::Definition{object:table("vv"),kind:DefinitionKind::View}),BrowseReply::Definition(s) if s.contains("VIEW"))
    );
    assert!(
        matches!(request(Request::Routines(name.clone())),BrowseReply::MysqlRoutines(r) if r.iter().any(|item| item.0 == "rr" && item.1))
    );
    assert!(
        matches!(request(Request::Definition{object:table("rr"),kind:DefinitionKind::Procedure}),BrowseReply::Definition(s) if s.contains("PROCEDURE"))
    );
    let find = |filters, order: Option<(String, bool)>, page| match request(Request::Find {
        table: table("sample"),
        page,
        find: Find {
            filters,
            order: order.into_iter().collect(),
            match_any: false,
        },
    }) {
        BrowseReply::Data { result, .. } => result,
        _ => panic!("expected data"),
    };
    for (op, value, id) in [
        (Operator::Equal, Cell::Null, "1"),
        (Operator::Equal, Cell::Text(String::new()), "2"),
        (Operator::Contains, Cell::Text("%_!".into()), "3"),
    ] {
        let r = find(vec![("t".into(), op, value)], None, 0);
        assert_eq!(r.rows.len(), 1);
        assert_eq!(r.rows[0][0].text(), id);
    }
    assert_eq!(
        find(
            vec![
                ("id".into(), Operator::Greater, Cell::Text("2".into())),
                ("t".into(), Operator::NotContains, Cell::Text("abc".into()))
            ],
            Some(("id".into(), true)),
            0
        )
        .rows[0][0]
            .text(),
        "4"
    );
    assert_eq!(
        find(
            vec![("t".into(), Operator::NotEqual, Cell::Text(String::new()))],
            None,
            0
        )
        .rows
        .len(),
        3
    );
    let change = |obj: &str, change| {
        browse(
            &browser,
            BrowseRequest::ChangeTable {
                table: table(obj),
                change,
            },
        )
    };
    change("sample", TableChange::CopyStructure("newtable".into()));
    let scalar = |s: &str| successful(&session, s).results[0].rows[0][0].text();
    assert_eq!(scalar("SELECT COUNT(*) FROM newtable"), "0");
    let temp = tempfile::tempdir().unwrap();
    for format in [Format::Csv, Format::Tsv, Format::Xlsx] {
        let path = temp.path().join(format.extension());
        let export = Transfer::Export {
            path: path.clone(),
            format,
        };
        let import = Transfer::Import { path, format };
        browse(
            &browser,
            BrowseRequest::MysqlTransfer {
                table: table("sample"),
                transfer: export,
            },
        );
        assert!(matches!(
            browse(
                &browser,
                BrowseRequest::MysqlTransfer {
                    table: table("newtable"),
                    transfer: import.clone()
                }
            ),
            BrowseReply::MysqlImported(5)
        ));
        assert_eq!(
            scalar(
                "SELECT COUNT(*) FROM sample s JOIN newtable t ON s.id=t.id AND s.t<=>t.t AND s.b<=>t.b AND s.n<=>t.n AND s.derived<=>t.derived"
            ),
            "5"
        );
        successful(&session, "DELETE FROM newtable WHERE id<5");
        assert!(
            block_on(
                browser
                    .load(BrowseRequest::MysqlTransfer {
                        table: table("newtable"),
                        transfer: import
                    })
                    .unwrap()
            )
            .unwrap()
            .is_err()
        );
        assert_eq!(scalar("SELECT COUNT(*) FROM newtable"), "1");
        change("newtable", TableChange::DeleteRows);
    }
    successful(&session, "INSERT INTO newtable(t) VALUES('next')");
    assert_eq!(scalar("SELECT id FROM newtable"), "6");
    change("newtable", TableChange::Truncate);
    successful(&session, "INSERT INTO newtable(t) VALUES('reset')");
    assert_eq!(scalar("SELECT id FROM newtable"), "1");
    for data in [false, true] {
        let path = temp.path().join("dump.sql");
        request(Request::Dump {
            table: table("sample"),
            path: path.clone(),
            data,
        });
        let dump = std::fs::read_to_string(path).unwrap();
        successful(&session, &dump.replace("`sample`", "`restored`"));
        assert_eq!(
            scalar("SELECT COUNT(*) FROM restored"),
            if data { "5" } else { "0" }
        );
        if data {
            assert_eq!(
                scalar(
                    "SELECT COUNT(*) FROM sample s JOIN restored r ON s.id=r.id AND s.t<=>r.t AND s.b<=>r.b AND s.n<=>r.n"
                ),
                "5"
            );
        }
        successful(&session, "DROP TABLE restored");
    }
    let records = (6..=207).map(|_| "('page')").collect::<Vec<_>>().join(",");
    successful(&session, &format!("INSERT INTO sample(t) VALUES {records}"));
    assert_eq!(
        find(
            vec![("t".into(), Operator::Equal, Cell::Text("page".into()))],
            Some(("id".into(), true)),
            1
        )
        .rows[0][0]
            .text(),
        "107"
    );
    request(Request::DropDatabase(name.clone()));
    assert!(
        matches!(browse(&browser,BrowseRequest::Databases),BrowseReply::Names(v) if !v.contains(&name))
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL databases including OTHER_DATABASE"]
fn postgres_catalog_browse_structure_paging_and_transaction_isolation() {
    browser_acceptance("DEVKIT_TEST_POSTGRES", true);
}
