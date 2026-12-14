use super::super::test_support::object_list_row;
use super::{
    ConnectionConfig, ConnectionProfile, DatabaseConnection, Node, Object, Section, SqliteConfig,
    Tool,
};
use crate::ui::{
    database::test_support::{choose_connection_menu, choose_tree_menu},
    test_support::{Harness, assert_window_titlebar},
};
use gpui_kit::{AnyWindowHandle, AppContext, ElementId, TestAppContext, test::TestWindowExt};
use std::time::Duration;

fn fixture(cx: &mut TestAppContext) -> Harness {
    let h = Harness::new(cx, Tool::Base64, "");
    for id in ["source", "destination"] {
        let path = h.directory.path().join(format!("{id}.sqlite"));
        let db = rusqlite::Connection::open(&path).unwrap();
        if id == "source" {
            db.execute_batch("CREATE TABLE books(id INTEGER PRIMARY KEY,title TEXT); INSERT INTO books VALUES(7,'示例');CREATE TABLE more(id INTEGER);").unwrap();
        }
        h.update(cx, |wb, w, cx| {
            wb.database.connections.push(DatabaseConnection::new(
                ConnectionProfile {
                    id: id.into(),
                    name: id.into(),
                    config: ConnectionConfig::Sqlite(SqliteConfig { path }),
                    group: None,
                    command: String::new(),
                },
                w,
                cx,
            ))
        });
    }
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    h
}

fn popup(h: &Harness, cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.update(|cx| {
        *cx.windows()
            .iter()
            .find(|win| win.window_id() != h.window.window_id())
            .expect("独立数据传输窗口")
    })
}
fn click(cx: &mut TestAppContext, win: AnyWindowHandle, id: &'static str) {
    cx.update_window(win, |_, w, cx| {
        w.render_frame(cx);
        w.click(id, cx)
    })
    .unwrap();
    cx.run_until_parked()
}
fn wait(cx: &mut TestAppContext, win: AnyWindowHandle, id: &'static str, expected: &str) {
    let end = std::time::Instant::now() + Duration::from_secs(12);
    loop {
        cx.run_until_parked();
        let label = cx
            .update_window(win, |_, w, cx| {
                w.render_frame(cx);
                let value = w
                    .try_find(id)
                    .and_then(|el| el.label().map(str::to_owned))
                    .unwrap_or_default();
                let error = w
                    .try_find("dt-error")
                    .and_then(|el| el.label().map(str::to_owned))
                    .unwrap_or_default();
                format!("{value} {error}")
            })
            .unwrap();
        if label.contains(expected) {
            return;
        }
        assert!(
            std::time::Instant::now() < end,
            "{id} expected {expected}: {label}"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}
fn node(h: &Harness, cx: &mut TestAppContext, object: Object) -> ElementId {
    h.update(cx, |wb, _, _| {
        Node::find(&wb.database.connections[0].browse.catalog.nodes, &object)
            .unwrap()
            .element_id()
            .into()
    })
}

#[gpui_kit::test]
fn data_transfer_menu_opens_independent_window_and_exports_selected_table(cx: &mut TestAppContext) {
    let h = fixture(cx);
    choose_connection_menu(&h, cx, 0, "数据传输…");
    let win = popup(&h, cx);
    assert_window_titlebar(cx, win);
    wait(cx, win, "dt-source-info", "共 2 张表");
    click(cx, win, "dt-close");
    let main = node(&h, cx, Object::Database("main".into()));
    choose_tree_menu(&h, cx, main.clone(), "数据传输…");
    let win = popup(&h, cx);
    wait(cx, win, "dt-source-info", "共 2 张表");
    click(cx, win, "dt-close");
    choose_tree_menu(&h, cx, main, "打开数据库");
    let folder = node(
        &h,
        cx,
        Object::Folder {
            database: "main".into(),
            section: Section::Tables,
        },
    );
    h.click(cx, folder);
    let table = object_list_row(&h, cx, "books");
    choose_tree_menu(&h, cx, table, "数据传输…");
    let win = popup(&h, cx);
    wait(cx, win, "dt-source-info", "已选表 books");
    click(cx, win, "dt-options");
    click(cx, win, "dt-apply-options");
    click(cx, win, "dt-file");
    click(cx, win, "dt-close");
    click(cx, win, "confirm-cancel");
    click(cx, win, "dt-browse");
    let path = h.directory.path().join("books.sql");
    h.save_to(cx, &path);
    click(cx, win, "dt-next");
    click(cx, win, "dt-next");
    click(cx, win, "dt-run");
    wait(cx, win, "dt-result", "传输完成");
    let restored = rusqlite::Connection::open_in_memory().unwrap();
    restored
        .execute_batch(&std::fs::read_to_string(path).unwrap())
        .unwrap();
    assert_eq!(
        restored
            .query_row("SELECT title FROM books WHERE id=7", [], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "示例"
    );
    assert!(restored.prepare("SELECT * FROM more").is_err());
    click(cx, win, "dt-close");
    h.update(cx, |wb, _, _| {
        let browse = &wb.database.connections[0].browse;
        assert!(browse.tabs.tables.is_empty());
        assert!(!browse.operations.submitting());
    });
}

#[gpui_kit::test]
fn data_transfer_selects_another_connection_and_preserves_existing_tables(cx: &mut TestAppContext) {
    let h = fixture(cx);
    let dest = rusqlite::Connection::open(h.directory.path().join("destination.sqlite")).unwrap();
    dest.execute_batch("CREATE TABLE more(item); INSERT INTO more VALUES(52)")
        .unwrap();
    choose_connection_menu(&h, cx, 0, "数据传输…");
    let win = popup(&h, cx);
    wait(cx, win, "dt-source-info", "共 2 张表");
    cx.update_window(win, |_, w, cx| {
        w.render_frame(cx);
        w.click(("dt-picker", 3usize), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(win, |_, w, cx| {
        w.render_frame(cx);
        w.press("down", cx);
        w.press("down", cx);
        w.press("enter", cx);
    })
    .unwrap();
    wait(cx, win, "dt-target-info", "目标已有 1 张表");
    click(cx, win, "dt-next");
    click(cx, win, "dt-all");
    click(cx, win, "dt-next");
    click(cx, win, "dt-run");
    wait(cx, win, "dt-result", "传输完成 · 1 张表 · 1 行");
    assert_eq!(
        dest.query_row("SELECT item FROM more", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        52
    );
    assert_eq!(
        dest.query_row("SELECT title FROM books WHERE id=7", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "示例"
    );
    click(cx, win, "dt-reset");
    wait(cx, win, "dt-target-info", "目标已有 2 张表");
    click(cx, win, "dt-replace");
    click(cx, win, "dt-next");
    click(cx, win, "dt-next");
    click(cx, win, "dt-run");
    click(cx, win, "confirm-cancel");
    assert_eq!(
        dest.query_row("SELECT item FROM more", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        52
    );
    click(cx, win, "dt-run");
    click(cx, win, "confirm-action");
    wait(cx, win, "dt-result", "传输完成 · 2 张表");
    assert_eq!(
        dest.query_row("SELECT count(id) FROM more", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    click(cx, win, "dt-close");
}

#[gpui_kit::test]
fn data_transfer_schema_menu_prefills_the_whole_path_even_on_catalog_failure(
    cx: &mut TestAppContext,
) {
    let h = Harness::new(cx, Tool::Base64, "");
    let schema = Object::Schema {
        database: "shop".into(),
        name: "sales".into(),
    };
    h.update(cx, |wb, w, cx| {
        // Invalid host fails local validation before any network connection.
        let mut c = DatabaseConnection::new(
            ConnectionProfile {
                id: "test-pg".into(),
                name: "测试连接".into(),
                group: None,
                command: String::new(),
                config: ConnectionConfig::postgres(super::ServerConfig {
                    host: String::new(),
                    port: 5432,
                    user: "fixture".into(),
                    database: "shop".into(),
                    tls: false,
                }),
            },
            w,
            cx,
        );
        c.main.connected = true;
        c.browse.catalog.expanded = true;
        let mut database = Node::new(Object::Database("shop".into()));
        database.expanded = true;
        database.loaded = true;
        database.children.push(Node::new(schema.clone()));
        c.browse.catalog.nodes.push(database);
        wb.database.connections.push(c);
    });
    h.click(cx, ("module", 1usize));
    let id = node(&h, cx, schema);
    choose_tree_menu(&h, cx, id, "数据传输…");
    let win = popup(&h, cx);
    wait(cx, win, "dt-source-info", "加载目录失败");
    wait(
        cx,
        win,
        "dt-source-scope",
        "测试连接 · PostgreSQL / shop / sales",
    );
    cx.update_window(win, |_, w, _| {
        assert_eq!(w.find("dt-next").disabled(), Some(true))
    })
    .unwrap();
    click(cx, win, "dt-close");
}
