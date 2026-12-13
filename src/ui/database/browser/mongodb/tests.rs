use super::super::{DatabasePage, Node, Object, Section, TableRef};
use crate::ui::database::browser::test_support::{
    choose_query_database, double_click, object_list_row,
};
use crate::ui::database::test_support::{
    choose_connection_menu, choose_tree_menu, nosql_crud_server, save_named_query,
};
use crate::ui::database::test_support::{
    choose_transfer_format, finish_transfer, review_transfer_import, save_transfer_export,
};
use crate::ui::database::{ConnectionProfile, DatabaseConnection};
use crate::ui::test_support::Harness;
use gpui_kit::{AppContext, TestAppContext, test::TestWindowExt};

fn enter(h: &Harness, cx: &mut TestAppContext, field: impl Into<gpui_kit::ElementId>, value: &str) {
    h.click(cx, field);
    cx.update_window(h.window.into(), |_, window, cx| {
        window.press("ctrl-a", cx);
        window.input(value, cx);
    })
    .unwrap();
}

#[gpui_kit::test]
fn mongo_data_menu_saves_one_document_and_preserves_staged_deletions(cx: &mut TestAppContext) {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let server = nosql_crud_server::MongoFixture::new();
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "mongo-documents".into(),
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
    h.update(cx, |view, window, cx| {
        view.database_actions().open_database_table(
            "mongo-documents".into(),
            super::mongo_target("test", "items"),
            window,
            cx,
        );
    });
    h.settle(cx);
    let cell = ("database-grid-cell", 1usize);
    let row = ("database-grid-row-menu", 0usize);
    let editor = "mongo-document-editor";

    choose_tree_menu(&h, cx, cell, "添加文档…");
    h.click(cx, "mongo-document-validate");
    h.update(cx, |view, window, _| {
        assert_eq!(
            window.find("mongo-document-validation").label(),
            Some("文档验证通过")
        );
        assert!(
            !view
                .database
                .active_database_table_mut()
                .unwrap()
                .data_pending()
        );
    });
    h.click(cx, "mongo-document-cancel");
    h.update(cx, |view, _, cx| {
        view.database_actions().stage_database_row_delete(0, cx)
    });
    h.settle(cx);
    choose_tree_menu(&h, cx, cell, "添加文档…");
    enter(&h, cx, editor, "[]");
    h.click(cx, "mongo-document-apply");
    h.update(cx, |_, window, _| {
        assert!(window.find(editor).visible());
        assert_eq!(
            window.find("mongo-document-validation").label(),
            Some("文档必须是 JSON 对象")
        );
    });
    enter(
        &h,
        cx,
        editor,
        r#"{"name":"added","counter":{"$numberLong":"7"}}"#,
    );
    h.click(cx, "mongo-document-apply");
    {
        let documents = server.documents.lock().unwrap();
        assert_eq!(documents.len(), 2);
        assert_eq!(documents[0].get_str("name").unwrap(), "hello");
        assert_eq!(documents[1].get_i64("counter").unwrap(), 7);
        assert!(documents[1].get_object_id("_id").is_ok());
    }
    h.update(cx, |view, window, cx| {
        assert!(window.try_find(editor).is_none());
        let page = view.database.active_database_table_mut().unwrap();
        assert!(page.data_pending());
        assert_eq!(
            page.grid.read(cx).delegate().data.rows[1][1].text(),
            "added"
        );
    });
    h.click(cx, "database-table-revert");

    choose_tree_menu(&h, cx, row, "编辑文档…");
    h.click(cx, "mongo-document-validate");
    enter(&h, cx, editor, r#"{"_id":9,"name":"wrong row"}"#);
    h.click(cx, "mongo-document-apply");
    h.update(cx, |_, window, _| {
        assert_eq!(
            window.find("mongo-document-validation").label(),
            Some("已有文档的 _id 不能修改或删除")
        );
    });
    enter(
        &h,
        cx,
        editor,
        r#"{"_id":1,"name":"edited","counter":{"$numberLong":"1"},"nested":{"enabled":true}}"#,
    );
    h.click(cx, "mongo-document-apply");
    {
        let documents = server.documents.lock().unwrap();
        assert_eq!(documents.len(), 2);
        assert_eq!(documents[0].get_str("name").unwrap(), "edited");
        assert_eq!(documents[0].get_i64("counter").unwrap(), 1);
        assert_eq!(documents[1].get_i64("counter").unwrap(), 7);
        assert!(documents[1].get_object_id("_id").is_ok());
    }

    h.click(cx, "mongo-json-grid");
    let cell = ("database-grid-cell", 0usize);
    choose_tree_menu(&h, cx, cell, "删除文档");
    assert_eq!(h.confirmation(cx).unwrap().0, "确认删除");
    h.answer_confirmation(cx, "取消");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert!(
            !view
                .database
                .active_database_table_mut()
                .unwrap()
                .data_pending()
        );
    });
    choose_tree_menu(&h, cx, cell, "删除文档");
    assert_eq!(server.documents.lock().unwrap().len(), 2);
    h.answer_confirmation(cx, "删除");
    h.settle(cx);
    let documents = server.documents.lock().unwrap();
    assert_eq!(documents.len(), 1);
    assert_eq!(documents[0].get_str("name").unwrap(), "added");
}

#[gpui_kit::test]
fn new_collection_designer_names_on_save_and_reloads_collection_options(cx: &mut TestAppContext) {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let fixture = nosql_crud_server::MongoFixture::new();
    h.update(cx, |wb, window, cx| {
        wb.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "mongo-create-design".into(),
                name: "MongoDB 集合设计验收".into(),
                config: fixture.config(),
                command: String::new(),
                group: None,
            },
            window,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let db = h.update(cx, |wb, _, _| {
        Node::find(
            &wb.database.connections[0].browse.catalog.nodes,
            &Object::Database("test".into()),
        )
        .unwrap()
        .element_id()
    });
    choose_tree_menu(&h, cx, db.clone(), "打开数据库");
    choose_tree_menu(&h, cx, db.clone(), "新建集合");
    let command_count = |name: &str| {
        fixture
            .server
            .trace
            .lock()
            .unwrap()
            .iter()
            .filter(|command| command.eq_ignore_ascii_case(name))
            .count()
    };
    assert_eq!(command_count("create"), 0);
    h.update(cx, |_, w, _| {
        assert!(w.find("mongo-design-indexes").visible());
        assert!(w.try_find("mongo-collection-name").is_none());
    });
    h.click(cx, "mongo-create-index");
    enter(&h, cx, ("mongo-index-name", 0usize), "by_label");
    enter(&h, cx, ("mongo-index-keys", 0usize), r#"{"label":1}"#);
    h.click(cx, ("database-structure-part", 1usize));
    h.click(cx, "mongo-schema-add");
    enter(&h, cx, "mongo-schema-name", "label");
    enter(&h, cx, "mongo-schema-type", "string");
    enter(&h, cx, "mongo-schema-required", "true");
    h.click(cx, "ok");
    h.update(cx, |_, w, _| {
        assert!(w.find(("mongo-schema-property", 0usize)).visible())
    });
    h.click(cx, ("database-structure-part", 2usize));
    enter(
        &h,
        cx,
        "mongo-design-storage",
        r#"{"wiredTiger":{"configString":"block_compressor=zlib"}}"#,
    );
    h.click(cx, ("database-structure-part", 3usize));
    enter(
        &h,
        cx,
        "mongo-design-index-options",
        r#"{"storageEngine":{"wiredTiger":{"configString":"prefix_compression=false"}}}"#,
    );
    h.click(cx, ("database-structure-part", 4usize));
    h.click(cx, "mongo-create-capped");
    h.click(cx, "mongo-design-save");
    h.update(cx, |view, w, _| {
        assert!(w.try_find("mongo-collection-name").is_none());
        let browse = &view.database.connections[0].browse;
        let DatabasePage::NewCollection(key) = browse.tabs.page else {
            panic!("draft expected")
        };
        assert!(
            browse.tabs.new_collections[&key]
                .error
                .as_deref()
                .unwrap()
                .contains("最大大小")
        );
    });
    enter(&h, cx, "mongo-create-size", "65536");
    enter(&h, cx, "mongo-create-max", "200");
    h.click(cx, ("database-structure-part", 5usize));
    enter(&h, cx, "mongo-create-locale", "en");
    h.click(cx, "mongo-collation-numericOrdering");
    cx.update_window(h.window.into(), |_, window, cx| {
        let mut menu = window.within("popup-menu");
        let entry = menu.find_by_label("是");
        menu.click(entry.path().last().unwrap().clone(), cx);
    })
    .unwrap();
    h.settle(cx);
    h.click(cx, ("database-structure-part", 6usize));
    h.click(cx, "mongo-copy-design-script");
    cx.update(|cx| {
        let script = cx.read_from_clipboard().unwrap().text().unwrap();
        for text in [
            "Untitled",
            "createIndexes",
            "storageEngine",
            "indexOptionDefaults",
            "numericOrdering",
            "65536",
            "by_label",
            "$jsonSchema",
        ] {
            assert!(script.contains(text), "{script}");
        }
    });
    assert_eq!(command_count("create"), 0);
    cx.update_window(h.window.into(), |_, window, cx| window.press("ctrl-s", cx))
        .unwrap();
    h.settle(cx);
    h.update(cx, |_, w, _| {
        assert!(w.find("mongo-collection-name").visible())
    });
    h.click(cx, "cancel");
    assert_eq!(command_count("create"), 0);
    h.click(cx, "mongo-design-save");
    enter(&h, cx, "mongo-collection-name", "devkit_design");
    h.click(cx, "ok");
    h.update(cx, |wb, w, _| {
        assert!(!wb.status.error, "{}", wb.status.message);
        let table = wb.database.active_database_table_mut().unwrap();
        assert_eq!(table.object.name, "devkit_design");
        let options = table.mongo_options.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(options["capped"], true);
        assert_eq!(options["size"]["$numberLong"], "65536");
        assert_eq!(options["max"]["$numberLong"], "200");
        assert_eq!(options["validator"]["$jsonSchema"]["required"][0], "label");
        assert_eq!(
            options["collation"],
            serde_json::json!({"locale": "en", "numericOrdering": true})
        );
        assert_eq!(
            options["storageEngine"]["wiredTiger"]["configString"],
            "block_compressor=zlib"
        );
        assert_eq!(
            options["indexOptionDefaults"]["storageEngine"]["wiredTiger"]["configString"],
            "prefix_compression=false"
        );
        assert!(
            table
                .structure
                .as_ref()
                .unwrap()
                .1
                .tsv()
                .contains("by_label")
        );
        assert!(w.try_find("mongo-collection-name").is_none());
    });
    assert_eq!(command_count("create"), 1);
    assert_eq!(command_count("createIndexes"), 1);
    assert_eq!(command_count("renameCollection"), 0);
    h.click(cx, ("database-structure-part", 4usize));
    h.click(cx, "mongo-create-capped");
    h.click(cx, "mongo-design-save");
    assert_eq!(command_count("collMod"), 0);
    h.click(cx, "mongo-create-preimages");
    assert_eq!(command_count("collMod"), 0);
    h.click(cx, "mongo-design-save");
    h.update(cx, |wb, _, _| {
        let table = wb.database.active_database_table_mut().unwrap();
        let options = table.mongo_options.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(options["changeStreamPreAndPostImages"]["enabled"], true);
    });
    assert_eq!(command_count("collMod"), 1);

    h.click(cx, db);
    h.click(cx, "mongo-new-collection");
    h.click(cx, "mongo-create-index");
    enter(&h, cx, ("mongo-index-name", 0usize), "on_close");
    enter(&h, cx, ("mongo-index-keys", 0usize), r#"{"label":1}"#);
    let draft_key = h.update(cx, |wb, _, _| {
        let DatabasePage::NewCollection(key) = wb.database.connections[0].browse.tabs.page else {
            panic!("draft expected");
        };
        key
    });
    let close = ("database-close-collection-design", draft_key);
    h.click(cx, close);
    h.click(cx, "save-changes-save");
    h.click(cx, "cancel");
    assert_eq!(command_count("create"), 1);
    h.click(cx, close);
    h.click(cx, "save-changes-save");
    enter(&h, cx, "mongo-collection-name", "devkit_design");
    h.click(cx, "ok");
    h.update(cx, |wb, _, _| {
        assert!(
            wb.status.error && wb.status.message.contains("已存在"),
            "{}",
            wb.status.message
        );
        assert!(matches!(
            wb.database.connections[0].browse.tabs.page,
            DatabasePage::NewCollection(_)
        ));
    });
    assert_eq!(command_count("create"), 1);
    assert_eq!(command_count("createIndexes"), 1);
    h.click(cx, close);
    h.click(cx, "save-changes-save");
    enter(&h, cx, "mongo-collection-name", "saved_on_close");
    h.click(cx, "ok");
    h.update(cx, |wb, _, _| {
        assert!(!wb.status.error, "{}", wb.status.message);
        let browse = &wb.database.connections[0].browse;
        assert!(
            browse.tabs.new_collections.is_empty() && browse.tabs.page == DatabasePage::Objects
        );
        assert_eq!(browse.tabs.tables.len(), 1);
    });
    assert_eq!(command_count("create"), 2);
    assert_eq!(command_count("createIndexes"), 2);

    h.click(cx, "mongo-new-collection");
    h.click(cx, "mongo-create-index");
    enter(&h, cx, ("mongo-index-name", 0usize), "bad_index");
    enter(
        &h,
        cx,
        ("mongo-index-keys", 0usize),
        r#"{"label":"unsupportedIndexType"}"#,
    );
    h.click(cx, "mongo-design-save");
    enter(&h, cx, "mongo-collection-name", "kept_after_index_error");
    h.click(cx, "ok");
    h.update(cx, |wb, window, _| {
        let browse = &wb.database.connections[0].browse;
        let DatabasePage::NewCollection(key) = browse.tabs.page else {
            panic!("draft expected")
        };
        let draft = &browse.tabs.new_collections[&key];
        assert!(wb.status.error && !draft.saving);
        let message = draft.error.as_deref().unwrap();
        for text in [
            "集合「kept_after_index_error」已创建并保留",
            "索引创建失败",
            "unsupportedIndexType",
        ] {
            assert!(message.contains(text), "{message}");
        }
        assert!(window.find(("mongo-draft-index", 0usize)).visible());
        assert!(
            Node::find(
                &browse.catalog.nodes,
                &Object::Table(TableRef {
                    database: "test".into(),
                    schema: None,
                    name: "kept_after_index_error".into(),
                })
            )
            .is_some()
        );
    });
    assert_eq!(command_count("create"), 3);
    assert_eq!(command_count("createIndexes"), 3);
    assert_eq!(command_count("renameCollection"), 0);
    assert_eq!(command_count("drop"), 0);
}

#[gpui_kit::test]
fn connection_queries_use_the_objects_page_and_save_to_the_selected_database(
    cx: &mut TestAppContext,
) {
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
    let database = h.update(cx, |wb, window, _| {
        let nodes = &wb.database.connections[0].browse.catalog.nodes;
        assert_eq!(nodes[0].object, Object::connection_queries());
        assert!(nodes[0].children.is_empty());
        assert!(window.try_find(nodes[0].element_id()).is_none());
        let db = Node::find(nodes, &Object::Database("test".into())).unwrap();
        db.element_id()
    });
    choose_tree_menu(&h, cx, database, "打开数据库");
    h.click(cx, ("database-connection", 0usize));
    choose_tree_menu(&h, cx, "database-table-list-body", "新建查询");
    h.update(cx, |wb, w, cx| {
        let connection = &wb.database.connections[0];
        assert!(connection.queries.current[&0].database.is_empty());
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
    let queries = h.update(cx, |wb, window, _| {
        assert!(
            window
                .try_find(("database-object-list-row", 0usize))
                .is_none()
        );
        let queries = wb.database.connections[0].browse.catalog.nodes[0].element_id();
        assert!(window.find(queries.clone()).visible());
        queries
    });
    h.click(cx, queries);
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "设计查询");
    h.update(cx, |wb, _, cx| {
        let connection = &wb.database.connections[0];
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
        assert_eq!(connection.queries.current[&0].database, "test");
        assert!(connection.queries.saved[&0].database.is_empty());
        assert_eq!(connection.browse.catalog.nodes[0].children.len(), 1);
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
    h.update(cx, |wb, window, _| {
        let connection = &wb.database.connections[0];
        let nodes = &connection.browse.catalog.nodes;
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
        assert!(window.find(db_queries.element_id()).visible());
        assert_eq!(
            db_queries.children[0].object,
            super::super::query_object(0, &connection.queries.saved[&0])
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
            Node::find(&wb.database.connections[0].browse.catalog.nodes, object)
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
            &wb.database.connections[0].browse.catalog.nodes,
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
        let DatabasePage::CatalogEditor(key) = c.browse.tabs.page else {
            panic!("expected view editor")
        };
        c.browse.tabs.catalog_editors[&key]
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
    h.update(cx, |wb, _, cx| {
        let nodes = &mut wb.database.connections[0].browse.catalog.nodes;
        Node::find_mut(nodes, &folder(Section::Views))
            .unwrap()
            .children
            .clear();
        cx.notify();
    });
    h.settle(cx);
    super::super::test_support::press(&h, cx, "f5");
    h.update(cx, |wb, _, _| {
        let node = Node::find(&wb.database.connections[0].browse.catalog.nodes, &view).unwrap();
        assert_eq!(node.details, ["view".to_owned(), source.clone()]);
        assert_eq!(
            wb.database.connections[0].browse.catalog.selected.as_ref(),
            Some(&folder(Section::Views))
        );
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
        assert!(Node::find(&wb.database.connections[0].browse.catalog.nodes, &view).is_none())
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
    h.update(cx, |wb, _, cx| {
        let nodes = &mut wb.database.connections[0].browse.catalog.nodes;
        Node::find_mut(nodes, &folder(Section::Functions))
            .unwrap()
            .children
            .clear();
        cx.notify();
    });
    h.settle(cx);
    h.click(cx, "database-object-refresh");
    let function_row = object_list_row(&h, cx, function.name());
    double_click(&h, cx, function_row);
    h.update(cx, |_, w, _| {
        assert!(w.find("catalog-definition-editor").visible())
    });
    let functions = find(cx, &folder(Section::Functions));
    h.click(cx, functions);
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "删除函数");
    h.answer_confirmation(cx, "删除函数");
    h.settle(cx);
    h.update(cx, |wb, _, _| {
        assert!(Node::find(&wb.database.connections[0].browse.catalog.nodes, &function).is_none());
        assert!(wb.database.snapshot().queries.is_empty());
    });
}

#[gpui_kit::test]
fn protected_mongo_collection_keeps_disabled_actions_in_list(cx: &mut TestAppContext) {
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
        c.browse.catalog.expanded = true;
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
        c.browse.catalog.selected = Some(root.children[0].object.clone());
        c.browse.catalog.nodes.push(root);
        v.database.active = Some(c.profile.id.clone());
        v.database.connections.push(c);
        entry
    });
    h.click(cx, ("module", 1usize));
    h.update(cx, |_, window, _| assert!(window.try_find(entry).is_none()));
    for label in [
        "重命名集合",
        "清空集合",
        "删除集合",
        "设计集合",
        "导入数据…",
    ] {
        check_disabled_item(&h, cx, ("database-object-list-row", 0usize), label);
    }
    h.click(cx, ("database-object-list-row", 0usize));
    for action in [
        "object-drop-table",
        "object-design-table",
        "object-import-data",
    ] {
        h.click(cx, action);
    }
    assert!(h.confirmation(cx).is_none());
    h.update(cx, |v, _, _| {
        assert!(v.database.connections[0].browse.tabs.tables.is_empty())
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
        view.database.connections[0].browse.catalog.nodes.push(node);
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
        assert!(!view.status.error, "{}", view.status.message);
        view.database.connections[0]
            .browse
            .catalog
            .nodes
            .iter()
            .find(|node| node.object.name() == "workbench_menu")
            .unwrap()
            .element_id()
    });
    choose_tree_menu(&h, cx, database_id.clone(), "新建查询");
    h.update(cx, |view, window, cx| {
        let connection = &mut view.database.connections[0];
        assert_eq!(connection.queries.current[&0].database, "workbench_menu");
        assert!(matches!(
            connection.browse.tabs.page,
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
            .catalog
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
    choose_tree_menu(&h, cx, folder_id, "新建集合");
    h.update(cx, |view, window, _| {
        assert!(matches!(
            view.database.connections[0].browse.tabs.page,
            DatabasePage::NewCollection(_)
        ));
        assert!(window.try_find("mongo-collection-name").is_none());
    });
    h.click(cx, "mongo-design-save");
    enter(&h, cx, "mongo-collection-name", "second");
    h.click(cx, "ok");
    h.click(cx, "database-objects-page");
    let fixture = tempfile::tempdir().unwrap();
    let input = fixture.path().join("input.json");
    std::fs::write(
        &input,
        r#"[{"_id":1,"name":"first"},{"_id":2,"name":"second"}]"#,
    )
    .unwrap();
    let row = ("database-object-list-row", 1usize);
    h.click(cx, row);
    h.click(cx, "object-import-data");
    choose_transfer_format(&h, cx, "mongo-transfer-json");
    review_transfer_import(&h, cx, &input);
    finish_transfer(&h, cx);
    h.settle(cx);
    h.click(cx, "object-open-table");
    let collection_title = format!(
        "second @workbench_menu (127.0.0.1 {}) - 集合",
        server.server.port
    );
    h.update(cx, |view, window, cx| {
        assert_eq!(
            window.find(("database-table-page", 0usize)).label(),
            Some(collection_title.as_str())
        );
        let table = &view.database.connections[0].browse.tabs.tables[0];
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
        let table = &view.database.connections[0].browse.tabs.tables[0];
        let result = &table.grid.read(cx).delegate().data;
        assert_eq!(result.rows.len(), 1);
        assert_eq!(result.rows[0][1].text(), "second");
    });
    h.click(cx, "mongo-json-grid");
    h.update(cx, |view, _, cx| {
        let table = &view.database.connections[0].browse.tabs.tables[0];
        let result = &table.grid.read(cx).delegate().data;
        assert_eq!(result.columns, ["document"]);
        assert!(result.rows[0][0].text().contains("$numberInt"));
    });
    h.click(cx, "mongo-field-grid");
    enter(&h, cx, "mongo-find-filter", r#"{"name":"second"}"#);
    h.click(cx, "mongo-find");
    h.update(cx, |view, _, _| {
        let table = &view.database.connections[0].browse.tabs.tables[0];
        let result = &table.edits.data().unwrap().0;
        assert_eq!(result.rows.len(), 1);
        assert!(result.rows[0][0].text().contains("second"));
    });
    h.click(cx, "mongo-find-reset");
    h.update(cx, |view, _, _| {
        assert_eq!(
            view.database.connections[0].browse.tabs.tables[0]
                .edits
                .data()
                .unwrap()
                .0
                .rows
                .len(),
            2
        )
    });

    h.click(cx, "database-objects-page");
    let command_count = |command: &str| {
        server
            .server
            .trace
            .lock()
            .unwrap()
            .iter()
            .filter(|name| name.eq_ignore_ascii_case(command))
            .count()
    };
    let writes = command_count("collMod");
    let index_writes = command_count("createIndexes");
    cx.update_window(h.window.into(), |_, window, cx| window.right_click(row, cx))
        .unwrap();
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, cx| {
        let menu = window.within("popup-menu");
        assert!(menu.try_find_by_label("管理索引").is_none());
        let mut last = None;
        for label in [
            "打开集合",
            "设计集合",
            "新建集合",
            "删除集合",
            "清空集合",
            "复制集合",
            "重命名集合",
            "导入数据…",
            "导出数据…",
            "刷新",
        ] {
            let current = menu.find_by_label(label).bounds().top();
            assert!(last.is_none_or(|last| last < current), "{label} order");
            last = Some(current);
        }
        window.press("escape", cx);
    })
    .unwrap();
    h.settle(cx);
    h.click(cx, "object-design-table");
    h.update(cx, |view, window, _| {
        assert_eq!(
            window.find(("database-table-page", 0usize)).label(),
            Some(collection_title.as_str())
        );
        let table = view.database.active_database_table_mut().unwrap();
        assert_eq!(table.object.name, "second");
        assert_eq!(table.structure_index, 0);
        assert!(table.mongo_options.as_ref().unwrap().is_ok());
        assert!(window.find("mongo-collection-designer").visible());
        let toolbar = window.find("designer-toolbar").bounds();
        let tabs = window.find("designer-tabs").bounds();
        assert!(window.try_find("mongo-refresh-design").is_none());
        assert!(toolbar.bottom() <= tabs.top());
        assert!(tabs.bottom() <= window.find("mongo-design-indexes").bounds().top());
        for id in [
            "mongo-design-save",
            "mongo-create-index",
            "mongo-drop-index",
        ] {
            assert!(window.within("designer-toolbar").find(id).visible());
        }
    });
    h.click(cx, "mongo-create-index");
    enter(&h, cx, ("mongo-index-name", 0usize), "discarded");
    let reads = command_count("listCollections");
    h.update(cx, |_, window, _| {
        assert!(window.try_find("mongo-discard-design").is_none())
    });
    let close = ("database-close-table", 0usize);
    h.click_with_button(
        cx,
        ("database-table-page", 0usize),
        gpui_kit::MouseButton::Middle,
    );
    assert_eq!(h.confirmation(cx).unwrap().1, "是否保存对集合的更改？");
    cx.update_window(h.window.into(), |_, window, cx| window.press("escape", cx))
        .unwrap();
    h.settle(cx);
    h.update(cx, |view, window, _| {
        assert!(
            view.database
                .active_database_table_mut()
                .unwrap()
                .design_dirty()
        );
        assert!(window.find(("mongo-draft-index", 0usize)).visible());
    });
    h.click(cx, close);
    h.click(cx, "save-changes-discard");
    h.update(cx, |view, _, _| {
        assert!(view.database.connections[0].browse.tabs.tables.is_empty())
    });
    assert_eq!(command_count("listCollections"), reads);
    choose_tree_menu(&h, cx, row, "设计集合");
    assert!(command_count("listCollections") > reads);
    assert_eq!(command_count("createIndexes"), index_writes);
    for (part, id) in [
        "mongo-design-indexes",
        "mongo-design-validation",
        "mongo-design-storage",
        "mongo-design-index-options",
        "mongo-design-collection-options",
        "mongo-design-collation",
        "mongo-design-script",
    ]
    .into_iter()
    .enumerate()
    {
        h.click(cx, ("database-structure-part", part));
        h.update(cx, |_, window, _| {
            assert!(window.find(id).visible(), "{id}")
        });
    }
    assert_eq!(command_count("collMod"), writes);
    h.click(cx, ("database-structure-part", 1usize));
    let choose_validation = |cx: &mut TestAppContext, id: &'static str, label: &str| {
        h.click(cx, id);
        cx.update_window(h.window.into(), |_, window, cx| {
            let mut menu = window.within("popup-menu");
            let entry = menu.find_by_label(label);
            menu.click(entry.path().last().unwrap().clone(), cx);
        })
        .unwrap();
        h.settle(cx);
    };
    choose_validation(cx, "mongo-validation-level", "moderate");
    choose_validation(cx, "mongo-validation-action", "warn");
    h.click(cx, "mongo-validation-text");
    enter(
        &h,
        cx,
        "mongo-validation-rule",
        r#"{"$jsonSchema":{"bsonType":"object"}}"#,
    );
    h.click(cx, ("database-structure-part", 0usize));
    h.click(cx, "mongo-create-index");
    enter(&h, cx, ("mongo-index-name", 0usize), "by_name");
    h.click(cx, close);
    h.click(cx, "save-changes-save");
    h.update(cx, |view, _, _| {
        assert!(
            view.database
                .active_database_table_mut()
                .unwrap()
                .error
                .as_deref()
                .unwrap()
                .contains("索引键")
        );
    });
    assert_eq!(command_count("collMod"), writes);
    assert_eq!(command_count("createIndexes"), index_writes);
    enter(&h, cx, ("mongo-index-keys", 0usize), r#"{"name":1}"#);
    h.click(cx, "mongo-create-index");
    enter(&h, cx, ("mongo-index-name", 1usize), "temporary_index");
    enter(&h, cx, ("mongo-index-keys", 1usize), r#"{"temporary":1}"#);
    h.click(cx, ("database-structure-part", 6usize));
    h.click(cx, "mongo-copy-design-script");
    cx.update(|cx| {
        let clipboard = cx.read_from_clipboard().unwrap().text().unwrap();
        assert!(
            clipboard.contains("collMod")
                && clipboard.contains("createIndexes")
                && clipboard.contains("by_name")
        );
    });
    assert_eq!(command_count("collMod"), writes);
    assert_eq!(command_count("createIndexes"), index_writes);
    h.click(cx, "mongo-design-save");
    h.update(cx, |view, _, _| {
        let table = view.database.active_database_table_mut().unwrap();
        assert!(table.error.is_none(), "{:?}", table.error);
        let options = table.mongo_options.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(options["validationLevel"], "moderate");
        assert_eq!(options["validationAction"], "warn");
        assert_eq!(options["validator"]["$jsonSchema"]["bsonType"], "object");
    });
    assert_eq!(command_count("collMod"), writes + 1);
    assert_eq!(command_count("createIndexes"), index_writes + 1);
    h.click(cx, ("database-structure-part", 0usize));
    let temporary = h.update(cx, |view, _, _| {
        let table = &view.database.connections[0].browse.tabs.tables[0];
        assert_eq!(table.structure_index, 0);
        assert!(
            table
                .structure
                .as_ref()
                .unwrap()
                .1
                .tsv()
                .contains("by_name")
        );
        let indexes = &table.structure.as_ref().unwrap().1;
        let name = indexes
            .columns
            .iter()
            .position(|name| name == "name")
            .unwrap();
        indexes
            .rows
            .iter()
            .position(|row| row[name].text() == "temporary_index")
            .unwrap()
    });
    let drops = command_count("dropIndexes");
    h.click(cx, ("mongo-saved-index", temporary));
    h.click(cx, "mongo-drop-index");
    assert_eq!(command_count("dropIndexes"), drops);
    h.click(cx, close);
    h.click(cx, "save-changes-save");
    assert!(h.confirmation(cx).unwrap().1.contains("temporary_index"));
    h.answer_confirmation(cx, "保存并删除");
    h.settle(cx);
    assert_eq!(command_count("dropIndexes"), drops + 1);
    h.update(cx, |view, _, _| {
        assert!(view.database.connections[0].browse.tabs.tables.is_empty())
    });
    choose_tree_menu(&h, cx, row, "设计集合");
    h.update(cx, |view, _, _| {
        let indexes = &view
            .database
            .active_database_table_mut()
            .unwrap()
            .structure
            .as_ref()
            .unwrap()
            .1;
        assert!(!indexes.tsv().contains("temporary_index"));
    });
    h.click(cx, "database-objects-page");
    h.click(cx, row);
    h.click(cx, "object-export-data");
    choose_transfer_format(&h, cx, "mongo-transfer-json");
    let output = fixture.path().join("output.json");
    save_transfer_export(&h, cx, &output);
    let exported: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output).unwrap()).unwrap();
    assert_eq!(exported.as_array().unwrap().len(), 2);

    let source = object_list_row(&h, cx, "second");
    choose_tree_menu(&h, cx, source, "设计集合");
    h.update(cx, |view, window, _| {
        let table = view.database.active_database_table_mut().unwrap();
        assert_eq!(table.object.name, "second");
        assert_eq!(table.structure_index, 0);
        assert!(window.find("mongo-collection-designer").visible());
    });
    h.click(cx, "database-objects-page");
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
        assert!(!view.status.error, "{}", view.status.message);
        assert_eq!(view.status.message, "导入 CSV完成 · 2 个文档");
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
    assert_eq!(
        h.confirmation(cx).unwrap().1,
        "将永久删除集合中的全部文档，保留集合及其索引。"
    );
    h.answer_confirmation(cx, "取消");
    h.settle(cx);
    assert_eq!(delete_count(), before);
    choose_tree_menu(&h, cx, row, "清空集合");
    h.answer_confirmation(cx, "清空集合");
    h.settle(cx);
    assert_eq!(delete_count(), before + 1);
    h.update(cx, |view, _, _| {
        let table = &view.database.connections[0].browse.tabs.tables[0];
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
    assert_eq!(
        h.confirmation(cx).unwrap().1,
        "将永久删除此数据库及其中的集合、文档和索引。"
    );
    h.answer_confirmation(cx, "删除数据库");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        let connection = &view.database.connections[0];
        assert!(
            connection
                .browse
                .catalog
                .nodes
                .iter()
                .all(|node| node.object.name() != "workbench_menu")
        );
        assert!(connection.browse.tabs.tables.is_empty() && connection.query_tabs.is_empty());
        assert_eq!(connection.queries.current.len(), 1);
        assert!(!view.status.error, "{}", view.status.message);
    });
}
