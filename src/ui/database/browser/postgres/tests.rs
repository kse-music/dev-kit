use super::super::test_support::object_list_row;
use super::{
    ConnectionConfig, ConnectionProfile, DatabaseConnection, Module, Node, Object, Section,
    ServerConfig, Session, SqlDraft, Tool,
};
use crate::ui::database::test_support::{
    choose_connection_menu, choose_tree_menu, enter_catalog_definition, save_new_catalog_object,
};
use crate::ui::database::test_support::{choose_transfer_format, save_transfer_export};
use crate::ui::test_support::Harness;
use futures::executor::block_on;
use gpui_kit::{AppContext, ElementId, TestAppContext, test::TestWindowExt};

#[gpui_kit::test]
fn postgres_creates_queries_in_schemas_and_lists_saved_connection_queries(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "");
    let (database, schema, schema_queries) = h.update(cx, |view, window, cx| {
        let mut connection = DatabaseConnection::new(
            ConnectionProfile {
                id: "pg-test".into(),
                name: "PostgreSQL fixture".into(),
                config: ConnectionConfig::postgres(ServerConfig {
                    host: "127.0.0.1".into(),
                    port: 5432,
                    user: "fixture".into(),
                    database: "fixture".into(),
                    tls: false,
                }),
                command: String::new(),
                group: None,
            },
            window,
            cx,
        );
        let database_query = SqlDraft {
            name: Some("Saved query".into()),
            database: "fixture".into(),
            command: "SELECT 1".into(),
            ..SqlDraft::default()
        };
        let schema_query = SqlDraft {
            id: 1,
            name: Some("Schema query".into()),
            schema: Some("public".into()),
            ..database_query.clone()
        };
        for query in [database_query, schema_query] {
            connection.queries.current.insert(query.id, query.clone());
            connection.queries.saved.insert(query.id, query);
        }

        let mut schemas = super::schema_nodes("fixture", vec!["public".into()]);
        let schema = &mut schemas[0];
        schema.loaded = true;
        schema.expanded = true;
        schema.children = connection.pg_schema_nodes("fixture", "public", Vec::new());
        let schema_id = schema.element_id();
        let schema_queries = schema
            .children
            .iter()
            .find(|node| node.object.name() == "查询")
            .unwrap()
            .element_id();
        let mut database = Node::new(Object::Database("fixture".into()));
        database.loaded = true;
        database.expanded = true;
        database.children = schemas;
        let database_id = database.element_id();
        connection.main.connected = true;
        connection.browse.catalog.expanded = true;
        connection.browse.catalog.nodes = vec![connection.connection_queries(), database];
        view.database.connections.push(connection);
        cx.notify();
        (database_id, schema_id, schema_queries)
    });

    h.click(cx, ("module", Module::Database as usize));
    let check_new_query = |cx: &mut TestAppContext, target: ElementId, expected: bool| {
        cx.update_window(h.window.into(), |_, window, cx| {
            window.right_click(target, cx);
        })
        .unwrap();
        h.settle(cx);
        cx.update_window(h.window.into(), |_, window, cx| {
            let menu = window.within("popup-menu");
            assert_eq!(menu.try_find_by_label("新建查询").is_some(), expected);
            window.press("escape", cx);
        })
        .unwrap();
        h.settle(cx);
    };
    check_new_query(cx, database.clone().into(), false);
    check_new_query(cx, schema.into(), true);
    check_new_query(cx, schema_queries.clone().into(), true);

    h.click(cx, database);
    h.update(cx, |_, window, _| {
        assert!(window.find(schema_queries.clone()).visible());
        assert!(window.find("object-new-table").visible());
        assert!(
            window
                .try_find(("database-object-column", 2usize))
                .is_none()
        );
        assert!(window.find(("database-object-list-row", 0usize)).visible());
        assert!(
            window
                .try_find(("database-object-list-row", 1usize))
                .is_none()
        );
    });
    assert_eq!(object_list_row(&h, cx, "public").1, 0);

    h.click(cx, schema_queries);
    assert_eq!(object_list_row(&h, cx, "Schema query").1, 0);
    h.update(cx, |_, window, _| {
        assert!(window.find("object-new-query").visible())
    });
    h.update(cx, |view, _, cx| {
        let browse = &mut view.database.connections[0].browse;
        let folder = browse.catalog.selected.clone().unwrap();
        Node::find_mut(&mut browse.catalog.nodes, &folder)
            .unwrap()
            .children
            .clear();
        cx.notify();
    });
    h.settle(cx);
    super::super::test_support::press(&h, cx, "f5");
    assert_eq!(object_list_row(&h, cx, "Schema query").1, 0);
    h.update(cx, |view, _, _| {
        assert!(view.database.connections[0].query_tabs.is_empty())
    });
    h.click(cx, ("database-connection", 0usize));
    h.update(cx, |_, window, _| {
        assert!(window.try_find("object-new-query").is_none())
    });
    check_new_query(cx, "database-table-list-body".into(), false);
    let queries = h.update(cx, |view, window, _| {
        assert!(
            window
                .try_find(("database-object-list-row", 0usize))
                .is_none()
        );
        view.database.connections[0].browse.catalog.nodes[0].element_id()
    });
    h.click(cx, queries);
    let saved = object_list_row(&h, cx, "Saved query");
    check_new_query(cx, saved.into(), false);
    choose_tree_menu(&h, cx, saved, "重命名");
    cx.update_window(h.window.into(), |_, window, cx| {
        window.input("Renamed query", cx);
        window.press("enter", cx);
    })
    .unwrap();
    h.settle(cx);
    let renamed = object_list_row(&h, cx, "Renamed query");
    h.update(cx, |view, window, _| {
        assert!(window.find(renamed).visible());
        let connection = &view.database.connections[0];
        assert_eq!(connection.browse.catalog.listed_nodes().len(), 1);
        let saved = &connection.queries.saved[&0];
        assert_eq!(saved.database, "fixture");
        assert!(saved.schema.is_none());
        assert_eq!(saved.command, "SELECT 1");
    });
}

#[gpui_kit::test]
#[ignore = "requires a disposable PostgreSQL server and a role with CREATEDB"]
fn real_postgres_right_clicks_manage_catalog_and_use_the_selected_schema(cx: &mut TestAppContext) {
    let value = |name| std::env::var(format!("DEVKIT_TEST_POSTGRES_{name}")).unwrap();
    let database = value("DATABASE");
    let password = value("PASSWORD");
    let config = ConnectionConfig::postgres(ServerConfig {
        host: value("HOST"),
        port: value("PORT").parse().unwrap(),
        user: value("USER"),
        database: database.clone(),
        tls: false,
    });
    let (session, ready) = Session::connect(config.clone(), password.clone()).unwrap();
    block_on(ready).unwrap().unwrap();
    let sql = |sql: &str| {
        let result = block_on(session.execute(sql.to_owned()).unwrap()).unwrap();
        assert!(result.error.is_none(), "{:?}", result.error);
    };
    sql(r#"DROP SCHEMA IF EXISTS "menu test" CASCADE;
        CREATE SCHEMA "menu test";
        CREATE TABLE "menu test".sample (value int PRIMARY KEY);
        INSERT INTO "menu test".sample VALUES (17);
        COMMENT ON TABLE "menu test".sample IS '样例表';
        ANALYZE "menu test".sample;
        CREATE VIEW "menu test".example_view AS SELECT value FROM "menu test".sample;
        CREATE MATERIALIZED VIEW "menu test".example_snapshot AS SELECT value FROM "menu test".sample;
        CREATE FUNCTION "menu test".example_fn(value int) RETURNS int LANGUAGE SQL AS 'SELECT value + 1';"#);

    let h = Harness::new(cx, Tool::Base64, "");
    h.update(cx, |view, window, cx| {
        let mut connection = DatabaseConnection::new(
            ConnectionProfile {
                id: "pg-test".into(),
                name: "PostgreSQL fixture".into(),
                config,
                command: String::new(),
                group: None,
            },
            window,
            cx,
        );
        connection.password = password;
        view.database.connections.push(connection);
        cx.notify();
    });
    h.click(cx, ("module", Module::Database as usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let find = |cx: &mut TestAppContext, object: &Object| {
        h.update(cx, |view, _, _| {
            Node::find(&view.database.connections[0].browse.catalog.nodes, object)
                .unwrap()
                .element_id()
        })
    };
    let db = Object::Database(database.clone());
    let schema = Object::Schema {
        database: database.clone(),
        name: "menu test".into(),
    };
    let db_id = find(cx, &db);
    choose_tree_menu(&h, cx, db_id.clone(), "打开数据库");
    let schema_id = find(cx, &schema);
    choose_tree_menu(&h, cx, schema_id.clone(), "打开模式");
    let folder = |section| Object::PgFolder {
        database: database.clone(),
        schema: "menu test".into(),
        section,
    };
    let tables = find(cx, &folder(Section::Tables));
    h.click(cx, tables);
    h.update(cx, |view, window, _| {
        let connection = &view.database.connections[0];
        assert_eq!(
            Node::find(&connection.browse.catalog.nodes, &schema)
                .unwrap()
                .children
                .len(),
            5
        );
        assert!(window.find(("database-object-list-row", 0usize)).visible());
        let table = &connection.browse.catalog.listed_nodes()[0];
        assert_eq!(table.object.name(), "sample");
        assert_eq!(table.details, ["1", "样例表"]);
    });
    for section in [Section::Views, Section::MaterializedViews] {
        let id = find(cx, &folder(section.clone()));
        h.click(cx, id);
        choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "打开视图");
        h.update(cx, |view, window, cx| {
            let connection = &view.database.connections[0];
            let table = connection.browse.tabs.active_table().unwrap();
            assert!(table.sql_view);
            assert!(
                table
                    .edits
                    .draft()
                    .unwrap()
                    .metadata
                    .read_only_reason
                    .is_some()
            );
            assert_eq!(table.grid.read(cx).delegate().data.rows[0][0].text(), "17");
            assert!(window.try_find("database-table-structure").is_none());
        });
        let view_folder = find(cx, &folder(section.clone()));
        h.click(cx, view_folder);
        choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "导出数据…");
        choose_transfer_format(&h, cx, "pg-transfer-csv");
        let csv = h.directory.path().join(if section == Section::Views {
            "pg-view.csv"
        } else {
            "pg-matview.csv"
        });
        save_transfer_export(&h, cx, &csv);
        assert_eq!(
            std::fs::read_to_string(csv)
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            ["value", "17"]
        );
    }
    let functions = find(cx, &folder(Section::Functions));
    h.click(cx, functions.clone());
    h.update(cx, |wb, _, _| {
        let rows = Node::find(
            &wb.database.connections[0].browse.catalog.nodes,
            &folder(Section::Functions),
        )
        .unwrap();
        assert_eq!(
            rows.children[0].details[3..],
            ["value integer", "integer", "sql"]
        );
    });
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "查看函数定义");
    h.update(cx, |_, window, _| {
        assert!(window.find("pg-function-definition").visible())
    });
    cx.update_window(h.window.into(), |_, window, cx| window.press("escape", cx))
        .unwrap();
    h.settle(cx);

    choose_tree_menu(&h, cx, schema_id, "新建查询");
    h.update(cx, |view, window, cx| {
        let connection = &view.database.connections[0];
        assert_eq!(
            connection.queries.current[&0].schema.as_deref(),
            Some("menu test")
        );
        let pane = &connection.query_tabs[&0];
        assert!(pane.connected, "{}", pane.message);
        pane.editor.update(cx, |editor, cx| {
            editor.set_value("SELECT current_schema(), value FROM sample", window, cx)
        });
    });
    h.click(cx, "database-execute");
    h.update(cx, |view, _, _| {
        let row = &view.database.connections[0].query_tabs[&0]
            .execution
            .results[0]
            .rows[0];
        assert_eq!([row[0].text(), row[1].text()], ["menu test", "17"]);
    });
    let views = find(cx, &folder(Section::Views));
    h.click(cx, views.clone());
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "设计视图");
    h.update(cx, |wb, _, cx| {
        let editor = &wb.database.connections[0].query_tabs[&1].editor;
        let text = editor.read(cx).value();
        assert!(text.starts_with("CREATE OR REPLACE VIEW"));
        assert!(text.contains("example_view"));
    });
    h.click(cx, functions.clone());
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "运行函数");
    h.update(cx, |wb, w, cx| {
        let editor = &wb.database.connections[0].query_tabs[&2].editor;
        let text = editor.read(cx).value().to_string();
        assert!(text.contains("NULL::integer"));
        editor.update(cx, |e, cx| {
            e.set_value(text.replace("NULL::integer", "8"), w, cx)
        });
    });
    h.click(cx, "database-execute");
    h.update(cx, |wb, _, _| {
        let e = &wb.database.connections[0].query_tabs[&2].execution;
        assert!(e.error.is_none(), "{:?}", e.error);
        assert_eq!(e.results[0].rows[0][0].text(), "9");
        assert!(wb.database.snapshot().queries.is_empty());
    });
    h.click(cx, functions);
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "删除函数");
    h.answer_confirmation(cx, "删除函数");
    h.settle(cx);
    h.click(cx, views);
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "删除视图");
    h.answer_confirmation(cx, "删除视图");
    h.settle(cx);
    sql(r#"DO $$ BEGIN
            IF to_regprocedure('"menu test".example_fn(integer)') IS NOT NULL OR
               to_regclass('"menu test".example_view') IS NOT NULL THEN
                RAISE EXCEPTION 'test objects were not removed';
            END IF;
        END $$;"#);
    let views = find(cx, &folder(Section::Views));
    choose_tree_menu(&h, cx, views, "新建视图…");
    enter_catalog_definition(&h, cx, "SELECT value FROM sample");
    h.click(cx, "catalog-editor-explain");
    h.update(cx, |_, w, _| {
        assert!(w.find("catalog-preview-result").visible())
    });
    h.click(cx, "catalog-advanced-tab");
    h.click(cx, "view-barrier-on");
    h.click(cx, "view-check-local");
    save_new_catalog_object(&h, cx, "manual view");
    sql(r#"DO $$ BEGIN
        IF (SELECT value FROM "menu test"."manual view") IS DISTINCT FROM 17 OR
           NOT (SELECT reloptions @> ARRAY['security_barrier=true', 'check_option=local']
                FROM pg_class WHERE oid = '"menu test"."manual view"'::regclass) THEN
            RAISE EXCEPTION 'view used the wrong schema';
        END IF;
    END $$;"#);

    let enter_name = |cx: &mut TestAppContext, name: &str| {
        cx.update_window(h.window.into(), |_, window, cx| {
            window.input(name, cx);
            window.press("enter", cx);
        })
        .unwrap();
        h.settle(cx);
        h.update(cx, |view, _, _| {
            assert!(!view.status.error, "{}", view.status.message)
        });
    };
    choose_tree_menu(&h, cx, db_id, "新建模式…");
    enter_name(cx, "menu_scratch");
    let scratch_schema = |name: &str| Object::Schema {
        database: database.clone(),
        name: name.into(),
    };
    let scratch = find(cx, &scratch_schema("menu_scratch"));
    choose_tree_menu(&h, cx, scratch, "重命名模式…");
    enter_name(cx, "menu_scratch_renamed");
    let scratch = find(cx, &scratch_schema("menu_scratch_renamed"));
    choose_tree_menu(&h, cx, scratch, "删除模式");
    h.answer_confirmation(cx, "删除模式");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert!(
            Node::find(
                &view.database.connections[0].browse.catalog.nodes,
                &scratch_schema("menu_scratch_renamed")
            )
            .is_none()
        )
    });

    choose_tree_menu(&h, cx, ("database-connection", 0usize), "新建数据库…");
    enter_name(cx, "menu_database");
    let created = find(cx, &Object::Database("menu_database".into()));
    choose_tree_menu(&h, cx, created, "重命名数据库…");
    enter_name(cx, "menu_database_renamed");
    let renamed = find(cx, &Object::Database("menu_database_renamed".into()));
    choose_tree_menu(&h, cx, renamed, "删除数据库");
    h.answer_confirmation(cx, "删除数据库");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert!(
            Node::find(
                &view.database.connections[0].browse.catalog.nodes,
                &Object::Database("menu_database_renamed".into())
            )
            .is_none()
        )
    });
}
