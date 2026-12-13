use super::{Cell, EditValue, TableDraft, ValueMode};
use crate::ui::database::DatabaseConnection;
use crate::ui::database::test_support::nosql_crud_server;
use crate::ui::database::test_support::{choose_connection_menu, choose_tree_menu};
use crate::ui::test_support::Harness;
use devkit::database::catalog::TableRef;
use devkit::database::catalog::edit::{EditColumn, EditMetadata};
use devkit::database::{
    ConnectionConfig, ConnectionProfile, DriverKind, ResultSet, ServerConfig, Session,
};
use futures::executor::block_on;
use gpui_kit::{AppContext, SharedString, TestAppContext, test::TestWindowExt};
#[gpui_kit::test]
fn nosql_record_save_writes_immediately_and_batch_keeps_partial_results(cx: &mut TestAppContext) {
    use nosql_crud_server::*;
    let mongo = MongoFixture::new();
    let redis = RedisFixture::new();
    let es = EsFixture::new();
    for config in [mongo.config(), redis.config(), es.config()] {
        let kind = config.kind();
        let database = if kind == DriverKind::Elasticsearch {
            "indices".into()
        } else {
            config.database()
        };
        let object = TableRef {
            database,
            schema: None,
            name: if kind == DriverKind::Redis {
                "keys"
            } else {
                "items"
            }
            .into(),
        };
        let h = Harness::new(cx, crate::ui::Tool::Base64, "工具草稿");
        h.update(cx, |view, window, cx| {
            view.database.connections.push(DatabaseConnection::new(
                ConnectionProfile {
                    id: "nosql-crud".into(),
                    name: kind.name().into(),
                    config,
                    command: String::new(),
                    group: None,
                },
                window,
                cx,
            ));
            view.database.active = Some("nosql-crud".into());
            cx.notify();
        });
        h.click(cx, ("module", 1usize));
        choose_connection_menu(&h, cx, 0, "打开连接");
        h.update(cx, |view, window, cx| {
            let connection = &view.database.connections[0];
            assert!(
                connection.main.connected,
                "{}: {}",
                kind.name(),
                connection.main.message
            );
            if kind == DriverKind::Redis {
                let names: Vec<_> = connection
                    .browse
                    .catalog
                    .nodes
                    .iter()
                    .map(|node| node.object.name())
                    .collect();
                assert_eq!(names[0], "查询");
                assert_eq!(
                    names[1..],
                    (0..16).map(|db| db.to_string()).collect::<Vec<_>>()
                );
            }
            view.database_actions().open_database_table(
                "nosql-crud".into(),
                object.clone(),
                window,
                cx,
            )
        });
        h.settle(cx);
        let replacement = h.update(cx, |view, _, cx| {
            let page = view.database.active_database_table_mut().unwrap();
            assert!(page.error.is_none(), "{}: {:?}", kind.name(), page.error);
            let data = &page.grid.read(cx).delegate().data;
            if kind == DriverKind::Mongodb {
                assert_eq!(data.columns, ["_id", "name", "counter", "nested"]);
                assert_eq!(data.rows[0][1].text(), "hello");
                let original = page.edits.draft().unwrap().mongo_document(0).unwrap();
                let mut value: serde_json::Value = serde_json::from_str(original).unwrap();
                value["name"] = serde_json::json!("GUI暂存");
                return value.to_string();
            }
            if kind == DriverKind::Redis {
                assert_eq!(data.columns.len(), 4);
                "GUI暂存".into()
            } else {
                assert_eq!(data.columns, ["_id", "name", "counter"]);
                let original = page.edits.data().unwrap().0.rows[0][1].text();
                let mut value: serde_json::Value = serde_json::from_str(&original).unwrap();
                value["name"] = serde_json::json!("GUI暂存");
                value.to_string()
            }
        });
        let (save, cancel) = if kind == DriverKind::Mongodb {
            ("mongo-document-apply", "mongo-document-cancel")
        } else {
            ("database-record-save", "database-record-cancel")
        };
        match kind {
            DriverKind::Mongodb => double_click_grid_cell(&h, cx, 0, 1),
            DriverKind::Redis => choose_tree_menu(&h, cx, ("redis-grid-cell", 0usize), "编辑键…"),
            _ => choose_tree_menu(&h, cx, ("database-grid-cell", 0usize), "编辑文档…"),
        }
        if kind == DriverKind::Mongodb {
            h.click(cx, "mongo-document-editor");
        }
        if kind == DriverKind::Elasticsearch {
            type_inline(&h, cx, "[]", None);
            h.click(cx, save);
            h.update(cx, |view, window, _| {
                assert!(
                    window
                        .find("database-record-error")
                        .label()
                        .unwrap()
                        .contains("JSON 对象")
                );
                assert!(!view.database.active_database_table_mut().unwrap().pending());
            });
            h.click(cx, "database-document-source");
        }
        type_inline(&h, cx, &replacement, None);
        h.update(cx, |_, window, _| {
            assert_eq!(window.find(save).label(), Some("保存"))
        });
        h.click(cx, save);
        match kind {
            DriverKind::Mongodb => assert_eq!(
                mongo.documents.lock().unwrap()[0].get_str("name").unwrap(),
                "GUI暂存"
            ),
            DriverKind::Redis => assert_eq!(
                redis.keys.lock().unwrap()[b"greeting".as_slice()].value,
                redis::Value::BulkString("GUI暂存".as_bytes().to_vec())
            ),
            _ => assert_eq!(es.documents.lock().unwrap()["1"].0["name"], "GUI暂存"),
        }
        h.update(cx, |view, window, cx| {
            let page = view.database.active_database_table_mut().unwrap();
            assert!(page.error.is_none(), "{:?}", page.error);
            assert!(!page.pending());
            assert!(window.try_find(save).is_none());
            if kind == DriverKind::Elasticsearch {
                assert_eq!(
                    page.grid.read(cx).delegate().data.rows[0][1].text(),
                    "GUI暂存"
                );
                assert_eq!(es.documents.lock().unwrap()["1"].0["name"], "GUI暂存");
            }
        });
        h.click(cx, "database-row-add");
        h.click(cx, cancel);
        h.update(cx, |view, _, _| {
            assert!(!view.database.active_database_table_mut().unwrap().pending())
        });
        h.click(cx, "database-row-add");
        h.update(cx, |_, window, _| {
            assert_eq!(window.find(save).label(), Some("保存"))
        });
        match kind {
            DriverKind::Redis => {
                type_inline(&h, cx, "gui-added", None);
                h.click(cx, "database-redis-value");
                type_inline(&h, cx, "GUI新增", None);
            }
            DriverKind::Mongodb => {
                h.click(cx, "mongo-document-editor");
                type_inline(&h, cx, r#"{"name":"GUI新增"}"#, None);
            }
            _ => {
                h.click(cx, "database-document-id");
                type_inline(&h, cx, "gui-added", None);
                h.click(cx, "database-document-source");
                type_inline(&h, cx, r#"{"name":"GUI新增"}"#, None);
            }
        }
        h.click(cx, save);
        match kind {
            DriverKind::Mongodb => assert_eq!(
                mongo.documents.lock().unwrap()[1].get_str("name").unwrap(),
                "GUI新增"
            ),
            DriverKind::Redis => assert_eq!(
                redis.keys.lock().unwrap()[b"gui-added".as_slice()].value,
                redis::Value::BulkString("GUI新增".as_bytes().to_vec())
            ),
            _ => assert_eq!(
                es.documents.lock().unwrap()["gui-added"].0["name"],
                "GUI新增"
            ),
        }
        h.update(cx, |view, _, cx| {
            let page = view.database.active_database_table_mut().unwrap();
            assert!(page.error.is_none(), "{:?}", page.error);
            let rows = &page.grid.read(cx).delegate().data.rows;
            assert_eq!(rows.len(), 2);
            let index = rows
                .iter()
                .position(|row| row.iter().any(|cell| cell.text().contains("GUI新增")))
                .unwrap();
            page.grid
                .update(cx, |grid, cx| grid.set_selected_cell(index, 0, cx));
        });
        h.settle(cx);
        h.click(cx, "database-row-delete");
        assert_eq!(h.confirmation(cx).unwrap().0, "确认删除");
        h.update(cx, |view, _, _| {
            assert!(!view.database.active_database_table_mut().unwrap().pending())
        });
        h.answer_confirmation(cx, "删除");
        h.settle(cx);
        match kind {
            DriverKind::Mongodb => assert_eq!(mongo.documents.lock().unwrap().len(), 1),
            DriverKind::Redis => assert!(
                !redis
                    .keys
                    .lock()
                    .unwrap()
                    .contains_key(b"gui-added".as_slice())
            ),
            _ => assert!(!es.documents.lock().unwrap().contains_key("gui-added")),
        }
        h.update(cx, |view, _, cx| {
            let page = view.database.active_database_table_mut().unwrap();
            assert!(page.error.is_none(), "{:?}", page.error);
            assert_eq!(page.grid.read(cx).delegate().data.rows.len(), 1);
        });
        choose_tree_menu(&h, cx, ("database-grid-row-menu", 0usize), "复制字段名称");
        cx.update(|cx| {
            let text = cx.read_from_clipboard().unwrap().text().unwrap();
            assert!(
                !text.contains("_seq_no")
                    && !text.contains("_primary_term")
                    && !text.contains("version")
            );
        });
        h.update(cx, |view, _, cx| {
            view.database
                .active_database_table_mut()
                .unwrap()
                .grid
                .update(cx, |grid, cx| grid.set_selected_cell(0, 0, cx));
        });
        h.settle(cx);
        h.click(cx, "database-row-delete");
        h.answer_confirmation(cx, "删除");
        h.settle(cx);
        h.update(cx, |view, _, cx| {
            let page = view.database.active_database_table_mut().unwrap();
            assert!(page.grid.read(cx).delegate().data.rows.is_empty());
        });
        h.click(cx, "database-row-add");
        if kind == DriverKind::Redis {
            type_inline(&h, cx, "empty-recreated", None);
        }
        h.click(cx, save);
        h.update(cx, |view, _, cx| {
            let page = view.database.active_database_table_mut().unwrap();
            assert!(page.error.is_none(), "{:?}", page.error);
            assert_eq!(page.grid.read(cx).delegate().data.rows.len(), 1);
        });
        if kind == DriverKind::Redis {
            h.click(cx, "database-row-add");
            type_inline(&h, cx, "discarded-key", None);
            h.click(cx, ("database-redis-type", 2usize));
            h.click(cx, "database-redis-value");
            type_inline(&h, cx, "[]", None);
            h.click(cx, save);
            h.update(cx, |view, window, _| {
                assert!(
                    window
                        .find("database-record-error")
                        .label()
                        .unwrap()
                        .contains("不能为空")
                );
                assert!(!view.database.active_database_table_mut().unwrap().pending());
            });
            h.click(cx, cancel);

            h.click(cx, "database-row-add");
            type_inline(&h, cx, "binary-ui", None);
            h.click(cx, ("database-redis-value-format", 1usize));
            h.click(cx, "database-redis-value");
            type_inline(&h, cx, "00ff", None);
            h.click(cx, save);
            assert_eq!(
                redis.keys.lock().unwrap()[b"binary-ui".as_slice()].value,
                redis::Value::BulkString(vec![0, 255])
            );
        }
        if kind == DriverKind::Mongodb {
            h.click(cx, "database-row-add");
            h.click(cx, "mongo-document-editor");
            type_inline(&h, cx, r#"{"name":"concurrent"}"#, None);
            h.click(cx, save);
            h.update(cx, |view, _, cx| {
                view.database_actions().stage_database_row_delete(0, cx);
                view.database_actions().stage_database_row_delete(1, cx);
            });
            mongo.documents.lock().unwrap()[1].insert("name", "external change");
            h.click(cx, "database-table-submit");
            let before = mongo.server.trace.lock().unwrap().len();
            h.update(cx, |view, window, cx| {
                let page = view.database.active_database_table_mut().unwrap();
                assert!(page.edits.uncertain());
                assert!(page.error.as_ref().unwrap().contains("已有 1 项"));
                view.database_actions().submit_database_rows(window, cx);
            });
            h.settle(cx);
            assert_eq!(mongo.server.trace.lock().unwrap().len(), before);
            h.click(cx, "database-table-revert");
            h.click(cx, "database-table-refresh");
            h.update(cx, |view, _, cx| {
                let page = view.database.active_database_table_mut().unwrap();
                assert!(!page.edits.uncertain());
                assert_eq!(page.grid.read(cx).delegate().data.rows.len(), 1);
            });
        }
        h.update(cx, |view, _, cx| view.persist(cx));
        let saved = crate::ui::test_support::workspace_bytes_text(
            h.directory.path().join("workspace.sqlite3"),
        );
        assert!(!saved.contains("GUI暂存"));
        assert!(!saved.contains("GUI新增"));
    }
}

#[test]
fn incomplete_composite_keys_block_edits_and_keep_a_multirow_paste_atomic() {
    let data = ResultSet {
        columns: vec!["tenant".into(), "id".into(), "note".into()],
        rows: vec![
            vec![Cell::Text("a".into()), Cell::Text("1".into()), Cell::Null],
            vec![Cell::Text("a".into()), Cell::Null, Cell::Null],
        ],
        ..Default::default()
    };
    let metadata = EditMetadata {
        columns: data
            .columns
            .iter()
            .map(|name| EditColumn {
                name: name.clone(),
                generated: false,
                binary: false,
                json_type: None,
            })
            .collect(),
        primary_key: vec![0, 1],
        ..Default::default()
    };
    let mut draft = TableDraft::new(DriverKind::Sqlite, &data, metadata);
    assert!(draft.editable(0, 2));
    assert!(draft.can_delete(0));
    assert!(!draft.editable(1, 2));
    assert!(!draft.can_delete(1));
    let rows = vec![vec![EditValue::Value(Cell::Text("changed".into()))]; 2];
    assert!(draft.paste_sql_rows(Some(0), &[2], rows.clone()).is_err());
    assert!(!draft.pending());
    assert_eq!(draft.paste_sql_rows(None, &[2], rows).unwrap(), 2);
    assert_eq!(draft.changes().len(), 2);
}

#[test]
fn staging_distinguishes_defaults_null_empty_and_reverts_to_clean() {
    let data = ResultSet {
        columns: vec!["id".into(), "note".into()],
        rows: vec![vec![Cell::Text("1".into()), Cell::Null]],
        ..Default::default()
    };
    let metadata = EditMetadata {
        columns: vec![
            EditColumn {
                name: "id".into(),
                generated: false,
                binary: false,
                json_type: None,
            },
            EditColumn {
                name: "note".into(),
                generated: false,
                binary: false,
                json_type: None,
            },
        ],
        primary_key: vec![0],
        ..Default::default()
    };
    let mut draft = TableDraft::new(DriverKind::Sqlite, &data, metadata);
    assert!(!draft.pending());
    draft.rows[0].values[1] = EditValue::Value(Cell::Text(String::new()));
    assert!(draft.pending());
    assert_eq!(draft.marks(), [2]);
    draft.rows[0].values[1] = EditValue::Value(Cell::Null);
    assert!(!draft.pending());
    draft.rows[0].values[1] = EditValue::Default;
    assert!(draft.pending());
    draft.rows[0].deleted = true;
    assert_eq!(draft.marks(), [3]);
}

#[gpui_kit::test]
fn sqlite_record_save_preserves_other_drafts_and_rejected_input(cx: &mut TestAppContext) {
    use devkit::database::SqliteConfig;

    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let path = h.directory.path().join("record-editor.sqlite");
    let fixture = rusqlite::Connection::open(&path).unwrap();
    fixture
        .execute_batch(
            "CREATE TABLE sample (
            id INTEGER PRIMARY KEY, note TEXT DEFAULT 'db default',
            payload BLOB, flag TEXT CHECK(flag <> 'reject'), computed TEXT GENERATED ALWAYS AS (note || '!') STORED
         );
         INSERT INTO sample VALUES (1, 'old', X'0010', 'keep');",
        )
        .unwrap();
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "record-form".into(),
                name: "记录编辑测试".into(),
                config: ConnectionConfig::Sqlite(SqliteConfig { path }),
                command: String::new(),
                group: None,
            },
            window,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    h.update(cx, |view, window, cx| {
        view.database_actions().open_database_table(
            "record-form".into(),
            TableRef {
                database: "main".into(),
                schema: None,
                name: "sample".into(),
            },
            window,
            cx,
        )
    });
    h.settle(cx);
    h.update(cx, |view, _, cx| {
        let table = view.database.active_database_table_mut().unwrap();
        table.hidden_columns.insert("payload".into());
        table.refresh_grid(cx);
    });

    let read_row = || {
        fixture
            .query_row(
                "SELECT note, payload, flag FROM sample WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Vec<u8>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .unwrap()
    };
    let json_mode = "database-record-json-mode";
    let form_mode = "database-record-form-mode";
    let stage = "database-record-stage";
    let save = "database-record-save";
    fixture
        .execute("INSERT INTO sample(id, note) VALUES (9, 'other')", [])
        .unwrap();
    h.click(cx, "database-table-refresh");
    double_click_grid_cell(&h, cx, 1, 1);
    type_inline(&h, cx, "另一条待提交", Some("enter"));
    choose_tree_menu(&h, cx, ("mysql-grid-cell", 1usize), "编辑记录…");
    h.update(cx, |_, window, _| {
        assert_eq!(window.find(form_mode).checked(), Some(true));
        assert!(window.find(("database-record-field", 2usize)).visible());
    });
    type_inline(&h, cx, "", None);
    h.click(cx, json_mode);
    h.update(cx, |_, window, _| {
        assert_eq!(window.find(json_mode).checked(), Some(true))
    });
    type_inline(&h, cx, r#"{"computed":"forged"}"#, None);
    h.click(cx, form_mode);
    h.update(cx, |view, window, _| {
        assert_eq!(window.find(json_mode).checked(), Some(true));
        assert!(
            window
                .find("database-record-error")
                .label()
                .unwrap()
                .contains("只读")
        );
        assert_eq!(
            view.database
                .active_database_table_mut()
                .unwrap()
                .edits
                .draft()
                .unwrap()
                .changes()
                .len(),
            1
        );
    });
    h.click(cx, "database-record-json");
    type_inline(&h, cx, r#"{"flag":"reject"}"#, None);
    h.click(cx, save);
    h.update(cx, |_, window, _| {
        assert!(window.find(save).visible());
        assert!(
            window
                .find("database-record-error")
                .label()
                .unwrap()
                .contains("CHECK")
        );
    });
    assert_eq!(read_row(), ("old".into(), vec![0, 16], Some("keep".into())));
    fixture
        .execute(
            "UPDATE sample SET note = 'external change' WHERE id = 9",
            [],
        )
        .unwrap();
    h.click(cx, "database-record-json");
    type_inline(
        &h,
        cx,
        r#"{"note":"","payload":{"$binary":"00ff"},"flag":null}"#,
        None,
    );
    h.click(cx, form_mode);
    h.update(cx, |_, window, _| {
        assert_eq!(window.find(form_mode).checked(), Some(true))
    });
    h.click(cx, json_mode);
    h.click(cx, save);
    assert_eq!(read_row(), (String::new(), vec![0, 255], None));
    h.update(cx, |view, _, cx| {
        let page = view.database.active_database_table_mut().unwrap();
        assert_eq!(page.edits.draft().unwrap().changes().len(), 1);
        let grid = page.grid.read(cx);
        assert_eq!(
            &grid.delegate().data.rows[0][1..4],
            &[
                Cell::Text(String::new()),
                Cell::Binary(vec![0, 255]),
                Cell::Null
            ],
        );
        assert_eq!(grid.delegate().data.rows[1][1].text(), "另一条待提交");
    });
    let read_other = || {
        fixture
            .query_row("SELECT note FROM sample WHERE id = 9", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap()
    };
    assert_eq!(read_other(), "external change");
    h.click(cx, "database-table-submit");
    h.update(cx, |view, _, _| {
        let page = view.database.active_database_table_mut().unwrap();
        assert!(page.data_pending());
        assert!(
            page.error
                .as_ref()
                .is_some_and(|error| error.contains("回滚"))
        );
    });
    assert_eq!(read_other(), "external change");
    h.click(cx, "database-table-revert");

    double_click_grid_cell(&h, cx, 1, 1);
    type_inline(&h, cx, "新增时也要保留的暂存", Some("enter"));
    h.click(cx, "database-row-add");
    h.click(cx, json_mode);
    type_inline(
        &h,
        cx,
        r#"{"id":"9","flag":"","payload":{"$binary":"00"}}"#,
        None,
    );
    h.click(cx, save);
    h.update(cx, |_, window, _| {
        assert_eq!(window.find(save).label(), Some("保存"));
        assert!(
            window
                .find("database-record-error")
                .label()
                .unwrap()
                .contains("UNIQUE")
        );
    });
    assert_eq!(
        fixture
            .query_row("SELECT count(*) FROM sample", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        2
    );
    h.click(cx, "database-record-json");
    type_inline(&h, cx, r#"{"flag":"","payload":{"$binary":"00"}}"#, None);
    h.click(cx, form_mode);
    h.click(cx, save);
    let inserted = fixture
        .query_row(
            "SELECT note, payload, flag FROM sample WHERE id = 10",
            [],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(inserted, ("db default".into(), vec![0], String::new()));
    assert_eq!(read_other(), "external change");
    h.update(cx, |view, window, cx| {
        let page = view.database.active_database_table_mut().unwrap();
        assert_eq!(page.edits.draft().unwrap().changes().len(), 1);
        assert_eq!(
            page.grid.read(cx).delegate().data.rows[1][1].text(),
            "新增时也要保留的暂存"
        );
        assert!(window.try_find("database-record-editor").is_none());
    });
    h.click(cx, "database-table-revert");

    double_click_grid_cell(&h, cx, 0, 1);
    type_inline(&h, cx, "稍后要撤销的暂存", Some("enter"));
    choose_tree_menu(&h, cx, ("mysql-grid-cell", 1usize), "编辑记录…");
    type_inline(&h, cx, "", None);
    h.click(cx, save);
    h.update(cx, |view, _, _| {
        assert!(
            !view
                .database
                .active_database_table_mut()
                .unwrap()
                .data_pending()
        )
    });

    h.click(cx, "database-table-transaction-start");
    choose_tree_menu(&h, cx, ("mysql-grid-cell", 1usize), "编辑记录…");
    h.update(cx, |_, window, _| {
        assert_eq!(window.find(stage).label(), Some("暂存"))
    });
    type_inline(&h, cx, "事务内编辑", None);
    h.click(cx, stage);
    assert_eq!(read_row().0, "");
    h.click(cx, "database-row-add");
    h.click(cx, stage);
    let record_count = || {
        fixture
            .query_row("SELECT count(*) FROM sample", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
    };
    assert_eq!(record_count(), 3);
    h.click(cx, "database-table-transaction-commit");
    assert_eq!(read_row().0, "事务内编辑");
    assert_eq!(record_count(), 4);
}

#[gpui_kit::test]
fn sqlite_rejected_transaction_keeps_both_edits_on_the_original_tab(cx: &mut TestAppContext) {
    use devkit::database::SqliteConfig;

    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let path = h.directory.path().join("transaction-rejection.sqlite");
    let fixture = rusqlite::Connection::open(&path).unwrap();
    fixture
        .execute_batch(
            "CREATE TABLE items (id INTEGER PRIMARY KEY, note TEXT CHECK(note <> 'invalid'));
         INSERT INTO items VALUES (1, 'one'), (2, 'two');
         CREATE TABLE writes (item_id INTEGER);
         CREATE TRIGGER track AFTER UPDATE ON items BEGIN INSERT INTO writes VALUES (NEW.id); END;",
        )
        .unwrap();
    let rows = || {
        fixture.query_row(
        "SELECT a.note, b.note, (SELECT COUNT(*) FROM writes) FROM items a, items b WHERE a.id=1 AND b.id=2",
        [],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?)),
    ).unwrap()
    };
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "tx".into(),
                name: "tx".into(),
                config: ConnectionConfig::Sqlite(SqliteConfig { path }),
                command: String::new(),
                group: None,
            },
            window,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let table = |name: &str| TableRef {
        database: "main".into(),
        schema: None,
        name: name.into(),
    };
    h.update(cx, |view, window, cx| {
        view.database_actions()
            .open_database_table("tx".into(), table("items"), window, cx);
    });
    h.settle(cx);
    h.click(cx, "database-table-transaction-start");
    h.update(cx, |view, window, cx| {
        let page = view.database.active_database_table_mut().unwrap();
        assert!(page.edits.transaction().is_some() && page.close_blocked());
        let token = page.token;
        for (row, value) in ["first", "invalid"].into_iter().enumerate() {
            view.database_actions()
                .stage_sql_cell(token, row, 1, Cell::Text(value.into()), cx);
        }
        view.database_actions().submit_database_rows(window, cx);
        assert!(view.database.submitting());
        view.database_actions()
            .open_database_table("tx".into(), table("writes"), window, cx);
    });
    h.settle(cx);
    assert_eq!(rows(), ("one".into(), "two".into(), 0));
    h.update(cx, |view, _, _| {
        let active = view.database.active_database_table_mut().unwrap();
        assert_eq!(active.object.name, "writes");
        assert!(!active.pending() && active.error.is_none());
    });
    h.click(cx, ("database-table-page", 0usize));
    h.update(cx, |view, window, cx| {
        let page = view.database.active_database_table_mut().unwrap();
        assert!(page.error.as_deref().unwrap().contains("事务已回滚"));
        assert!(page.edits.transaction().is_none() && !page.edits.uncertain() && !page.busy());
        assert!(page.close_blocked());
        assert_eq!(page.edits.draft().unwrap().changes().len(), 2);
        let token = page.token;
        view.database_actions()
            .stage_sql_cell(token, 1, 1, Cell::Text("second".into()), cx);
        view.database_actions().submit_database_rows(window, cx);
        view.database_actions().submit_database_rows(window, cx);
    });
    h.settle(cx);
    assert_eq!(rows(), ("first".into(), "second".into(), 2));
    h.update(cx, |view, _, _| {
        let page = view.database.active_database_table_mut().unwrap();
        assert!(!page.close_blocked() && page.error.is_none());
        assert_eq!(
            page.edits.draft().unwrap().display().rows[1][1].text(),
            "second"
        );
    });
}

#[gpui_kit::test]
fn sqlite_table_edits_new_and_existing_cells_in_place(cx: &mut TestAppContext) {
    use devkit::database::SqliteConfig;
    use gpui_kit::Focusable;

    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let path = h.directory.path().join("append-row.sqlite");
    let fixture = rusqlite::Connection::open(&path).unwrap();
    fixture
        .execute_batch(
            "CREATE TABLE sample (id INTEGER PRIMARY KEY, extra BLOB, note TEXT DEFAULT 'db default',
                              computed TEXT GENERATED ALWAYS AS (note || '!') STORED, label TEXT);
             WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<100)
             INSERT INTO sample(id, extra, note) SELECT n, X'0010', 'DEFAULT' FROM ids;",
        )
        .unwrap();
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "append-row".into(),
                name: "新增数据验收".into(),
                config: ConnectionConfig::Sqlite(SqliteConfig { path }),
                command: String::new(),
                group: None,
            },
            window,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    h.update(cx, |view, window, cx| {
        view.database_actions().open_database_table(
            "append-row".into(),
            TableRef {
                database: "main".into(),
                schema: None,
                name: "sample".into(),
            },
            window,
            cx,
        )
    });
    h.settle(cx);
    double_click_grid_cell(&h, cx, 0, 1);
    type_inline(&h, cx, "bad hex", Some("tab"));
    h.update(cx, |view, window, _| {
        let table = view.database.active_database_table_mut().unwrap();
        assert!(table.error.as_deref().unwrap().contains("十六进制"));
        assert!(window.find("database-inline-cell").visible());
    });
    type_inline(&h, cx, "00ff", Some("enter"));
    h.update(cx, |view, window, cx| {
        assert_eq!(
            window.find(("database-table-page", 0usize)).label(),
            Some("sample @main (新增数据验收) - 表 *")
        );
        let table = view.database.active_database_table_mut().unwrap();
        assert!(table.error.is_none());
        assert!(window.try_find("database-inline-cell").is_none());
        assert_eq!(
            table.grid.read(cx).delegate().data.rows[0][1],
            Cell::Binary(vec![0, 255])
        );
        assert_eq!(table.grid.read(cx).selected_cell(), Some((1, 1)));
    });
    h.click(cx, "database-table-revert");
    h.click(cx, "database-table-transaction-start");
    h.update(cx, |view, _, cx| {
        let table = view.database.active_database_table_mut().unwrap();
        table.hidden_columns.insert("extra".into());
        table.refresh_grid(cx);
    });
    h.settle(cx);
    h.click(cx, ("mysql-grid-cell", 2usize));
    h.update(cx, |_, window, _| {
        assert_eq!(window.find("table-cell-0:1").label(), Some("DEFAULT"));
        assert!(
            !window
                .try_find("table-cell-100:1")
                .is_some_and(|cell| cell.visible())
        );
    });

    double_click_grid_cell(&h, cx, 0, 1);
    h.update(cx, |_, window, _| {
        let cell = window.find("table-cell-0:1").bounds();
        let input = window.find("database-inline-cell").bounds();
        assert!(input.left() >= cell.left() && input.right() <= cell.right());
        assert!(input.top() >= cell.top() && input.bottom() <= cell.bottom());
        assert!(window.try_find("database-record-editor").is_none());
    });
    type_inline(&h, cx, "丢弃这次输入", Some("escape"));
    h.update(cx, |_, window, _| {
        assert!(window.try_find("database-inline-cell").is_none());
        assert_eq!(window.find("table-cell-0:1").label(), Some("DEFAULT"));
    });

    double_click_grid_cell(&h, cx, 0, 1);
    type_inline(&h, cx, "第一行\n第二行", None);
    h.click(cx, ("mysql-grid-cell", 0usize));
    h.update(cx, |view, window, cx| {
        assert!(window.try_find("database-inline-cell").is_none());
        let table = view.database.active_database_table_mut().unwrap();
        assert_eq!(
            table.grid.read(cx).delegate().data.rows[0][2].text(),
            "第一行\n第二行"
        );
    });
    assert_eq!(
        fixture
            .query_row("SELECT note FROM sample WHERE id=1", [], |row| row
                .get::<_, String>(0))
            .unwrap(),
        "DEFAULT"
    );

    let assert_editing = |cx: &mut TestAppContext, row, visible, source| {
        h.update(cx, |view, window, cx| {
            let table = view.database.active_database_table_mut().unwrap();
            let editor = table.editor.as_ref().expect("导航后应继续原位编辑");
            let (editing_row, editing_column, _) = editor.inline_input();
            assert_eq!((editing_row, editing_column), (row, source));
            assert!(editor.focus_handle(cx).is_focused(window));
            assert_eq!(table.grid.read(cx).selected_cell(), Some((row, visible)));
        });
    };
    double_click_grid_cell(&h, cx, 0, 1);
    type_inline(&h, cx, "已暂存的旧记录", Some("tab"));
    assert_editing(cx, 0, 3, 4);
    type_inline(&h, cx, "右侧的值", Some("shift-tab"));
    assert_editing(cx, 0, 1, 2);
    type_inline(&h, cx, "这次取消", Some("escape"));
    h.update(cx, |view, window, cx| {
        assert!(window.try_find("database-inline-cell").is_none());
        let table = view.database.active_database_table_mut().unwrap();
        let grid = table.grid.read(cx);
        assert_eq!(grid.selected_cell(), Some((0, 1)));
        assert_eq!(grid.delegate().data.rows[0][2].text(), "已暂存的旧记录");
        assert_eq!(grid.delegate().data.rows[0][4].text(), "右侧的值");
    });

    double_click_grid_cell(&h, cx, 0, 3);
    type_inline(&h, cx, "旧记录行尾", Some("tab"));
    assert_editing(cx, 1, 0, 0);
    type_inline(&h, cx, "102", Some("shift-tab"));
    assert_editing(cx, 0, 3, 4);
    type_inline(&h, cx, "取消跨行后的输入", Some("escape"));
    h.update(cx, |view, _, cx| {
        let grid = view
            .database
            .active_database_table_mut()
            .unwrap()
            .grid
            .read(cx);
        assert_eq!(grid.delegate().data.rows[0][4].text(), "旧记录行尾");
        assert_eq!(grid.delegate().data.rows[1][0].text(), "102");
    });

    let database_count = || {
        fixture
            .query_row("SELECT COUNT(*) FROM sample", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
    };
    h.click(cx, ("mysql-grid-cell", 2usize));
    h.click(cx, "database-row-add");
    h.click(cx, "database-record-stage");
    h.update(cx, |view, window, cx| {
        let table = view.database.active_database_table_mut().unwrap();
        assert!(table.editor.is_none() && table.data_pending());
        assert!(window.try_find("database-record-editor").is_none());
        let grid = table.grid.read(cx);
        assert_eq!(grid.delegate().data.rows.len(), 101);
        assert_eq!(grid.selected_cell(), Some((100, 1)));
        assert!(grid.focus_handle(cx).is_focused(window));
        let cell = window.find("table-cell-100:1");
        assert!(cell.visible());
        assert_eq!(cell.label(), Some("(Default)"));
    });
    assert_eq!(database_count(), 100);

    double_click_grid_cell(&h, cx, 99, 3);
    type_inline(&h, cx, "跳到新行", Some("tab"));
    assert_editing(cx, 100, 0, 0);
    type_inline(&h, cx, "101", Some("shift-tab"));
    assert_editing(cx, 99, 3, 4);
    cx.update_window(h.window.into(), |_, window, cx| window.press("escape", cx))
        .unwrap();
    h.settle(cx);

    double_click_grid_cell(&h, cx, 100, 1);
    h.update(cx, |view, window, _| {
        let editor = view
            .database
            .active_database_table_mut()
            .unwrap()
            .editor
            .as_ref()
            .unwrap();
        assert_eq!(editor.column, 2);
        assert!(editor.mode == ValueMode::Default);
        assert!(window.find("database-inline-cell").visible());
        assert!(window.try_find("database-record-editor").is_none());
    });
    type_inline(&h, cx, "DEFAULT", Some("shift-tab"));
    assert_editing(cx, 100, 0, 0);
    cx.update_window(h.window.into(), |_, window, cx| window.press("tab", cx))
        .unwrap();
    h.settle(cx);
    assert_editing(cx, 100, 1, 2);
    cx.update_window(h.window.into(), |_, window, cx| window.press("enter", cx))
        .unwrap();
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert!(window.try_find("database-inline-cell").is_none());
        assert_eq!(window.find("table-cell-100:1").label(), Some("DEFAULT"));
        assert_eq!(window.find("table-cell-100:0").label(), Some("101"));
    });
    double_click_grid_cell(&h, cx, 100, 3);
    type_inline(&h, cx, "行末暂存", Some("tab"));
    h.update(cx, |view, window, cx| {
        assert!(window.try_find("database-inline-cell").is_none());
        let table = view.database.active_database_table_mut().unwrap();
        let grid = table.grid.read(cx);
        assert_eq!(grid.selected_cell(), Some((100, 3)));
        assert_eq!(grid.delegate().data.rows[100][4].text(), "行末暂存");
    });
    h.click(cx, "table-cell-100:1");
    choose_tree_menu(&h, cx, ("mysql-grid-cell", 502usize), "编辑记录…");
    h.update(cx, |_, window, _| {
        assert!(window.find("database-record-stage").visible());
        assert!(window.try_find("database-inline-cell").is_none());
        assert!(window.try_find("database-cell-edit").is_none());
    });
    h.click(cx, "database-record-cancel");
    h.click(cx, "database-table-revert");
    h.update(cx, |view, _, cx| {
        let table = view.database.active_database_table_mut().unwrap();
        assert!(!table.data_pending());
        assert_eq!(table.grid.read(cx).delegate().data.rows.len(), 100);
        table.grid.update(cx, |grid, cx| grid.clear_selection(cx));
    });
    assert_eq!(database_count(), 100);

    h.click(cx, "database-row-add");
    h.click(cx, "database-record-stage");
    h.update(cx, |view, _, cx| {
        let table = view.database.active_database_table_mut().unwrap();
        assert_eq!(table.grid.read(cx).selected_cell(), Some((100, 0)));
    });
    double_click_grid_cell(&h, cx, 100, 1);
    cx.update_window(h.window.into(), |_, window, cx| window.press("enter", cx))
        .unwrap();
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert_eq!(window.find("table-cell-100:1").label(), Some("(Default)"));
    });
    h.click(cx, "database-table-submit");
    assert_eq!(database_count(), 101);
    let inserted = fixture
        .query_row("SELECT note FROM sample WHERE id=101", [], |row| {
            row.get::<_, String>(0)
        })
        .unwrap();
    assert_eq!(inserted, "db default");
}

fn double_click_grid_cell(h: &Harness, cx: &mut TestAppContext, row: usize, column: usize) {
    cx.update_window(h.window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.double_click(SharedString::from(format!("table-cell-{row}:{column}")), cx);
    })
    .unwrap();
    h.settle(cx);
}

fn type_inline(h: &Harness, cx: &mut TestAppContext, value: &str, finish: Option<&str>) {
    cx.update_window(h.window.into(), |_, window, cx| {
        window.press("ctrl-a", cx);
        if value.is_empty() {
            window.press("backspace", cx);
        } else {
            window.input(value, cx);
        }
        if let Some(key) = finish {
            window.press(key, cx);
        }
    })
    .unwrap();
    h.settle(cx);
}

#[gpui_kit::test]
fn window_close_waits_for_submit_and_respects_the_unsaved_changes_prompt(cx: &mut TestAppContext) {
    use devkit::workspace::Store;
    use gpui_kit::{px, size};

    let h = Harness::new(cx, crate::ui::Tool::Json, "");
    let store = Store::at(h.directory.path().join("workspace.sqlite3"));
    cx.simulate_window_resize(h.window.into(), size(px(1550.), px(980.)));
    h.update(cx, |view, window, cx| {
        let profile = ConnectionProfile {
            id: "close-regression".into(),
            name: "合成退出测试".into(),
            config: ConnectionConfig::mysql(ServerConfig {
                host: "127.0.0.1".into(),
                port: 1,
                user: "synthetic".into(),
                database: "synthetic".into(),
                tls: false,
            }),
            command: String::new(),
            group: None,
        };
        view.database
            .connections
            .push(DatabaseConnection::new(profile, window, cx));
        view.database.active = Some("close-regression".into());
        // This disconnected connection only constructs the table UI; it never opens a socket.
        view.database_actions().open_database_table(
            "close-regression".into(),
            TableRef {
                database: "synthetic".into(),
                schema: None,
                name: "items".into(),
            },
            window,
            cx,
        );
        let table = view.database.active_database_table_mut().unwrap();
        table
            .edits
            .load_page(
                DriverKind::Mysql,
                ResultSet {
                    columns: vec!["note".into()],
                    rows: vec![vec![Cell::Text("before".into())]],
                    ..Default::default()
                },
                0,
                false,
                EditMetadata::default(),
                false,
            )
            .unwrap();
        table.edits.draft_mut().unwrap().rows[0].values[0] =
            EditValue::Value(Cell::Text("after".into()));
        table
            .edits
            .submit(super::WriteTarget::Batch, |_| Ok(()))
            .unwrap();
        view.request_close(window, cx);
        assert!(view.status.message.contains("正在提交"));
    });
    assert!(!h.confirmation(cx).is_some());
    h.update(cx, |view, window, cx| {
        let table = view.database.active_database_table_mut().unwrap();
        assert!(table.edits.finish_write(&super::CommitOutcome::Rejected {
            message: "rejected".into()
        }));
        view.request_close(window, cx);
    });
    assert!(h.confirmation(cx).is_some());
    h.answer_confirmation(cx, "继续编辑");
    h.settle(cx);
    assert!(store.load().unwrap().window_size.is_none());
    h.update(cx, |view, window, cx| {
        assert!(view.database.active_database_table_mut().unwrap().pending());
        view.request_close(window, cx);
    });
    assert!(h.confirmation(cx).is_some());
    h.answer_confirmation(cx, "丢弃并退出");
    crate::ui::test_support::wait_for_close(cx, h.window.into());
    assert!(cx.update_window(h.window.into(), |_, _, _| ()).is_err());
    let saved = store.load().unwrap().window_size.unwrap();
    assert_eq!((saved.width, saved.height), (1550., 980.));
}

#[gpui_kit::test]
#[ignore = "requires disposable MySQL and PostgreSQL servers"]
fn real_grid_stages_inserts_updates_deletes_until_submit_and_preserves_failed_changes(
    cx: &mut TestAppContext,
) {
    for (prefix, postgres) in [("DEVKIT_TEST_MYSQL", false), ("DEVKIT_TEST_POSTGRES", true)] {
        let value = |key| {
            std::env::var(format!("{prefix}_{key}")).expect("missing disposable database config")
        };
        let server = ServerConfig {
            host: value("HOST"),
            port: value("PORT").parse().unwrap(),
            user: value("USER"),
            database: value("DATABASE"),
            tls: false,
        };
        let config = if postgres {
            ConnectionConfig::postgres(server)
        } else {
            ConnectionConfig::mysql(server)
        };
        let (setup, ready) = Session::connect(config.clone(), value("PASSWORD")).unwrap();
        block_on(ready).unwrap().unwrap();
        let query = |sql: &str| {
            let result = block_on(setup.execute(sql.into()).unwrap()).unwrap();
            assert!(result.error.is_none(), "{:?}", result.error);
            result
        };
        let table = TableRef {
            database: value("DATABASE"),
            schema: postgres.then(|| "public".into()),
            name: "devkit_ui_staged_edits".into(),
        };
        let qualified = table.qualified_name(config.kind()).unwrap();
        query(&format!(
            "DROP TABLE IF EXISTS {qualified}; CREATE TABLE {qualified}(id INTEGER PRIMARY KEY,note TEXT DEFAULT ('默认')); INSERT INTO {qualified} VALUES(1,'old'),(2,'two')"
        ));
        let h = Harness::new(cx, crate::ui::Tool::Base64, "工具草稿保留");
        h.update(cx, |view, window, cx| {
            let profile = ConnectionProfile {
                id: "editing".into(),
                name: "数据编辑验收".into(),
                config,
                command: String::new(),
                group: None,
            };
            let mut connection = DatabaseConnection::new(profile, window, cx);
            connection.password = value("PASSWORD");
            view.database.connections.push(connection);
            view.database.active = Some("editing".into());
            cx.notify();
        });
        h.click(cx, ("module", 1usize));
        choose_connection_menu(&h, cx, 0, "打开连接");
        h.update(cx, |view, window, cx| {
            view.database_actions()
                .open_database_table("editing".into(), table.clone(), window, cx)
        });
        h.settle(cx);
        let stage_default_row = |cx: &mut TestAppContext| {
            use super::super::row_clipboard::RowClipboard;
            cx.update(|cx| {
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string_with_json_metadata(
                    String::new(),
                    RowClipboard::new(vec!["id".into()], vec![EditValue::Default]),
                ));
            });
            choose_tree_menu(&h, cx, ("database-grid-row-menu", 0usize), "粘贴为新记录");
        };
        double_click_grid_cell(&h, cx, 0, 1);
        type_inline(&h, cx, "UI暂存'\n中文", Some("enter"));
        assert_eq!(
            query(&format!("SELECT note FROM {qualified} WHERE id=1")).results[0].rows[0][0].text(),
            "old"
        );
        h.click(cx, ("database-close-table", 0usize));
        h.update(cx, |view, _, _| {
            assert_eq!(view.database.connections[0].browse.tabs.tables.len(), 1)
        });
        h.update(cx, |view, _, cx| {
            view.database
                .active_database_table_mut()
                .unwrap()
                .grid
                .update(cx, |grid, cx| grid.set_selected_cell(1, 0, cx))
        });
        h.update(cx, |view, _, cx| {
            view.database_actions().stage_database_row_delete(1, cx)
        });
        h.settle(cx);
        stage_default_row(cx);
        double_click_grid_cell(&h, cx, 2, 0);
        type_inline(&h, cx, "3", Some("enter"));
        double_click_grid_cell(&h, cx, 2, 1);
        type_inline(&h, cx, "new", Some("enter"));
        assert_eq!(
            query(&format!("SELECT COUNT(*) FROM {qualified}")).results[0].rows[0][0].text(),
            "2"
        );
        h.click(cx, ("module", 0usize));
        h.click(cx, ("module", 1usize));
        h.update(cx, |view, window, cx| {
            assert!(view.database.active_database_table_mut().unwrap().pending());
            view.database_actions().disconnect_database("editing", cx);
            assert!(view.database.connections[0].main.connected);
            view.database_actions()
                .refresh_database_table(1, window, cx);
            assert_eq!(
                view.database
                    .active_database_table_mut()
                    .unwrap()
                    .edits
                    .data()
                    .unwrap()
                    .1,
                0
            );
            view.persist(cx);
        });
        let saved = crate::ui::test_support::workspace_bytes_text(
            h.directory.path().join("workspace.sqlite3"),
        );
        assert!(!saved.contains("UI暂存"));
        h.update(cx, |view, window, cx| {
            view.request_close(window, cx);
            assert!(!view.saves.busy());
        });
        assert!(h.confirmation(cx).is_some());
        h.answer_confirmation(cx, "继续编辑");
        h.settle(cx);
        h.update(cx, |view, _, _| {
            assert!(view.database.active_database_table_mut().unwrap().pending())
        });
        h.click(cx, "database-table-submit");
        h.update(cx, |view, _, cx| {
            let table = view.database.active_database_table_mut().unwrap();
            assert!(table.error.is_none(), "{:?}", table.error);
            assert!(!table.pending());
            assert_eq!(
                table.grid.read(cx).delegate().data.rows[0][1].text(),
                "UI暂存'\n中文"
            );
        });
        let rows = query(&format!("SELECT * FROM {qualified} ORDER BY id"))
            .results
            .remove(0)
            .rows;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1][0].text(), "3");
        assert_eq!(rows[1][1].text(), "new");
        stage_default_row(cx);
        double_click_grid_cell(&h, cx, 2, 0);
        type_inline(&h, cx, "1", None);
        // Submit also stages unfinished cell input before sending the batch.
        h.click(cx, "database-table-submit");
        h.update(cx, |view, _, _| {
            let table = view.database.active_database_table_mut().unwrap();
            assert!(table.pending());
            assert!(table.error.as_ref().unwrap().contains("回滚"));
            assert!(!table.edits.uncertain());
        });
        assert_eq!(
            query(&format!("SELECT COUNT(*) FROM {qualified}")).results[0].rows[0][0].text(),
            "2"
        );
        h.click(cx, "database-table-revert");
        h.update(cx, |view, _, cx| {
            assert!(!view.database.active_database_table_mut().unwrap().pending());
            assert_eq!(view.tools.tabs[0].input.read(cx).value(), "工具草稿保留");
        });
        h.update(cx, |view, window, cx| {
            let table = view.database.active_database_table_mut().unwrap();
            table.edits.draft_mut().unwrap().rows[0].values[1] =
                EditValue::Value(Cell::Text("结果未知时不得重放".into()));
            table.edits.simulate_unknown_write();
            view.database_actions().submit_database_rows(window, cx);
            let token = view.database.active_database_table_mut().unwrap().token;
            view.database_actions()
                .open_database_record(token, Some(0), Some(1), window, cx);
            window.render_frame(cx);
            assert!(window.try_find("database-record-editor").is_none());
            assert!(!view.database.active_database_table_mut().unwrap().busy());
        });
        assert_eq!(
            query(&format!("SELECT note FROM {qualified} WHERE id=1")).results[0].rows[0][0].text(),
            "UI暂存'\n中文"
        );
        h.click(cx, "database-table-revert");
    }
}
