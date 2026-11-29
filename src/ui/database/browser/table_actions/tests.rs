use super::super::{Node, Object, Section, TableMode, TableRef};
use crate::ui::database::browser::test_support::{
    add_connection, double_click, enter_name, open_sql_folders, press,
};
use crate::ui::database::test_support::{choose_connection_menu, choose_tree_menu};
use crate::ui::database::{ConnectionConfig, ConnectionProfile, DatabaseConnection, ServerConfig};
use crate::ui::test_support::Harness;
use devkit::database::{Cell, Session};
use futures::executor::block_on;
use gpui_kit::{AppContext, TestAppContext, test::TestWindowExt};

fn submit_name(h: &Harness, cx: &mut TestAppContext, name: &str) {
    enter_name(h, cx, "table-action-name", name);
    h.click(cx, "ok");
}

#[gpui_kit::test]
fn table_shortcuts_use_the_focused_row_and_respect_inline_editing(cx: &mut TestAppContext) {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    add_connection(&h, cx, "inline");
    h.click(cx, ("module", 1usize));
    let (first, second, folder_id) = h.update(cx, |v, _, cx| {
        let connection = &mut v.database.connections[0];
        connection.main.connected = true;
        connection.browse.expanded = true;
        let mut db = Node::new(Object::Database("demo".into()));
        db.loaded = true;
        db.expanded = true;
        let tables = ["first", "second"]
            .into_iter()
            .map(|name| {
                Node::new(Object::Table(TableRef {
                    database: "demo".into(),
                    schema: None,
                    name: name.into(),
                }))
            })
            .collect();
        db.children = connection.sql_sections("demo", tables);
        let folder = &mut db.children[0];
        folder.expanded = true;
        let ids = (
            folder.children[0].element_id(),
            folder.children[1].element_id(),
            folder.element_id(),
        );
        connection.browse.selected = Some(folder.object.clone());
        connection.browse.nodes.push(db);
        cx.notify();
        ids
    });
    h.settle(cx);
    let row = ("database-object-list-row", 1usize);
    let edit = "database-table-rename-input";
    choose_tree_menu(&h, cx, first.clone(), "清空表");
    let (title, detail) = h.confirmation(cx).unwrap();
    assert_eq!(title, "清空表");
    assert!(detail.contains("demo / first") && detail.contains("全部记录"));
    h.answer_confirmation(cx, "取消");
    h.settle(cx);
    h.click(cx, first.clone());
    press(&h, cx, "delete");
    assert!(h.confirmation(cx).unwrap().1.contains("demo / first"));
    assert!(!cx.has_pending_prompt());
    press(&h, cx, "enter");
    assert!(h.confirmation(cx).unwrap().1.contains("demo / first"));
    press(&h, cx, "escape");
    h.settle(cx);
    assert!(h.confirmation(cx).is_none());
    h.click(cx, row);
    press(&h, cx, "delete");
    assert!(h.confirmation(cx).unwrap().1.contains("demo / second"));
    press(&h, cx, "delete");
    h.answer_confirmation(cx, "取消");
    h.settle(cx);
    assert!(!h.confirmation(cx).is_some());
    press(&h, cx, "f2");
    h.update(cx, |_, w, _| {
        assert!(w.find(edit).path().contains(&row.into()));
        assert!(w.try_find("table-action-name").is_none());
    });
    cx.update_window(h.window.into(), |_, w, cx| w.input("replacement", cx))
        .unwrap();
    press(&h, cx, "escape");
    h.update(cx, |v, _, _| {
        let browse = &v.database.connections[0].browse;
        assert!(browse.rename.is_none());
        assert_eq!(browse.list_selection.as_ref().unwrap().name(), "second");
    });
    press(&h, cx, "f2");
    press(&h, cx, "enter");
    h.update(cx, |v, _, _| {
        assert!(v.database.connections[0].browse.rename.is_none());
        assert!(!v.status_error);
    });
    choose_tree_menu(&h, cx, first.clone(), "重命名表");
    h.update(cx, |_, w, _| {
        assert!(w.find(edit).path().contains(&first.clone().into()))
    });
    h.click(cx, second.clone());
    h.update(cx, |v, _, _| {
        assert!(v.database.connections[0].browse.rename.is_none())
    });
    press(&h, cx, "f2");
    h.update(cx, |_, w, _| {
        assert!(w.find(edit).path().contains(&second.into()))
    });
    press(&h, cx, "delete");
    assert!(!h.confirmation(cx).is_some());
    press(&h, cx, "enter");
    h.update(cx, |v, w, _| {
        assert!(v.status_error);
        assert!(w.find(edit).visible());
    });
    press(&h, cx, "escape");
    h.click(cx, folder_id);
    press(&h, cx, "delete");
    assert!(!h.confirmation(cx).is_some());
    press(&h, cx, "f2");
    h.update(cx, |_, w, _| assert!(w.try_find(edit).is_none()));
}

#[gpui_kit::test]
fn new_table_design_targets_clicked_schema_or_default_from_blank_space(cx: &mut TestAppContext) {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    add_connection(&h, cx, "design");
    h.click(cx, ("module", 1usize));
    h.update(cx, |v, _, cx| {
        let c = &mut v.database.connections[0];
        let ConnectionConfig::Mysql(config) = &c.profile.config else {
            unreachable!()
        };
        c.profile.config = ConnectionConfig::Postgres(config.clone());
        c.main.connected = true;
        let mut db = Node::new(Object::Database("demo".into()));
        db.loaded = true;
        db.expanded = true;
        db.children = c.pg_database_nodes(
            "demo",
            ["inventory", "public"]
                .into_iter()
                .map(|name| {
                    Node::new(Object::Schema {
                        database: "demo".into(),
                        name: name.into(),
                    })
                })
                .collect(),
        );
        c.browse.selected = Some(db.object.clone());
        c.browse.nodes.push(db);
        cx.notify();
    });
    h.settle(cx);
    for (trigger, expected, key) in [
        (
            gpui_kit::ElementId::from(("database-object-list-row", 0usize)),
            "inventory",
            0,
        ),
        ("database-table-list-body".into(), "public", 1),
    ] {
        choose_tree_menu(&h, cx, trigger, "新建表");
        h.update(cx, |v, window, cx| {
            assert!(
                v.database.connections[0].browse.page == super::super::DatabasePage::NewTable(key)
            );
            assert!(window.find("new-table-schema").visible());
            assert_eq!(
                v.database.connections[0].browse.designs[&key]
                    .schema(cx)
                    .as_deref(),
                Some(expected)
            );
        });
        h.click_with_button(
            cx,
            ("database-new-table-page", key),
            gpui_kit::MouseButton::Middle,
        );
        assert!(h.confirmation(cx).is_none());
    }
    choose_tree_menu(&h, cx, "database-table-list-body", "新建表");
    enter_name(&h, cx, "new-table-name", "ordered_keys");
    enter_name(&h, cx, ("new-column-name", 0usize), "first_key");
    h.click(cx, "design-key");
    h.click(cx, "design-insert");
    enter_name(&h, cx, ("new-column-name", 0usize), "second_key");
    h.click(cx, "design-key");
    h.click(cx, "design-down");
    h.click(cx, "design-up");
    h.click(cx, ("database-structure-part", 7usize));
    h.click(cx, "copy-design-sql");
    cx.update(|cx| {
        let sql = cx.read_from_clipboard().unwrap().text().unwrap();
        assert!(sql.contains(
            "\"second_key\" varchar(255) NOT NULL,\n  \"first_key\" varchar(255) NOT NULL"
        ));
        assert!(sql.contains("PRIMARY KEY (\"first_key\", \"second_key\")"));
    });
}

#[gpui_kit::test]
#[ignore = "requires disposable MySQL and PostgreSQL servers including OTHER_DATABASE"]
fn real_sql_table_context_actions(cx: &mut TestAppContext) {
    for (prefix, postgres) in [("DEVKIT_TEST_MYSQL", false), ("DEVKIT_TEST_POSTGRES", true)] {
        let value = |name| std::env::var(format!("{prefix}_{name}")).unwrap();
        let other = value("OTHER_DATABASE");
        let server = ServerConfig {
            host: value("HOST"),
            port: value("PORT").parse().unwrap(),
            user: value("USER"),
            database: value("DATABASE"),
            tls: false,
        };
        let config = |server| {
            if postgres {
                ConnectionConfig::Postgres(server)
            } else {
                ConnectionConfig::Mysql(server)
            }
        };
        let (setup, ready) = Session::connect(
            config(ServerConfig {
                database: other.clone(),
                ..server.clone()
            }),
            value("PASSWORD"),
        )
        .unwrap();
        block_on(ready).unwrap().unwrap();
        let sql = |s: String| {
            let reply = block_on(setup.execute(s).unwrap()).unwrap();
            assert!(reply.error.is_none(), "{:?}", reply.error);
            reply
        };
        let name = format!("fixture_{}", uuid::Uuid::new_v4().simple());
        let table = |name: &str| TableRef {
            database: other.clone(),
            schema: postgres.then(|| "public".into()),
            name: name.to_owned(),
        };
        let qualified = |name: &str| {
            table(name)
                .qualified_name(config(server.clone()).kind())
                .unwrap()
        };
        let original = qualified(&name);
        let copy = format!("{name}_副本");
        let renamed = format!("{name}_改`名\"");
        let key = if postgres {
            "SERIAL"
        } else {
            "INTEGER AUTO_INCREMENT"
        };
        sql(format!(
            "CREATE TABLE {original} (id {key} PRIMARY KEY, n INTEGER, doubled INTEGER GENERATED ALWAYS AS (n*2) STORED)"
        ));
        sql(format!("INSERT INTO {original}(n) VALUES(7),(12)"));
        let schema = format!("schema_{}", uuid::Uuid::new_v4().simple());
        if postgres {
            sql(format!("CREATE SCHEMA {schema}"));
        }
        let h = Harness::new(cx, crate::ui::Tool::Base64, "");
        h.update(cx, |view, window, cx| {
            let mut c = DatabaseConnection::new(
                ConnectionProfile {
                    id: "table-actions".into(),
                    name: "测试".into(),
                    config: config(server.clone()),
                    command: String::new(),
                    group: None,
                },
                window,
                cx,
            );
            c.password = value("PASSWORD");
            view.database.connections.push(c);
        });
        h.click(cx, ("module", 1usize));
        choose_connection_menu(&h, cx, 0, "打开连接");
        let [folder, ..] = open_sql_folders(&h, cx, &other);
        choose_tree_menu(&h, cx, folder.clone(), "新建表");
        assert!(h.confirmation(cx).is_none());
        h.click(cx, "new-table-save");
        h.update(cx, |v, _, _| {
            let b = &v.database.connections[0].browse;
            assert!(b.page == super::super::DatabasePage::NewTable(0));
            assert!(b.designs[&0].error.as_deref().unwrap().contains("表名"));
            assert!(b.tables.is_empty());
        });
        enter_name(&h, cx, "new-table-name", &name);
        enter_name(&h, cx, ("new-column-name", 0usize), "sample");
        h.click(cx, "new-table-save");
        h.update(cx, |v, _, _| {
            assert!(v.database.connections[0].browse.designs[&0].error.is_some())
        });
        assert_eq!(
            sql(format!("SELECT COUNT(*) FROM {original}")).results[0].rows[0][0].text(),
            "2"
        );
        h.click_with_button(
            cx,
            ("database-new-table-page", 0usize),
            gpui_kit::MouseButton::Middle,
        );
        h.answer_confirmation(cx, "继续设计");
        h.settle(cx);
        h.click(cx, ("database-close-design", 0usize));
        h.answer_confirmation(cx, "放弃");
        h.settle(cx);
        double_click(&h, cx, folder);
        // On PostgreSQL the empty list belongs to the selected (non-default) schema.
        if postgres {
            let id = h.update(cx, |v, _, _| {
                Node::find(
                    &v.database.connections[0].browse.nodes,
                    &Object::Schema {
                        database: other.clone(),
                        name: schema.clone(),
                    },
                )
                .unwrap()
                .element_id()
            });
            double_click(&h, cx, id);
        }
        choose_tree_menu(&h, cx, "database-table-list-body", "新建表");
        let created = format!("{name}_新");
        enter_name(&h, cx, "new-table-name", &created);
        enter_name(&h, cx, ("new-column-name", 0usize), "the_key");
        h.click(cx, ("new-column-primary", 0usize));
        h.click(cx, "new-table-add-column");
        enter_name(&h, cx, ("new-column-name", 1usize), "the_key");
        h.click(cx, "new-table-save");
        h.update(cx, |v, _, _| {
            assert!(
                v.database.connections[0].browse.designs[&1]
                    .error
                    .as_deref()
                    .unwrap()
                    .contains("重复")
            )
        });
        enter_name(&h, cx, ("new-column-name", 1usize), "description");
        let new_ref = TableRef {
            schema: postgres.then(|| schema.clone()),
            ..table(&created)
        };
        let dest = new_ref
            .qualified_name(config(server.clone()).kind())
            .unwrap();
        assert!(
            block_on(setup.execute(format!("SELECT * FROM {dest}")).unwrap())
                .unwrap()
                .error
                .is_some()
        );
        h.click(cx, "new-table-save");
        h.update(cx, |v, _, _| {
            let b = &v.database.connections[0].browse;
            assert!(b.designs.is_empty(), "{}", v.status);
            assert!(b.page == super::super::DatabasePage::Table(0));
            assert_eq!(b.tables[0].object, new_ref);
            assert!(b.tables[0].mode == TableMode::Structure);
            assert!(Node::find(&b.nodes, &Object::Table(new_ref.clone())).is_some());
        });
        sql(format!(
            "INSERT INTO {dest} (the_key, description) VALUES ('k', 'v')"
        ));
        assert!(
            block_on(
                setup
                    .execute(format!("INSERT INTO {dest} (the_key) VALUES ('k')"))
                    .unwrap()
            )
            .unwrap()
            .error
            .is_some()
        );
        h.click(cx, ("database-close-table", 0usize));
        sql(format!("DROP TABLE {dest}"));
        if postgres {
            sql(format!("DROP SCHEMA {schema}"));
        }
        let parent = if postgres {
            Object::pg_tables(&other, "public")
        } else {
            Object::Folder {
                database: other.clone(),
                section: Section::Tables,
            }
        };
        if postgres {
            let id = h.update(cx, |view, _, _| {
                Node::find(&view.database.connections[0].browse.nodes, &parent)
                    .unwrap()
                    .element_id()
            });
            h.click(cx, id);
        }
        let row = |cx: &mut TestAppContext, name: &str| {
            h.update(cx, |view, _, _| {
                let parent =
                    Node::find(&view.database.connections[0].browse.nodes, &parent).unwrap();
                (
                    "database-object-list-row",
                    parent
                        .children
                        .iter()
                        .position(|n| n.object.name() == name)
                        .unwrap(),
                )
            })
        };
        let tree = |cx: &mut TestAppContext, name: &str| {
            h.update(cx, |view, _, _| {
                Node::find(
                    &view.database.connections[0].browse.nodes,
                    &Object::Table(table(name)),
                )
                .unwrap()
                .element_id()
            })
        };
        if postgres {
            let index_name = format!("menu_{}", uuid::Uuid::new_v4().simple());
            sql(format!(
                "CREATE INDEX {index_name} ON {original} ((n+1)) WHERE n IS NOT NULL"
            ));
            let target_session =
                Session::connect(config(server.clone()), value("PASSWORD")).unwrap();
            block_on(target_session.1).unwrap().unwrap();
            let restored_sql = |s: String| {
                let reply = block_on(target_session.0.execute(s).unwrap()).unwrap();
                assert!(reply.error.is_none(), "{:?}", reply.error);
                reply
            };
            for data in [false, true] {
                let source = row(cx, &name);
                choose_tree_menu(&h, cx, source, "转储 SQL 文件");
                if !data {
                    press(&h, cx, "down")
                }
                press(&h, cx, "enter");
                let path = h.directory.path().join("postgres.sql");
                h.save_to(cx, &path);
                restored_sql(std::fs::read_to_string(path).unwrap());
                assert_eq!(
                    restored_sql(format!("SELECT count(*) FROM {original}")).results[0].rows[0][0]
                        .text(),
                    if data { "2" } else { "0" }
                );
                assert_eq!(restored_sql(format!("SELECT count(*) FROM pg_indexes WHERE schemaname='public' AND tablename='{}'",name.replace('\'',"''"))).results[0].rows[0][0].text(),"2");
                let row = restored_sql(format!(
                    "INSERT INTO {original}(n) VALUES(20) RETURNING id,doubled"
                ));
                assert_eq!(
                    row.results[0].rows[0][0].text(),
                    if data { "3" } else { "1" }
                );
                assert_eq!(row.results[0].rows[0][1].text(), "40");
                restored_sql(format!("DROP TABLE {original}"));
            }
            sql(format!("DROP INDEX {index_name}"));
            let source_row = row(cx, &name);
            choose_tree_menu(&h, cx, source_row, "维护");
            press(&h, cx, "enter");
            h.answer_confirmation(cx, "执行");
            h.settle(cx);
            assert!(h.confirmation(cx).unwrap().0.contains("执行结果"));
            h.answer_confirmation(cx, "关闭");
            h.settle(cx);
            let empty = format!("{name}_empty");
            choose_tree_menu(&h, cx, source_row, "复制表");
            press(&h, cx, "down");
            press(&h, cx, "enter");
            submit_name(&h, cx, &empty);
            let destination = qualified(&empty);
            assert_eq!(
                sql(format!("SELECT count(*) FROM {destination}")).results[0].rows[0][0].text(),
                "0"
            );
            sql(format!("INSERT INTO {destination}(n) VALUES(3)"));
            assert_eq!(
                sql(format!("SELECT id,doubled FROM {destination}")).results[0].rows[0],
                vec![Cell::Text("1".into()), Cell::Text("6".into())]
            );
            sql(format!("DROP TABLE {destination}"));
        }
        let source_row = row(cx, &name);
        choose_tree_menu(&h, cx, source_row, "复制表");
        cx.update_window(h.window.into(), |_, window, cx| window.press("enter", cx))
            .unwrap();
        h.settle(cx);
        submit_name(&h, cx, &copy);
        h.update(cx, |v, _, _| assert!(!v.status_error, "{}", v.status));
        let dest = qualified(&copy);
        let data = sql(format!("SELECT doubled FROM {dest} ORDER BY id"))
            .results
            .remove(0);
        assert_eq!(data.rows.len(), 2);
        assert_eq!(data.rows[1][0].text(), "24");
        sql(format!("INSERT INTO {dest}(n) VALUES(33)"));
        assert_eq!(
            sql(format!("SELECT MAX(id) FROM {dest}")).results[0].rows[0][0].text(),
            "3"
        );
        // Reusing the destination must fail without replacing either table.
        let source_tree = tree(cx, &name);
        choose_tree_menu(&h, cx, source_tree, "复制表");
        cx.update_window(h.window.into(), |_, window, cx| window.press("enter", cx))
            .unwrap();
        h.settle(cx);
        submit_name(&h, cx, &copy);
        h.update(cx, |v, _, _| assert!(v.status_error));
        assert_eq!(
            sql(format!("SELECT COUNT(*) FROM {dest}")).results[0].rows[0][0].text(),
            "3"
        );
        let copy_row = row(cx, &copy);
        choose_tree_menu(&h, cx, copy_row, "打开表");
        h.update(cx, |v, _, _| {
            let tab = &v.database.connections[0].browse.tables[0];
            assert_eq!(tab.object.name, copy);
            assert_eq!(tab.data.as_ref().unwrap().0.rows.len(), 3);
        });
        h.click(cx, "database-objects-page");
        choose_tree_menu(&h, cx, copy_row, "设计表");
        h.update(cx, |v, w, _| {
            assert!(v.database.connections[0].browse.tables[0].mode == TableMode::Structure);
            let toolbar = w.find("designer-toolbar").bounds();
            let fields = w.find(("database-structure-part", 0usize)).bounds();
            let row = w.find(("design-field-row", 0usize)).bounds();
            assert!(toolbar.bottom() <= fields.top() && fields.bottom() < row.top());
            assert_eq!(row.size.height, gpui_kit::px(24.));
        });
        for part in 1..8usize {
            h.click(cx, ("database-structure-part", part));
            if part <= 5 {
                h.update(cx, |_, w, _| assert!(w.find("design-metadata").visible()));
            }
        }
        h.click(cx, ("database-structure-part", 0usize));
        h.click(cx, "new-table-add-column");
        enter_name(&h, cx, ("new-column-name", 3usize), "extra");
        enter_name(&h, cx, ("field-length", 3usize), "48");
        enter_name(&h, cx, ("field-comment", 3usize), "备注 '设计'");
        h.click(cx, ("database-structure-part", 7usize));
        h.update(cx, |_, w, _| assert!(w.find("design-sql").visible()));
        h.click(cx, "copy-design-sql");
        cx.update(|cx| {
            let preview = cx.read_from_clipboard().unwrap().text().unwrap();
            assert!(preview.contains("ALTER TABLE") && preview.contains("varchar(48)"));
            assert!(preview.contains("备注 ''设计''"));
        });
        assert!(
            block_on(setup.execute(format!("SELECT extra FROM {dest}")).unwrap())
                .unwrap()
                .error
                .is_some()
        );
        h.click(cx, "new-table-save");
        h.update(cx, |v, _, _| {
            let t = &v.database.connections[0].browse.tables[0];
            assert!(t.error.is_none(), "{:?} {}", t.error, v.status);
        });
        sql(format!("SELECT extra FROM {dest}"));
        h.click(cx, ("database-structure-part", 0usize));
        enter_name(&h, cx, ("new-column-name", 3usize), "extra_renamed");
        if !postgres {
            h.click(cx, "design-up");
        }
        h.click(cx, "new-table-save");
        h.update(cx, |v, _, _| {
            let t = &v.database.connections[0].browse.tables[0];
            assert!(t.error.is_none(), "{:?} {}", t.error, v.status);
        });
        let inspected = if postgres {
            format!(
                "SELECT c.character_maximum_length, pg_catalog.col_description('{dest}'::regclass,c.ordinal_position) FROM information_schema.columns c WHERE c.table_schema='public' AND c.table_name='{copy}' AND c.column_name='extra_renamed'"
            )
        } else {
            format!(
                "SELECT CHARACTER_MAXIMUM_LENGTH,COLUMN_COMMENT FROM information_schema.COLUMNS WHERE TABLE_SCHEMA=DATABASE() AND TABLE_NAME='{copy}' AND COLUMN_NAME='extra_renamed'"
            )
        };
        let result = sql(inspected);
        assert_eq!(result.results[0].rows[0][0].text(), "48");
        assert_eq!(result.results[0].rows[0][1].text(), "备注 '设计'");
        sql(format!("INSERT INTO {dest}(n) VALUES(41)"));
        let result = sql(format!("SELECT id,doubled FROM {dest} WHERE n=41"));
        assert_eq!(result.results[0].rows[0][0].text(), "4");
        assert_eq!(result.results[0].rows[0][1].text(), "82");
        sql(format!("DELETE FROM {dest} WHERE n=41"));
        let field = if postgres { 3usize } else { 2usize };
        h.click(cx, ("field-select", field));
        h.click(cx, "table-drop-column");
        assert!(!cx.has_pending_prompt());
        sql(format!("SELECT extra_renamed FROM {dest}"));
        h.click(cx, "new-table-save");
        assert!(h.confirmation(cx).unwrap().1.contains("extra_renamed"));
        h.answer_confirmation(cx, "取消");
        h.settle(cx);
        sql(format!("SELECT extra_renamed FROM {dest}"));
        h.click(cx, "new-table-save");
        h.answer_confirmation(cx, "保存并删除字段");
        h.settle(cx);
        assert!(
            block_on(
                setup
                    .execute(format!("SELECT extra_renamed FROM {dest}"))
                    .unwrap()
            )
            .unwrap()
            .error
            .is_some()
        );
        h.click(cx, "database-objects-page");
        let copy_row = row(cx, &copy);
        choose_tree_menu(&h, cx, copy_row, "重命名表");
        cx.update_window(h.window.into(), |_, w, cx| w.input(&name, cx))
            .unwrap();
        press(&h, cx, "enter");
        h.update(cx, |v, w, _| {
            assert!(v.status_error);
            assert!(w.find("database-table-rename-input").visible());
            assert_eq!(v.database.connections[0].browse.tables[0].object.name, copy);
        });
        enter_name(&h, cx, "database-table-rename-input", &renamed);
        press(&h, cx, "enter");
        h.update(cx, |v, _, _| {
            assert!(!v.status_error, "{}", v.status);
            assert_eq!(
                v.database.connections[0].browse.tables[0].object.name,
                renamed
            );
        });
        let id = tree(cx, &renamed);
        choose_tree_menu(&h, cx, id.clone(), "清空表");
        assert!(h.confirmation(cx).unwrap().1.contains(&renamed));
        h.answer_confirmation(cx, "取消");
        h.settle(cx);
        let dest = qualified(&renamed);
        assert_eq!(
            sql(format!("SELECT COUNT(*) FROM {dest}")).results[0].rows[0][0].text(),
            "3"
        );
        choose_tree_menu(&h, cx, id, "清空表");
        h.answer_confirmation(cx, "清空表");
        h.settle(cx);
        assert_eq!(
            sql(format!("SELECT COUNT(*) FROM {dest}")).results[0].rows[0][0].text(),
            "0"
        );
        let drop_row = row(cx, &renamed);
        choose_tree_menu(&h, cx, drop_row, "删除表");
        let menu_prompt = h.confirmation(cx).unwrap();
        assert!(menu_prompt.1.contains(&table(&renamed).label()));
        h.answer_confirmation(cx, "取消");
        h.settle(cx);
        let original_tree = tree(cx, &name);
        h.click(cx, original_tree);
        press(&h, cx, "delete");
        assert!(
            h.confirmation(cx)
                .unwrap()
                .1
                .contains(&table(&name).label())
        );
        h.answer_confirmation(cx, "取消");
        h.settle(cx);
        assert_eq!(
            sql(format!("SELECT COUNT(*) FROM {original}")).results[0].rows[0][0].text(),
            "2"
        );
        h.click(cx, drop_row);
        press(&h, cx, "delete");
        assert_eq!(h.confirmation(cx).unwrap().1, menu_prompt.1);
        h.answer_confirmation(cx, "删除表");
        h.settle(cx);
        h.update(cx, |v, _, _| {
            let browse = &v.database.connections[0].browse;
            assert!(browse.tables.is_empty());
            assert!(Node::find(&browse.nodes, &Object::Table(table(&renamed))).is_none());
        });
        assert_eq!(
            sql(format!("SELECT COUNT(*) FROM {original}")).results[0].rows[0][0].text(),
            "2"
        );
        sql(format!("INSERT INTO {original}(n) VALUES(15)"));
        assert_eq!(
            sql(format!("SELECT MAX(id) FROM {original}")).results[0].rows[0][0].text(),
            "3"
        );
        sql(format!("DROP TABLE {original}"));
    }
}
