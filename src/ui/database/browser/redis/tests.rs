use super::{ConnectionProfile, DatabaseConnection, Module, Tool};
use crate::ui::database::test_support::nosql_crud_server::RedisFixture;
use crate::ui::database::test_support::{choose_connection_menu, choose_tree_menu};
use crate::ui::test_support::Harness;
use gpui_kit::{AppContext, TestAppContext, test::TestWindowExt};

#[gpui_kit::test]
fn redis_data_tabs_show_the_database_and_connection_name(cx: &mut TestAppContext) {
    use super::{Node, Object};
    use gpui_kit::base::test_support::texts;

    let fixture = RedisFixture::new();
    let h = Harness::new(cx, Tool::Base64, "");
    h.update(cx, |view, window, cx| {
        for name in ["cache-a", "cache-b"] {
            view.database.connections.push(DatabaseConnection::new(
                ConnectionProfile {
                    id: name.into(),
                    name: name.into(),
                    config: fixture.config(),
                    command: String::new(),
                    group: None,
                },
                window,
                cx,
            ));
        }
    });
    h.click(cx, ("module", Module::Database as usize));
    for index in 0..2 {
        choose_connection_menu(&h, cx, index, "打开连接");
        let database = h.update(cx, |view, _, _| {
            let connection = &view.database.connections[index];
            assert!(connection.main.connected, "{}", connection.main.message);
            Node::find(
                &connection.browse.catalog.nodes,
                &Object::Database("1".into()),
            )
            .expect("Redis fixture database 1")
            .element_id()
        });
        choose_tree_menu(&h, cx, database, "打开键列表");
    }
    h.update(cx, |view, window, _| {
        let painted = texts(window);
        for (connection, title) in view.database.connections.iter().zip([
            "(所有数据) @1 (cache-a) - 数据",
            "(所有数据) @1 (cache-b) - 数据",
        ]) {
            let scope = ("database-tab", connection.browse.tabs.tables[0].tab_order);
            let tab = window.within(scope).find(("database-table-page", 0usize));
            assert!(tab.visible());
            assert_eq!(tab.label(), Some(title));
            assert!(
                painted
                    .iter()
                    .any(|text| { text.path().contains(&scope.into()) && text.text() == title })
            );
        }
    });
}

#[gpui_kit::test]
fn redis_menus_filter_keys_confirm_delete_and_open_database_scoped_queries(
    cx: &mut TestAppContext,
) {
    let fixture = RedisFixture::new();
    let h = Harness::new(cx, Tool::Base64, "");
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "redis-test".into(),
                name: "Redis fixture".into(),
                config: fixture.config(),
                command: String::new(),
                group: None,
            },
            window,
            cx,
        ));
        cx.notify();
    });
    h.click(cx, ("module", Module::Database as usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let (db0, db15) = h.update(cx, |view, window, _| {
        assert!(window.find("database-objects-page").visible());
        assert!(window.try_find("database-query-page").is_none());
        assert!(view.database.connections[0].query_tabs.is_empty());
        let nodes = &view.database.connections[0].browse.catalog.nodes;
        let locate = |name: &str| {
            super::Node::find(nodes, &super::Object::Database(name.into()))
                .unwrap()
                .element_id()
        };
        let db0 = locate("0");
        let db15 = locate("15");
        let mut assert_count = |id: gpui_kit::SharedString, expected| {
            let row = window.find(id.clone());
            assert_eq!(row.label(), Some(expected));
            let count = window.within(id).find("redis-database-key-count");
            assert!(count.visible());
            assert_eq!(
                row.bounds().right() - count.bounds().right(),
                gpui_kit::px(4.)
            );
        };
        assert_count(db0.clone(), "0，1 个键");
        assert_count(db15.clone(), "15，0 个键");
        (db0, db15)
    });
    choose_tree_menu(&h, cx, db15.clone(), "新建查询");
    h.update(cx, |view, window, cx| {
        let connection = &view.database.connections[0];
        assert!(window.try_find("database-query-page").is_none());
        assert_eq!(connection.queries.current[&0].database, "15");
        let pane = &connection.query_tabs[&0];
        assert!(pane.connected, "{}", pane.message);
        pane.editor
            .update(cx, |editor, cx| editor.set_value("DBSIZE", window, cx));
    });
    h.click(cx, "database-execute");
    h.update(cx, |view, _, _| {
        assert_eq!(
            view.database.connections[0].query_tabs[&0]
                .execution
                .results[0]
                .rows[0][0]
                .text(),
            "0"
        );
    });

    crate::ui::database::browser::test_support::choose_query_database(&h, cx, "0");
    h.answer_confirmation(cx, "切换数据库");
    h.settle(cx);
    h.click(cx, "database-execute");
    h.update(cx, |view, _, _| {
        let pane = &view.database.connections[0].query_tabs[&0];
        assert!(!pane.error, "{}", pane.message);
        assert_eq!(pane.execution.results[0].rows[0][0].text(), "1");
    });
    choose_tree_menu(&h, cx, db0.clone(), "打开数据库");
    let keys = h.update(cx, |view, _, _| {
        use super::{Node, Object, Section};
        Node::find(
            &view.database.connections[0].browse.catalog.nodes,
            &Object::Folder {
                database: "0".into(),
                section: Section::Keys,
            },
        )
        .unwrap()
        .element_id()
    });
    h.click(cx, keys.clone());
    let entry = fixture
        .keys
        .lock()
        .unwrap()
        .remove(b"greeting".as_slice())
        .unwrap();
    choose_tree_menu(&h, cx, keys, "刷新");
    h.update(cx, |_, window, _| {
        assert_eq!(window.find(db0.clone()).label(), Some("0，0 个键"))
    });
    fixture
        .keys
        .lock()
        .unwrap()
        .insert(b"greeting".to_vec(), entry);
    h.click(cx, "database-object-refresh");
    h.update(cx, |_, window, _| {
        assert_eq!(window.find(db0.clone()).label(), Some("0，1 个键"))
    });

    let query_folder = h.update(cx, |wb, _, _| {
        use super::{Node, Object, Section};
        Node::find(
            &wb.database.connections[0].browse.catalog.nodes,
            &Object::Folder {
                database: "0".into(),
                section: Section::Queries,
            },
        )
        .unwrap()
        .element_id()
    });
    let external = h.directory.path().join("redis-query.txt");
    std::fs::write(&external, "DBSIZE").unwrap();
    choose_tree_menu(&h, cx, query_folder, "打开外部查询…");
    h.choose_path(cx, &external);
    h.update(cx, |wb, _, cx| {
        let c = &wb.database.connections[0];
        assert_eq!(c.queries.current[&1].database, "0");
        assert_eq!(c.query_tabs[&1].editor.read(cx).value().as_ref(), "DBSIZE");
        assert!(c.query_tabs[&1].execution.results.is_empty());
        assert!(wb.database.snapshot().queries.is_empty());
    });
    h.click(cx, "database-execute");
    h.update(cx, |wb, _, _| {
        assert_eq!(
            wb.database.connections[0].query_tabs[&1].execution.results[0].rows[0][0].text(),
            "1"
        );
    });
    crate::ui::database::test_support::run_fixture_file(
        &h,
        cx,
        db0.clone(),
        "运行命令文件…",
        "DBSIZE\nDBSIZE",
        "已返回 2 个结果",
    );
    choose_tree_menu(&h, cx, db0.clone(), "打开键列表");
    let apply = |pattern: &str, cx: &mut TestAppContext| {
        h.update(cx, |view, window, cx| {
            let table = &view.database.connections[0].browse.tabs.tables[0];
            let controls = table.redis_filter.as_ref().unwrap();
            controls
                .pattern
                .update(cx, |input, cx| input.set_value(pattern, window, cx));
        });
        h.click(cx, "redis-apply-filter");
    };
    apply("missing:*", cx);
    h.update(cx, |view, _, cx| {
        assert!(
            view.database.connections[0].browse.tabs.tables[0]
                .grid
                .read(cx)
                .delegate()
                .data
                .rows
                .is_empty()
        )
    });
    apply("greet*", cx);
    let set_type = |cx: &mut TestAppContext, kind: &str| {
        h.update(cx, |view, window, cx| {
            let controls = view.database.connections[0].browse.tabs.tables[0]
                .redis_filter
                .as_ref()
                .unwrap();
            controls.kind.update(cx, |state, cx| {
                state.set_selected_value(&kind.into(), window, cx)
            });
        });
    };
    set_type(cx, "hash");
    apply("greet*", cx);
    h.update(cx, |view, _, cx| {
        assert!(
            view.database.connections[0].browse.tabs.tables[0]
                .grid
                .read(cx)
                .delegate()
                .data
                .rows
                .is_empty()
        );
    });
    set_type(cx, "string");
    apply("greet*", cx);
    h.update(cx, |view, _, cx| {
        assert_eq!(
            view.database.connections[0].browse.tabs.tables[0]
                .grid
                .read(cx)
                .delegate()
                .data
                .rows[0][0]
                .text(),
            "greeting"
        )
    });
    choose_tree_menu(&h, cx, ("redis-grid-cell", 3usize), "编辑键…");
    h.update(cx, |_, window, _| {
        assert!(window.find("database-redis-ttl").visible());
    });
    h.click(cx, "database-record-cancel");
    choose_tree_menu(&h, cx, ("redis-grid-cell", 0usize), "删除键");
    h.update(cx, |view, window, _| {
        let table = &view.database.connections[0].browse.tabs.tables[0];
        assert!(table.edits.draft().unwrap().changes().is_empty());
        assert!(
            fixture
                .keys
                .lock()
                .unwrap()
                .contains_key(b"greeting".as_slice())
        );
        assert_eq!(window.find(db0.clone()).label(), Some("0，1 个键"));
    });

    let external = fixture.keys.lock().unwrap()[b"greeting".as_slice()].clone();
    h.answer_confirmation(cx, "删除");
    h.settle(cx);
    h.update(cx, |view, window, cx| {
        let table = &view.database.connections[0].browse.tabs.tables[0];
        assert!(table.error.is_none(), "{:?}", table.error);
        assert!(table.grid.read(cx).delegate().data.rows.is_empty());
        assert_eq!(window.find(db0.clone()).label(), Some("0，0 个键"));
    });
    assert!(
        !fixture
            .keys
            .lock()
            .unwrap()
            .contains_key(b"greeting".as_slice())
    );

    fixture
        .keys
        .lock()
        .unwrap()
        .insert(b"outside-filter".to_vec(), external);
    h.click(cx, "database-row-add");
    cx.update_window(h.window.into(), |_, window, cx| {
        window.input("greeting-new", cx)
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert_eq!(window.find(db0.clone()).label(), Some("0，0 个键"));
    });
    h.click(cx, "database-record-save");
    h.update(cx, |view, window, cx| {
        let table = &view.database.connections[0].browse.tabs.tables[0];
        assert!(table.error.is_none(), "{:?}", table.error);
        assert_eq!(table.grid.read(cx).delegate().data.rows.len(), 1);
        assert_eq!(window.find(db0.clone()).label(), Some("0，2 个键"));
        assert_eq!(window.find(db15.clone()).label(), Some("15，0 个键"));
    });

    fixture.keys.lock().unwrap().clear();
    choose_connection_menu(&h, cx, 0, "刷新");
    h.update(cx, |_, window, _| {
        for (db, label) in [(db0, "0，0 个键"), (db15, "15，0 个键")] {
            assert_eq!(window.find(db).label(), Some(label));
        }
    });
}
