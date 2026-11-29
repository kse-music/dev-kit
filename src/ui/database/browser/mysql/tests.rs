use super::{
    Cell, ConnectionConfig, ConnectionProfile, DatabaseConnection, Module, Node, Object, Section,
    ServerConfig, Session, TableRef, Tool,
};
use crate::ui::database::test_support::{
    choose_connection_menu, choose_tree_menu, enter_catalog_definition, save_named_query,
    save_new_catalog_object,
};
use crate::ui::database::test_support::{
    choose_transfer_format, finish_transfer, review_transfer_import, save_transfer_export,
};
use crate::ui::test_support::Harness;
use futures::executor::block_on;
use gpui_kit::{AppContext, TestAppContext, test::TestWindowExt};

#[gpui_kit::test]
#[ignore = "requires a disposable local MySQL or MariaDB server"]
fn mysql_view_routine_and_saved_query_actions(cx: &mut TestAppContext) {
    let value = |name| std::env::var(format!("DEVKIT_TEST_MYSQL_{name}")).unwrap();
    let database = format!("menu_objects_{}", uuid::Uuid::new_v4().simple());
    let password = value("PASSWORD");
    let config = ConnectionConfig::Mysql(ServerConfig {
        host: value("HOST"),
        port: value("PORT").parse().unwrap(),
        user: value("USER"),
        database: value("DATABASE"),
        tls: false,
    });
    let (setup, ready) = Session::connect(config.clone(), password.clone()).unwrap();
    block_on(ready).unwrap().unwrap();
    let run = |sql: &str| {
        let result = block_on(setup.execute(sql.into()).unwrap()).unwrap();
        assert!(result.error.is_none(), "{:?}", result.error);
        result.results
    };
    run(&format!("CREATE DATABASE `{database}`; USE `{database}`"));
    run("CREATE TABLE values_source (id INT PRIMARY KEY); INSERT INTO values_source VALUES (2), (3);
         CREATE VIEW source_view AS SELECT id FROM values_source;
         CREATE FUNCTION bump(n INT) RETURNS INT DETERMINISTIC COMMENT 'fixture' RETURN n + 1;
         CREATE PROCEDURE sample(OUT result INT) SET result = 12;");

    let h = Harness::new(cx, Tool::Base64, "");
    let id = "mysql-objects";
    h.update(cx, |wb, w, cx| {
        let mut connection = DatabaseConnection::new(
            ConnectionProfile {
                id: id.into(),
                name: "临时对象库".into(),
                config,
                group: None,
                command: String::new(),
            },
            w,
            cx,
        );
        connection.password.clone_from(&password);
        wb.database.connections.push(connection);
        cx.notify();
    });
    h.click(cx, ("module", Module::Database as usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let locate = |cx: &mut TestAppContext, object: &Object| {
        h.update(cx, |wb, _, _| {
            Node::find(&wb.database.connections[0].browse.nodes, object)
                .unwrap()
                .element_id()
        })
    };
    let folder = |section| Object::Folder {
        database: database.clone(),
        section,
    };
    let item = |section, name: &str, procedure| Object::CatalogItem {
        database: database.clone(),
        section,
        name: name.into(),
        procedure,
    };
    let node = locate(cx, &Object::Database(database.clone()));
    choose_tree_menu(&h, cx, node, "打开数据库");

    let views = folder(Section::Views);
    let node = locate(cx, &views);
    h.click(cx, node);
    let source = item(Section::Views, "source_view", false);
    h.update(cx, |wb, _, _| {
        let entry = Node::find(&wb.database.connections[0].browse.nodes, &source).unwrap();
        assert_eq!(entry.details, ["是"]);
    });
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "设计视图");
    h.update(cx, |wb, w, cx| {
        let c = &wb.database.connections[0];
        let editor = &c.query_tabs[&0].editor;
        assert!(editor.read(cx).value().starts_with("ALTER "));
        editor.update(cx, |input, cx| {
            input.set_value(
                "ALTER VIEW source_view AS SELECT id FROM values_source WHERE id > 2;",
                w,
                cx,
            )
        });
    });
    h.click(cx, "database-execute");
    assert_eq!(
        run("SELECT count(*) FROM source_view")[0].rows[0][0].text(),
        "1"
    );
    save_named_query(&h, cx, "查询 1");
    let node = locate(cx, &views);
    h.click(cx, node);
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "导出数据…");
    choose_transfer_format(&h, cx, "pg-transfer-csv");
    let csv = h.directory.path().join("view.csv");
    save_transfer_export(&h, cx, &csv);
    let contents = std::fs::read_to_string(csv).unwrap();
    assert_eq!(contents.lines().collect::<Vec<_>>(), ["id", "3"]);
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "删除视图");
    h.answer_confirmation(cx, "取消");
    h.settle(cx);
    assert_eq!(run("SELECT id FROM source_view")[0].rows[0][0].text(), "3");
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "删除视图");
    h.answer_confirmation(cx, "删除视图");
    h.settle(cx);
    h.update(cx, |wb, _, _| {
        assert!(Node::find(&wb.database.connections[0].browse.nodes, &source).is_none());
    });
    let node = locate(cx, &views);
    choose_tree_menu(&h, cx, node, "新建视图…");
    enter_catalog_definition(&h, cx, "SELECT id FROM values_source WHERE id = 2");
    h.click(cx, "catalog-editor-preview");
    h.update(cx, |_, w, _| {
        assert!(w.find("catalog-preview-result").visible())
    });
    h.click(cx, "catalog-advanced-tab");
    h.click(cx, "view-algorithm-merge");
    h.click(cx, "view-security-invoker");
    save_new_catalog_object(&h, cx, "manual view");
    assert_eq!(
        run("SELECT id FROM `manual view`")[0].rows[0][0].text(),
        "2"
    );

    assert!(
        run("SHOW CREATE VIEW `manual view`")[0].rows[0][1]
            .text()
            .contains("SQL SECURITY INVOKER")
    );
    let functions = folder(Section::Functions);
    let node = locate(cx, &functions);
    h.click(cx, node.clone());
    let function = item(Section::Functions, "bump", false);
    let procedure = item(Section::Functions, "sample", true);
    h.update(cx, |wb, _, _| {
        let nodes = &wb.database.connections[0].browse.nodes;
        let function = Node::find(nodes, &function).unwrap();
        assert_eq!(&function.details[1..], ["函数", "是", "fixture"]);
        assert_eq!(
            Node::find(nodes, &procedure).unwrap().details[1],
            "存储过程"
        );
    });
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "运行函数");
    h.update(cx, |wb, w, cx| {
        let editor = &wb.database.connections[0].query_tabs[&1].editor;
        let call = editor.read(cx).value().to_string();
        assert!(call.contains("NULL /* 参数 1 */"));
        editor.update(cx, |e, cx| {
            e.set_value(&call.replace("NULL /* 参数 1 */", "4"), w, cx)
        });
    });
    h.click(cx, "database-execute");
    h.update(cx, |wb, _, _| {
        let execution = &wb.database.connections[0].query_tabs[&1].execution;
        assert_eq!(execution.results[0].rows[0][0].text(), "5");
    });
    save_named_query(&h, cx, "查询 2");
    h.click(cx, node.clone());
    choose_tree_menu(&h, cx, ("database-object-list-row", 1usize), "运行存储过程");
    h.click(cx, "database-execute");
    h.update(cx, |wb, _, _| {
        let execution = &wb.database.connections[0].query_tabs[&2].execution;
        assert!(execution.error.is_none(), "{:?}", execution.error);
        assert_eq!(execution.results.last().unwrap().rows[0][0].text(), "12");
    });
    save_named_query(&h, cx, "查询 3");
    h.click(cx, node);
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "删除函数");
    h.answer_confirmation(cx, "删除函数");
    h.settle(cx);
    h.update(cx, |wb, _, _| {
        let nodes = &wb.database.connections[0].browse.nodes;
        assert!(Node::find(nodes, &function).is_none());
        assert!(Node::find(nodes, &procedure).is_some());
    });

    let queries = folder(Section::Queries);
    let node = locate(cx, &queries);
    h.click(cx, node.clone());
    h.update(cx, |wb, w, _| {
        let c = &wb.database.connections[0];
        assert_eq!(c.browse.selected.as_ref(), Some(&queries));
        assert_eq!(
            Node::find(&c.browse.nodes, &queries)
                .unwrap()
                .children
                .len(),
            3
        );
        assert!(w.find(("database-object-list-row", 1usize)).visible());
    });
    choose_tree_menu(&h, cx, ("database-object-list-row", 1usize), "重命名");
    cx.update_window(h.window.into(), |_, w, cx| {
        w.input("保留的草稿", cx);
        w.press("enter", cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |wb, _, _| {
        assert_eq!(
            wb.database.connections[0].drafts[&1].name.as_deref(),
            Some("保留的草稿")
        );
    });
    let delete = Object::Query {
        database: database.clone(),
        index: 0,
        name: "查询 1".into(),
    };
    let draft_node = locate(cx, &delete);
    choose_tree_menu(&h, cx, draft_node, "删除查询");
    h.answer_confirmation(cx, "取消");
    h.settle(cx);
    assert_eq!(
        h.update(cx, |wb, _, _| wb.database.connections[0].drafts.len()),
        3
    );
    h.click(cx, node.clone());
    h.click(cx, ("database-object-list-row", 0usize));
    h.click(cx, "object-delete-query");
    h.answer_confirmation(cx, "删除查询");
    h.settle(cx);
    h.update(cx, |wb, _, _| {
        let c = &wb.database.connections[0];
        assert!(!c.drafts.contains_key(&0) && !c.query_tabs.contains_key(&0));
        assert!(Node::find(&c.browse.nodes, &delete).is_none());
        assert!(c.query_tabs[&1].connected && c.query_tabs[&2].connected);
        assert!(c.drafts[&1].command.contains("(4)"));
        assert!(c.drafts[&2].command.contains("CALL"));
    });
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "复制查询");
    save_named_query(&h, cx, "查询 4");
    h.update(cx, |wb, w, cx| {
        let saved = wb.database.snapshot();
        assert_eq!(
            saved.queries[id]
                .iter()
                .map(|draft| draft.id)
                .collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3)]
        );
        assert_eq!(saved.queries[id][2].command, saved.queries[id][0].command);
        wb.database = super::DatabaseState::new(saved, w, cx);
        wb.database.connections[0].password = password;
        cx.notify();
    });
    choose_connection_menu(&h, cx, 0, "打开连接");
    let node = locate(cx, &Object::Database(database.clone()));
    choose_tree_menu(&h, cx, node, "打开数据库");
    let node = locate(cx, &queries);
    h.click(cx, node);
    choose_tree_menu(&h, cx, ("database-object-list-row", 1usize), "设计查询");
    h.update(cx, |wb, _, cx| {
        let c = &wb.database.connections[0];
        assert!(!c.drafts.contains_key(&0));
        assert_eq!(c.drafts[&1].name.as_deref(), Some("保留的草稿"));
        assert!(c.query_tabs[&2].editor.read(cx).value().contains("CALL"));
    });
    run(&format!("DROP DATABASE `{database}`"));
}

#[gpui_kit::test]
#[ignore = "requires a disposable local MySQL or MariaDB server"]
fn mysql_table_files_use_tree_and_object_menus_and_roll_back_errors(cx: &mut TestAppContext) {
    use devkit::database::catalog::quote_identifier;
    use std::fs;
    let value = |name| std::env::var(format!("DEVKIT_TEST_MYSQL_{name}")).unwrap();
    let db = format!("files_{}", uuid::Uuid::new_v4().simple());
    let qualified_db = quote_identifier(super::DriverKind::Mysql, &db);
    let config = ConnectionConfig::Mysql(ServerConfig {
        host: value("HOST"),
        port: value("PORT").parse().unwrap(),
        user: value("USER"),
        database: value("DATABASE"),
        tls: false,
    });
    let password = value("PASSWORD");
    let (setup, ready) = Session::connect(config.clone(), password.clone()).unwrap();
    block_on(ready).unwrap().unwrap();
    let sql = |statement: &str| {
        let result = block_on(setup.execute(statement.into()).unwrap()).unwrap();
        assert!(result.error.is_none(), "{:?}", result.error);
        result.results
    };
    sql(&format!(
        "CREATE DATABASE {qualified_db} CHARACTER SET utf8mb4 COLLATE utf8mb4_bin; USE {qualified_db}"
    ));
    sql(r#"CREATE TABLE export_source (
              id BIGINT UNSIGNED PRIMARY KEY, label TEXT, payload VARBINARY(8),
              amount DECIMAL(32,8), day DATE, derived INT AS (CHAR_LENGTH(label)) STORED
           ) ENGINE=InnoDB;
           CREATE TABLE import_target LIKE export_source;
           CREATE TABLE non_transactional (id BIGINT UNSIGNED PRIMARY KEY) ENGINE=MyISAM;
           INSERT INTO export_source (id,label,payload,amount,day) VALUES
              (9007199254740993, CONCAT('中文,',CHAR(34),'引号',CHAR(34),CHAR(13),CHAR(10),'换行'), X'00ff', 12345678901234567890.12345678, '2024-02-29'),
              (2, '', X'', 0, NULL), (3, NULL, NULL, NULL, NULL), (4, CONCAT(CHAR(92),'N'), NULL, 1, '2025-01-02')"#);
    let rows = (100..=220)
        .map(|id| format!("({id},'page')"))
        .collect::<Vec<_>>()
        .join(",");
    sql(&format!(
        "INSERT INTO export_source (id,label) VALUES {rows}"
    ));
    let scalar = |statement: &str| sql(statement)[0].rows[0][0].text();

    let h = Harness::new(cx, Tool::Base64, "");
    h.update(cx, |view, window, cx| {
        let mut connection = DatabaseConnection::new(
            ConnectionProfile {
                id: "mysql-table-files".into(),
                name: "MySQL file fixture".into(),
                config,
                group: None,
                command: String::new(),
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
            Node::find(&view.database.connections[0].browse.nodes, object)
                .unwrap()
                .element_id()
        })
    };
    let database = find(cx, &Object::Database(db.clone()));
    choose_tree_menu(&h, cx, database, "打开数据库");
    let folder = Object::Folder {
        database: db.clone(),
        section: Section::Tables,
    };
    let folder_id = find(cx, &folder);
    cx.update_window(h.window.into(), |_, window, cx| {
        window.double_click(folder_id, cx)
    })
    .unwrap();
    h.settle(cx);
    let source = find(
        cx,
        &Object::Table(TableRef {
            database: db.clone(),
            schema: None,
            name: "export_source".into(),
        }),
    );
    let row = |cx: &mut TestAppContext, name: &str| {
        h.update(cx, |view, _, _| {
            let tree = &view.database.connections[0].browse.nodes;
            let rows = &Node::find(tree, &folder).unwrap().children;
            (
                "database-object-list-row",
                rows.iter()
                    .position(|node| node.object.name() == name)
                    .unwrap(),
            )
        })
    };
    let target = row(cx, "import_target");
    let choose_import = |cx: &mut TestAppContext, target, format, path: &std::path::Path| {
        choose_tree_menu(&h, cx, target, "导入数据…");
        choose_transfer_format(&h, cx, format);
        review_transfer_import(&h, cx, path);
    };

    for (format, extension) in [
        ("pg-transfer-csv", "csv"),
        ("pg-transfer-tsv", "tsv"),
        ("pg-transfer-xlsx", "xlsx"),
    ] {
        let path = h.directory.path().join(format!("data.{extension}"));
        choose_tree_menu(&h, cx, source.clone(), "导出数据…");
        choose_transfer_format(&h, cx, format);
        save_transfer_export(&h, cx, &path);
        h.update(cx, |view, _, _| assert_eq!(view.status, "表数据已导出"));
        assert!(path.is_file());

        choose_import(cx, target, format, &path);
        assert_eq!(scalar("SELECT COUNT(*) FROM import_target"), "0");
        if extension == "csv" {
            h.click(cx, "transfer-close");
            h.settle(cx);
            assert_eq!(scalar("SELECT COUNT(*) FROM import_target"), "0");
            choose_import(cx, target, format, &path);
        }
        finish_transfer(&h, cx);
        h.settle(cx);
        h.update(cx, |view, _, _| assert_eq!(view.status, "已导入 125 行"));
        assert_eq!(scalar("SELECT COUNT(*) FROM import_target"), "125");
        assert_eq!(scalar(
            "SELECT COUNT(*) FROM export_source s JOIN import_target t ON s.id=t.id AND s.label<=>t.label
             AND s.payload<=>t.payload AND s.amount<=>t.amount AND s.day<=>t.day AND s.derived<=>t.derived"
        ), "125");
        sql("DELETE FROM import_target");
    }

    sql("INSERT INTO import_target(id) VALUES (2)");
    let duplicate = h.directory.path().join("duplicate.csv");
    fs::write(&duplicate, "label,id\r\n先写入,1\r\n重复键,2\r\n").unwrap();
    choose_import(cx, target, "pg-transfer-csv", &duplicate);
    finish_transfer(&h, cx);
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert!(
            view.status_error && view.status.contains("1062"),
            "{}",
            view.status
        )
    });
    assert_eq!(scalar("SELECT COUNT(*) FROM import_target WHERE id=1"), "0");

    let invalid_engine = row(cx, "non_transactional");
    let single = h.directory.path().join("ids.csv");
    fs::write(&single, "id\n1\n").unwrap();
    choose_import(cx, invalid_engine, "pg-transfer-csv", &single);
    finish_transfer(&h, cx);
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert!(
            view.status_error && view.status.contains("支持事务的表引擎"),
            "{}",
            view.status
        )
    });
    assert_eq!(scalar("SELECT COUNT(*) FROM non_transactional"), "0");
    sql(&format!("DROP DATABASE {qualified_db}"));
}

#[gpui_kit::test]
#[ignore = "requires a disposable local MySQL server"]
fn mysql_menus_open_database_objects_filter_cells_and_run_selected_sql(cx: &mut TestAppContext) {
    let var = |name| std::env::var(format!("DEVKIT_TEST_MYSQL_{name}")).unwrap();
    let db = format!("menu_{}", uuid::Uuid::new_v4().simple());
    let password = var("PASSWORD");
    let mut server = ServerConfig {
        host: var("HOST"),
        port: var("PORT").parse().unwrap(),
        user: var("USER"),
        database: var("DATABASE"),
        tls: false,
    };
    let (setup, ready) =
        Session::connect(ConnectionConfig::Mysql(server.clone()), password.clone()).unwrap();
    block_on(ready).unwrap().unwrap();
    let sql = |sql: String| {
        let result = block_on(setup.execute(sql).unwrap()).unwrap();
        assert!(result.error.is_none(), "{:?}", result.error);
    };
    sql(format!("CREATE DATABASE `{db}`; USE `{db}`"));
    sql(
        "CREATE TABLE menu_fixture (id INTEGER PRIMARY KEY, label VARCHAR(40));
         INSERT INTO menu_fixture VALUES (1,'first'),(2,'second');
         CREATE VIEW menu_view AS SELECT label FROM menu_fixture"
            .into(),
    );
    server.database = db.clone();
    let config = ConnectionConfig::Mysql(server);
    let h = Harness::new(cx, Tool::Base64, "");
    h.update(cx, |view, window, cx| {
        let mut c = DatabaseConnection::new(
            ConnectionProfile {
                id: "mysql-fixture".into(),
                name: "MySQL fixture".into(),
                config,
                group: None,
                command: String::new(),
            },
            window,
            cx,
        );
        c.password = password;
        view.database.connections.push(c);
        cx.notify();
    });
    h.click(cx, ("module", Module::Database as usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let find = |cx: &mut TestAppContext, object: &Object| {
        h.update(cx, |v, _, _| {
            Node::find(&v.database.connections[0].browse.nodes, object)
                .unwrap()
                .element_id()
        })
    };
    let db_node = find(cx, &Object::Database(db.clone()));
    choose_tree_menu(&h, cx, db_node.clone(), "打开数据库");
    let folder = |section| Object::Folder {
        database: db.clone(),
        section,
    };
    let views = find(cx, &folder(Section::Views));
    h.click(cx, views);
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "打开视图");
    h.update(cx, |view, window, cx| {
        let c = &view.database.connections[0];
        let table = &c.browse.tables[c.browse.active_table().unwrap()];
        assert!(
            table.mysql_view
                && table
                    .draft
                    .as_ref()
                    .unwrap()
                    .metadata
                    .read_only_reason
                    .is_some()
        );
        assert_eq!(table.grid.read(cx).delegate().data.rows.len(), 2);
        assert!(window.try_find("database-table-structure").is_none());
    });
    let tables = find(cx, &folder(Section::Tables));
    h.click(cx, tables.clone());
    let fixture = Object::Table(TableRef {
        database: db.clone(),
        schema: None,
        name: "menu_fixture".into(),
    });
    let list_row = h.update(cx, |v, _, _| {
        let c = &v.database.connections[0];
        Node::find(&c.browse.nodes, &folder(Section::Tables))
            .unwrap()
            .children
            .iter()
            .position(|n| n.object == fixture)
            .unwrap()
    });
    choose_tree_menu(&h, cx, ("database-object-list-row", list_row), "打开表");
    choose_tree_menu(&h, cx, ("mysql-grid-cell", 3usize), "复制字段名称");
    assert_eq!(
        cx.update(|cx| cx.read_from_clipboard().unwrap().text().unwrap()),
        "label"
    );
    choose_tree_menu(&h, cx, ("mysql-grid-cell", 3usize), "筛选");
    cx.update_window(h.window.into(), |_, window, cx| window.press("enter", cx))
        .unwrap();
    h.settle(cx);
    h.update(cx, |v, _, cx| {
        let b = &v.database.connections[0].browse;
        let t = &b.tables[b.active_table().unwrap()];
        assert_eq!(
            t.grid.read(cx).delegate().data.rows,
            [vec![Cell::Text("2".into()), Cell::Text("second".into())]]
        );
    });
    h.click(cx, "mysql-reset-find");
    choose_tree_menu(&h, cx, ("mysql-grid-cell", 0usize), "排序");
    cx.update_window(h.window.into(), |_, window, cx| {
        window.press("down", cx);
        window.press("enter", cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |v, _, cx| {
        let b = &v.database.connections[0].browse;
        let t = &b.tables[b.active_table().unwrap()];
        assert_eq!(t.grid.read(cx).delegate().data.rows[0][0].text(), "2");
    });
    h.click(cx, "mysql-reset-find");
    h.click(cx, "mysql-add-filter");
    h.click(cx, ("mysql-filter-column", 0usize));
    cx.update_window(h.window.into(), |_, window, cx| {
        window.press("down", cx);
        window.press("enter", cx);
    })
    .unwrap();
    h.click(cx, ("mysql-filter-value", 0usize));
    cx.update_window(h.window.into(), |_, window, cx| window.input("second", cx))
        .unwrap();
    h.click(cx, "table-filter-apply");
    let count = |cx: &mut TestAppContext| {
        h.update(cx, |v, _, cx| {
            let c = &v.database.connections[0];
            let page = &c.browse.tables[c.browse.active_table().unwrap()];
            assert!(page.error.is_none(), "{:?}", page.error);
            page.grid.read(cx).delegate().data.rows.clone()
        })
    };
    assert_eq!(
        count(cx),
        [vec![Cell::Text("2".into()), Cell::Text("second".into())]]
    );
    h.click(cx, "mysql-reset-find");
    assert_eq!(count(cx).len(), 2);
    h.click(cx, tables);
    choose_tree_menu(&h, cx, ("database-object-list-row", list_row), "截断表");
    assert!(h.confirmation(cx).unwrap().1.contains("重置自增计数"));
    h.answer_confirmation(cx, "取消");
    h.settle(cx);
    choose_tree_menu(&h, cx, ("database-object-list-row", list_row), "复制表");
    cx.update_window(h.window.into(), |_, window, cx| {
        window.press("down", cx);
        window.press("enter", cx);
    })
    .unwrap();
    h.settle(cx);
    h.click(cx, "ok");
    let copy = block_on(
        setup
            .execute("SELECT COUNT(*) FROM menu_fixture_copy".into())
            .unwrap(),
    )
    .unwrap();
    assert!(copy.error.is_none(), "{:?}", copy.error);
    assert_eq!(copy.results[0].rows[0][0].text(), "0");
    choose_tree_menu(&h, cx, db_node.clone(), "转储 SQL 文件");
    cx.update_window(h.window.into(), |_, w, cx| w.press("enter", cx))
        .unwrap();
    h.settle(cx);
    let dump = h.directory.path().join("tables.sql");
    h.save_to(cx, &dump);
    let content = std::fs::read_to_string(&dump).unwrap();
    assert!(content.contains("CREATE TABLE `menu_fixture_copy`"));
    assert!(content.contains("INSERT INTO `menu_fixture`"));
    let restore = format!("menu_{}", uuid::Uuid::new_v4().simple());
    sql(format!("CREATE DATABASE `{restore}`; USE `{restore}`"));
    sql(content);
    assert_eq!(
        block_on(
            setup
                .execute("SELECT count(*) FROM menu_fixture".into())
                .unwrap()
        )
        .unwrap()
        .results[0]
            .rows[0][0]
            .text(),
        "2"
    );
    sql(format!("USE `{db}`; DROP DATABASE `{restore}`"));
    let tables = find(cx, &folder(Section::Tables));
    h.click(cx, tables);
    choose_tree_menu(&h, cx, ("database-object-list-row", list_row), "维护");
    // First action analyzes only the fixture table. Its result is returned by the server.
    cx.update_window(h.window.into(), |_, w, cx| w.press("enter", cx))
        .unwrap();
    h.settle(cx);
    assert!(h.confirmation(cx).unwrap().1.contains("ANALYZE TABLE"));
    h.answer_confirmation(cx, "执行");
    h.settle(cx);
    assert!(h.confirmation(cx).unwrap().1.contains("OK"));
    h.answer_confirmation(cx, "关闭");
    h.settle(cx);
    choose_connection_menu(&h, cx, 0, "新建数据库…");
    let scratch = format!("menu_{}", uuid::Uuid::new_v4().simple());
    h.click(cx, "mysql-db-name");
    cx.update_window(h.window.into(), |_, window, cx| window.input(&scratch, cx))
        .unwrap();
    h.click(cx, "ok");
    h.settle(cx);
    let created = find(cx, &Object::Database(scratch.clone()));
    choose_tree_menu(&h, cx, created.clone(), "编辑数据库…");
    h.update(cx, |_, window, _| {
        assert!(window.find("mysql-db-collation").visible())
    });
    cx.update_window(h.window.into(), |_, window, cx| window.press("escape", cx))
        .unwrap();
    h.settle(cx);
    choose_tree_menu(&h, cx, created, "删除数据库");
    h.answer_confirmation(cx, "删除数据库");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert!(
            Node::find(
                &view.database.connections[0].browse.nodes,
                &Object::Database(scratch)
            )
            .is_none()
        )
    });
    choose_tree_menu(&h, cx, db_node, "新建查询");
    let script = "SELECT '中文'; SELECT COUNT(*) FROM menu_fixture";
    h.update(cx, |v, window, cx| {
        let c = &v.database.connections[0];
        let pane = &c.query_tabs[&0];
        assert!(pane.connected, "{}", pane.message);
        pane.editor.update(cx, |editor, cx| {
            editor.set_value(script, window, cx);
            editor.set_selected_range(script.find("SELECT COUNT").unwrap()..script.len(), cx);
        });
    });
    h.click(cx, "database-execute");
    h.update(cx, |v, _, _| {
        let c = &v.database.connections[0];
        let pane = &c.query_tabs[&0];
        assert_eq!(pane.execution.results.len(), 1);
        assert_eq!(pane.execution.results[0].rows[0][0].text(), "2");
        assert_eq!(c.drafts[&0].command, script);
    });
    sql(format!("DROP DATABASE `{db}`"));
}
