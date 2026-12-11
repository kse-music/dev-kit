use devkit::database::{Cell, ConnectionConfig, Execution, ServerConfig, Session};
use dm_rust::proto::{
    codec::Codec,
    msg,
    wire::{HEADER_LEN, Writer},
};
use futures::executor::block_on;
use std::{
    env,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    time::Duration,
};

fn query(session: &Session, sql: &str) -> Execution {
    let result = block_on(session.execute(sql.into()).unwrap()).unwrap();
    assert!(
        result.error.is_none(),
        "DM8 query failed: {:?}",
        result.error
    );
    assert!(!result.disconnected);
    result
}

#[test]
#[ignore = "requires a disposable DM8 instance configured via DEVKIT_TEST_DAMENG_*"]
fn dameng_login_and_read_only_query() {
    let setting =
        |key| env::var(format!("DEVKIT_TEST_DAMENG_{key}")).expect("missing DM8 test setting");
    let schema = env::var("DEVKIT_TEST_DAMENG_SCHEMA").unwrap_or_default();
    let config = ConnectionConfig::Dameng {
        show_system_objects: false,
        server: ServerConfig {
            host: setting("HOST"),
            port: setting("PORT").parse().unwrap(),
            user: setting("USER"),
            database: schema.clone(),
            tls: env::var("DEVKIT_TEST_DAMENG_TLS")
                .map(|v| v.parse::<bool>().unwrap())
                .unwrap_or(false),
        },
    };
    let (session, ready) = Session::connect(config, setting("PASSWORD")).unwrap();
    assert!(block_on(ready).unwrap().unwrap().starts_with("达梦"));
    if !schema.is_empty() {
        let current = query(
            &session,
            "SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') FROM DUAL",
        );
        assert!(current.results[0].rows[0][0] == Cell::Text(schema));
    }
    let reply = query(
        &session,
        "SELECT 1 AS N, '中文' AS TXT, CAST(NULL AS INT) AS V FROM DUAL",
    );
    assert_eq!(reply.results.len(), 1);
    let result = &reply.results[0];
    assert_eq!(result.columns, ["N", "TXT", "V"]);
    assert_eq!(result.row_count, 1);
    assert_eq!(
        result.rows[0],
        [
            Cell::Text("1".into()),
            Cell::Text("中文".into()),
            Cell::Null
        ]
    );
    let empty = query(&session, "SELECT 1 AS N FROM DUAL WHERE 1 = 0");
    assert_eq!(empty.results[0].columns, ["N"]);
    assert_eq!(empty.results[0].row_count, 0);
}

fn test_server() -> (ConnectionConfig, String) {
    let setting =
        |key| env::var(format!("DEVKIT_TEST_DAMENG_{key}")).expect("missing DM8 test setting");
    (
        ConnectionConfig::Dameng {
            show_system_objects: false,
            server: ServerConfig {
                host: setting("HOST"),
                port: setting("PORT").parse().unwrap(),
                user: setting("USER"),
                database: env::var("DEVKIT_TEST_DAMENG_SCHEMA").unwrap_or_default(),
                tls: env::var("DEVKIT_TEST_DAMENG_TLS").is_ok_and(|v| v.parse::<bool>().unwrap()),
            },
        },
        setting("PASSWORD"),
    )
}

#[test]
#[ignore = "requires a disposable DM8 instance with access to the SYS catalog"]
fn dameng_catalog_features() {
    use devkit::database::catalog::{
        BrowseReply as Reply, BrowseRequest as Req, Browser, PgObjectKind, TableRef,
    };
    let (config, password) = test_server();
    let (session, ready) = Session::connect(config.clone(), password.clone()).unwrap();
    block_on(ready).unwrap().unwrap();
    let browser = Browser::new(config, password).unwrap();
    let load = |req| block_on(browser.load(req).unwrap()).unwrap().unwrap();
    let table = TableRef {
        database: "SYS".into(),
        schema: None,
        name: "ALL_TABLES".into(),
    };
    let Reply::Names(cols) = load(Req::ColumnNames {
        table: table.clone(),
    }) else {
        panic!()
    };
    assert!(cols.iter().any(|c| c == "OWNER"));
    for kind in [
        PgObjectKind::View,
        PgObjectKind::MaterializedView,
        PgObjectKind::Function,
    ] {
        let Reply::Tables(objects) = load(Req::PgObjects {
            database: "SYS".into(),
            schema: "SYS".into(),
            kind,
        }) else {
            panic!()
        };
        if kind == PgObjectKind::View {
            assert!(objects.iter().any(|o| o.table == table));
        }
    }
    let Reply::Definition(sql) = load(Req::PgViewDefinition {
        table,
        materialized: false,
    }) else {
        panic!()
    };
    assert!(sql.to_uppercase().contains("VIEW"));
    assert!(matches!(
        load(Req::ChatSchema {
            database: "SYS".into()
        }),
        Reply::ChatSchema(_)
    ));
    let table = TableRef {
        database: "SYS".into(),
        schema: None,
        name: "SYSOBJECTS".into(),
    };
    assert!(matches!(
        load(Req::Data { table, page: 0 }),
        Reply::Data { .. }
    ));
    let result = block_on(session.explain("SELECT 1 FROM DUAL".into()).unwrap()).unwrap();
    assert!(result.error.is_none(), "{:?}", result.error);
    assert!(result.results.iter().any(|r| !r.rows.is_empty()));
}

#[test]
#[ignore = "creates and removes a unique schema on the configured disposable DM8 test instance"]
fn dameng_disposable_objects() {
    use devkit::database::catalog::{
        BrowseReply as Reply, BrowseRequest as Req, Browser, PgCatalogChange, PgObjectKind,
        TableChange, TableRef,
        design::{DesignEdit, FieldDesign, TableDefinition},
        edit::{CommitOutcome, EditValue, RowChange},
        transfer::{Format, Transfer},
        view_editor::SqlView,
    };
    let (config, password) = test_server();
    let (session, ready) = Session::connect(config.clone(), password.clone()).unwrap();
    block_on(ready).unwrap().unwrap();
    let browser = Browser::new(config.clone(), password.clone()).unwrap();
    #[track_caller]
    fn request(browser: &Browser, req: Req) -> Reply {
        block_on(browser.load(req).unwrap()).unwrap().unwrap()
    }
    macro_rules! load {
        ($req:expr) => {
            request(&browser, $req)
        };
    }

    let schema = format!("DEVKIT_TEST_{}", uuid::Uuid::new_v4().simple());
    let object = |name: &str| TableRef {
        database: schema.clone(),
        schema: None,
        name: name.into(),
    };
    let change = |name: &str, change| {
        load!(Req::ChangeTable {
            table: object(name),
            change
        })
    };
    let qualified = format!("\"{schema}\".\"T\"");
    load!(Req::PgChange {
        database: None,
        change: PgCatalogChange::Create {
            name: schema.clone()
        }
    });
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let id = FieldDesign {
            name: "ID".into(),
            data_type: "int".into(),
            length: String::new(),
            key: Some(1),
            ..Default::default()
        };
        let val = FieldDesign {
            name: "VAL".into(),
            ..Default::default()
        };
        let design = DesignEdit {
            before: None,
            after: TableDefinition {
                fields: vec![id, val],
                ..Default::default()
            },
        };
        change("T", TableChange::Design(Box::new(design)));
        let Reply::Design(catalog) = load!(Req::Design { table: object("T") }) else {
            panic!()
        };
        assert_eq!(catalog.snapshot.definition.fields[0].key, Some(1));
        let mut after = catalog.snapshot.definition.clone();
        after.fields[1].comment = "test comment".into();
        use devkit::database::catalog::design::{DesignItem, ItemGroup};
        let mut ix = DesignItem::new(ItemGroup::Index);
        ix.name = "IX_TEST_VAL".into();
        ix.definition = "\"VAL\"".into();
        after.objects.items_mut(ItemGroup::Index).push(ix);
        change(
            "T",
            TableChange::Design(Box::new(DesignEdit {
                before: Some(catalog.snapshot),
                after,
            })),
        );
        let Reply::Design(catalog) = load!(Req::Design { table: object("T") }) else {
            panic!()
        };
        assert_eq!(
            catalog.snapshot.definition.fields[1].comment,
            "test comment"
        );
        for rebuild in [true, false] {
            query(&session, &object("T").dameng_index_maintenance(rebuild));
        }
        let commit = |changes| {
            load!(Req::Commit {
                table: object("T"),
                columns: vec!["ID".into(), "VAL".into()],
                changes
            })
        };
        let value = |s: &str| EditValue::Value(Cell::Text(s.into()));
        let insert = |id: &str| RowChange::Insert {
            values: vec![value(id), value("one")],
        };
        assert!(matches!(
            commit(vec![insert("1")]),
            Reply::Commit(CommitOutcome::Committed { rows: 1 })
        ));
        assert!(matches!(
            commit(vec![insert("2"), insert("1")]),
            Reply::Commit(CommitOutcome::Rejected { .. })
        ));
        let count = || {
            query(&session, &format!("SELECT COUNT(*) FROM {qualified}")).results[0].rows[0][0]
                .text()
        };
        assert_eq!(count(), "1");
        query(&session, "BEGIN");
        query(&session, &format!("DELETE FROM {qualified}"));
        query(&session, "ROLLBACK");
        assert_eq!(count(), "1");
        let values = vec![value("1"), value("changed")];
        let original = vec![Cell::Text("1".into()), Cell::Text("one".into())];
        let updated = commit(vec![RowChange::Update {
            original: original.clone(),
            values,
        }]);
        assert!(matches!(
            updated,
            Reply::Commit(CommitOutcome::Committed { rows: 1 })
        ));
        assert!(matches!(
            commit(vec![RowChange::Delete { original }]),
            Reply::Commit(CommitOutcome::Rejected { .. })
        ));
        let Reply::Data { result: data, .. } = load!(Req::PgFind {
            table: object("T"),
            page: 0,
            view: false,
            find: devkit::database::catalog::mysql_catalog::Find {
                filters: vec![(
                    "VAL".into(),
                    devkit::database::catalog::mysql_catalog::Operator::Contains,
                    Cell::Text("hang".into())
                )],
                ..Default::default()
            }
        }) else {
            panic!()
        };
        assert_eq!(data.rows.len(), 1);
        query(
            &session,
            &format!("CREATE FUNCTION \"{schema}\".F(X INT) RETURN INT AS BEGIN RETURN X+1; END;"),
        );
        let Reply::Tables(functions) = load!(Req::PgObjects {
            database: schema.clone(),
            schema: schema.clone(),
            kind: PgObjectKind::Function
        }) else {
            panic!()
        };
        assert!(functions.iter().any(|f| f.table == object("F")));
        let Reply::Definition(call) = load!(Req::PgRoutineCall {
            database: schema.clone(),
            signature: "F".into()
        }) else {
            panic!()
        };
        assert!(call.contains("NULL"));
        let Reply::Definition(ddl) = load!(Req::PgFunction {
            database: schema.clone(),
            signature: "F".into()
        }) else {
            panic!()
        };
        assert!(ddl.to_uppercase().contains("FUNCTION"));
        load!(Req::PgDropFunction {
            database: schema.clone(),
            signature: "F".into()
        });
        let mut view = SqlView {
            query: format!("SELECT * FROM {qualified}"),
            materialized: false,
            options: Default::default(),
        };
        let Reply::ViewPreview(grid) = load!(Req::PreviewSqlView {
            table: object("V"),
            view: view.clone(),
            explain: false
        }) else {
            panic!()
        };
        assert_eq!(grid.rows.len(), 1);
        load!(Req::CreateSqlView {
            table: object("V"),
            view: view.clone(),
            replace: false
        });
        let (tx, ready) = devkit::database::catalog::transaction::TableTransaction::start(
            config.clone(),
            password.clone(),
            object("T"),
        )
        .unwrap();
        block_on(ready).unwrap().unwrap();
        let committed = block_on(
            tx.finish(Some((vec!["ID".into(), "VAL".into()], vec![insert("3")])))
                .unwrap(),
        )
        .unwrap();
        assert!(matches!(committed, CommitOutcome::Committed { rows: 1 }));
        assert_eq!(count(), "2");
        query(&session, &format!("DELETE FROM {qualified} WHERE ID=3"));
        let temp = tempfile::tempdir().unwrap();
        let identity = format!("\"{schema}\".IDENTITY_T");
        query(
            &session,
            &format!("CREATE TABLE {identity} (ID INT IDENTITY(7,3) PRIMARY KEY, N INT)"),
        );
        query(
            &session,
            &format!("INSERT INTO {identity}(N) SELECT LEVEL FROM DUAL CONNECT BY LEVEL<=1205"),
        );
        let path = temp.path().join("identity.csv");
        load!(Req::PgTransfer {
            table: object("IDENTITY_T"),
            transfer: Transfer::Export {
                path: path.clone(),
                format: Format::Csv
            }
        });
        assert_eq!(
            csv::Reader::from_path(&path).unwrap().records().count(),
            1205
        );
        change("IDENTITY_T", TableChange::DeleteRows);
        std::fs::write(&path, "ID,N\n42,99\n").unwrap();
        assert!(matches!(
            load!(Req::PgTransfer {
                table: object("IDENTITY_T"),
                transfer: Transfer::Import {
                    path: path.clone(),
                    format: Format::Csv
                }
            }),
            Reply::PgImported(1)
        ));
        assert_eq!(
            query(&session, &format!("SELECT ID FROM {identity} WHERE N=99")).results[0].rows[0][0]
                .text(),
            "42"
        );
        std::fs::write(&path, "ID,N\n45,100\n42,77\n").unwrap();
        let failed = block_on(
            browser
                .load(Req::PgTransfer {
                    table: object("IDENTITY_T"),
                    transfer: Transfer::Import {
                        path,
                        format: Format::Csv,
                    },
                })
                .unwrap(),
        )
        .unwrap();
        assert!(failed.is_err());
        assert_eq!(
            query(&session, &format!("SELECT COUNT(*) FROM {identity}")).results[0].rows[0][0]
                .text(),
            "1"
        );
        for format in [Format::Csv, Format::Tsv, Format::Xlsx] {
            let path = temp.path().join(format!("data.{}", format.extension()));
            load!(Req::PgTransfer {
                table: object("V"),
                transfer: Transfer::Export {
                    path: path.clone(),
                    format
                }
            });
            change("T", TableChange::DeleteRows);
            assert!(matches!(
                load!(Req::PgTransfer {
                    table: object("T"),
                    transfer: Transfer::Import { path, format }
                }),
                Reply::PgImported(1)
            ));
            assert_eq!(count(), "1");
        }
        let path = temp.path().join("dump.sql");
        load!(Req::PgDump {
            table: object("T"),
            path: path.clone(),
            data: true
        });
        let script = std::fs::read_to_string(path).unwrap();
        assert!(
            script.contains("INSERT INTO")
                && script.contains("CREATE TABLE")
                && script.contains("IX_TEST_VAL")
                && script.contains("test comment")
        );
        change("T", TableChange::Copy("COPY_T".into()));
        assert_eq!(
            query(
                &session,
                &format!("SELECT COUNT(*) FROM \"{schema}\".COPY_T")
            )
            .results[0]
                .rows[0][0]
                .text(),
            "1"
        );
        let Reply::Design(copied) = load!(Req::Design {
            table: object("COPY_T")
        }) else {
            panic!()
        };
        assert_eq!(copied.snapshot.definition.fields[0].key, Some(1));
        assert_eq!(copied.snapshot.definition.fields[1].comment, "test comment");
        assert!(
            copied
                .snapshot
                .definition
                .objects
                .items(ItemGroup::Index)
                .iter()
                .any(|ix| ix.definition.contains("VAL"))
        );
        change("T", TableChange::CopyStructure("EMPTY_T".into()));
        assert_eq!(
            query(
                &session,
                &format!("SELECT COUNT(*) FROM \"{schema}\".EMPTY_T")
            )
            .results[0]
                .rows[0][0]
                .text(),
            "0"
        );
        load!(Req::DropView {
            table: object("V"),
            materialized: false
        });
        view.materialized = true;
        load!(Req::CreateSqlView {
            table: object("MV"),
            view,
            replace: false
        });
        let Reply::Tables(views) = load!(Req::PgObjects {
            database: schema.clone(),
            schema: schema.clone(),
            kind: PgObjectKind::MaterializedView
        }) else {
            panic!()
        };
        assert!(views.iter().any(|o| o.table == object("MV")));
        let Reply::Tables(ordinary) = load!(Req::PgObjects {
            database: schema.clone(),
            schema: schema.clone(),
            kind: PgObjectKind::View
        }) else {
            panic!()
        };
        assert!(!ordinary.iter().any(|o| o.table == object("MV")));
        let Reply::Definition(ddl) = load!(Req::PgViewDefinition {
            table: object("MV"),
            materialized: true
        }) else {
            panic!()
        };
        assert!(ddl.to_uppercase().contains("MATERIALIZED"));
        load!(Req::DropView {
            table: object("MV"),
            materialized: true
        });
    }));
    // The schema was created by this invocation. Restrict ensures cleanup cannot remove any
    // unexpected object. Always clean up after an assertion or a rejected server operation.
    for (kind, name) in [
        ("TABLE", "IDENTITY_T"),
        ("TABLE", "EMPTY_T"),
        ("FUNCTION", "F"),
        ("MATERIALIZED VIEW", "MV"),
        ("VIEW", "V"),
        ("TABLE", "COPY_T"),
        ("TABLE", "T"),
    ] {
        if query(&session,&format!("SELECT OBJECT_NAME FROM SYS.ALL_OBJECTS WHERE OWNER='{schema}' AND OBJECT_NAME='{name}'")).results[0].row_count>0 {query(&session,&format!("DROP {kind} \"{schema}\".{name}"));}
    }
    load!(Req::PgChange {
        database: None,
        change: PgCatalogChange::Drop {
            name: schema.clone()
        }
    });
    let Reply::DamengSchemas { schemas, .. } = load!(Req::Databases) else {
        panic!()
    };
    assert!(schemas.iter().all(|s| s.name != schema));
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

fn receive(stream: &mut TcpStream, command: i16) {
    let mut header = [0; HEADER_LEN];
    stream.read_exact(&mut header).unwrap();
    assert_eq!(i16::from_le_bytes([header[4], header[5]]), command);
    let length = Codec::body_len(&header).unwrap();
    let copied = std::io::copy(&mut stream.take(length as u64), &mut std::io::sink()).unwrap();
    assert_eq!(copied, length as u64);
}

fn reply(stream: &mut TcpStream, response: Writer) {
    let bytes = Codec::default().encode(response.finish()).unwrap();
    stream.write_all(&bytes).unwrap();
}

fn handshake(
    tls: bool,
) -> (
    Session,
    futures::channel::oneshot::Receiver<anyhow::Result<String>>,
    TcpStream,
) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let config = ConnectionConfig::Dameng {
        show_system_objects: false,
        server: ServerConfig {
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
            user: "fixture".into(),
            database: String::new(),
            tls,
        },
    };
    let (session, ready) = Session::connect(config, "SYNTHETIC_DM_PASSWORD".into()).unwrap();
    let (mut stream, _) = listener.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    receive(&mut stream, msg::CMD_STARTUP);
    let mut startup = Writer::new(msg::CMD_STARTUP, 0);
    startup.set_u16(48, 6);
    startup.push_i32_bytes(b"8.1.0");
    reply(&mut stream, startup);
    (session, ready, stream)
}

#[test]
fn required_tls_rejects_plaintext_before_login() {
    let (_session, ready, mut stream) = handshake(true);
    let error = block_on(ready).unwrap().unwrap_err();
    assert!(format!("{error:#}").contains("TLS"));
    assert_eq!(
        stream.read(&mut [0; 1]).unwrap(),
        0,
        "unexpected login data"
    );
}

#[test]
fn invalidated_plan_returns_error_without_resubmitting_the_write() {
    let (session, ready, mut stream) = handshake(false);
    receive(&mut stream, msg::CMD_LOGIN);
    let mut login = Writer::new(msg::CMD_LOGIN, 0);
    // Empty length-prefixed login metadata, including the 12-byte account status.
    login.push_raw(&[0; 36]);
    reply(&mut stream, login);
    block_on(ready).unwrap().unwrap();

    let result = session
        .execute("INSERT INTO fixture VALUES (1)".into())
        .unwrap();
    for command in [msg::CMD_STMT_ALLOC, msg::CMD_PREPARE] {
        receive(&mut stream, command);
        reply(&mut stream, Writer::new(command, 1));
    }
    receive(&mut stream, msg::CMD_EXECUTE);
    let mut rejected = Writer::new(msg::CMD_EXECUTE, 1);
    rejected.set_i32(10, -7009);
    reply(&mut stream, rejected);
    receive(&mut stream, msg::CMD_STMT_FREE);
    reply(&mut stream, Writer::new(msg::CMD_STMT_FREE, 1));
    drop(session);
    assert_eq!(stream.read(&mut [0; 1]).unwrap(), 0, "unexpected retry");
    let result = block_on(result).unwrap();
    assert!(result.error.unwrap().contains("-7009"));
    assert!(!result.disconnected);
}
