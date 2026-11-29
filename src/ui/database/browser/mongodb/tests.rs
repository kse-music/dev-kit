use super::super::{DatabasePage, Node, Object, Section, TableRef};
use crate::ui::database::browser::test_support::choose_query_database;
use crate::ui::database::test_support::{
    choose_connection_menu, choose_tree_menu, nosql_crud_server, save_named_query,
};
use crate::ui::database::test_support::{
    choose_transfer_format, finish_transfer, review_transfer_import, save_transfer_export,
};
use crate::ui::database::{ConnectionProfile, DatabaseConnection};
use crate::ui::test_support::Harness;
use gpui_kit::{AppContext, TestAppContext, test::TestWindowExt};

fn enter(h: &Harness, cx: &mut TestAppContext, field: &'static str, value: &str) {
    h.click(cx, field);
    cx.update_window(h.window.into(), |_, window, cx| {
        window.press("ctrl-a", cx);
        window.input(value, cx);
    })
    .unwrap();
}

#[gpui_kit::test]
fn connection_query_folder_stays_first_and_saves_to_the_selected_database(cx: &mut TestAppContext) {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let fixture = nosql_crud_server::MongoFixture::new();
    let id = "mongo-query-folders";
    h.update(cx, |wb, w, cx| {
        wb.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: id.into(),
                name: "查询目录验收".into(),
                config: fixture.config(),
                command: String::new(),
                group: None,
            },
            w,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let (folder, database) = h.update(cx, |wb, _, _| {
        let nodes = &wb.database.connections[0].browse.nodes;
        assert_eq!(nodes[0].object, Object::connection_queries());
        assert!(nodes[0].children.is_empty());
        let db = Node::find(nodes, &Object::Database("test".into())).unwrap();
        (nodes[0].element_id(), db.element_id())
    });
    choose_tree_menu(&h, cx, database, "打开数据库");
    h.click(cx, folder.clone());
    h.click(cx, "object-new-query");
    h.update(cx, |wb, w, cx| {
        let connection = &wb.database.connections[0];
        assert!(connection.drafts[&0].database.is_empty());
        let tab = &connection.query_tabs[&0];
        assert!(tab.session.is_none() && !tab.connected);
        assert!(w.find("query-database-picker").visible());
        tab.editor
            .update(cx, |s, cx| s.set_value(r#"{"ping":1}"#, w, cx));
    });
    h.click(cx, "database-execute");
    h.update(cx, |wb, _, _| {
        assert!(wb.database.snapshot().queries.is_empty());
        assert!(
            wb.database.connections[0].query_tabs[&0]
                .execution
                .results
                .is_empty()
        );
    });
    save_named_query(&h, cx, "连接查询");
    h.click(cx, ("sql-query-close", 0usize));
    choose_connection_menu(&h, cx, 0, "刷新");
    h.click(cx, folder.clone());
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "设计查询");
    h.update(cx, |wb, _, cx| {
        let connection = &wb.database.connections[0];
        assert_eq!(connection.browse.nodes[0].element_id(), folder);
        assert_eq!(
            connection.query_tabs[&0].editor.read(cx).value().as_ref(),
            r#"{"ping":1}"#
        );
    });
    choose_query_database(&h, cx, "test");
    h.update(cx, |wb, _, _| {
        let connection = &wb.database.connections[0];
        assert!(
            connection.query_tabs[&0].connected,
            "{}",
            connection.query_tabs[&0].message
        );
        assert_eq!(connection.drafts[&0].database, "test");
        assert!(connection.saved_queries[&0].database.is_empty());
        assert_eq!(connection.browse.nodes[0].children.len(), 1);
    });
    h.click(cx, "database-execute");
    h.update(cx, |wb, _, _| {
        assert!(
            !wb.database.connections[0].query_tabs[&0]
                .execution
                .results
                .is_empty()
        );
    });
    h.click(cx, "query-save");
    h.update(cx, |wb, _, _| {
        let connection = &wb.database.connections[0];
        let nodes = &connection.browse.nodes;
        assert_eq!(nodes[0].object, Object::connection_queries());
        assert!(nodes[0].children.is_empty());
        let db_queries = Node::find(
            nodes,
            &Object::Folder {
                database: "test".into(),
                section: Section::Queries,
            },
        )
        .unwrap();
        assert_eq!(
            db_queries.children[0].object,
            super::super::query_object(0, &connection.saved_queries[&0])
        );
        assert_eq!(wb.database.snapshot().queries[id][0].database, "test");
    });
}

#[gpui_kit::test]
fn mongo_view_and_function_catalog_edit_save_and_delete(cx: &mut TestAppContext) {
    use crate::ui::database::test_support::{enter_catalog_definition, save_new_catalog_object};
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let fixture = nosql_crud_server::MongoFixture::new();
    h.update(cx, |wb, w, cx| {
        wb.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "mongo-catalog".into(),
                name: "MongoDB 对象测试".into(),
                config: fixture.config(),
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
            Node::find(&wb.database.connections[0].browse.nodes, object)
                .unwrap()
                .element_id()
        })
    };
    let folder = |section| Object::Folder {
        database: "test".into(),
        section,
    };
    let database = find(cx, &Object::Database("test".into()));
    choose_tree_menu(&h, cx, database, "打开数据库");
    let views = find(cx, &folder(Section::Views));
    let source = h.update(cx, |wb, _, _| {
        Node::find(
            &wb.database.connections[0].browse.nodes,
            &folder(Section::Collections),
        )
        .unwrap()
        .children[0]
            .object
            .name()
            .to_owned()
    });
    choose_tree_menu(&h, cx, views.clone(), "新建视图…");
    h.update(cx, |wb, w, cx| {
        let c = &wb.database.connections[0];
        let DatabasePage::CatalogEditor(key) = c.browse.page else {
            panic!("expected view editor")
        };
        c.browse.catalog_editors[&key]
            .source
            .as_ref()
            .unwrap()
            .update(cx, |state, cx| {
                let source = gpui_kit::SharedString::from(source.clone());
                state.set_selected_value(&source, w, cx);
                assert_eq!(state.selected_value(), Some(&source));
                cx.emit(super::super::SelectEvent::Confirm(Some(source)));
            });
    });
    enter_catalog_definition(&h, cx, "[]");
    h.click(cx, "catalog-editor-preview");
    h.update(cx, |_, w, _| {
        assert!(w.find("catalog-preview-result").visible())
    });
    save_new_catalog_object(&h, cx, "fixture_view");
    let views = find(cx, &folder(Section::Views));
    h.click(cx, views);
    let view = Object::Table(TableRef {
        database: "test".into(),
        schema: None,
        name: "fixture_view".into(),
    });
    h.update(cx, |wb, _, _| {
        let node = Node::find(&wb.database.connections[0].browse.nodes, &view).unwrap();
        assert_eq!(node.details, ["view".to_owned(), source.clone()]);
    });
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "设计视图");
    enter_catalog_definition(&h, cx, r#"[{"$limit":1}]"#);
    h.click(cx, "catalog-editor-save");
    h.update(cx, |_, w, _| {
        assert!(w.try_find("catalog-save-name").is_none())
    });
    let views = find(cx, &folder(Section::Views));
    h.click(cx, views);
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "删除视图");
    h.answer_confirmation(cx, "删除视图");
    h.settle(cx);
    h.update(cx, |wb, _, _| {
        assert!(Node::find(&wb.database.connections[0].browse.nodes, &view).is_none())
    });

    let functions = find(cx, &folder(Section::Functions));
    choose_tree_menu(&h, cx, functions.clone(), "新建函数…");
    enter_catalog_definition(&h, cx, "function () { return 1; }");
    save_new_catalog_object(&h, cx, "fixture_function");
    h.click(cx, functions);
    let function = Object::CatalogItem {
        database: "test".into(),
        section: Section::Functions,
        procedure: false,
        name: "fixture_function".into(),
    };
    find(cx, &function);
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "设计函数");
    h.update(cx, |_, w, _| {
        assert!(w.find("catalog-definition-editor").visible())
    });
    let functions = find(cx, &folder(Section::Functions));
    h.click(cx, functions);
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "删除函数");
    h.answer_confirmation(cx, "删除函数");
    h.settle(cx);
    h.update(cx, |wb, _, _| {
        assert!(Node::find(&wb.database.connections[0].browse.nodes, &function).is_none());
        assert!(wb.database.snapshot().queries.is_empty());
    });
}

#[gpui_kit::test]
fn protected_mongo_collection_keeps_disabled_actions_in_tree_and_list(cx: &mut TestAppContext) {
    use crate::ui::database::test_support::check_disabled_item;
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let server = nosql_crud_server::MongoFixture::new();
    let entry = h.update(cx, |v, w, cx| {
        let profile = ConnectionProfile {
            id: "protected".into(),
            name: "Mongo fixture".into(),
            config: server.config(),
            command: String::new(),
            group: None,
        };
        let mut c = DatabaseConnection::new(profile, w, cx);
        c.main.connected = true;
        c.browse.expanded = true;
        let mut root = Node::new(Object::Database("test".into()));
        root.loaded = true;
        root.expanded = true;
        let node = Node::new(Object::Table(TableRef {
            database: "test".into(),
            schema: None,
            name: "system.fixture".into(),
        }));
        let entry = node.element_id();
        root.children = c.mongo_sections("test", vec![node]);
        root.children[0].expanded = true;
        c.browse.selected = Some(root.children[0].object.clone());
        c.browse.nodes.push(root);
        v.database.active = Some(c.profile.id.clone());
        v.database.connections.push(c);
        entry
    });
    h.click(cx, ("module", 1usize));
    for label in [
        "重命名集合",
        "清空集合",
        "删除集合",
        "管理索引",
        "导入数据…",
    ] {
        check_disabled_item(&h, cx, entry.clone(), label);
        check_disabled_item(&h, cx, ("database-object-list-row", 0usize), label);
    }
    h.update(cx, |v, _, _| {
        assert!(v.database.connections[0].browse.tables.is_empty())
    });
}

#[gpui_kit::test]
fn mongo_right_click_lifecycle_targets_the_selected_database_and_collection(
    cx: &mut TestAppContext,
) {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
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
        assert_eq!(connection.drafts[&0].database, "workbench_menu");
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

    choose_query_database(&h, cx, "test");
    h.click(cx, "database-execute");
    h.update(cx, |view, _, _| {
        let pane = &view.database.connections[0].query_tabs[&0];
        assert!(!pane.error, "{}", pane.message);
        assert!(pane.execution.results[0].tsv().contains("test"));
    });
    choose_query_database(&h, cx, "workbench_menu");
    crate::ui::database::test_support::save_named_query(&h, cx, "MongoDB 验收查询");
    choose_tree_menu(&h, cx, database_id.clone(), "打开数据库");
    crate::ui::database::test_support::run_fixture_file(
        &h,
        cx,
        database_id.clone(),
        "运行脚本文件…",
        r#"{"ping":1}"#,
        "运行完成",
    );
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
    choose_transfer_format(&h, cx, "mongo-transfer-json");
    review_transfer_import(&h, cx, &input);
    finish_transfer(&h, cx);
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
    choose_tree_menu(&h, cx, ("database-grid-cell", 3usize), "筛选");
    cx.update_window(h.window.into(), |_, win, cx| win.press("enter", cx))
        .unwrap();
    h.settle(cx);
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
    enter(&h, cx, "mongo-find-filter", r#"{"name":"second"}"#);
    h.click(cx, "mongo-find");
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
    choose_transfer_format(&h, cx, "mongo-transfer-json");
    let output = fixture.path().join("output.json");
    save_transfer_export(&h, cx, &output);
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
    choose_transfer_format(&h, cx, "mongo-transfer-csv");
    let output = fixture.path().join("output.csv");
    save_transfer_export(&h, cx, &output);
    assert_eq!(
        std::fs::read_to_string(&output).unwrap(),
        "_id,name\n1,first\n2,second\n"
    );
    let first = ("database-object-list-row", 0usize);
    let choose_csv = |cx: &mut TestAppContext| {
        choose_tree_menu(&h, cx, first, "导入数据…");
        choose_transfer_format(&h, cx, "mongo-transfer-csv");
        review_transfer_import(&h, cx, &output);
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
    h.click(cx, "transfer-close");
    h.settle(cx);
    assert_eq!(insert_count(), before);
    choose_csv(cx);
    finish_transfer(&h, cx);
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
