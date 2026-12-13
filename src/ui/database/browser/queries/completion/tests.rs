use super::{SqlContext, context};
use crate::ui::Tool;
use crate::ui::database::test_support::choose_connection_menu;
use crate::ui::test_support::Harness;
use devkit::database::{ConnectionConfig, ConnectionProfile, DriverKind, SqliteConfig};
use gpui_kit::{AppContext, TestAppContext, px, test::TestWindowExt};
use std::time::{Duration, Instant};

#[test]
fn sql_completion_context_handles_aliases_quotes_and_statement_boundaries() {
    let sql = r#"SELECT 'ignore; FROM nope f'; SELECT f."显示名" FROM sales."Line Items" AS f"#;
    let cursor = sql.find("显示").unwrap() + "显".len();
    let context = SqlContext::at(sql, cursor, DriverKind::Postgres).unwrap();
    assert_eq!(context.prefix, "显");
    assert_eq!(&sql[context.edit], "\"显示名\"");
    assert_eq!(context.alias.unwrap(), ["sales", "Line Items"]);
    assert_eq!(
        context::pg_function_name(r#"sales."Calc.dot"(integer)"#).as_deref(),
        Some("Calc.dot")
    );

    for sql in [
        "SELECT 'se",
        "-- SELECT se",
        "/* SELECT se",
        "SELECT $$select se",
    ] {
        assert!(
            SqlContext::at(sql, sql.len(), DriverKind::Postgres).is_none(),
            "{sql}"
        );
    }
    let sql = "SELECT * FROM archive.item";
    let context = SqlContext::at(sql, sql.len(), DriverKind::Mysql).unwrap();
    assert!(context.relation);
    assert_eq!(context.qualifiers, ["archive"]);
    assert_eq!(context.prefix, "item");
}

#[gpui_kit::test]
fn sqlite_query_editor_sql_completion_uses_catalog_and_keyboard(cx: &mut TestAppContext) {
    use super::super::super::DatabaseConnection;

    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("sql-completion.sqlite");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(
            r#"CREATE TABLE sample (id INTEGER, "display name" TEXT);
        CREATE VIEW sample_view AS SELECT id FROM sample;"#,
        )
        .unwrap();
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "sql-completion".into(),
                name: "SQL completion".into(),
                config: ConnectionConfig::Sqlite(SqliteConfig { path }),
                group: None,
                command: String::new(),
            },
            window,
            cx,
        ));
    });
    cx.simulate_window_resize(h.window.into(), gpui_kit::size(px(1200.), px(720.)));
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let query = h.update(cx, |view, window, cx| {
        view.database_actions()
            .open_query_text("sql-completion", "main", None, String::new(), window, cx)
            .unwrap()
    });
    h.settle(cx);
    let editor = h.update(cx, |view, window, cx| {
        let editor = view.database.connections[0].query_tabs[&query]
            .editor
            .clone();
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        editor
    });
    let press = |cx: &mut TestAppContext, key| {
        cx.update_window(h.window.into(), |_, window, cx| window.press(key, cx))
            .unwrap();
        h.settle(cx);
    };
    let set_sql = |cx: &mut TestAppContext, sql: &str, byte| {
        h.update(cx, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                use gpui_kit::component::input::{Rope, RopeExt};
                editor.set_value(sql, window, cx);
                editor.set_cursor_position(
                    Rope::from_str(sql).offset_to_position(byte),
                    window,
                    cx,
                );
                editor.focus(window, cx);
            })
        });
        h.settle(cx);
    };
    let wait_for = |cx: &mut TestAppContext, expected| {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            h.settle(cx);
            let matches = h.update(cx, |_, window, cx| {
                let menu = editor.read(cx).completion_menu_state();
                menu.open
                    && window.try_find("completion-menu").is_some()
                    && menu
                        .items
                        .first()
                        .is_some_and(|item| item.label == expected)
            });
            if matches {
                break;
            }
            assert!(Instant::now() < end, "missing completion {expected}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let value =
        |cx: &mut TestAppContext| h.update(cx, |_, _, cx| editor.read(cx).value().to_string());

    press(cx, "s");
    press(cx, "e");
    wait_for(cx, "SELECT");
    press(cx, "tab");
    assert_eq!(value(cx), "SELECT");

    set_sql(cx, "SELECT COU", "SELECT COU".len());
    press(cx, "ctrl-space");
    wait_for(cx, "COUNT");
    press(cx, "escape");
    assert!(!h.update(cx, |_, _, cx| editor.read(cx).completion_menu_state().open));
    assert_eq!(value(cx), "SELECT COU");

    set_sql(cx, "SELECT * FROM main", "SELECT * FROM main".len());
    cx.update_window(h.window.into(), |_, window, cx| window.input(".", cx))
        .unwrap();
    wait_for(cx, "sample");
    h.update(cx, |_, _, cx| {
        let menu = editor.read(cx).completion_menu_state();
        assert!(menu.items.iter().any(|item| item.label == "sample_view"));
    });
    press(cx, "down");
    press(cx, "enter");
    assert_eq!(value(cx), "SELECT * FROM main.sample_view");

    let sql = "SELECT s. FROM sample AS s";
    set_sql(cx, sql, "SELECT s.".len());
    press(cx, "ctrl-space");
    wait_for(cx, "display name");
    press(cx, "enter");
    assert_eq!(value(cx), r#"SELECT s."display name" FROM sample AS s"#);

    set_sql(cx, "SELECT 1", "SELECT 1".len());
    press(cx, "tab");
    let sql = value(cx);
    assert!(sql.starts_with("SELECT 1") && sql.len() > "SELECT 1".len());
}
