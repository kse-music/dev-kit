use super::super::{DatabasePage, Node, Object, Section, TableRef};
use super::*;

fn enter(h: &Harness, cx: &mut TestAppContext, field: &'static str, value: &str) {
    h.click(cx, field);
    cx.update_window(h.window.into(), |_, window, cx| {
        window.press("ctrl-a", cx);
        window.input(value, cx);
    })
    .unwrap();
}

#[gpui_kit::test]
fn mongo_right_click_lifecycle_targets_the_selected_database_and_collection(
    cx: &mut TestAppContext,
) {
    let h = Harness::new(cx, super::super::super::Tool::Base64, "");
    let server = nosql_crud_server::MongoFixture::new();
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "mongo-menu".into(),
                name: "MongoDB 测试".into(),
                config: server.config(),
                command: String::new(),
                group: None,
            },
            window,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");

    let system_id = h.update(cx, |view, _, cx| {
        let node = Node::new(Object::Database("admin".into()));
        let id = node.element_id();
        view.database.connections[0].browse.nodes.push(node);
        cx.notify();
        id
    });
    h.settle(cx);
    h.update(cx, |_, win, _| {
        assert!(win.try_find(system_id.clone()).is_none())
    });
    choose_connection_menu(&h, cx, 0, "显示系统数据库");
    h.update(cx, |_, win, _| {
        assert!(win.find(system_id.clone()).visible())
    });
    choose_connection_menu(&h, cx, 0, "隐藏系统数据库");
    h.update(cx, |_, win, _| assert!(win.try_find(system_id).is_none()));

    choose_connection_menu(&h, cx, 0, "新建数据库…");
    enter(&h, cx, "mongo-database-name", "workbench_menu");
    enter(&h, cx, "mongo-collection-name", "first");
    h.click(cx, "ok");
    let database_id = h.update(cx, |view, _, _| {
        assert!(!view.status_error, "{}", view.status);
        view.database.connections[0]
            .browse
            .nodes
            .iter()
            .find(|node| node.object.name() == "workbench_menu")
            .unwrap()
            .element_id()
    });
    choose_tree_menu(&h, cx, database_id.clone(), "新建查询");
    h.update(cx, |view, window, cx| {
        let connection = &mut view.database.connections[0];
        assert_eq!(connection.drafts[0].database, "workbench_menu");
        assert!(matches!(
            connection.browse.page,
            DatabasePage::Query(Some(0))
        ));
        assert!(connection.query_tabs[&0].connected);
        connection.query_tabs[&0].editor.update(cx, |editor, cx| {
            editor.set_value(r#"{"ping":1}"#, window, cx)
        });
    });
    h.click(cx, "database-execute");
    h.update(cx, |view, _, _| {
        let pane = &view.database.connections[0].query_tabs[&0];
        assert!(!pane.error, "{}", pane.message);
        assert!(pane.execution.results[0].tsv().contains("workbench_menu"));
    });

    choose_tree_menu(&h, cx, database_id.clone(), "打开数据库");
    let folder_id = h.update(cx, |view, _, _| {
        let root = view.database.connections[0]
            .browse
            .nodes
            .iter()
            .find(|node| node.object.name() == "workbench_menu")
            .unwrap();
        assert!(root.children.iter().any(|node| matches!(
            &node.object,
            Object::Folder {
                section: Section::Queries,
                ..
            }
        ) && node.children.len() == 1));
        root.children[0].element_id()
    });
    choose_tree_menu(&h, cx, folder_id, "新建集合…");
    enter(&h, cx, "mongo-collection-name", "second");
    h.click(cx, "ok");
    let fixture = tempfile::tempdir().unwrap();
    let input = fixture.path().join("input.json");
    std::fs::write(
        &input,
        r#"[{"_id":1,"name":"first"},{"_id":2,"name":"second"}]"#,
    )
    .unwrap();
    let row = ("database-object-list-row", 1usize);
    choose_tree_menu(&h, cx, row, "导入数据…");
    h.click(cx, "mongo-transfer-json");
    h.choose_path(cx, &input);
    assert_eq!(h.confirmation(cx).unwrap().0, "导入 JSON");
    h.answer_confirmation(cx, "导入 JSON");
    h.settle(cx);
    choose_tree_menu(&h, cx, row, "打开集合");
    h.update(cx, |view, _, cx| {
        let table = &view.database.connections[0].browse.tables[0];
        assert_eq!(table.grid.read(cx).delegate().data.columns, ["_id", "name"]);
        table
            .grid
            .update(cx, |grid, cx| grid.set_selected_cell(1, 1, cx));
        cx.notify();
    });
    h.settle(cx);
    h.click(cx, "mongo-view-document");
    cx.update_window(h.window.into(), |_, win, cx| {
        assert!(win.find("mongo-document-preview").visible());
        win.press("escape", cx);
    })
    .unwrap();
    h.settle(cx);
    h.click(cx, "mongo-filter-value");
    h.update(cx, |view, _, cx| {
        let table = &view.database.connections[0].browse.tables[0];
        let result = &table.grid.read(cx).delegate().data;
        assert_eq!(result.rows.len(), 1);
        assert_eq!(result.rows[0][1].text(), "second");
    });
    h.click(cx, "mongo-json-grid");
    h.update(cx, |view, _, cx| {
        let table = &view.database.connections[0].browse.tables[0];
        let result = &table.grid.read(cx).delegate().data;
        assert_eq!(result.columns, ["document"]);
        assert!(result.rows[0][0].text().contains("$numberInt"));
    });
    h.click(cx, "mongo-field-grid");
    h.click(cx, "mongo-find");
    enter(&h, cx, "mongo-find-filter", r#"{"name":"second"}"#);
    h.click(cx, "ok");
    h.update(cx, |view, _, _| {
        let table = &view.database.connections[0].browse.tables[0];
        let result = &table.data.as_ref().unwrap().0;
        assert_eq!(result.rows.len(), 1);
        assert!(result.rows[0][0].text().contains("second"));
    });
    h.click(cx, "mongo-find-reset");
    h.update(cx, |view, _, _| {
        assert_eq!(
            view.database.connections[0].browse.tables[0]
                .data
                .as_ref()
                .unwrap()
                .0
                .rows
                .len(),
            2
        )
    });

    h.click(cx, "database-objects-page");
    choose_tree_menu(&h, cx, row, "管理索引");
    h.click(cx, "mongo-create-index");
    enter(&h, cx, "mongo-index-name", "by_name");
    enter(&h, cx, "mongo-index-keys", r#"{"name":1}"#);
    h.click(cx, "ok");
    h.update(cx, |view, _, _| {
        let table = &view.database.connections[0].browse.tables[0];
        assert_eq!(table.structure_index, 1);
        assert!(
            table
                .structure
                .as_ref()
                .unwrap()
                .1
                .tsv()
                .contains("by_name")
        );
    });
    h.click(cx, "database-objects-page");
    choose_tree_menu(&h, cx, row, "导出数据…");
    h.click(cx, "mongo-transfer-json");
    let output = fixture.path().join("output.json");
    h.save_to(cx, &output);
    let exported: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output).unwrap()).unwrap();
    assert_eq!(exported.as_array().unwrap().len(), 2);

    let (source, disclosure) = h.update(cx, |view, _, _| {
        let nodes = &view.database.connections[0].browse.nodes;
        let folder = Node::find(
            nodes,
            &Object::Folder {
                database: "workbench_menu".into(),
                section: Section::Collections,
            },
        )
        .unwrap();
        let source = Node::find(
            &folder.children,
            &Object::Table(TableRef {
                database: "workbench_menu".into(),
                schema: None,
                name: "second".into(),
            }),
        )
        .unwrap()
        .element_id();
        let disclosure = (!folder.expanded)
            .then(|| gpui_kit::SharedString::from(format!("database-disclosure-{}", folder.id)));
        (source, disclosure)
    });
    if let Some(disclosure) = disclosure {
        h.click(cx, disclosure);
    }
    choose_tree_menu(&h, cx, source, "导出数据…");
    h.click(cx, "mongo-transfer-csv");
    let output = fixture.path().join("output.csv");
    h.save_to(cx, &output);
    assert_eq!(
        std::fs::read_to_string(&output).unwrap(),
        "_id,name\n1,first\n2,second\n"
    );
    let first = ("database-object-list-row", 0usize);
    let choose_csv = |cx: &mut TestAppContext| {
        choose_tree_menu(&h, cx, first, "导入数据…");
        h.click(cx, "mongo-transfer-csv");
        h.choose_path(cx, &output);
        let (title, detail) = h.confirmation(cx).unwrap();
        assert_eq!(title, "导入 CSV");
        assert!(detail.contains("workbench_menu / first"));
    };
    let insert_count = || {
        server
            .server
            .trace
            .lock()
            .unwrap()
            .iter()
            .filter(|name| *name == "insert")
            .count()
    };
    let before = insert_count();
    choose_csv(cx);
    h.answer_confirmation(cx, "取消");
    h.settle(cx);
    assert_eq!(insert_count(), before);
    choose_csv(cx);
    h.answer_confirmation(cx, "导入 CSV");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert!(!view.status_error, "{}", view.status);
        assert_eq!(view.status, "导入 CSV完成 · 2 个文档");
    });
    assert_eq!(insert_count(), before + 1);
    h.click(cx, "database-objects-page");

    let delete_count = || {
        server
            .server
            .trace
            .lock()
            .unwrap()
            .iter()
            .filter(|name| name.as_str() == "delete")
            .count()
    };
    let before = delete_count();
    choose_tree_menu(&h, cx, row, "清空集合");
    assert!(
        h.confirmation(cx)
            .unwrap()
            .1
            .contains("workbench_menu / second")
    );
    h.answer_confirmation(cx, "取消");
    h.settle(cx);
    assert_eq!(delete_count(), before);
    choose_tree_menu(&h, cx, row, "清空集合");
    h.answer_confirmation(cx, "清空集合");
    h.settle(cx);
    assert_eq!(delete_count(), before + 1);
    h.update(cx, |view, _, _| {
        let table = &view.database.connections[0].browse.tables[0];
        assert!(
            table
                .structure
                .as_ref()
                .unwrap()
                .1
                .tsv()
                .contains("by_name")
        );
    });
    choose_tree_menu(&h, cx, database_id.clone(), "删除数据库");
    assert!(h.confirmation(cx).unwrap().1.contains("workbench_menu"));
    h.answer_confirmation(cx, "删除数据库");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        let connection = &view.database.connections[0];
        assert!(
            connection
                .browse
                .nodes
                .iter()
                .all(|node| node.object.name() != "workbench_menu")
        );
        assert!(connection.browse.tables.is_empty() && connection.query_tabs.is_empty());
        assert_eq!(connection.drafts.len(), 1);
        assert!(!view.status_error, "{}", view.status);
    });
}
