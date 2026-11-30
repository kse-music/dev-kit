use super::{ConnectionProfile, DatabaseConnection, Module, RowChange, Tool};
use crate::ui::database::test_support::nosql_crud_server::RedisFixture;
use crate::ui::database::test_support::{choose_connection_menu, choose_tree_menu};
use crate::ui::test_support::Harness;
use gpui_kit::{TestAppContext, test::TestWindowExt};

#[gpui_kit::test]
fn redis_menus_filter_keys_stage_delete_and_open_database_scoped_queries(cx: &mut TestAppContext) {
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
        let nodes = &view.database.connections[0].browse.nodes;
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
        assert_eq!(connection.drafts[&0].database, "15");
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
    let query_folder = h.update(cx, |wb, _, _| {
        use super::{Node, Object, Section};
        Node::find(
            &wb.database.connections[0].browse.nodes,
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
        assert_eq!(c.drafts[&1].database, "0");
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
            let table = &view.database.connections[0].browse.tables[0];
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
            view.database.connections[0].browse.tables[0]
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
            let controls = view.database.connections[0].browse.tables[0]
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
            view.database.connections[0].browse.tables[0]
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
            view.database.connections[0].browse.tables[0]
                .grid
                .read(cx)
                .delegate()
                .data
                .rows[0][0]
                .text(),
            "greeting"
        )
    });
    choose_tree_menu(&h, cx, ("redis-grid-cell", 0usize), "设置 TTL");
    h.update(cx, |view, _, _| {
        assert!(
            view.database.connections[0].browse.tables[0]
                .editor
                .is_some()
        )
    });
    h.click(cx, "database-cell-cancel");
    choose_tree_menu(&h, cx, ("redis-grid-cell", 0usize), "删除键");
    h.update(cx, |view, _, _| {
        let table = &view.database.connections[0].browse.tables[0];
        assert!(matches!(
            table.draft.as_ref().unwrap().changes().as_slice(),
            [RowChange::Delete { .. }]
        ));
        assert!(
            fixture
                .keys
                .lock()
                .unwrap()
                .contains_key(b"greeting".as_slice())
        );
    });

    fixture.keys.lock().unwrap().clear();
    choose_connection_menu(&h, cx, 0, "刷新");
    h.update(cx, |_, window, _| {
        for (db, label) in [(db0, "0，0 个键"), (db15, "15，0 个键")] {
            assert_eq!(window.find(db).label(), Some(label));
        }
    });
}
