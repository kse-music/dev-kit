use super::super::tests::Harness;
use super::{Cell, DatabaseState, IndexPath, Store, Tool};
use gpui_kit::TestAppContext;

#[gpui_kit::test]
fn connection_form_validates_before_saving_and_cancel_preserves_tools(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "工具草稿保留");
    h.click(cx, ("module", 1usize));
    h.click(cx, "database-create-first");
    h.update(cx, |view, window, cx| {
        let form = view.database.form.as_ref().unwrap();
        form.host
            .update(cx, |state, cx| state.set_value("", window, cx));
        form.password.update(cx, |state, cx| {
            state.set_value("SYNTHETIC_FORM_PASSWORD", window, cx)
        });
    });
    h.click(cx, "database-form-save");
    h.update(cx, |view, _, _| {
        assert!(view.database.connections.is_empty());
        let form = view.database.form.as_ref().unwrap();
        assert!(form.error);
        assert!(form.message.contains("主机不能为空"));
    });
    h.click(cx, "database-form-cancel");
    h.click(cx, ("module", 0usize));
    h.update(cx, |view, _, cx| {
        assert!(!view.database.form_open());
        assert!(view.database.connections.is_empty());
        assert_eq!(view.tabs[0].input.read(cx).value(), "工具草稿保留");
    });
    let contents = std::fs::read_to_string(h.directory.path().join("workspace.json")).unwrap();
    assert!(!contents.contains("SYNTHETIC_FORM_PASSWORD"));
}

#[gpui_kit::test]
#[ignore = "requires disposable MySQL and PostgreSQL servers"]
fn database_buttons_use_real_connections_results_and_clipboard(cx: &mut TestAppContext) {
    for (prefix, postgres) in [("DEVKIT_TEST_MYSQL", false), ("DEVKIT_TEST_POSTGRES", true)] {
        let value = |name| {
            std::env::var(format!("{prefix}_{name}"))
                .expect("missing disposable database test configuration")
        };
        let password = value("PASSWORD");
        let h = Harness::new(cx, Tool::Base64, "工具区内容");
        h.click(cx, ("module", 1usize));
        h.click(cx, "database-create-first");
        h.update(cx, |view, window, cx| {
            let form = view.database.form.as_ref().unwrap();
            form.kind.update(cx, |state, cx| {
                state.set_selected_index(Some(IndexPath::new(usize::from(postgres))), window, cx)
            });
            for (state, text) in [
                (&form.name, "数据库界面验收".into()),
                (&form.host, value("HOST")),
                (&form.port, value("PORT")),
                (&form.user, value("USER")),
                (&form.database, value("DATABASE")),
                (&form.password, password.clone()),
            ] {
                state.update(cx, |state, cx| state.set_value(text, window, cx));
            }
        });
        h.click(cx, "database-test");
        h.update(cx, |view, _, _| {
            let form = view.database.form.as_ref().unwrap();
            assert!(!form.error, "{}", form.message);
            assert!(form.message.starts_with("连接成功"));
        });
        h.click(cx, "database-form-save");
        h.update(cx, |view, window, cx| {
            assert!(!view.database.form_open());
            let connection = &view.database.connections[0];
            assert!(connection.connected, "{}", connection.message);
            connection.editor.update(cx, |state, cx| state.set_value("SELECT 42 AS answer, '中文结果' AS label, NULL AS optional_value; SELECT 7 AS second_result;", window, cx));
        });
        h.click(cx, "database-execute");
        h.update(cx, |view, _, _| {
            let connection = &view.database.connections[0];
            assert!(!connection.error, "{}", connection.message);
            assert_eq!(connection.execution.results.len(), 2);
            assert_eq!(connection.selected_result, Some(1));
        });
        h.click(cx, ("database-result", 0usize));
        h.update(cx, |view, _, cx| {
            let connection = &view.database.connections[0];
            let grid = connection.grid.read(cx);
            assert_eq!(
                grid.delegate().data.columns,
                ["answer", "label", "optional_value"]
            );
            assert_eq!(
                grid.delegate().data.rows[0],
                [
                    Cell::Text("42".into()),
                    Cell::Text("中文结果".into()),
                    Cell::Null
                ]
            );
            connection
                .grid
                .update(cx, |grid, cx| grid.set_selected_cell(0, 1, cx));
        });
        h.settle(cx);
        h.click(cx, "database-copy-cell");
        cx.update(|cx| {
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().unwrap(),
                "中文结果"
            )
        });
        h.click(cx, "database-copy-result");
        cx.update(|cx| {
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().unwrap(),
                "answer\tlabel\toptional_value\r\n42\t中文结果\tNULL"
            )
        });
        h.update(cx, |view, window, cx| {
            view.database.connections[0].editor.update(cx, |state, cx| {
                state.set_value("SELECT * FROM devkit_ui_missing_table", window, cx)
            });
        });
        h.click(cx, "database-execute");
        h.update(cx, |view, _, _| {
            let connection = &view.database.connections[0];
            assert!(connection.error);
            assert!(connection.connected);
            assert!(connection.execution.results.is_empty());
            assert!(connection.selected_result.is_none());
        });
        h.update(cx, |view, window, cx| {
            view.database.connections[0].editor.update(cx, |state, cx| {
                state.set_value("SELECT 99 AS recovered", window, cx)
            });
        });
        h.click(cx, "database-execute");
        h.click(cx, ("module", 0usize));
        h.update(cx, |view, _, cx| {
            assert_eq!(view.tabs[0].input.read(cx).value(), "工具区内容")
        });
        h.click(cx, ("module", 1usize));
        h.update(cx, |view, _, cx| {
            assert_eq!(
                view.database.connections[0]
                    .grid
                    .read(cx)
                    .delegate()
                    .data
                    .rows[0][0],
                Cell::Text("99".into())
            );
        });
        h.click(cx, "database-disconnect");
        h.update(cx, |view, _, _| {
            assert!(!view.database.connections[0].connected)
        });
        let contents = std::fs::read_to_string(h.directory.path().join("workspace.json")).unwrap();
        assert!(!contents.contains(&password));
        let loaded = Store::at(h.directory.path().join("workspace.json"))
            .load()
            .unwrap();
        assert_eq!(loaded.database.connections.len(), 1);
        assert_eq!(
            loaded.database.connections[0].command,
            "SELECT 99 AS recovered"
        );
        h.update(cx, |view, window, cx| {
            view.database = DatabaseState::new(loaded.database, window, cx);
            let connection = &view.database.connections[0];
            assert!(!connection.connected);
            assert!(connection.password.is_empty());
            assert!(connection.execution.results.is_empty());
            assert_eq!(connection.editor.read(cx).value(), "SELECT 99 AS recovered");
        });
    }
}
