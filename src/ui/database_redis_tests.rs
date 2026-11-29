use super::super::tests::nosql_crud_server::RedisFixture;
use super::{ConnectionProfile, DatabaseConnection, Module, RowChange, Tool};
use crate::ui::database::tests::{choose_connection_menu, choose_tree_menu};
use crate::ui::tests::Harness;
use gpui_kit::TestAppContext;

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
    let (db0, db15) = h.update(cx, |view, _, _| {
        let nodes = &view.database.connections[0].browse.nodes;
        (nodes[0].element_id(), nodes[15].element_id())
    });
    choose_tree_menu(&h, cx, db15, "新建查询");
    h.update(cx, |view, window, cx| {
        let connection = &view.database.connections[0];
        assert_eq!(connection.drafts[0].database, "15");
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

    choose_tree_menu(&h, cx, db0, "打开键列表");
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
}
