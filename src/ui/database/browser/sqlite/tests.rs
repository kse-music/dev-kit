use super::super::test_support::object_list_row;
use super::{ConnectionConfig, Node, Object, Section, TableRef, Tool};
use crate::ui::{
    database::test_support::{
        check_disabled_item, choose_connection_menu, choose_tree_menu, save_named_query,
    },
    test_support::{Harness, assert_window_titlebar},
};
use gpui_kit::{AppContext, TestAppContext, px, test::TestWindowExt};

#[gpui_kit::test]
fn sqlite_object_toolbar_targets_the_filtered_table(cx: &mut TestAppContext) {
    use super::{ConnectionProfile, DatabaseConnection, DatabasePage, SqliteConfig, TableMode};
    use crate::ui::database::test_support::{choose_transfer_format, save_transfer_export};

    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("object-toolbar.sqlite");
    let fixture = rusqlite::Connection::open(&path).unwrap();
    fixture
        .execute_batch(
            "CREATE TABLE first (id INTEGER PRIMARY KEY);
         CREATE TABLE Second (id INTEGER PRIMARY KEY);
         INSERT INTO Second VALUES (42);",
        )
        .unwrap();
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "object-toolbar".into(),
                name: "对象工具栏".into(),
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
    let main = h.update(cx, |view, _, _| {
        Node::find(
            &view.database.connections[0].browse.catalog.nodes,
            &Object::Database("main".into()),
        )
        .unwrap()
        .element_id()
    });
    choose_tree_menu(&h, cx, main, "打开数据库");
    h.update(cx, |_, window, _| {
        let toolbar = window.find("database-object-toolbar").bounds();
        let table = window.find("database-objects").bounds();
        let search = window.find("database-object-search").bounds();
        let export = window.find("object-export-data").bounds();
        assert!(toolbar.bottom() <= table.top() && export.right() <= search.left());
    });
    h.click(cx, "object-open-table");
    h.click(cx, "object-new-table");
    h.update(cx, |view, _, _| {
        let browse = &view.database.connections[0].browse;
        let DatabasePage::NewTable(key) = browse.tabs.page else {
            panic!("new table design expected")
        };
        assert_eq!(browse.tabs.designs[&key].database, "main");
        assert!(browse.tabs.tables.is_empty());
    });
    h.click(cx, "database-objects-page");
    let first = object_list_row(&h, cx, "first");
    h.click(cx, first);
    h.click(cx, "database-object-search");
    cx.update_window(h.window.into(), |_, window, cx| {
        window.input("  SECOND  ", cx)
    })
    .unwrap();
    h.settle(cx);
    h.click(cx, "object-drop-table");
    assert!(h.confirmation(cx).is_none());
    h.update(cx, |view, window, _| {
        assert!(
            view.database.connections[0]
                .browse
                .catalog
                .list_selection
                .is_none()
        );
        assert!(
            window
                .try_find(("database-object-list-row", 1usize))
                .is_none()
        );
    });
    h.click(cx, ("database-object-list-row", 0usize));
    h.click(cx, "object-open-table");
    h.update(cx, |view, _, _| {
        let page = view.database.active_database_table_mut().unwrap();
        assert!(page.mode == TableMode::Data);
        assert_eq!(page.object.name, "Second");
    });
    h.click(cx, "database-objects-page");
    h.click(cx, "object-design-table");
    h.update(cx, |view, _, _| {
        let page = view.database.active_database_table_mut().unwrap();
        assert!(page.mode == TableMode::Structure);
        assert_eq!(page.object.name, "Second");
    });
    h.click(cx, "database-objects-page");
    h.click(cx, "object-import-data");
    h.update(cx, |_, window, _| {
        assert!(window.find("pg-transfer-csv").visible())
    });
    h.click(cx, "transfer-close");
    h.click(cx, "object-export-data");
    choose_transfer_format(&h, cx, "pg-transfer-csv");
    let output = h.directory.path().join("second.csv");
    save_transfer_export(&h, cx, &output);
    assert_eq!(std::fs::read_to_string(output).unwrap(), "id\r\n42\r\n");
    h.click(cx, "object-drop-table");
    assert_eq!(
        h.confirmation(cx).unwrap().1,
        "将永久删除这张表及其全部记录。"
    );
    h.answer_confirmation(cx, "取消");
    h.settle(cx);
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "重命名表");
    cx.update_window(h.window.into(), |_, window, cx| {
        window.input("renamed", cx);
        window.press("enter", cx);
    })
    .unwrap();
    h.settle(cx);
    assert_eq!(
        fixture
            .query_row("SELECT id FROM renamed", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        42,
    );
    h.update(cx, |_, window, _| {
        assert!(
            window
                .try_find(("database-object-list-row", 0usize))
                .is_none()
        );
    });
    super::super::test_support::press(&h, cx, "delete");
    h.click(cx, "object-drop-table");
    assert!(h.confirmation(cx).is_none());
    cx.update_window(h.window.into(), |_, window, cx| {
        window.within("database-object-search").click("clean", cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert!(window.find(("database-object-list-row", 1usize)).visible())
    });
}

#[gpui_kit::test]
fn object_column_drag_resizes_rows_and_columns_scroll_together(cx: &mut TestAppContext) {
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};
    use gpui_kit::{Pixels, ScrollDelta, point, size};

    let h = Harness::new(cx, Tool::Base64, "");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    let path = h.directory.path().join("object-widths.sqlite");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE sample_objects (id INTEGER);")
        .unwrap();
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "object-widths".into(),
                name: "object widths".into(),
                group: None,
                command: String::new(),
                config: ConnectionConfig::Sqlite(SqliteConfig { path }),
            },
            window,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let main = h.update(cx, |view, _, _| {
        Node::find(
            &view.database.connections[0].browse.catalog.nodes,
            &Object::Database("main".into()),
        )
        .unwrap()
        .element_id()
    });
    choose_tree_menu(&h, cx, main, "打开数据库");

    let column_bounds = |cx: &mut TestAppContext, column| {
        h.update(cx, |_, window, _| {
            let header = window.find(("database-object-column", column)).bounds();
            let cell = window
                .within(("database-object-list-row", 0usize))
                .find(("database-object-cell", column))
                .bounds();
            assert_eq!(header.left(), cell.left());
            assert_eq!(header.size.width, cell.size.width);
            header
        })
    };
    let drag_first = |cx: &mut TestAppContext, target: fn(Pixels, Pixels) -> Pixels| {
        cx.update_window(h.window.into(), |_, window, cx| {
            let viewport = window.find("database-objects").bounds();
            let start = window
                .find(("database-object-column-resize", 0usize))
                .bounds()
                .center();
            window.drag(start, point(target(start.x, viewport.right()), start.y), cx);
        })
        .unwrap();
        h.settle(cx);
    };
    let initial = column_bounds(cx, 0usize);
    drag_first(cx, |x, _| x - px(75.));
    assert_eq!(
        column_bounds(cx, 0usize).size.width,
        initial.size.width - px(75.)
    );
    assert_eq!(column_bounds(cx, 1usize).left(), initial.right() - px(75.));

    drag_first(cx, |x, _| x - px(130.));
    assert_eq!(column_bounds(cx, 0usize).size.width, px(48.));
    drag_first(cx, |_, right| right - px(80.));
    let last_before_scroll = column_bounds(cx, 3usize);
    cx.update_window(h.window.into(), |_, window, cx| {
        let viewport = window.find("database-objects").bounds();
        assert!(last_before_scroll.left() > viewport.right());
        window.scroll(
            "database-objects",
            ScrollDelta::Pixels(point(-px(800.), px(0.))),
            cx,
        );
    })
    .unwrap();
    h.settle(cx);
    let last_after_scroll = column_bounds(cx, 3usize);
    h.update(cx, |_, window, _| {
        let viewport = window.find("database-objects").bounds();
        assert!(last_after_scroll.left() < last_before_scroll.left());
        assert!(last_after_scroll.right() <= viewport.right() + px(1.));
    });
}

#[gpui_kit::test]
fn database_tab_strip_reveals_new_tabs_and_scrolls_with_the_wheel(cx: &mut TestAppContext) {
    use super::super::{DatabasePage, test_support::double_click};
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};
    use gpui_kit::{ScrollDelta, point, size};

    let h = Harness::new(cx, Tool::Base64, "");
    cx.simulate_window_resize(h.window.into(), size(px(1024.), px(720.)));
    let path = h.directory.path().join("overflow.sqlite");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE early (id INTEGER); CREATE TABLE late (id INTEGER);")
        .unwrap();
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "overflow".into(),
                name: "overflow".into(),
                group: None,
                command: String::new(),
                config: ConnectionConfig::Sqlite(SqliteConfig { path }),
            },
            window,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let node_id = |cx: &mut TestAppContext, object: Object| {
        h.update(cx, |view, _, _| {
            Node::find(&view.database.connections[0].browse.catalog.nodes, &object)
                .unwrap()
                .element_id()
        })
    };
    let main = node_id(cx, Object::Database("main".into()));
    choose_tree_menu(&h, cx, main.clone(), "打开数据库");
    let tables = node_id(
        cx,
        Object::Folder {
            database: "main".into(),
            section: Section::Tables,
        },
    );
    let open_table = |cx: &mut TestAppContext, name| {
        h.click(cx, tables.clone());
        let row = object_list_row(&h, cx, name);
        double_click(&h, cx, row);
    };
    open_table(cx, "early");
    h.update(cx, |view, window, cx| {
        for _ in 0..16 {
            view.database_actions()
                .new_sql_query("overflow", "main", window, cx);
        }
    });
    h.settle(cx);

    let assert_right = |cx: &mut TestAppContext, query| {
        h.update(cx, |view, window, _| {
            let scroll = &view.database.tabs.scroll;
            assert!(scroll.max_offset().x > px(0.));
            assert_eq!(scroll.offset().x, -scroll.max_offset().x);
            let strip = window.find("database-pages").bounds();
            let tab = window.find(("sql-query-tab", query));
            assert!(tab.visible());
            assert!(tab.bounds().left() >= strip.left());
            assert!(tab.bounds().right() <= strip.right() + px(1.));
            scroll.offset().x
        })
    };
    let right = assert_right(cx, 15usize);
    let offset =
        |cx: &mut TestAppContext| h.update(cx, |view, _, _| view.database.tabs.scroll.offset().x);
    let wheel = |cx: &mut TestAppContext, lines| {
        cx.update_window(h.window.into(), |_, window, cx| {
            window.scroll("database-pages", ScrollDelta::Lines(point(0., lines)), cx);
        })
        .unwrap();
    };
    wheel(cx, 4.);
    assert!(offset(cx) > right);
    wheel(cx, -4.);
    assert_right(cx, 15usize);
    wheel(cx, 1000.);
    assert_eq!(offset(cx), px(0.));
    h.click(cx, ("sql-query-tab", 0usize));
    assert_eq!(offset(cx), px(0.));

    choose_tree_menu(&h, cx, main, "新建查询");
    assert!(assert_right(cx, 16usize) < right);

    open_table(cx, "late");
    let assert_table_visible = |cx: &mut TestAppContext, index| {
        h.update(cx, |view, window, _| {
            let browse = &view.database.connections[0].browse;
            assert_eq!(browse.tabs.tables.len(), 2);
            assert!(browse.tabs.page == DatabasePage::Table(index));
            let strip = window.find("database-pages").bounds();
            let tab = window.find(("database-table-page", index));
            assert!(tab.visible(), "table tab {index} should be visible");
            assert!(tab.bounds().left() >= strip.left());
            assert!(tab.bounds().right() <= strip.right() + px(1.));
        });
    };
    assert_table_visible(cx, 1usize);
    h.update(cx, |_, window, _| {
        assert!(!window.find(("database-table-page", 0usize)).visible())
    });
    open_table(cx, "early");
    assert_table_visible(cx, 0usize);
    let first_offset = offset(cx);
    open_table(cx, "early");
    assert_eq!(offset(cx), first_offset);
    h.update(cx, |_, window, _| {
        assert!(!window.find(("database-table-page", 1usize)).visible())
    });
    open_table(cx, "late");
    assert_table_visible(cx, 1usize);
}

#[gpui_kit::test]
fn database_tabs_follow_opening_order_across_connections(cx: &mut TestAppContext) {
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};
    use gpui_kit::{MouseButton, size, test::ClickOptions};

    let h = Harness::new(cx, Tool::Base64, "");
    cx.simulate_window_resize(h.window.into(), size(px(1520.), px(760.)));
    for (id, value) in [("first", 11), ("second", 22)] {
        let path = h.directory.path().join(format!("{id}.sqlite"));
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(&format!(
                "CREATE TABLE sample (id INTEGER PRIMARY KEY); INSERT INTO sample VALUES ({value});"
            ))
            .unwrap();
        h.update(cx, |view, window, cx| {
            view.database.connections.push(DatabaseConnection::new(
                ConnectionProfile {
                    id: id.into(),
                    name: id.into(),
                    group: None,
                    command: String::new(),
                    config: ConnectionConfig::Sqlite(SqliteConfig { path }),
                },
                window,
                cx,
            ));
        });
    }
    h.click(cx, ("module", 1usize));
    let mut databases = Vec::new();
    for index in 0..2 {
        choose_connection_menu(&h, cx, index, "打开连接");
        let main = h.update(cx, |view, _, _| {
            Node::find(
                &view.database.connections[index].browse.catalog.nodes,
                &Object::Database("main".into()),
            )
            .unwrap()
            .element_id()
        });
        choose_tree_menu(&h, cx, main.clone(), "打开数据库");
        choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "打开表");
        databases.push(main);
    }
    for index in [1, 0] {
        choose_tree_menu(&h, cx, databases[index].clone(), "新建查询");
    }
    let [[first_table, first_query], [second_table, second_query]] = h.update(cx, |view, _, _| {
        [0, 1].map(|index| {
            let connection = &view.database.connections[index];
            [
                ("database-tab", connection.browse.tabs.tables[0].tab_order),
                ("database-tab", connection.query_tabs[&0].tab_order.unwrap()),
            ]
        })
    });
    let assert_order = |cx: &mut TestAppContext| {
        h.update(cx, |_, window, _| {
            let objects = window.find("database-objects-page").bounds();
            let first_table = window
                .within(first_table)
                .find(("database-table-page", 0usize))
                .bounds();
            let second_table = window
                .within(second_table)
                .find(("database-table-page", 0usize))
                .bounds();
            let second_query = window
                .within(second_query)
                .find(("sql-query-tab", 0usize))
                .bounds();
            let first_query = window
                .within(first_query)
                .find(("sql-query-tab", 0usize))
                .bounds();
            assert_eq!(objects.right(), first_table.left());
            assert_eq!(first_table.right(), second_table.left());
            assert_eq!(second_table.right(), second_query.left());
            assert_eq!(second_query.right(), first_query.left());
        });
    };
    assert_order(cx);

    let click_tab = |cx: &mut TestAppContext, scope, target, button| {
        cx.update_window(h.window.into(), |_, window, cx| {
            window.within(scope).click_with_options(
                (target, 0usize),
                ClickOptions::new().with_button(button),
                cx,
            );
        })
        .unwrap();
        h.settle(cx);
    };
    let assert_table = |cx: &mut TestAppContext, id, value| {
        h.update(cx, |view, _, cx| {
            assert_eq!(view.database.active.as_deref(), Some(id));
            let table = view.database.active_database_table_mut().unwrap();
            assert_eq!(table.object.name, "sample");
            assert_eq!(table.grid.read(cx).delegate().data.rows[0][0].text(), value);
        });
    };
    click_tab(cx, first_table, "database-table-page", MouseButton::Left);
    assert_table(cx, "first", "11");
    click_tab(cx, second_table, "database-table-page", MouseButton::Left);
    assert_table(cx, "second", "22");
    assert_order(cx);

    click_tab(cx, first_query, "sql-query-tab", MouseButton::Left);
    h.update(cx, |view, _, _| {
        assert_eq!(view.database.active.as_deref(), Some("first"));
    });
    cx.update_window(h.window.into(), |_, window, cx| {
        window.input("SELECT id FROM sample", cx);
    })
    .unwrap();
    h.click(cx, "database-execute");
    h.update(cx, |view, _, cx| {
        let first = &view.database.connections[0].query_tabs[&0];
        let second = &view.database.connections[1].query_tabs[&0];
        assert_eq!(first.execution.results[0].rows[0][0].text(), "11");
        assert!(second.editor.read(cx).value().is_empty());
    });

    click_tab(cx, second_table, "database-table-page", MouseButton::Left);
    click_tab(cx, first_query, "sql-query-tab", MouseButton::Middle);
    h.click(cx, "query-close-cancel");
    assert_table(cx, "second", "22");
    click_tab(cx, first_query, "sql-query-close", MouseButton::Middle);
    h.click(cx, "query-close-discard");
    assert_table(cx, "second", "22");
    h.update(cx, |view, window, _| {
        assert!(view.database.connections[0].query_tabs.is_empty());
        assert!(
            window
                .within(second_query)
                .find(("sql-query-tab", 0usize))
                .visible()
        );
    });

    click_tab(cx, first_table, "database-table-page", MouseButton::Left);
    click_tab(cx, second_table, "database-close-table", MouseButton::Left);
    assert_table(cx, "first", "11");
    h.update(cx, |view, _, _| {
        assert!(view.database.connections[1].browse.tabs.tables.is_empty())
    });
    h.click(cx, databases[1].clone());
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "打开表");
    h.update(cx, |view, window, _| {
        let reopened = (
            "database-tab",
            view.database.connections[1].browse.tabs.tables[0].tab_order,
        );
        let query = window
            .within(second_query)
            .find(("sql-query-tab", 0usize))
            .bounds();
        let table = window
            .within(reopened)
            .find(("database-table-page", 0usize))
            .bounds();
        assert_eq!(query.right(), table.left());
    });
    choose_connection_menu(&h, cx, 1, "关闭连接");
    h.update(cx, |_, window, _| {
        assert!(window.try_find(("sql-query-tab", 0usize)).is_none());
        assert!(
            window
                .within(first_table)
                .find(("database-table-page", 0usize))
                .visible()
        );
    });
    click_tab(cx, first_table, "database-table-page", MouseButton::Left);
    assert_table(cx, "first", "11");
}

#[gpui_kit::test]
fn sqlite_filter_panel_and_file_wizards_apply_only_on_confirmation(cx: &mut TestAppContext) {
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};
    use crate::ui::database::test_support::{
        choose_transfer_format, finish_transfer, review_transfer_import, save_transfer_export,
    };
    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("view-workflows.sqlite");
    let fixture = rusqlite::Connection::open(&path).unwrap();
    fixture
        .execute_batch(
            "CREATE TABLE sample (id INTEGER PRIMARY KEY, label TEXT, note TEXT);
        INSERT INTO sample VALUES (1,'alpha',NULL),(2,'beta',''),(3,'gamma','third');",
        )
        .unwrap();
    h.update(cx, |wb, w, cx| {
        wb.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "view-workflows".into(),
                name: "表数据流程验收".into(),
                group: None,
                command: String::new(),
                config: ConnectionConfig::Sqlite(SqliteConfig { path }),
            },
            w,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let database = h.update(cx, |wb, _, _| {
        Node::find(
            &wb.database.connections[0].browse.catalog.nodes,
            &Object::Database("main".into()),
        )
        .unwrap()
        .element_id()
    });
    choose_tree_menu(&h, cx, database, "打开数据库");
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "打开表");
    let ids = |cx: &mut TestAppContext| {
        h.update(cx, |wb, _, cx| {
            wb.database
                .active_database_table_mut()
                .unwrap()
                .grid
                .read(cx)
                .delegate()
                .data
                .rows
                .iter()
                .map(|row| row[0].text())
                .collect::<Vec<_>>()
        })
    };
    let type_text = |cx: &mut TestAppContext, value: &str| {
        cx.update_window(h.window.into(), |_, w, cx| {
            w.press("ctrl-a", cx);
            w.input(value, cx);
        })
        .unwrap();
        h.settle(cx);
    };
    h.click(cx, "database-table-find");
    h.update(cx, |_, w, _| {
        let heading = w.find("table-filter-heading").bounds();
        let title = w.find("table-filter-title").bounds();
        let mode = w.within("table-filter-mode").find(1usize).bounds();
        let criteria = w.find("table-filter-criteria").bounds();
        let sort = w.find("table-filter-sort-row").bounds();
        let sort_title = w.find("table-filter-sort-title").bounds();
        let sort_add = w.find("table-sort-add").bounds();
        let actions = w.find("table-filter-actions").bounds();
        assert!(mode.left() > title.right());
        assert!((mode.center().y - title.center().y).abs() <= px(2.));
        assert!(heading.bottom() <= criteria.top());
        assert!(criteria.bottom() <= sort.top() && sort.bottom() <= actions.top());
        assert!(sort_add.left() >= sort_title.right());
        assert!((sort_add.center().y - sort_title.center().y).abs() <= px(2.));
        assert!(w.try_find("table-filter-edited").is_none());
    });
    h.click(cx, "mysql-add-filter");
    h.update(cx, |_, w, _| {
        let field = w.find(("mysql-filter-column", 0usize)).bounds();
        let operator = w.find(("mysql-filter-op", 0usize)).bounds();
        let value = w.find(("mysql-filter-value", 0usize)).bounds();
        let add = w.find("mysql-add-filter").bounds();
        assert!(field.right() <= operator.left());
        assert!(operator.right() <= value.left() && value.right() <= add.left());
        assert!(value.size.width < px(120.));
        assert!((field.center().y - add.center().y).abs() <= px(2.));
        assert!(w.find("table-filter-edited").visible());
    });
    h.click(cx, ("mysql-filter-value", 0usize));
    type_text(cx, "1");
    h.click(cx, "mysql-add-filter");
    h.click(cx, ("mysql-filter-value", 1usize));
    type_text(cx, "2");
    h.click(cx, "table-filter-join");
    h.click(cx, "table-sort-add");
    h.click(cx, ("table-sort-direction", 0usize));
    h.click(cx, "table-sort-add");
    assert_eq!(ids(cx), ["1", "2", "3"]);
    h.click(cx, "table-filter-apply");
    assert_eq!(ids(cx), ["2", "1"]);
    h.update(cx, |_, w, _| {
        assert!(w.try_find("table-filter-edited").is_none())
    });
    cx.update_window(h.window.into(), |_, w, cx| {
        w.within("table-filter-mode").click(1usize, cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |_, w, _| {
        let title = w.find("table-filter-sort-title").bounds();
        let editor = w.find("table-sql-sort-text").bounds();
        assert!(editor.left() >= title.right());
        assert!((editor.center().y - title.center().y).abs() <= px(2.));
    });
    h.click(cx, "table-sql-filter-text");
    type_text(cx, "label = 'beta'; DELETE FROM sample");
    h.click(cx, "table-filter-apply");
    assert_eq!(ids(cx), ["2", "1"]);
    h.update(cx, |wb, _, _| {
        assert!(
            wb.database
                .active_database_table_mut()
                .unwrap()
                .error
                .as_deref()
                .unwrap()
                .contains("不支持")
        );
    });
    h.click(cx, "table-sql-filter-text");
    type_text(cx, "label = 'beta' AND id > 1");
    h.click(cx, "table-filter-apply");
    assert_eq!(ids(cx), ["2"]);

    h.click(cx, "database-table-export");
    h.click(cx, "transfer-scope-page");
    choose_transfer_format(&h, cx, "pg-transfer-csv");
    let page = h.directory.path().join("filtered.csv");
    h.save_to(cx, &page);
    assert!(!page.exists());
    h.click(cx, "transfer-next");
    h.click(cx, "transfer-headings");
    finish_transfer(&h, cx);
    assert_eq!(std::fs::read_to_string(page).unwrap(), "2,beta,\r\n");

    h.click(cx, "database-table-export");
    choose_transfer_format(&h, cx, "pg-transfer-tsv");
    let full = h.directory.path().join("all.tsv");
    save_transfer_export(&h, cx, &full);
    assert!(
        std::fs::read_to_string(full)
            .unwrap()
            .contains("1\talpha\t\\N\r\n")
    );
    h.click(cx, "database-table-export");
    choose_transfer_format(&h, cx, "pg-transfer-xlsx");
    let excel = h.directory.path().join("all.xlsx");
    save_transfer_export(&h, cx, &excel);
    use calamine::{Data, Reader, Xlsx};
    let mut workbook: Xlsx<_> = calamine::open_workbook(&excel).unwrap();
    let sheet = workbook.worksheet_range_at(0).unwrap().unwrap();
    assert_eq!(sheet.height(), 4);
    assert_eq!(sheet.get_value((1, 1)), Some(&Data::String("alpha".into())));

    let input = h.directory.path().join("incoming.csv");
    std::fs::write(&input, "label,id,note\r\nnew row,4,\\N\r\n").unwrap();
    h.click(cx, "database-table-import");
    choose_transfer_format(&h, cx, "pg-transfer-csv");
    review_transfer_import(&h, cx, &input);
    let count = || {
        fixture
            .query_row("SELECT COUNT(*) FROM sample", [], |row| {
                row.get::<_, i32>(0)
            })
            .unwrap()
    };
    assert_eq!(count(), 3);
    h.click(cx, "transfer-close");
    assert_eq!(count(), 3);
    h.click(cx, "database-table-import");
    choose_transfer_format(&h, cx, "pg-transfer-csv");
    review_transfer_import(&h, cx, &input);
    finish_transfer(&h, cx);
    assert_eq!(count(), 4);
    assert_eq!(
        fixture
            .query_row("SELECT label, note FROM sample WHERE id=4", [], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })
            .unwrap(),
        ("new row".into(), None)
    );

    std::fs::write(
        &input,
        "id,label\r\n5,should roll back\r\n4,duplicate key\r\n",
    )
    .unwrap();
    h.click(cx, "database-table-import");
    choose_transfer_format(&h, cx, "pg-transfer-csv");
    review_transfer_import(&h, cx, &input);
    finish_transfer(&h, cx);
    assert_eq!(count(), 4);
    h.update(cx, |wb, _, _| {
        assert!(
            wb.status.error && wb.status.message.contains("回滚"),
            "{}",
            wb.status.message
        )
    });
}

#[gpui_kit::test]
fn sqlite_catalog_refresh_reloads_each_object_list(cx: &mut TestAppContext) {
    use super::super::test_support::press;
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};

    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("refresh-catalog.sqlite");
    let fixture = rusqlite::Connection::open(&path).unwrap();
    fixture
        .execute_batch("CREATE TABLE sample(id INTEGER PRIMARY KEY, label TEXT);")
        .unwrap();
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "sqlite-catalog".into(),
                name: "SQLite 目录刷新".into(),
                group: None,
                command: String::new(),
                config: ConnectionConfig::Sqlite(SqliteConfig { path }),
            },
            window,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let database = Object::Database("main".into());
    let node_id = |cx: &mut TestAppContext, object: &Object| {
        h.update(cx, |view, _, _| {
            Node::find(&view.database.connections[0].browse.catalog.nodes, object)
                .unwrap()
                .element_id()
        })
    };
    let main = node_id(cx, &database);
    h.click(cx, main.clone());
    h.update(cx, |_, window, _| {
        assert_eq!(
            window.find("database-object-refresh").disabled(),
            Some(true)
        )
    });
    choose_tree_menu(&h, cx, main, "打开数据库");

    for (section, name, sql) in [
        (
            Section::Tables,
            "refresh_table",
            "CREATE TABLE refresh_table(id INTEGER);",
        ),
        (
            Section::Views,
            "refresh_view",
            "CREATE VIEW refresh_view AS SELECT id FROM sample;",
        ),
        (
            Section::Indexes,
            "refresh_index",
            "CREATE INDEX refresh_index ON sample(label);",
        ),
        (
            Section::Triggers,
            "refresh_trigger",
            "CREATE TRIGGER refresh_trigger AFTER INSERT ON sample BEGIN SELECT 1; END;",
        ),
    ] {
        let folder = Object::Folder {
            database: "main".into(),
            section: section.clone(),
        };
        let folder_id = node_id(cx, &folder);
        h.click(cx, folder_id.clone());
        fixture.execute_batch(sql).unwrap();
        match section {
            Section::Views => h.click(cx, "database-object-refresh"),
            Section::Triggers => choose_tree_menu(&h, cx, folder_id, "刷新"),
            _ => press(&h, cx, "f5"),
        }
        h.update(cx, |view, _, _| {
            let browse = &view.database.connections[0].browse;
            assert_eq!(browse.catalog.selected.as_ref(), Some(&folder));
            assert!(
                browse
                    .catalog
                    .listed_nodes()
                    .iter()
                    .any(|node| node.object.name() == name)
            );
        });
    }

    let tables = node_id(
        cx,
        &Object::Folder {
            database: "main".into(),
            section: Section::Tables,
        },
    );
    h.click(cx, tables);
    let old_row = object_list_row(&h, cx, "refresh_table");
    h.click(cx, old_row);
    h.click(cx, "database-object-search");
    cx.update_window(h.window.into(), |_, window, cx| window.input("refresh", cx))
        .unwrap();
    h.settle(cx);
    fixture
        .execute_batch("DROP TABLE refresh_table; CREATE TABLE refresh_again(id INTEGER);")
        .unwrap();
    press(&h, cx, "f5");
    h.update(cx, |view, window, cx| {
        let connection = &view.database.connections[0];
        assert_eq!(
            connection.object_search.read(cx).value().as_ref(),
            "refresh"
        );
        assert!(connection.browse.catalog.list_selection.is_none());
        assert!(
            window
                .try_find(("database-object-list-row", 1usize))
                .is_none()
        );
    });
    assert_eq!(object_list_row(&h, cx, "refresh_again").1, 0);
}

#[gpui_kit::test]
fn f5_refreshes_the_visible_data_page_without_discarding_edits(cx: &mut TestAppContext) {
    use super::super::test_support::{double_click, press};
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};

    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("refresh-shortcut.sqlite");
    let fixture = rusqlite::Connection::open(&path).unwrap();
    fixture
        .execute_batch(
            "CREATE TABLE sample(id INTEGER PRIMARY KEY, label TEXT);
             WITH RECURSIVE ids(id) AS (VALUES(1) UNION ALL SELECT id + 1 FROM ids WHERE id < 102)
             INSERT INTO sample SELECT id, 'before' FROM ids;",
        )
        .unwrap();
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "refresh-shortcut".into(),
                name: "快捷键刷新测试".into(),
                group: None,
                command: String::new(),
                config: ConnectionConfig::Sqlite(SqliteConfig { path }),
            },
            window,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let main = h.update(cx, |view, _, _| {
        Node::find(
            &view.database.connections[0].browse.catalog.nodes,
            &Object::Database("main".into()),
        )
        .unwrap()
        .element_id()
    });
    choose_tree_menu(&h, cx, main, "打开数据库");
    let row = object_list_row(&h, cx, "sample");
    double_click(&h, cx, row);

    let first_record = |cx: &mut TestAppContext| {
        h.update(cx, |view, _, cx| {
            let table = view.database.active_database_table_mut().unwrap();
            let page = table.edits.data().unwrap().1;
            let grid = &table.grid.read(cx).delegate().data;
            (
                page,
                grid.rows[0][0].text().to_string(),
                grid.rows[0][1].text().to_string(),
            )
        })
    };
    fixture
        .execute("UPDATE sample SET label = 'first refresh' WHERE id = 1", [])
        .unwrap();
    press(&h, cx, "f5");
    assert_eq!(first_record(cx), (0, "1".into(), "first refresh".into()));

    choose_tree_menu(&h, cx, ("mysql-grid-cell", 0usize), "排序");
    press(&h, cx, "down");
    press(&h, cx, "enter");
    assert_eq!(first_record(cx).1, "102");
    h.click(cx, "database-table-next");
    h.click(cx, ("mysql-grid-cell", 0usize));
    fixture
        .execute(
            "UPDATE sample SET label = 'second refresh' WHERE id = 2",
            [],
        )
        .unwrap();
    press(&h, cx, "f5");
    assert_eq!(first_record(cx), (1, "2".into(), "second refresh".into()));

    h.click(cx, "database-objects-page");
    let row = object_list_row(&h, cx, "sample");
    double_click(&h, cx, row);
    fixture
        .execute("UPDATE sample SET label = 'reopened' WHERE id = 2", [])
        .unwrap();
    press(&h, cx, "f5");
    assert_eq!(first_record(cx), (1, "2".into(), "reopened".into()));

    h.update(cx, |view, _, cx| {
        view.database_actions().stage_database_row_delete(0, cx)
    });
    h.settle(cx);
    fixture
        .execute("UPDATE sample SET label = 'outside edit' WHERE id = 2", [])
        .unwrap();
    press(&h, cx, "f5");
    h.update(cx, |view, window, _| {
        assert!(
            view.database
                .active_database_table_mut()
                .unwrap()
                .data_pending()
        );
        assert_eq!(window.find("database-table-refresh").disabled(), Some(true));
    });
    assert_eq!(first_record(cx), (1, "2".into(), "reopened".into()));
}

#[gpui_kit::test]
fn table_toolbar_and_grid_menus_act_on_the_clicked_data(cx: &mut TestAppContext) {
    use super::super::test_support::press;
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};
    use gpui_kit::{ClipboardItem, point, px};

    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("table-operations.sqlite");
    let fixture = rusqlite::Connection::open(&path).unwrap();
    fixture
        .execute_batch(
            "CREATE TABLE sample(id INTEGER PRIMARY KEY, label TEXT, payload BLOB);
         INSERT INTO sample VALUES (1, 'first', X'00FF'), (2, 'O''Brien', X'0010');",
        )
        .unwrap();
    h.update(cx, |wb, w, cx| {
        wb.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "grid-fixture".into(),
                name: "数据操作测试".into(),
                group: None,
                command: String::new(),
                config: ConnectionConfig::Sqlite(SqliteConfig { path }),
            },
            w,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let database = h.update(cx, |wb, _, _| {
        Node::find(
            &wb.database.connections[0].browse.catalog.nodes,
            &Object::Database("main".into()),
        )
        .unwrap()
        .element_id()
    });
    choose_tree_menu(&h, cx, database, "打开数据库");
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "打开表");
    h.update(cx, |_, w, _| {
        assert!(w.try_find("mysql-add-filter").is_none());
        assert!(w.try_find("database-table-copy-cell").is_none());
        assert!(w.try_find("database-table-copy").is_none());
        let start = w.find("database-row-add").bounds();
        let mut previous = start.left();
        for (id, label, disabled) in [
            ("database-row-add", "新增行", false),
            ("database-row-delete", "删除行", true),
            ("database-table-submit", "提交", true),
            ("database-table-revert", "撤销暂存", true),
            ("database-table-refresh", "刷新", false),
        ] {
            let button = w.find(id);
            let bounds = button.bounds();
            assert!(button.visible(), "{label}");
            assert_eq!(button.label(), Some(label));
            assert!(button.description().unwrap().starts_with(label));
            assert_eq!(button.disabled().unwrap_or(false), disabled);
            assert_eq!(bounds.size.width, start.size.height);
            assert_eq!(bounds.center().y, start.center().y);
            assert!(bounds.left() >= previous);
            previous = bounds.right();
        }
    });
    h.click(cx, ("mysql-grid-cell", 4usize));
    h.update(cx, |_, w, _| {
        assert_ne!(w.find("database-row-delete").disabled(), Some(true));
        assert!(w.try_find("database-table-copy-cell").is_none());
    });
    h.click(cx, "database-table-transaction-start");
    h.click(cx, "database-row-delete");
    let prompt = h.confirmation(cx).unwrap();
    assert!(prompt.1.contains("提交事务"));
    h.answer_confirmation(cx, "删除");
    h.settle(cx);
    h.click(cx, ("mysql-grid-cell", 4usize));
    h.update(cx, |_, w, _| {
        assert_eq!(w.find("database-row-delete").label(), Some("恢复行"));
        assert_ne!(w.find("database-table-submit").disabled(), Some(true));
        assert_ne!(w.find("database-table-revert").disabled(), Some(true));
        assert_eq!(w.find("database-table-refresh").disabled(), Some(true));
    });
    h.click(cx, "database-row-delete");
    h.update(cx, |_, w, _| {
        assert_eq!(w.find("database-table-submit").disabled(), Some(true));
        assert_ne!(w.find("database-table-refresh").disabled(), Some(true));
    });
    h.click(cx, "database-table-transaction-rollback");
    h.click(cx, "database-table-find");
    h.update(cx, |_, w, _| assert!(w.find("mysql-add-filter").visible()));
    choose_tree_menu(&h, cx, ("mysql-grid-cell", 4usize), "显示/隐藏筛选及排序");
    h.update(cx, |_, w, _| {
        assert!(w.try_find("mysql-add-filter").is_none())
    });

    let panel_id = h.update(cx, |wb, w, _| {
        let id = (
            "database-table-column-panel",
            wb.database.active_database_table_mut().unwrap().token,
        );
        assert!(w.try_find(id).is_none());
        id
    });
    h.click(cx, "database-table-columns");
    h.update(cx, |_, w, _| {
        assert_eq!(w.find("database-table-columns").checked(), Some(true));
        let panel = w.find(panel_id).bounds();
        let grid = w.find("database-table-grid").bounds();
        assert_eq!(panel.top(), grid.top());
        assert_eq!(panel.right(), grid.left());
        for (index, name) in ["id", "label", "payload"].into_iter().enumerate() {
            let column = w.find(("database-table-column", index));
            assert_eq!(column.label(), Some(name));
            assert_eq!(column.checked(), Some(true));
        }
    });
    h.click(cx, ("database-table-column", 1usize));
    h.update(cx, |wb, w, cx| {
        assert_eq!(
            w.find(("database-table-column", 1usize)).checked(),
            Some(false)
        );
        let grid = wb
            .database
            .active_database_table_mut()
            .unwrap()
            .grid
            .read(cx);
        assert_eq!(
            grid.delegate().visible_columns.as_deref(),
            Some(&[0, 2][..])
        );
        assert!(w.try_find(("mysql-grid-cell", 4usize)).is_none());
    });
    h.click(cx, ("database-table-column", 0usize));
    h.update(cx, |_, w, _| {
        let last = w.find(("database-table-column", 2usize));
        assert_eq!(last.checked(), Some(true));
        assert_eq!(last.disabled(), Some(true));
    });
    h.click(cx, ("database-table-column", 0usize));
    h.click(cx, "database-table-columns");
    h.update(cx, |_, w, _| {
        assert_eq!(w.find("database-table-columns").checked(), Some(false));
        assert!(w.try_find(panel_id).is_none());
        assert!(w.try_find(("mysql-grid-cell", 4usize)).is_none());
    });
    choose_tree_menu(&h, cx, ("mysql-grid-cell", 5usize), "保存数据为…");
    let output = h.directory.path().join("cell.bin");
    h.save_to(cx, &output);
    assert_eq!(std::fs::read(output).unwrap(), [0, 16]);

    h.click(cx, ("mysql-grid-cell", 0usize));
    cx.update_window(h.window.into(), |_, w, cx| {
        w.right_click(("database-grid-row-menu", 1usize), cx);
    })
    .unwrap();
    h.settle(cx);
    cx.update_window(h.window.into(), |_, w, cx| {
        let entry = w.within("popup-menu").find_by_label("复制为");
        w.within("popup-menu")
            .click(entry.path().last().unwrap().clone(), cx);
        w.press("down", cx);
        w.press("enter", cx);
    })
    .unwrap();
    let sql = cx.update(|cx| cx.read_from_clipboard().unwrap().text().unwrap());
    assert!(
        sql.contains("O''Brien") && sql.ends_with("WHERE \"id\" = '2';"),
        "{sql}"
    );

    choose_tree_menu(&h, cx, ("database-grid-row-menu", 1usize), "删除记录");
    assert!(h.confirmation(cx).unwrap().1.contains("删除后无法撤销"));
    h.answer_confirmation(cx, "取消");
    h.settle(cx);
    h.update(cx, |wb, _, _| {
        let draft = wb
            .database
            .active_database_table_mut()
            .unwrap()
            .edits
            .draft()
            .unwrap();
        assert_eq!(draft.marks(), [0, 0]);
    });
    assert_eq!(
        fixture
            .query_row("SELECT COUNT(*) FROM sample", [], |row| row
                .get::<_, i32>(0))
            .unwrap(),
        2
    );
    h.click(cx, "database-table-columns");
    h.update(cx, |_, w, _| {
        assert_eq!(
            w.find(("database-table-column", 1usize)).checked(),
            Some(false)
        );
    });
    choose_tree_menu(&h, cx, ("database-table-column", 1usize), "显示全部列");
    h.update(cx, |wb, w, cx| {
        assert_eq!(
            w.find(("database-table-column", 1usize)).checked(),
            Some(true)
        );
        let grid = wb
            .database
            .active_database_table_mut()
            .unwrap()
            .grid
            .read(cx);
        assert!(grid.delegate().visible_columns.is_none());
    });
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("替换".into())));
    choose_tree_menu(&h, cx, ("mysql-grid-cell", 4usize), "粘贴");
    h.update(cx, |wb, _, cx| {
        let grid = wb
            .database
            .active_database_table_mut()
            .unwrap()
            .grid
            .read(cx);
        assert_eq!(grid.delegate().data.rows[1][1].text(), "替换");
    });
    assert_eq!(
        fixture
            .query_row("SELECT label FROM sample WHERE id=2", [], |row| row
                .get::<_, String>(0))
            .unwrap(),
        "O'Brien"
    );
    h.click(cx, "database-table-revert");
    h.click(cx, "database-table-transaction-start");
    h.update(cx, |wb, w, _| {
        assert!(
            wb.database
                .active_database_table_mut()
                .unwrap()
                .edits
                .transaction()
                .is_some()
        );
        assert!(w.find("database-table-transaction-commit").visible());
    });
    choose_tree_menu(&h, cx, ("database-grid-row-menu", 0usize), "复制");
    choose_tree_menu(&h, cx, ("database-grid-row-menu", 1usize), "粘贴整行");
    h.update(cx, |wb, _, cx| {
        let grid = wb
            .database
            .active_database_table_mut()
            .unwrap()
            .grid
            .read(cx);
        assert_eq!(
            grid.delegate().data.rows[1],
            [
                devkit::database::Cell::Text("2".into()),
                devkit::database::Cell::Text("first".into()),
                devkit::database::Cell::Binary(vec![0, 255]),
            ]
        );
    });
    assert_eq!(
        fixture
            .query_row("SELECT label FROM sample WHERE id=2", [], |row| row
                .get::<_, String>(0))
            .unwrap(),
        "O'Brien"
    );
    h.click(cx, "database-table-transaction-rollback");
    h.answer_confirmation(cx, "回滚事务");
    h.settle(cx);
    h.update(cx, |wb, _, cx| {
        let table = wb.database.active_database_table_mut().unwrap();
        assert!(table.edits.transaction().is_none());
        assert_eq!(
            table.grid.read(cx).delegate().data.rows[1][1].text(),
            "O'Brien"
        );
    });

    h.click(cx, "database-table-transaction-start");
    cx.update(|cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(
            "2\t\"more\tdata\"\t0x8010\r\ninvalid\trow".into(),
        ))
    });
    choose_tree_menu(&h, cx, ("database-grid-row-menu", 1usize), "粘贴整行");
    h.update(cx, |wb, _, cx| {
        let table = wb.database.active_database_table_mut().unwrap();
        assert!(table.error.as_deref().unwrap().contains("第 2 行"));
        assert_eq!(
            table.grid.read(cx).delegate().data.rows[1][1].text(),
            "O'Brien"
        );
    });
    cx.update(|cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(
            "3\t\"more\tdata\"\t0x8010".into(),
        ))
    });
    choose_tree_menu(&h, cx, ("database-grid-row-menu", 1usize), "粘贴为新记录");
    h.click(cx, "database-table-transaction-commit");
    assert_eq!(
        fixture
            .query_row("SELECT label, payload FROM sample WHERE id=3", [], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
            })
            .unwrap(),
        ("more\tdata".into(), vec![128, 16])
    );

    let width = |cx: &mut TestAppContext| {
        h.update(cx, |wb, _, cx| {
            wb.database
                .active_database_table_mut()
                .unwrap()
                .grid
                .read(cx)
                .col_width(1)
                .unwrap()
        })
    };
    let drag = |cx: &mut TestAppContext, amount| {
        cx.update_window(h.window.into(), |_, w, cx| {
            let header = w.find(("col-header", 1usize)).bounds();
            let edge = point(header.right() - px(2.), header.center().y);
            w.drag(edge, edge + point(px(amount), px(0.)), cx);
        })
        .unwrap();
        h.settle(cx);
    };
    let initial_width = width(cx);
    drag(cx, 75.);
    let saved_width = width(cx);
    assert!(saved_width > initial_width);
    let stored = crate::ui::Store::at(h.directory.path().join("workspace.sqlite3"))
        .load()
        .unwrap();
    assert_eq!(
        stored.database.table_widths["grid-fixture"][0].widths["label"],
        saved_width.as_f32().round() as u16
    );

    choose_tree_menu(&h, cx, ("mysql-grid-cell", 0usize), "筛选");
    cx.update_window(h.window.into(), |_, w, cx| w.press("enter", cx))
        .unwrap();
    h.settle(cx);
    assert_eq!(width(cx), saved_width);
    h.update(cx, |_, w, _| {
        assert!(w.try_find("database-table-profiles").is_none())
    });
    h.click(cx, ("database-close-table", 0usize));
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "打开表");
    assert_eq!(width(cx), saved_width);

    choose_tree_menu(&h, cx, ("mysql-grid-cell", 1usize), "设置为空字符串");
    choose_tree_menu(&h, cx, ("database-grid-row-menu", 1usize), "删除记录");
    assert_eq!(h.confirmation(cx).unwrap().0, "确认删除");
    press(&h, cx, "enter");
    assert!(h.confirmation(cx).is_some());
    h.answer_confirmation(cx, "删除");
    h.settle(cx);
    let labels = || {
        let mut stmt = fixture
            .prepare("SELECT label FROM sample ORDER BY id")
            .unwrap();
        stmt.query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(Result::unwrap)
            .collect::<Vec<_>>()
    };
    assert_eq!(labels(), ["first", "more\tdata"]);
    h.update(cx, |view, _, cx| {
        let page = view.database.active_database_table_mut().unwrap();
        assert_eq!(page.edits.draft().unwrap().changes().len(), 1);
        assert_eq!(page.grid.read(cx).delegate().data.rows[0][1].text(), "");
    });

    choose_tree_menu(&h, cx, ("database-grid-row-menu", 1usize), "删除记录");
    fixture
        .execute(
            "UPDATE sample SET label = 'changed elsewhere' WHERE id = 3",
            [],
        )
        .unwrap();
    h.answer_confirmation(cx, "删除");
    h.settle(cx);
    assert_eq!(labels(), ["first", "changed elsewhere"]);
    h.update(cx, |view, _, _| {
        let page = view.database.active_database_table_mut().unwrap();
        assert!(page.error.as_ref().unwrap().contains("删除失败"));
        assert_eq!(page.edits.draft().unwrap().changes().len(), 1);
    });
}

#[gpui_kit::test]
fn wide_table_scrollbar_reaches_last_column_and_stays_above_paging(cx: &mut TestAppContext) {
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};
    use gpui_kit::{ScrollDelta, point, px, size};

    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("wide-table.sqlite");
    let fixture = rusqlite::Connection::open(&path).unwrap();
    let columns = (1..=24)
        .map(|i| format!("field_{i:02}"))
        .collect::<Vec<_>>();
    let definitions = columns
        .iter()
        .map(|name| format!("{name} TEXT"))
        .collect::<Vec<_>>()
        .join(", ");
    fixture
        .execute_batch(&format!(
            "CREATE TABLE wide (id INTEGER PRIMARY KEY, {definitions});
         WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<105)
         INSERT INTO wide(id, field_24) SELECT n, '末列 ' || n FROM ids;"
        ))
        .unwrap();
    h.update(cx, |wb, w, cx| {
        wb.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "wide-fixture".into(),
                name: "宽表验收".into(),
                group: None,
                command: String::new(),
                config: ConnectionConfig::Sqlite(SqliteConfig { path }),
            },
            w,
            cx,
        ));
    });
    cx.simulate_window_resize(h.window.into(), size(px(1000.), px(680.)));
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let database = h.update(cx, |wb, _, _| {
        Node::find(
            &wb.database.connections[0].browse.catalog.nodes,
            &Object::Database("main".into()),
        )
        .unwrap()
        .element_id()
    });
    choose_tree_menu(&h, cx, database, "打开数据库");
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "打开表");
    h.update(cx, |wb, w, cx| {
        let grid = wb.database.connections[0].browse.tabs.tables[0]
            .grid
            .read(cx);
        assert_eq!(grid.horizontal_scroll_handle.offset().x, px(0.));
        let bar = w.find("database-table-horizontal-scroll").bounds();
        let paging = w.find("database-table-pagination").bounds();
        assert!(bar.bottom() <= paging.top());
        assert!(
            !w.try_find(("mysql-grid-cell", 24usize))
                .is_some_and(|cell| cell.visible())
        );
    });
    cx.update_window(h.window.into(), |_, w, cx| {
        let bar = w.find("database-table-horizontal-scroll").bounds();
        w.drag(
            point(bar.left() + px(26.), bar.center().y),
            point(bar.right() - px(3.), bar.center().y),
            cx,
        );
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |wb, w, cx| {
        let grid = wb.database.connections[0].browse.tabs.tables[0]
            .grid
            .read(cx);
        assert!(grid.horizontal_scroll_handle.offset().x < px(0.));
        assert!(w.find(("col-header", 24usize)).visible());
        assert!(w.find(("mysql-grid-cell", 24usize)).visible());
    });
    choose_tree_menu(&h, cx, ("mysql-grid-cell", 24usize), "复制");
    cx.update(|cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("末列 1")
        )
    });
    h.click(cx, "database-table-columns");
    choose_tree_menu(&h, cx, ("database-table-column", 0usize), "定位列");
    h.update(cx, |wb, w, cx| {
        let grid = wb.database.connections[0].browse.tabs.tables[0]
            .grid
            .read(cx);
        assert_eq!(grid.horizontal_scroll_handle.offset().x, px(0.));
        assert!(w.find(("mysql-grid-cell", 0usize)).visible());
    });
    let panel_id = h.update(cx, |wb, _, _| {
        (
            "database-table-column-panel",
            wb.database.active_database_table_mut().unwrap().token,
        )
    });
    cx.update_window(h.window.into(), |_, w, cx| {
        assert!(!w.find(("database-table-column", 24usize)).visible());
        w.scroll(panel_id, ScrollDelta::Pixels(point(px(0.), px(-200.))), cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |_, w, _| {
        assert!(w.find(("database-table-column", 24usize)).visible())
    });
    h.click(cx, "database-table-next");
    h.update(cx, |wb, _, _| {
        assert_eq!(
            wb.database.connections[0].browse.tabs.tables[0]
                .edits
                .data()
                .unwrap()
                .1,
            1
        )
    });
    h.click(cx, "database-table-first");
    h.update(cx, |wb, _, _| {
        assert_eq!(
            wb.database.connections[0].browse.tabs.tables[0]
                .edits
                .data()
                .unwrap()
                .1,
            0
        )
    });
}

#[gpui_kit::test]
fn sqlite_recovery_keeps_both_instances_new_queries(cx: &mut TestAppContext) {
    use super::{ConnectionProfile, SqliteConfig};
    use devkit::{
        database::SqlDraft,
        workspace::{Store, Workspace},
    };

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("queries.sqlite");
    rusqlite::Connection::open(&path).unwrap();
    let mut workspace = Workspace::default();
    workspace.database.connections.push(ConnectionProfile {
        id: "db".into(),
        name: "查询恢复".into(),
        group: None,
        command: String::new(),
        config: ConnectionConfig::Sqlite(SqliteConfig { path }),
    });
    let h = Harness::with_workspace(cx, workspace);
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let id = h.update(cx, |view, window, cx| {
        view.database_actions()
            .open_query_text("db", "main", None, "SELECT 2".into(), window, cx)
            .unwrap()
    });
    h.settle(cx);
    let other = Store::at(h.directory.path().join("workspace.sqlite3"));
    let mut disk = other.load().unwrap();
    disk.database
        .save_query(
            "db",
            SqlDraft {
                id,
                name: Some("alpha".into()),
                database: "main".into(),
                command: "SELECT 1".into(),
                ..Default::default()
            },
        )
        .unwrap();
    other.save(&disk).unwrap();

    save_named_query(&h, cx, "beta");
    h.update(cx, |view, _, _| assert!(view.saves.recovery.is_some()));
    super::super::test_support::press(&h, cx, "escape");
    h.click(cx, "workspace-recover");
    assert_eq!(h.confirmation(cx).unwrap().0, "恢复工作区");
    h.answer_confirmation(cx, "保留草稿并重新载入");
    h.settle(cx);

    let h = h.reopen(cx);
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    for (name, command) in [("alpha", "SELECT 1"), ("beta", "SELECT 2")] {
        let key = h.update(cx, |view, window, cx| {
            let saved = &view.database.connections[0].queries.saved;
            assert_eq!(saved.len(), 2);
            let key = saved
                .values()
                .find(|q| q.display_name() == name)
                .unwrap()
                .id;
            view.database_actions().open_sql_query(0, key, window, cx);
            key
        });
        h.settle(cx);
        h.update(cx, |view, _, cx| {
            let pane = &view.database.connections[0].query_tabs[&key];
            assert_eq!(pane.editor.read(cx).value().as_ref(), command);
        });
    }
}

#[gpui_kit::test]
fn sqlite_query_formats_the_editor_and_shows_run_reports(cx: &mut TestAppContext) {
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};

    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("query-report.sqlite");
    rusqlite::Connection::open(&path).unwrap();
    let source = "select '保留  原样' as value, 7 as n; -- keep this comment\nselect 8 as other;";
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "query-report".into(),
                name: "查询验收".into(),
                group: None,
                command: String::new(),
                config: ConnectionConfig::Sqlite(SqliteConfig { path }),
            },
            window,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let query = h.update(cx, |view, window, cx| {
        view.database_actions()
            .open_query_text("query-report", "main", None, source.into(), window, cx)
            .unwrap()
    });
    h.settle(cx);
    h.click(cx, "query-format-sql");
    let formatted = h.update(cx, |view, _, cx| {
        let pane = &view.database.connections[0].query_tabs[&query];
        assert!(pane.query_report.is_none());
        let sql = pane.editor.read(cx).value().to_string();
        assert!(sql.contains("SELECT\n"), "{sql}");
        assert!(sql.contains("'保留  原样'"), "{sql}");
        assert!(sql.contains("-- keep this comment"), "{sql}");
        sql
    });
    cx.update_window(h.window.into(), |_, window, cx| {
        window.press(
            if cfg!(target_os = "macos") {
                "cmd-z"
            } else {
                "ctrl-z"
            },
            cx,
        );
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |view, _, cx| {
        let pane = &view.database.connections[0].query_tabs[&query];
        assert_eq!(pane.editor.read(cx).value().as_ref(), source);
    });
    h.click(cx, "query-format-sql");
    h.click(cx, "database-execute");
    h.update(cx, |view, window, _| {
        let pane = &view.database.connections[0].query_tabs[&query];
        let report = pane.query_report.as_ref().unwrap();
        assert_eq!(report.command, formatted);
        assert!(report.finished.is_some());
        assert!(pane.execution.error.is_none(), "{}", pane.message);
        assert_eq!(window.find("database-result-info").label(), Some("消息"));
        assert_eq!(
            window.find("database-explain-summary").label(),
            Some("摘要")
        );
        for index in 0..2usize {
            assert!(window.find(("database-result", index)).visible());
        }
        assert!(window.find("database-query-grid").visible());
    });
    h.click(cx, "database-result-info");
    h.update(cx, |_, window, _| {
        assert!(window.find("database-execution-info").visible())
    });
    h.click(cx, "database-explain-summary");
    h.update(cx, |_, window, _| {
        assert!(window.find("database-explain-summary-body").visible())
    });
    h.click(cx, ("database-result", 0usize));
    h.update(cx, |view, _, cx| {
        let grid = view.database.connections[0].query_tabs[&query]
            .grid
            .read(cx);
        assert_eq!(grid.delegate().data.rows[0][0].text(), "保留  原样");
    });

    h.update(cx, |view, window, cx| {
        view.database.connections[0].query_tabs[&query]
            .editor
            .update(cx, |editor, cx| {
                editor.set_value("select * from missing_table", window, cx);
            });
    });
    h.click(cx, "database-execute");
    h.update(cx, |view, window, _| {
        let pane = &view.database.connections[0].query_tabs[&query];
        assert!(pane.message.contains("missing_table"));
        assert!(window.find("database-execution-info").visible());
        assert!(window.find("database-explain-summary").visible());
        assert!(window.try_find(("database-result", 0usize)).is_none());
    });
}

#[gpui_kit::test]
fn wide_query_result_scrollbar_reaches_the_last_column(cx: &mut TestAppContext) {
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};
    use gpui_kit::{point, size};

    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("wide-query.sqlite");
    rusqlite::Connection::open(&path).unwrap();
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "wide-query".into(),
                name: "宽查询结果".into(),
                group: None,
                command: String::new(),
                config: ConnectionConfig::Sqlite(SqliteConfig { path }),
            },
            window,
            cx,
        ));
    });
    cx.simulate_window_resize(h.window.into(), size(px(1200.), px(720.)));
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    h.update(cx, |view, window, cx| {
        view.database_actions()
            .new_sql_query("wide-query", "main", window, cx)
    });
    h.settle(cx);

    let columns = (1..=14)
        .map(|index| format!("n AS field_{index}"))
        .collect::<Vec<_>>()
        .join(", ");
    h.update(cx, |view, window, cx| {
        let pane = &view.database.connections[0].query_tabs[&0];
        pane.editor.update(cx, |editor, cx| {
            editor.set_value(
                format!(
                    "SELECT 1 AS small;\n\
                     WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<100)\n\
                     SELECT {columns} FROM ids;"
                ),
                window,
                cx,
            );
        });
    });
    h.click(cx, "database-execute");

    for orientation in 0..=1usize {
        h.click(cx, ("query-orientation", orientation));
        h.click(cx, ("database-result", 0usize));
        h.click(cx, ("database-result", 1usize));
        h.update(cx, |view, window, cx| {
            let grid = view.database.connections[0].query_tabs[&0].grid.read(cx);
            assert_eq!(grid.delegate().data.rows.len(), 100);
            assert_eq!(grid.horizontal_scroll_handle.offset().x, px(0.));
            assert!(
                !window
                    .try_find(("col-header", 13usize))
                    .is_some_and(|header| header.visible())
            );
        });
        cx.update_window(h.window.into(), |_, window, cx| {
            let scrollbar = window.find("database-query-horizontal-scroll");
            assert!(scrollbar.visible());
            let bar = scrollbar.bounds();
            assert!(window.find("table").bounds().bottom() <= bar.top());
            window.drag(
                point(bar.left() + px(26.), bar.center().y),
                point(bar.right() - px(3.), bar.center().y),
                cx,
            );
        })
        .unwrap();
        h.settle(cx);
        h.update(cx, |view, window, cx| {
            let grid = view.database.connections[0].query_tabs[&0].grid.read(cx);
            assert!(grid.horizontal_scroll_handle.offset().x < px(0.));
            assert!(window.find(("col-header", 13usize)).visible());
            assert!(window.find("table-cell-0:13").visible());
        });
    }

    h.update(cx, |view, window, cx| {
        view.database.connections[0].query_tabs[&0]
            .editor
            .update(cx, |editor, cx| {
                editor.set_value("SELECT 1;", window, cx);
            });
    });
    h.click(cx, "database-explain");
    h.click(cx, "database-explain-grid");
    h.update(cx, |view, window, cx| {
        let pane = &view.database.connections[0].query_tabs[&0];
        assert!(pane.execution.error.is_none());
        assert_eq!(
            window.find(("database-result", 0usize)).label(),
            Some("解释 1")
        );
        assert!(window.find("database-query-grid").visible());
        let grid = pane.grid.read(cx);
        assert_eq!(grid.horizontal_scroll_handle.offset().x, px(0.));
        assert_eq!(
            grid.delegate().data.columns,
            ["id", "parent", "notused", "detail"]
        );
        assert!(
            grid.delegate().data.rows[0][3]
                .text()
                .contains("SCAN CONSTANT ROW")
        );
    });
}

#[gpui_kit::test]
fn sqlite_new_view_previews_then_names_on_manual_save(cx: &mut TestAppContext) {
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};
    use crate::ui::database::test_support::enter_catalog_definition;

    let h = Harness::new(cx, Tool::Base64, "");
    let file = h.directory.path().join("view-editor.sqlite");
    let fixture = rusqlite::Connection::open(&file).unwrap();
    fixture
        .execute_batch("CREATE TABLE items (id INTEGER); INSERT INTO items VALUES (7)")
        .unwrap();
    h.update(cx, |wb, w, cx| {
        wb.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "view-editor".into(),
                name: "视图验收".into(),
                config: ConnectionConfig::Sqlite(SqliteConfig { path: file }),
                command: String::new(),
                group: None,
            },
            w,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let find = |cx: &mut TestAppContext, object: &Object| {
        h.update(cx, |wb, _, _| {
            Node::find(&wb.database.connections[0].browse.catalog.nodes, object)
                .unwrap()
                .element_id()
        })
    };
    let database_id = find(cx, &Object::Database("main".into()));
    choose_tree_menu(&h, cx, database_id, "打开数据库");
    let folder = Object::Folder {
        database: "main".into(),
        section: Section::Views,
    };
    let folder_id = find(cx, &folder);
    choose_tree_menu(&h, cx, folder_id, "新建视图…");
    enter_catalog_definition(&h, cx, "SELECT id FROM items");
    h.click(cx, "catalog-script-tab");
    h.update(cx, |_, w, _| {
        assert!(w.find("catalog-script-editor").visible())
    });
    h.click(cx, "catalog-editor-preview");
    h.update(cx, |_, w, _| {
        assert!(w.find("catalog-preview-result").visible())
    });
    h.click(cx, "catalog-definition-tab");
    let name = |cx: &mut TestAppContext| {
        cx.update_window(h.window.into(), |_, w, cx| {
            w.click("catalog-definition-editor", cx);
            w.press("ctrl-s", cx);
        })
        .unwrap();
        h.settle(cx);
        h.update(cx, |_, w, _| assert!(w.find("catalog-save-name").visible()));
    };
    name(cx);
    cx.update_window(h.window.into(), |_, w, cx| w.press("escape", cx))
        .unwrap();
    h.settle(cx);
    assert_eq!(
        fixture
            .query_row(
                "SELECT count(*) FROM sqlite_schema WHERE type='view'",
                [],
                |row| row.get::<_, i32>(0)
            )
            .unwrap(),
        0
    );
    name(cx);
    cx.update_window(h.window.into(), |_, w, cx| {
        w.input("manual view", cx);
        w.press("enter", cx);
    })
    .unwrap();
    h.settle(cx);
    assert_eq!(
        fixture
            .query_row("SELECT id FROM [manual view]", [], |row| row
                .get::<_, i32>(0))
            .unwrap(),
        7
    );
    let item = Object::CatalogItem {
        database: "main".into(),
        section: Section::Views,
        procedure: false,
        name: "manual view".into(),
    };
    find(cx, &item);
    h.update(cx, |wb, _, _| {
        assert!(wb.database.snapshot().queries.is_empty())
    });
}

#[gpui_kit::test]
fn query_tabs_only_persist_explicitly_saved_text(cx: &mut TestAppContext) {
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};
    use devkit::workspace::Store;

    let h = Harness::new(cx, Tool::Base64, "");
    let file = h.directory.path().join("manual-save.sqlite");
    rusqlite::Connection::open(&file).unwrap();
    h.update(cx, |wb, w, cx| {
        wb.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "manual".into(),
                name: "手动保存验收".into(),
                config: ConnectionConfig::Sqlite(SqliteConfig { path: file }),
                command: String::new(),
                group: None,
            },
            w,
            cx,
        ));
    });
    let store = Store::at(h.directory.path().join("workspace.sqlite3"));
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let main = h.update(cx, |view, _, _| {
        Node::find(
            &view.database.connections[0].browse.catalog.nodes,
            &Object::Database("main".into()),
        )
        .unwrap()
        .element_id()
    });
    let open = |cx: &mut TestAppContext| choose_tree_menu(&h, cx, main.clone(), "新建查询");
    let input = |cx: &mut TestAppContext, sql: &str| {
        cx.update_window(h.window.into(), |_, w, cx| {
            w.click("query-editor", cx);
            w.press("ctrl-a", cx);
            w.input(sql, cx);
        })
        .unwrap();
        h.settle(cx);
    };
    open(cx);
    input(cx, "SELECT 1;");
    h.click(cx, "database-execute");
    h.update(cx, |wb, _, cx| wb.persist(cx));
    assert!(store.load().unwrap().database.queries.is_empty());
    h.click(cx, ("sql-query-close", 0usize));
    cx.update_window(h.window.into(), |_, window, cx| {
        let header = window.find("workbench-dialog-header").bounds();
        let detail = window.find("query-close-detail").bounds();
        let cancel = window.find("query-close-cancel").bounds();
        let discard = window.find("query-close-discard").bounds();
        let save = window.find("query-close-save").bounds();
        let compact = crate::ui::dialogs::COMPACT;
        assert!((px(compact - 2.)..=px(compact)).contains(&header.size.width));
        assert!(detail.top() > header.bottom() && cancel.top() > detail.bottom());
        assert!(cancel.right() <= discard.left() && discard.right() <= save.left());
        assert_eq!(cancel.size.height, save.size.height);
        window.press("enter", cx);
        assert!(window.find("query-close-save").visible());
    })
    .unwrap();
    h.click(cx, "query-close-cancel");
    h.update(cx, |wb, _, _| {
        assert!(wb.database.connections[0].query_tabs.contains_key(&0))
    });
    h.click(cx, ("sql-query-close", 0usize));
    h.click(cx, "query-close-discard");
    h.update(cx, |wb, _, _| {
        assert!(!wb.database.connections[0].queries.current.contains_key(&0))
    });

    open(cx);
    input(cx, "SELECT 2;");
    let lock = rusqlite::Connection::open(h.directory.path().join("workspace.sqlite3")).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    save_named_query(&h, cx, "手动保存的查询");
    assert!(store.load().unwrap().database.queries.is_empty());
    lock.execute_batch("ROLLBACK").unwrap();
    cx.update_window(h.window.into(), |_, window, cx| {
        assert!(window.find("query-name").visible());
        window.press("enter", cx);
    })
    .unwrap();
    h.settle(cx);
    assert_eq!(
        store.load().unwrap().database.queries["manual"][0]
            .name
            .as_deref(),
        Some("手动保存的查询")
    );
    let read_saved = || {
        store.load().unwrap().database.queries["manual"][0]
            .command
            .clone()
    };
    assert_eq!(read_saved(), "SELECT 2;");
    input(cx, "SELECT 3;");
    h.update(cx, |wb, _, cx| wb.persist(cx));
    assert_eq!(read_saved(), "SELECT 2;");
    h.click(cx, ("sql-query-close", 1usize));
    h.click(cx, "query-close-discard");
    h.update(cx, |wb, w, cx| {
        wb.database_actions().open_sql_query(0, 1, w, cx)
    });
    h.settle(cx);
    h.update(cx, |wb, _, cx| {
        assert_eq!(
            wb.database.connections[0].query_tabs[&1]
                .editor
                .read(cx)
                .value()
                .as_ref(),
            "SELECT 2;"
        );
    });
    input(cx, "SELECT 4;");
    h.click(cx, ("sql-query-close", 1usize));
    h.click(cx, "query-close-save");
    assert_eq!(read_saved(), "SELECT 4;");
    h.update(cx, |wb, _, _| {
        assert!(wb.database.connections[0].query_tabs.is_empty())
    });

    open(cx);
    input(cx, "SELECT 5;");
    cx.update_window(h.window.into(), |_, w, cx| w.press("ctrl-s", cx))
        .unwrap();
    h.settle(cx);
    h.update(cx, |_, w, _| assert!(w.find("query-name").visible()));
    cx.update_window(h.window.into(), |_, w, cx| w.press("escape", cx))
        .unwrap();
    h.settle(cx);
    assert_eq!(store.load().unwrap().database.queries["manual"].len(), 1);
    h.click(cx, ("sql-query-close", 2usize));
    h.click(cx, "query-close-save");
    cx.update_window(h.window.into(), |_, w, cx| {
        assert!(w.find("query-name").visible());
        w.input("关闭时保存", cx);
        w.press("enter", cx);
    })
    .unwrap();
    h.settle(cx);
    let records = store.load().unwrap().database.queries;
    assert_eq!(records["manual"][1].command, "SELECT 5;");
    h.update(cx, |wb, _, _| {
        assert!(wb.database.connections[0].query_tabs.is_empty())
    });
}

#[gpui_kit::test]
fn sqlite_new_connection_opens_existing_file_for_writes(cx: &mut TestAppContext) {
    use super::super::test_support::enter_name;
    use crate::ui::database::ConnectionType;

    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("本地 样本.sqlite3");
    let db = rusqlite::Connection::open(&path).unwrap();
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    h.click(
        cx,
        ("database-form-driver", ConnectionType::Sqlite as usize),
    );
    h.click(cx, "database-form-sqlite-browse");
    h.choose_path(cx, &path);
    h.click(cx, "database-test");
    h.update(cx, |v, _, cx| {
        let f = v.database.form.as_ref().unwrap();
        let message = f.feedback.message();
        assert!(
            !f.feedback.is_error() && message.contains("读写"),
            "{message}"
        );
        let (profile, secret) = f.values(cx).unwrap();
        assert_eq!(profile.name, "本地 样本");
        assert!(secret.is_empty());
        assert!(matches!(profile.config, ConnectionConfig::Sqlite(s) if s.path == path));
    });
    h.click(cx, "database-form-save");
    let config = saved_connection_config(&h);
    assert!(config["settings"].get("read_only").is_none());
    assert!(matches!(
        serde_json::from_value::<ConnectionConfig>(config.clone()).unwrap(),
        ConnectionConfig::Sqlite(s) if s.path == path
    ));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let find = |cx: &mut TestAppContext, object: Object| {
        h.update(cx, |view, _, _| {
            Node::find(&view.database.connections[0].browse.catalog.nodes, &object)
                .unwrap()
                .element_id()
        })
    };
    let main = find(cx, Object::Database("main".into()));
    choose_tree_menu(&h, cx, main, "打开数据库");
    let tables = find(
        cx,
        Object::Folder {
            database: "main".into(),
            section: Section::Tables,
        },
    );
    choose_tree_menu(&h, cx, tables, "新建表");
    enter_name(&h, cx, "new-table-name", "writable");
    enter_name(&h, cx, ("new-column-name", 0usize), "value");
    h.click(cx, "new-table-save");
    let column: i64 = db
        .query_row(
            "SELECT count(*) FROM pragma_table_info('writable') WHERE name='value'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(column, 1);
}

#[gpui_kit::test]
fn sqlite_saved_profile_supports_catalog_queries_and_scripts(cx: &mut TestAppContext) {
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};

    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("本地 样本.sqlite3");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE items(id INTEGER PRIMARY KEY,name TEXT); INSERT INTO items VALUES (1,'一'),(2,'二'); CREATE VIEW recent AS SELECT * FROM items WHERE id=2; CREATE INDEX labels ON items(name); CREATE TRIGGER inserted AFTER INSERT ON items BEGIN SELECT 1; END;").unwrap();
    let profile = ConnectionProfile {
        id: "local-sqlite".into(),
        name: "本地 样本".into(),
        config: ConnectionConfig::Sqlite(SqliteConfig { path: path.clone() }),
        command: String::new(),
        group: None,
    };
    h.update(cx, |view, window, cx| {
        view.database
            .connections
            .push(DatabaseConnection::new(profile, window, cx));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "编辑连接");
    h.update(cx, |v, window, cx| {
        let f = v.database.form.as_ref().unwrap();
        assert!(window.try_find("database-form-sqlite-readonly").is_none());
        assert!(
            matches!(f.values(cx).unwrap().0.config, ConnectionConfig::Sqlite(s) if s.path == path)
        );
    });
    h.click(cx, "database-form-save");
    assert_eq!(
        saved_connection_config(&h)["settings"],
        serde_json::json!({"path": path})
    );
    choose_connection_menu(&h, cx, 0, "打开连接");
    let find = |cx: &mut TestAppContext, o: &Object| {
        h.update(cx, |v, _, _| {
            Node::find(&v.database.connections[0].browse.catalog.nodes, o)
                .unwrap()
                .element_id()
        })
    };
    let main = find(cx, &Object::Database("main".into()));
    check_disabled_item(&h, cx, main.clone(), "运行 SQL 文件…");
    check_disabled_item(&h, cx, main.clone(), "刷新");
    choose_tree_menu(&h, cx, main.clone(), "打开数据库");
    let folder = |section| Object::Folder {
        database: "main".into(),
        section,
    };
    for section in [
        Section::Tables,
        Section::Views,
        Section::Indexes,
        Section::Triggers,
        Section::Queries,
    ] {
        find(cx, &folder(section));
    }
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "打开表");
    h.update(cx, |v, _, _| {
        let page = &v.database.connections[0].browse.tabs.tables[0];
        assert_eq!(page.edits.data().unwrap().0.rows.len(), 2);
        assert!(
            page.edits
                .draft()
                .unwrap()
                .metadata
                .read_only_reason
                .is_none()
        );
    });
    choose_tree_menu(&h, cx, ("mysql-grid-cell", 3usize), "筛选");
    cx.update_window(h.window.into(), |_, w, cx| w.press("enter", cx))
        .unwrap();
    h.settle(cx);
    let displayed = |cx: &mut TestAppContext| {
        h.update(cx, |v, _, _| {
            v.database.connections[0].browse.tabs.tables[0]
                .edits
                .data()
                .unwrap()
                .0
                .rows
                .clone()
        })
    };
    assert_eq!(displayed(cx).len(), 1);
    assert_eq!(displayed(cx)[0][1].text(), "二");
    h.click(cx, "mysql-reset-find");
    choose_tree_menu(&h, cx, ("mysql-grid-cell", 0usize), "排序");
    cx.update_window(h.window.into(), |_, w, cx| {
        w.press("down", cx);
        w.press("enter", cx);
    })
    .unwrap();
    h.settle(cx);
    assert_eq!(displayed(cx)[0][0].text(), "2");
    assert_eq!(displayed(cx).len(), 2);
    h.update(cx, |_, w, _| {
        assert!(w.try_find("database-table-structure").is_none());
    });
    h.click(cx, "database-objects-page");
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "设计表");
    h.settle(cx);
    h.update(cx, |v, w, _| {
        let p = &v.database.connections[0].browse.tabs.tables[0];
        let (columns, indexes) = p.structure.as_ref().unwrap();
        assert_eq!(columns.rows.len(), 2);
        assert_eq!(indexes.rows[0][0].text(), "labels");
        assert_ne!(w.find("new-table-add-column").disabled(), Some(true));
        assert_eq!(w.find("new-table-save").disabled(), Some(true));
    });
    let view_folder = folder(Section::Views);
    let views = find(cx, &view_folder);
    h.click(cx, views);
    let retry = h.update(cx, |v, _, cx| {
        let folder = Node::find_mut(
            &mut v.database.connections[0].browse.catalog.nodes,
            &view_folder,
        )
        .unwrap();
        assert_eq!(folder.children[0].object.name(), "recent");
        folder.children.clear();
        folder.error = Some("测试目录加载失败".into());
        cx.notify();
        gpui_kit::SharedString::from(format!("database-retry-{}", folder.id))
    });
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert!(
            window
                .within(("module-workspace", 1usize))
                .find(retry.clone())
                .visible()
        );
    });
    h.click(cx, retry.clone());
    h.update(cx, |_, window, _| assert!(window.try_find(retry).is_none()));
    let recent = object_list_row(&h, cx, "recent");
    super::super::test_support::double_click(&h, cx, recent);
    h.update(cx, |v, _, _| {
        assert_eq!(
            v.database.connections[0].browse.tabs.tables[1]
                .edits
                .data()
                .unwrap()
                .0
                .rows[0][1]
                .text(),
            "二"
        )
    });
    let (queries, query_arrow) = h.update(cx, |v, _, _| {
        let node = Node::find(
            &v.database.connections[0].browse.catalog.nodes,
            &folder(Section::Queries),
        )
        .unwrap();
        (
            node.element_id(),
            gpui_kit::SharedString::from(format!("database-disclosure-{}", node.id)),
        )
    });
    h.click(cx, queries.clone());
    h.update(cx, |_, w, _| {
        assert!(w.find(queries.clone()).visible());
        assert!(w.try_find(query_arrow.clone()).is_none());
        assert!(
            !gpui_kit::base::test_support::texts(w)
                .iter()
                .any(|text| text.visible() && text.text() == "暂无对象")
        );
    });
    choose_tree_menu(&h, cx, queries, "新建查询");
    h.update(cx, |v, w, cx| {
        assert!(w.try_find(query_arrow.clone()).is_none());
        assert!(v.database.snapshot().queries.is_empty());
        let c = &v.database.connections[0];
        assert!(c.query_tabs[&0].connected);
        c.query_tabs[&0].editor.update(cx, |s, cx| {
            s.set_value("SELECT count(*) FROM items;", w, cx)
        });
    });
    h.click(cx, "database-execute");
    h.settle(cx);
    h.update(cx, |v, _, _| {
        let c = &v.database.connections[0];
        assert_eq!(c.query_tabs[&0].execution.results[0].rows[0][0].text(), "2");
        assert_eq!(c.queries.current[&0].database, "main");
        assert!(
            v.database.snapshot().queries.is_empty(),
            "执行查询不能保存草稿"
        );
        assert!(matches!(c.browse.tabs.tables[0].object,TableRef {ref name,..} if name=="items"));
    });
    save_named_query(&h, cx, "统计条数");
    h.update(cx, |v, w, _| {
        assert!(w.try_find(query_arrow).is_none());
        assert_eq!(
            v.database.connections[0].queries.saved[&0].name.as_deref(),
            Some("统计条数")
        );
    });
    h.click(cx, ("sql-query-close", 0usize));
    let query = object_list_row(&h, cx, "统计条数");
    super::super::test_support::double_click(&h, cx, query);
    h.update(cx, |v, w, cx| {
        let c = &v.database.connections[0];
        assert!(w.find("query-editor").visible());
        assert_eq!(
            c.query_tabs[&0].editor.read(cx).value(),
            "SELECT count(*) FROM items;"
        );
    });
    choose_tree_menu(&h, cx, main.clone(), "命令列界面…");
    let console = cx.update(|cx| {
        *cx.windows()
            .iter()
            .find(|win| win.window_id() != h.window.window_id())
            .unwrap()
    });
    assert_window_titlebar(cx, console);
    let read_console = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.update_window(console, |_, w, cx| {
            w.render_frame(cx);
            w.find("console-output").label().unwrap().to_owned()
        })
        .unwrap()
    };
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while read_console(cx).contains("正在连接") {
        assert!(std::time::Instant::now() < end);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    cx.update_window(console, |_, w, cx| {
        w.input("SELECT count(*) AS fixture_count FROM items", cx);
        w.press("enter", cx)
    })
    .unwrap();
    while !read_console(cx).contains("fixture_count\r\n2") {
        assert!(std::time::Instant::now() < end, "{}", read_console(cx));
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    cx.update_window(console, |_, w, _| w.remove_window())
        .unwrap();
    choose_tree_menu(&h, cx, main.clone(), "转储 SQL 文件");
    cx.update_window(h.window.into(), |_, w, cx| w.press("enter", cx))
        .unwrap();
    h.settle(cx);
    let dump = h.directory.path().join("main.sql");
    h.save_to(cx, &dump);
    let restored = rusqlite::Connection::open_in_memory().unwrap();
    restored
        .execute_batch(&std::fs::read_to_string(dump).unwrap())
        .unwrap();
    assert_eq!(
        restored
            .query_row("SELECT name FROM recent", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "二"
    );
    assert_eq!(
        restored
            .query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name IN ('inserted','labels')",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
    let script = h.directory.path().join("menu.sql");
    std::fs::write(&script, "\u{feff}SELECT 'a;b'; SELECT 42;").unwrap();
    choose_tree_menu(&h, cx, main, "运行 SQL 文件…");
    assert!(!cx.did_prompt_for_paths());
    let runner = cx.update(|cx| {
        *cx.windows()
            .iter()
            .find(|win| win.window_id() != h.window.window_id())
            .expect("独立脚本窗口")
    });
    assert_window_titlebar(cx, runner);
    let click = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(runner, |_, w, cx| {
            w.render_frame(cx);
            w.click(id, cx)
        })
        .unwrap();
        cx.run_until_parked();
    };
    click(cx, "script-browse");
    h.choose_path(cx, &script);
    h.update(cx, |v, _, _| {
        assert_eq!(v.database.connections[0].queries.current.len(), 1)
    });
    let wait_log = |cx: &mut TestAppContext, expected: &str| {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            cx.run_until_parked();
            let log = cx
                .update_window(runner, |_, w, cx| {
                    w.render_frame(cx);
                    w.find("script-log").label().unwrap().to_owned()
                })
                .unwrap();
            if log.contains(expected) {
                break;
            }
            assert!(std::time::Instant::now() < end, "{log}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    let run = |cx: &mut TestAppContext, expected: &str| {
        click(cx, "script-start");
        wait_log(cx, expected);
    };
    run(cx, "已返回 2 个结果");
    std::fs::write(&script, "INSERT INTO items VALUES (1,'重复主键');").unwrap();
    run(cx, "运行失败");
    assert_eq!(
        db.query_row("SELECT count(*) FROM items", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    std::fs::write(&script, "WITH RECURSIVE t(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM t WHERE n<100000000) SELECT sum(n) FROM t;").unwrap();
    click(cx, "script-start");
    wait_log(cx, "正在运行");
    click(cx, "script-stop");
    wait_log(cx, "已停止");
    click(cx, "script-close");
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
    choose_connection_menu(&h, cx, 0, "关闭连接");
    choose_connection_menu(&h, cx, 0, "打开连接");
    h.update(cx, |view, window, _| {
        let connection = &view.database.connections[0];
        assert!(connection.query_tabs.is_empty());
        let queries = Node::find(
            &connection.browse.catalog.nodes,
            &Object::connection_queries(),
        )
        .unwrap()
        .element_id();
        assert!(window.try_find(queries).is_none());
    });
    choose_tree_menu(&h, cx, "database-table-list-body", "新建查询");
    h.update(cx, |v, _, _| {
        let c = &v.database.connections[0];
        assert!(c.main.connected && c.query_tabs[&1].connected);
        assert!(c.queries.current[&1].command.is_empty());
    });
    choose_connection_menu(&h, cx, 0, "编辑连接");
    let created = h.directory.path().join("新建.sqlite3");
    h.click(cx, "database-form-sqlite-create");
    h.save_to(cx, &created);
    h.update(cx, |v, _, cx| {
        let f = v.database.form.as_ref().unwrap();
        assert!(
            matches!(f.values(cx).unwrap().0.config,ConnectionConfig::Sqlite(s) if s.path==created)
        );
        assert_eq!(
            rusqlite::Connection::open_with_flags(
                &created,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
            )
            .unwrap()
            .query_row("SELECT count(*) FROM sqlite_schema", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
            0
        );
    });
}

#[gpui_kit::test]
fn sqlite_new_table_menus_open_visual_designer_and_save_to_main(cx: &mut TestAppContext) {
    use super::super::{
        DatabasePage, TableMode,
        test_support::{enter_name, press},
    };
    use gpui_kit::ElementId;

    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("new-table.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE items(value TEXT);
         INSERT INTO items VALUES ('keep');
         CREATE TABLE z_parent(id INTEGER PRIMARY KEY, label TEXT);",
    )
    .unwrap();
    h.update(cx, |view, window, cx| {
        view.database
            .connections
            .push(super::DatabaseConnection::new(
                super::ConnectionProfile {
                    name: "SQLite 新建表验收".into(),
                    id: "sqlite-new-table".into(),
                    group: None,
                    command: String::new(),
                    config: ConnectionConfig::Sqlite(super::SqliteConfig { path }),
                },
                window,
                cx,
            ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let find = |cx: &mut TestAppContext, object: &Object| {
        h.update(cx, |view, _, _| {
            Node::find(&view.database.connections[0].browse.catalog.nodes, object)
                .unwrap()
                .element_id()
        })
    };
    let main = find(cx, &Object::Database("main".into()));
    choose_tree_menu(&h, cx, main, "打开数据库");
    let folder = find(
        cx,
        &Object::Folder {
            database: "main".into(),
            section: Section::Tables,
        },
    );
    h.click(cx, folder.clone());
    let assert_designer = |cx: &mut TestAppContext| {
        h.update(cx, |view, window, cx| {
            let c = &view.database.connections[0];
            let DatabasePage::NewTable(key) = c.browse.tabs.page else {
                panic!("新建表应进入可视化设计");
            };
            assert!(c.query_tabs.is_empty());
            assert!(!c.browse.tabs.designs[&key].edited(cx));
            assert!(window.find("new-table-name").visible());
            assert!(window.find(("field-type", 0usize)).visible());
            assert!(window.try_find(("field-length", 0usize)).is_none());
            key
        })
    };
    for menu in [
        ElementId::from(folder),
        ("database-object-list-row", 0usize).into(),
    ] {
        choose_tree_menu(&h, cx, menu, "新建表");
        let key = assert_designer(cx);
        h.click(cx, ("database-close-design", key));
        h.update(cx, |view, _, _| {
            assert!(view.database.connections[0].browse.tabs.designs.is_empty());
        });
    }
    choose_tree_menu(&h, cx, "database-table-list-body", "新建表");
    let key = assert_designer(cx);
    let tab_order = h.update(cx, |view, _, _| {
        view.database.connections[0].browse.tabs.designs[&key].tab_order
    });
    enter_name(&h, cx, "new-table-name", "items");
    enter_name(&h, cx, ("new-column-name", 0usize), "id");
    h.click(cx, ("field-type", 0usize));
    h.click(cx, ("field-type", 0usize));
    press(&h, cx, "up");
    press(&h, cx, "up");
    press(&h, cx, "enter");
    h.click(cx, ("new-column-primary", 0usize));
    h.click(cx, "new-table-add-column");
    enter_name(&h, cx, ("new-column-name", 1usize), "value");
    enter_name(&h, cx, ("sqlite-field-default", 1usize), "NULL");
    h.click(cx, ("database-structure-part", 1usize));
    h.click(cx, "design-object-add");
    enter_name(&h, cx, ("design-object-name", 0usize), "new_items_value");
    h.click(cx, ("design-object-definition", 0usize));
    h.click(cx, ("design-picker-option", 1usize));
    h.click(cx, "picker-apply");
    let foreign_page = ("database-structure-part", 2usize);
    h.click(cx, foreign_page);
    h.click(cx, "design-object-add");
    enter_name(&h, cx, ("design-object-name", 0usize), "fk_value");
    h.click(cx, ("design-object-qualifier", 0usize));
    h.click(cx, ("design-picker-option", 1usize));
    h.click(cx, "picker-apply");
    let choose = |cx: &mut TestAppContext, field, name: &str| {
        h.click(cx, (field, 0usize));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let option = loop {
            h.settle(cx);
            if let Some(choice) = h.update(cx, |_, window, _| {
                (0..)
                    .map_while(|i: usize| window.try_find(("design-picker-option", i)))
                    .find(|item| item.label() == Some(name))
                    .and_then(|item| item.path().last().cloned())
            }) {
                break choice;
            }
            assert!(std::time::Instant::now() < deadline, "缺少可选项 {name}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        h.click(cx, option);
    };
    choose(cx, "reference-table", "z_parent");
    choose(cx, "design-object-definition", "id");
    h.click(cx, "picker-apply");
    h.click(cx, ("database-structure-part", 7usize));
    h.click(cx, "copy-design-sql");
    let preview = cx.update(|cx| cx.read_from_clipboard().unwrap().text().unwrap());
    assert!(preview.contains("\"id\" integer NOT NULL"), "{preview}");
    assert!(
        preview.contains("\"value\" text DEFAULT (NULL)"),
        "{preview}"
    );
    assert!(preview.contains("PRIMARY KEY (\"id\")"), "{preview}");
    assert!(
        preview.contains("FOREIGN KEY (\"value\") REFERENCES \"z_parent\" (\"id\")"),
        "{preview}"
    );
    assert!(
        preview.contains("CREATE INDEX main.\"new_items_value\""),
        "{preview}"
    );

    h.click(cx, "new-table-save");
    h.settle(cx);
    h.update(cx, |view, _, cx| {
        let browse = &view.database.connections[0].browse;
        assert!(browse.tabs.page == DatabasePage::NewTable(key));
        let draft = &browse.tabs.designs[&key];
        assert!(draft.edited(cx));
        assert!(draft.error.as_ref().unwrap().contains("already exists"));
    });
    assert_eq!(
        db.query_row("SELECT value FROM items", [], |row| row.get::<_, String>(0))
            .unwrap(),
        "keep"
    );

    enter_name(&h, cx, "new-table-name", "new items");
    h.click(cx, "new-table-save");
    h.settle(cx);
    h.update(cx, |view, window, _| {
        assert!(!view.status.error, "{}", view.status.message);
        let c = &view.database.connections[0];
        assert!(c.browse.tabs.designs.is_empty() && c.query_tabs.is_empty());
        let created = super::object("new items");
        assert!(Node::find(&c.browse.catalog.nodes, &Object::Table(created.clone())).is_some());
        let DatabasePage::Table(index) = c.browse.tabs.page else {
            panic!("保存后应打开新表结构");
        };
        let table = &c.browse.tabs.tables[index];
        assert_eq!(table.object, created);
        assert_eq!(table.tab_order, tab_order);
        assert!(table.mode == TableMode::Structure);
        assert!(window.find("new-table-add-column").visible());
    });
    let columns: Vec<(String, String, i64, i64)> = db
        .prepare(
            "SELECT name, type, \"notnull\", pk FROM pragma_table_info('new items') ORDER BY cid",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        columns,
        [
            ("id".into(), "INTEGER".into(), 1, 1),
            ("value".into(), "TEXT".into(), 0, 0),
        ]
    );
    assert_eq!(
        db.query_row(
            "SELECT dflt_value FROM pragma_table_info('new items') WHERE name='value'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "NULL"
    );
    assert_eq!(
        db.query_row(
            "SELECT name FROM pragma_index_info('new_items_value')",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "value"
    );
    let definition = || {
        db.query_row(
            "SELECT sql FROM sqlite_schema WHERE name='new items'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap()
    };
    assert!(definition().contains("fk_value"));
    h.click(cx, foreign_page);
    enter_name(&h, cx, ("design-object-name", 0usize), "fk_renamed");
    assert!(definition().contains("fk_value"));
    h.click(cx, "new-table-save");
    assert!(definition().contains("fk_renamed"));
    h.click(cx, ("design-object-row", 0usize));
    h.click(cx, "design-object-delete");
    assert!(definition().contains("fk_renamed"));
    h.click(cx, "new-table-save");
    assert!(!definition().contains("FOREIGN KEY"));

    h.click(cx, "database-objects-page");
    choose_tree_menu(&h, cx, "database-table-list-body", "新建表");
    let key = assert_designer(cx);
    enter_name(&h, cx, "new-table-name", "saved on close");
    enter_name(&h, cx, ("new-column-name", 0usize), "value");
    h.click(cx, ("database-close-design", key));
    h.click(cx, "save-changes-save");
    h.update(cx, |view, _, _| {
        assert!(!view.status.error, "{}", view.status.message);
        let browse = &view.database.connections[0].browse;
        assert_eq!(browse.tabs.tables.len(), 1);
        assert!(browse.tabs.designs.is_empty() && browse.tabs.page == DatabasePage::Objects);
    });
    assert_eq!(
        db.query_row(
            "SELECT name FROM pragma_table_info('saved on close')",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "value"
    );
}

#[gpui_kit::test]
fn sqlite_table_menus_share_design_and_save_field_changes_atomically(cx: &mut TestAppContext) {
    use super::super::test_support::{enter_name, press};
    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("table-design.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE items(id INTEGER PRIMARY KEY, label VARCHAR(80) DEFAULT 'fallback', spare INTEGER);
         CREATE INDEX z_id ON items(id);
         CREATE INDEX items_label ON items(label);
         INSERT INTO items VALUES(1, 'keep', 42);",
    )
    .unwrap();
    h.update(cx, |view, window, cx| {
        view.database
            .connections
            .push(super::DatabaseConnection::new(
                super::ConnectionProfile {
                    name: "SQLite 设计验收".into(),
                    id: "sqlite-table-design".into(),
                    group: None,
                    command: String::new(),
                    config: ConnectionConfig::Sqlite(super::SqliteConfig { path }),
                },
                window,
                cx,
            ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let find = |cx: &mut TestAppContext, object: &Object| {
        h.update(cx, |view, _, _| {
            Node::find(&view.database.connections[0].browse.catalog.nodes, object)
                .unwrap()
                .element_id()
        })
    };
    let main = find(cx, &Object::Database("main".into()));
    choose_tree_menu(&h, cx, main, "打开数据库");
    let folder = find(
        cx,
        &Object::Folder {
            database: "main".into(),
            section: Section::Tables,
        },
    );
    h.click(cx, folder);
    let row = object_list_row(&h, cx, "items");
    {
        cx.update_window(h.window.into(), |_, window, cx| window.right_click(row, cx))
            .unwrap();
        h.settle(cx);
        cx.update_window(h.window.into(), |_, window, cx| {
            let menu = window.within("popup-menu");
            let ordered = [
                "打开表",
                "设计表",
                "重命名表",
                "清空表",
                "删除表",
                "导入数据…",
                "导出数据…",
                "新建表",
                "刷新",
                "复制表",
                "查看建表 SQL",
                "转储 SQL 文件",
                "复制名称",
                "维护",
            ]
            .map(|label| menu.find_by_label(label).bounds().top());
            assert!(ordered.windows(2).all(|pair| pair[0] < pair[1]));
            assert!(menu.try_find_by_label("截断表").is_none());
            window.press("escape", cx);
        })
        .unwrap();
        h.settle(cx);
    }
    choose_tree_menu(&h, cx, row, "设计表");
    let field_names = || {
        db.prepare("SELECT name FROM pragma_table_info('items') ORDER BY cid")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    let remove = |cx: &mut TestAppContext, row| {
        h.click(cx, ("field-select", row));
        h.click(cx, "table-drop-column");
    };
    let fields = ("database-structure-part", 0usize);
    let preview = ("database-structure-part", 7usize);
    let save = "new-table-save";
    h.update(cx, |_, window, _| {
        assert_eq!(window.find(save).disabled(), Some(true));
        assert_eq!(window.find("table-drop-column").disabled(), Some(true));
        assert!(window.try_find("design-refresh").is_none());
    });
    h.click(cx, ("database-structure-part", 1usize));
    h.update(cx, |view, _, cx| {
        let table = view.database.active_database_table_mut().unwrap();
        assert_eq!(
            table.grid.read(cx).delegate().data.rows[0][0].text(),
            "items_label"
        );
    });
    h.click(cx, fields);
    remove(cx, 1usize);
    remove(cx, 1usize);
    assert_eq!(field_names(), ["id", "label", "spare"]);
    h.click(cx, preview);
    h.click(cx, "copy-design-sql");
    let sql = cx.update(|cx| cx.read_from_clipboard().unwrap().text().unwrap());
    assert!(
        sql.find("DROP COLUMN \"spare\"").unwrap() < sql.find("DROP COLUMN \"label\"").unwrap()
    );
    let close = ("database-close-table", 0usize);
    h.update(cx, |_, window, _| {
        assert!(window.try_find("discard-design").is_none())
    });
    h.click(cx, close);
    assert_eq!(h.confirmation(cx).unwrap().1, "是否保存对表的更改？");
    h.click(cx, "save-changes-cancel");
    h.update(cx, |view, _, _| {
        assert!(
            view.database
                .active_database_table_mut()
                .unwrap()
                .design_dirty()
        );
    });
    h.click(cx, close);
    h.click(cx, "save-changes-save");
    h.answer_confirmation(cx, "保存并删除字段");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        let table = view.database.active_database_table_mut().unwrap();
        assert!(table.design_dirty());
        assert!(table.error.as_ref().unwrap().contains("items_label"));
    });
    assert_eq!(field_names(), ["id", "label", "spare"]);
    assert_eq!(
        db.query_row("SELECT spare FROM items", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        42
    );

    h.click(cx, close);
    h.click(cx, "save-changes-discard");
    h.update(cx, |view, _, _| {
        assert!(view.database.connections[0].browse.tabs.tables.is_empty());
    });
    choose_tree_menu(&h, cx, row, "设计表");
    h.click(cx, fields);
    enter_name(&h, cx, ("new-column-name", 1usize), "display_name");
    remove(cx, 2usize);
    h.click(cx, "new-table-add-column");
    enter_name(&h, cx, ("new-column-name", 2usize), "new_field");
    assert_eq!(field_names(), ["id", "label", "spare"]);
    h.click(cx, save);
    let (_, detail) = h.confirmation(cx).unwrap();
    assert!(detail.contains("spare") && !detail.contains("label"));
    h.answer_confirmation(cx, "取消");
    h.settle(cx);
    assert_eq!(field_names(), ["id", "label", "spare"]);
    h.click(cx, close);
    h.click(cx, "save-changes-save");
    h.answer_confirmation(cx, "保存并删除字段");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert!(!view.status.error, "{}", view.status.message);
        assert!(view.database.connections[0].browse.tabs.tables.is_empty());
    });
    assert_eq!(field_names(), ["id", "display_name", "new_field"]);
    let retained = db.query_row(
        "SELECT display_name, new_field FROM items INDEXED BY items_label WHERE display_name='keep'",
        [],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
    ).unwrap();
    assert_eq!(retained, ("keep".into(), None));
    assert_eq!(
        db.query_row(
            "SELECT dflt_value FROM pragma_table_info('items') WHERE name='display_name'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "'fallback'"
    );
    h.click(cx, "database-objects-page");
    choose_tree_menu(&h, cx, row, "设计表");
    h.update(cx, |view, window, _| {
        let table = view.database.active_database_table_mut().unwrap();
        assert!(table.error.is_none(), "{:?}", table.error);
        assert!(window.find("new-table-add-column").visible());
        let columns = &table.structure.as_ref().unwrap().0;
        assert_eq!(
            columns
                .rows
                .iter()
                .map(|cells| cells[0].text())
                .collect::<Vec<_>>(),
            ["id", "display_name", "new_field"]
        );
    });
    h.click(cx, ("field-type", 1usize));
    h.click(cx, ("field-type", 1usize));
    for _ in 0..3 {
        press(&h, cx, "up");
    }
    press(&h, cx, "enter");
    h.click(cx, ("field-not-null", 1usize));
    h.click(cx, ("new-column-primary", 0usize));
    h.click(cx, ("new-column-primary", 1usize));
    let layout = || {
        db.query_row(
            "SELECT type, \"notnull\", pk FROM pragma_table_info('items') WHERE name='display_name'",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?)),
        ).unwrap()
    };
    assert_eq!(layout(), ("VARCHAR(80)".into(), 0, 0));
    h.click(cx, save);
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert!(!view.status.error, "{}", view.status.message);
        assert!(
            !view
                .database
                .active_database_table_mut()
                .unwrap()
                .design_dirty()
        );
    });
    assert_eq!(layout(), ("BLOB".into(), 1, 1));
    assert_eq!(
        db.query_row(
            "SELECT rowid, id FROM items WHERE display_name='keep'",
            [],
            |row| { Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)) }
        )
        .unwrap(),
        (1, 1)
    );
    h.click(cx, ("database-structure-part", 1usize));
    h.click(cx, ("design-object-row", 1usize));
    h.update(cx, |_, window, _| {
        assert_eq!(window.find("design-object-delete").disabled(), Some(true));
    });
    enter_name(&h, cx, ("design-object-name", 0usize), "by_label");
    enter_name(&h, cx, ("index-condition", 0usize), "id > 0");
    h.click(cx, ("design-object-definition", 0usize));
    h.click(cx, "sqlite-index-edit-keys");
    enter_name(
        &h,
        cx,
        "sqlite-index-keys-input",
        "lower(display_name) DESC",
    );
    h.click(cx, "picker-apply");
    h.click(cx, ("design-object-row", 2usize));
    h.click(cx, "design-object-delete");
    h.click(cx, "design-object-add");
    enter_name(&h, cx, ("design-object-name", 2usize), "by_id");
    h.click(cx, ("design-object-definition", 2usize));
    h.click(cx, ("design-picker-option", 0usize));
    h.click(cx, ("picker-sort", 0usize));
    h.click(cx, "picker-apply");
    let indexes = || {
        db.prepare("SELECT name FROM pragma_index_list('items') ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(
        indexes(),
        ["items_label", "sqlite_autoindex_items_1", "z_id"]
    );
    h.click(cx, save);
    h.update(cx, |view, _, _| {
        assert!(!view.status.error, "{}", view.status.message);
        assert!(
            !view
                .database
                .active_database_table_mut()
                .unwrap()
                .design_dirty()
        );
    });
    assert_eq!(indexes(), ["by_id", "by_label", "sqlite_autoindex_items_1"]);
    assert!(
        db.query_row(
            "SELECT sql FROM sqlite_schema WHERE name='by_label'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap()
        .contains("lower(display_name) DESC")
    );
    assert_eq!(
        db.query_row(
            "SELECT \"desc\" FROM pragma_index_xinfo('by_id') WHERE \"key\"=1",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

#[gpui_kit::test]
fn sqlite_catalog_opens_index_design_and_stages_a_trigger_on_its_table(cx: &mut TestAppContext) {
    use super::super::test_support::{enter_name, press};
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};

    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("sqlite-catalog-design.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT);
        CREATE INDEX by_name ON items(name);",
    )
    .unwrap();
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "sqlite-catalog-design".into(),
                name: "SQLite".into(),
                command: String::new(),
                group: None,
                config: ConnectionConfig::Sqlite(SqliteConfig { path }),
            },
            window,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let node = |cx: &mut TestAppContext, object| {
        h.update(cx, |view, _, _| {
            Node::find(&view.database.connections[0].browse.catalog.nodes, &object)
                .unwrap()
                .element_id()
        })
    };
    let folder = |cx: &mut TestAppContext, section| {
        node(
            cx,
            Object::Folder {
                database: "main".into(),
                section,
            },
        )
    };
    let main = node(cx, Object::Database("main".into()));
    choose_tree_menu(&h, cx, main, "打开数据库");
    let indexes = folder(cx, Section::Indexes);
    h.click(cx, indexes);
    let index = object_list_row(&h, cx, "by_name");
    choose_tree_menu(&h, cx, index, "设计索引");
    h.update(cx, |view, _, _| {
        let page = view.database.active_database_table_mut().unwrap();
        assert_eq!(page.object.name, "items");
        assert_eq!(page.structure_index, 1);
        assert!(!page.design_dirty());
    });
    h.click(cx, ("database-structure-part", 0usize));
    h.click(cx, ("field-type", 1usize));
    h.click(cx, ("field-type", 1usize));
    press(&h, cx, "down");
    press(&h, cx, "down");
    press(&h, cx, "enter");
    h.click(cx, "new-table-save");
    h.settle(cx);
    assert_eq!(
        db.query_row(
            "SELECT type FROM pragma_table_info('items') WHERE name='name'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "numeric"
    );
    let triggers = folder(cx, Section::Triggers);
    choose_tree_menu(&h, cx, triggers, "新建触发器…");
    h.click(cx, "sqlite-design-table-picker");
    press(&h, cx, "down");
    press(&h, cx, "enter");
    h.click(cx, "sqlite-design-table-confirm");
    h.settle(cx);
    h.update(cx, |view, window, _| {
        let page = view.database.active_database_table_mut().unwrap();
        assert_eq!(page.object.name, "items");
        assert_eq!(page.structure_index, 4);
        assert!(page.design_dirty());
        assert!(window.find(("design-object-row", 0usize)).visible());
    });
    enter_name(&h, cx, ("design-object-name", 0usize), "record_update");
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type='trigger'",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[gpui_kit::test]
fn sqlite_constraint_trigger_and_option_pages_share_the_design_draft(cx: &mut TestAppContext) {
    use super::super::test_support::{enter_name, press};
    use super::{ConnectionProfile, DatabaseConnection, SqliteConfig};

    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("design-pages.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT);
         CREATE TABLE zz_audit (id INTEGER);",
    )
    .unwrap();
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "sqlite-design-pages".into(),
                name: "SQLite 表设计验收".into(),
                command: String::new(),
                group: None,
                config: ConnectionConfig::Sqlite(SqliteConfig { path }),
            },
            window,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let main = h.update(cx, |view, _, _| {
        Node::find(
            &view.database.connections[0].browse.catalog.nodes,
            &Object::Database("main".into()),
        )
        .unwrap()
        .element_id()
    });
    choose_tree_menu(&h, cx, main, "打开数据库");
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "设计表");
    let part = |cx: &mut TestAppContext, index| h.click(cx, ("database-structure-part", index));
    let add = |cx: &mut TestAppContext, name| {
        h.click(cx, "design-object-add");
        enter_name(&h, cx, ("design-object-name", 0usize), name);
    };

    enter_name(&h, cx, ("sqlite-field-default", 1usize), "'valid'");
    part(cx, 8usize);
    add(cx, "uq_label");
    h.click(cx, ("design-object-definition", 0usize));
    h.click(cx, ("design-picker-option", 1usize));
    h.click(cx, "picker-apply");
    part(cx, 3usize);
    add(cx, "ck_label");
    enter_name(
        &h,
        cx,
        ("design-object-definition", 0usize),
        "length(label) > 0",
    );
    part(cx, 4usize);
    add(cx, "tr_record");
    enter_name(&h, cx, ("trigger-condition", 0usize), "NEW.id > 0");
    enter_name(
        &h,
        cx,
        ("design-object-definition", 0usize),
        "INSERT INTO zz_audit VALUES (NEW.id);",
    );
    part(cx, 5usize);
    h.click(cx, "sqlite-option-strict");
    h.click(cx, "sqlite-option-without-rowid");
    part(cx, 7usize);
    h.click(cx, "copy-design-sql");
    let sql = cx.update(|cx| cx.read_from_clipboard().unwrap().text().unwrap());
    for expected in [
        "uq_label",
        "ck_label",
        "tr_record",
        "WITHOUT ROWID, STRICT",
        "DEFAULT ('valid')",
    ] {
        assert!(sql.contains(expected), "{sql}");
    }
    let ddl = || {
        db.query_row(
            "SELECT sql FROM sqlite_schema WHERE name='items'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap()
    };
    assert!(!ddl().contains("uq_label"));
    assert!(!ddl().contains("DEFAULT"));
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name='tr_record'",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    h.click(cx, "new-table-save");
    h.update(cx, |view, _, _| {
        assert!(!view.status.error, "{}", view.status.message)
    });
    assert!(ddl().contains("uq_label") && ddl().contains("ck_label"));
    assert!(ddl().contains("WITHOUT ROWID, STRICT"));
    db.execute("INSERT INTO items (id) VALUES (7)", []).unwrap();
    assert_eq!(
        db.query_row("SELECT id FROM zz_audit", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        7
    );
    part(cx, 5usize);
    h.update(cx, |_, window, _| {
        assert_eq!(window.find("sqlite-option-strict").checked(), Some(true));
        assert_eq!(
            window.find("sqlite-option-without-rowid").checked(),
            Some(true)
        );
    });
    let label = || {
        db.query_row("SELECT label FROM items WHERE id=7", [], |row| {
            row.get::<_, String>(0)
        })
        .unwrap()
    };
    assert_eq!(label(), "valid");
    part(cx, 0usize);
    h.click(cx, ("sqlite-field-default", 1usize));
    press(&h, cx, "ctrl-a");
    press(&h, cx, "backspace");
    assert!(ddl().contains("DEFAULT ('valid')"));
    h.click(cx, "new-table-save");
    h.update(cx, |view, _, _| {
        assert!(!view.status.error, "{}", view.status.message)
    });
    assert!(!ddl().contains("DEFAULT"));
    assert_eq!(label(), "valid");
}

#[gpui_kit::test]
fn sqlite_copy_submenu_preserves_generated_columns_and_partial_indexes(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("copies.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(r#"CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT, len INTEGER AS (length(name)) STORED) STRICT;
        CREATE UNIQUE INDEX "i(x" ON items(lower(name)) WHERE name IS NOT NULL;
        INSERT INTO items(name) VALUES ('sample');
        INSERT INTO items(id,name) VALUES(10,'deleted');
        DELETE FROM items WHERE id=10;"#).unwrap();
    h.update(cx, |v, w, cx| {
        v.database.connections.push(super::DatabaseConnection::new(
            super::ConnectionProfile {
                name: "复制测试".into(),
                id: "sqlite-copy".into(),
                group: None,
                command: String::new(),
                config: ConnectionConfig::Sqlite(super::SqliteConfig { path }),
            },
            w,
            cx,
        ))
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let main = h.update(cx, |v, _, _| {
        Node::find(
            &v.database.connections[0].browse.catalog.nodes,
            &Object::Database("main".into()),
        )
        .unwrap()
        .element_id()
    });
    choose_tree_menu(&h, cx, main, "打开数据库");
    for data in [false, true] {
        choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "复制表");
        cx.update_window(h.window.into(), |_, w, cx| {
            if !data {
                w.press("down", cx)
            }
            w.press("enter", cx)
        })
        .unwrap();
        h.settle(cx);
        h.click(cx, "ok");
        h.update(cx, |v, _, _| {
            assert!(!v.status.error, "{}", v.status.message)
        });
        let count = db
            .query_row("SELECT count(*) FROM items_copy", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap();
        assert_eq!(count, i64::from(data));
        let id: i64 = db
            .query_row(
                "INSERT INTO items_copy(name) VALUES('new') RETURNING id",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(id, if data { 11 } else { 1 });
        assert!(
            db.execute("INSERT INTO items_copy(name) VALUES('NEW')", [])
                .is_err()
        );
        assert_eq!(
            db.query_row("SELECT len FROM items_copy WHERE name='new'", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            3
        );
        if data {
            choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "复制表");
            cx.update_window(h.window.into(), |_, w, cx| w.press("enter", cx))
                .unwrap();
            h.settle(cx);
            h.click(cx, "ok");
            h.update(cx, |v, _, _| assert!(v.status.error));
            assert_eq!(
                db.query_row("SELECT count(*) FROM items_copy", [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                2
            );
        }
        db.execute("DROP TABLE items_copy", []).unwrap();
    }
}

fn saved_connection_config(h: &Harness) -> serde_json::Value {
    let db = rusqlite::Connection::open_with_flags(
        h.directory.path().join("workspace.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let config: String = db
        .query_row("SELECT config FROM db_connections", [], |row| row.get(0))
        .unwrap();
    serde_json::from_str(&config).unwrap()
}
