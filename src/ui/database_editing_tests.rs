use super::super::super::super::tests::Harness;
use super::super::super::DatabaseConnection;
use super::{Cell, EditMetadata, EditValue, TableDraft, ValueMode};
use devkit::database::catalog::TableRef;
use devkit::database::catalog::edit::EditColumn;
use devkit::database::{ConnectionConfig, ConnectionProfile, ResultSet, ServerConfig, Session};
use futures::executor::block_on;
use gpui_kit::{AppContext, SharedString, TestAppContext, test::TestWindowExt};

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
    let mut draft = TableDraft::new(&data, metadata);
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
fn double_click(h: &Harness, cx: &mut TestAppContext, row: usize, column: usize) {
    cx.update_window(h.window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.double_click(SharedString::from(format!("table-cell-{row}:{column}")), cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert!(
            view.active_database_table_mut().unwrap().editor.is_some(),
            "double-click should open editor"
        )
    });
}
fn input(h: &Harness, cx: &mut TestAppContext, value: &str) {
    h.update(cx, |view, window, cx| {
        let editor = view
            .active_database_table_mut()
            .unwrap()
            .editor
            .as_mut()
            .unwrap();
        editor.mode = ValueMode::Value;
        editor
            .value
            .update(cx, |state, cx| state.set_value(value, window, cx));
    });
}
#[gpui_kit::test]
fn window_close_waits_for_submit_and_respects_the_unsaved_changes_prompt(cx: &mut TestAppContext) {
    let h = Harness::new(cx, super::super::Tool::Json, "");
    h.update(cx, |view, window, cx| {
        let profile = ConnectionProfile {
            id: "close-regression".into(),
            name: "合成退出测试".into(),
            config: ConnectionConfig::Mysql(ServerConfig {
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
        view.open_database_table(
            "close-regression".into(),
            TableRef {
                database: "synthetic".into(),
                schema: None,
                name: "items".into(),
            },
            window,
            cx,
        );
        let mut draft = TableDraft::new(
            &ResultSet {
                columns: vec!["note".into()],
                rows: vec![vec![Cell::Text("before".into())]],
                ..Default::default()
            },
            EditMetadata::default(),
        );
        draft.rows[0].values[0] = EditValue::Value(Cell::Text("after".into()));
        let table = view.active_database_table_mut().unwrap();
        table.draft = Some(draft);
        table.submitting = true;
        assert!(!view.guard_database_close(window, cx));
        assert!(view.status.contains("正在提交"));
    });
    assert!(!cx.has_pending_prompt());
    h.update(cx, |view, window, cx| {
        view.active_database_table_mut().unwrap().submitting = false;
        assert!(!view.guard_database_close(window, cx));
    });
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("继续编辑");
    h.settle(cx);
    h.update(cx, |view, window, cx| {
        assert!(view.active_database_table_mut().unwrap().pending());
        assert!(!view.guard_database_close(window, cx));
    });
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("丢弃并退出");
    cx.run_until_parked();
    assert!(cx.update_window(h.window.into(), |_, _, _| ()).is_err());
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
            ConnectionConfig::Postgres(server)
        } else {
            ConnectionConfig::Mysql(server)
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
            "DROP TABLE IF EXISTS {qualified}; CREATE TABLE {qualified}(id INTEGER PRIMARY KEY,note TEXT DEFAULT '默认'); INSERT INTO {qualified} VALUES(1,'old'),(2,'two')"
        ));
        let h = Harness::new(cx, super::super::Tool::Base64, "工具草稿保留");
        h.update(cx, |view, window, cx| {
            let profile = ConnectionProfile {
                id: "editing".into(),
                name: "数据编辑验收".into(),
                config,
                command: "SELECT 123".into(),
                group: None,
            };
            let mut connection = DatabaseConnection::new(profile, window, cx);
            connection.password = value("PASSWORD");
            view.database.connections.push(connection);
            view.database.active = Some("editing".into());
            cx.notify();
        });
        h.click(cx, ("module", 1usize));
        h.click(cx, "database-connect");
        h.update(cx, |view, window, cx| {
            view.open_database_table("editing".into(), table.clone(), window, cx)
        });
        h.settle(cx);
        double_click(&h, cx, 0, 1);
        input(&h, cx, "UI暂存'\n中文");
        h.click(cx, "database-cell-apply");
        assert_eq!(
            query(&format!("SELECT note FROM {qualified} WHERE id=1")).results[0].rows[0][0].text(),
            "old"
        );
        h.click(cx, ("database-close-table", 0usize));
        h.update(cx, |view, _, _| {
            assert_eq!(view.database.connections[0].browse.tables.len(), 1)
        });
        h.update(cx, |view, _, cx| {
            view.active_database_table_mut()
                .unwrap()
                .grid
                .update(cx, |grid, cx| grid.set_selected_cell(1, 0, cx))
        });
        h.click(cx, "database-row-delete");
        h.click(cx, "database-row-add");
        input(&h, cx, "3");
        h.click(cx, "database-cell-apply");
        double_click(&h, cx, 2, 1);
        input(&h, cx, "new");
        h.click(cx, "database-cell-apply");
        assert_eq!(
            query(&format!("SELECT COUNT(*) FROM {qualified}")).results[0].rows[0][0].text(),
            "2"
        );
        h.click(cx, ("module", 0usize));
        h.click(cx, ("module", 1usize));
        h.update(cx, |view, window, cx| {
            assert!(view.active_database_table_mut().unwrap().pending());
            view.disconnect_database(cx);
            assert!(view.database.connections[0].connected);
            view.refresh_database_table(1, window, cx);
            assert_eq!(
                view.active_database_table_mut()
                    .unwrap()
                    .data
                    .as_ref()
                    .unwrap()
                    .1,
                0
            );
            view.persist(cx);
        });
        let saved = std::fs::read_to_string(h.directory.path().join("workspace.json")).unwrap();
        assert!(!saved.contains("UI暂存"));
        h.update(cx, |view, window, cx| {
            assert!(!view.guard_database_close(window, cx))
        });
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("继续编辑");
        h.settle(cx);
        h.update(cx, |view, _, _| {
            assert!(view.active_database_table_mut().unwrap().pending())
        });
        h.click(cx, "database-table-submit");
        h.update(cx, |view, _, cx| {
            let table = view.active_database_table_mut().unwrap();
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
        h.click(cx, "database-row-add");
        input(&h, cx, "1");
        // Submit also stages unfinished cell input before sending the batch.
        h.click(cx, "database-table-submit");
        h.update(cx, |view, _, _| {
            let table = view.active_database_table_mut().unwrap();
            assert!(table.pending());
            assert!(table.error.as_ref().unwrap().contains("回滚"));
            assert!(!table.uncertain);
        });
        assert_eq!(
            query(&format!("SELECT COUNT(*) FROM {qualified}")).results[0].rows[0][0].text(),
            "2"
        );
        h.click(cx, "database-table-revert");
        h.update(cx, |view, _, cx| {
            assert!(!view.active_database_table_mut().unwrap().pending());
            assert_eq!(view.tabs[0].input.read(cx).value(), "工具草稿保留");
        });
        h.update(cx, |view, window, cx| {
            let table = view.active_database_table_mut().unwrap();
            table.draft.as_mut().unwrap().rows[0].values[1] =
                EditValue::Value(Cell::Text("结果未知时不得重放".into()));
            table.uncertain = true;
            view.submit_database_rows(window, cx);
            view.open_database_cell(
                "editing",
                &TableRef {
                    database: value("DATABASE"),
                    schema: postgres.then(|| "public".into()),
                    name: "devkit_ui_staged_edits".into(),
                },
                0,
                1,
                window,
                cx,
            );
            assert!(view.active_database_table_mut().unwrap().editor.is_none());
            assert!(!view.active_database_table_mut().unwrap().busy);
        });
        assert_eq!(
            query(&format!("SELECT note FROM {qualified} WHERE id=1")).results[0].rows[0][0].text(),
            "UI暂存'\n中文"
        );
        h.click(cx, "database-table-revert");
    }
}
