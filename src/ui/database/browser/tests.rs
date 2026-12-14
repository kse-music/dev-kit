use super::super::test_support::{choose_connection_menu, choose_tree_menu, save_named_query};
use super::super::{
    ConnectionConfig, ConnectionProfile, ConnectionType, DatabaseConnection, ServerConfig, SqlDraft,
};
use super::test_support::*;
use crate::ui::database::test_support::{nosql_crud_server, nosql_server};
use crate::ui::test_support::Harness;
use gpui_kit::{AppContext, SharedString, TestAppContext, test::TestWindowExt};

#[gpui_kit::test]
fn empty_database_has_only_the_blank_tree_menu_in_both_themes(cx: &mut TestAppContext) {
    use gpui_kit::{px, size};
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    h.click(cx, ("module", 1usize));
    for dark in [true, false] {
        h.update(cx, |view, window, cx| {
            if view.workspace.dark != dark {
                view.theme(&super::super::super::SwitchTheme, window, cx);
            }
            assert!(view.database.connections.is_empty());
            assert!(view.database.groups.is_empty());
        });
        h.settle(cx);
        cx.update_window(h.window.into(), |_, window, cx| {
            for removed in [
                "database-new",
                "database-new-group",
                "database-ungrouped",
                "database-create-first",
                "database-refresh-tree",
            ] {
                assert!(window.try_find(removed).is_none(), "{removed}");
            }
            window.right_click("database-tree-blank", cx);
        })
        .unwrap();
        h.settle(cx);
        cx.update_window(h.window.into(), |_, window, cx| {
            let menu = window.within("popup-menu");
            for label in ["新建连接…", "新建组", "刷新"] {
                assert!(menu.find_by_label(label).visible());
            }
            for label in ["删除组", "重命名"] {
                assert!(menu.try_find_by_label(label).is_none());
            }
            let bounds = window.find("popup-menu").bounds();
            assert!(bounds.left() >= px(0.) && bounds.right() <= px(1050.));
            assert!(bounds.top() >= px(0.) && bounds.bottom() <= px(700.));
            window.press("escape", cx);
        })
        .unwrap();
        h.settle(cx);
        h.update(cx, |view, _, _| assert!(!view.database.form_open()));
    }
}

#[gpui_kit::test]
fn context_connections_use_the_clicked_folder_and_refresh_preserves_drafts(
    cx: &mut TestAppContext,
) {
    let server = nosql_crud_server::EsFixture::new();
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建组");
    name_group(&h, cx, "开发");
    cx.update_window(h.window.into(), |_, window, cx| {
        window.right_click("database-group-header-0", cx);
    })
    .unwrap();
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, cx| {
        let menu = window.within("popup-menu");
        let mut previous = None;
        for label in ["新建连接…", "新建组", "删除组", "重命名", "刷新"] {
            let item = menu.find_by_label(label);
            assert!(item.visible());
            let y = item.bounds().top();
            assert!(previous.is_none_or(|previous| y > previous));
            previous = Some(y);
        }
        window.press("escape", cx);
    })
    .unwrap();
    h.settle(cx);
    choose_tree_menu(&h, cx, "database-group-header-0", "新建组");
    name_group(&h, cx, "测试");
    for (trigger, expected_group) in [
        ("database-group-header-0", true),
        ("database-tree-blank", false),
    ] {
        // The selected folder deliberately differs from the menu destination.
        h.update(cx, |view, _, cx| {
            view.database.selected_group = Some(view.database.groups[1].id.clone());
            view.database.groups[0].collapsed = true;
            cx.notify();
        });
        choose_tree_menu(&h, cx, trigger, "新建连接…");
        h.click(
            cx,
            (
                "database-form-driver",
                ConnectionType::Elasticsearch as usize,
            ),
        );
        h.update(cx, |view, window, cx| {
            let form = view.database.form.as_ref().unwrap();
            form.name
                .update(cx, |state, cx| state.set_value(trigger, window, cx));
            form.port.update(cx, |state, cx| {
                state.set_value(server.server.port.to_string(), window, cx)
            });
        });
        let previous = h.update(cx, |view, _, _| view.database.active.clone());
        h.click(cx, "database-form-save");
        let index = h.update(cx, |view, _, _| {
            assert_eq!(view.database.active, previous);
            assert!(view.database.groups[0].collapsed);
            let connection = view.database.connections.last().unwrap();
            assert!(!connection.main.connected && connection.main.session.is_none());
            assert_eq!(connection.generation, 0);
            view.database.connections.len() - 1
        });
        if expected_group {
            double_click(&h, cx, trigger);
        }
        cx.update_window(h.window.into(), |_, window, _| {
            assert!(
                window
                    .try_find(("database-expand-connection", index))
                    .is_none()
            );
        })
        .unwrap();
        choose_connection_menu(&h, cx, index, "打开连接");
        h.update(cx, |view, _, _| {
            let connection = view.database.connections.last().unwrap();
            assert!(connection.main.connected, "{}", connection.main.message);
            assert!(
                connection.browse.catalog.error.is_none(),
                "{:?}",
                connection.browse.catalog.error
            );
            let group = expected_group.then(|| view.database.groups[0].id.as_str());
            assert_eq!(connection.profile.group.as_deref(), group);
        });
    }
    add_connection(&h, cx, "offline");
    h.update(cx, |view, window, cx| {
        let id = view.database.connections[1].profile.id.clone();
        view.database.active = Some(id.clone());
        view.database_actions().open_database_table(
            id,
            super::TableRef {
                database: "indices".into(),
                schema: None,
                name: "items".into(),
            },
            window,
            cx,
        );
    });
    h.settle(cx);
    let token = h.update(cx, |view, _, cx| {
        view.database_actions().stage_database_row_delete(0, cx);
        for connection in &mut view.database.connections[..2] {
            connection.browse.catalog.nodes.clear();
        }
        cx.notify();
        let table = &view.database.connections[1].browse.tabs.tables[0];
        assert!(table.pending());
        table.token
    });
    choose_tree_menu(&h, cx, "database-group-header-0", "刷新");
    h.update(cx, |view, _, _| {
        assert_eq!(view.database.connections[0].browse.catalog.nodes.len(), 2);
        assert!(view.database.connections[1].browse.catalog.nodes.is_empty());
    });
    h.update(cx, |view, _, _| {
        view.database.connections[0].browse.catalog.nodes.clear()
    });
    h.click(cx, "database-group-header-0");
    press(&h, cx, "f5");
    h.update(cx, |view, _, _| {
        assert_eq!(view.database.connections[0].browse.catalog.nodes.len(), 2);
        assert!(view.database.connections[1].browse.catalog.nodes.is_empty());
    });
    choose_tree_menu(&h, cx, "database-tree-blank", "刷新");
    h.update(cx, |view, _, cx| {
        assert_eq!(view.database.connections[1].browse.catalog.nodes.len(), 2);
        let table = &view.database.connections[1].browse.tabs.tables[0];
        assert_eq!(table.token, token);
        assert!(table.pending());
        assert_eq!(table.grid.read(cx).delegate().data.rows.len(), 1);
        assert!(!view.database.connections[2].main.connected);
        assert!(view.database.connections[2].main.session.is_none());
    });
    assert_eq!(server.documents.lock().unwrap().len(), 1);
    // Staged edits protect this connection even when its menu is opened on a table page.
    cx.update_window(h.window.into(), |_, window, cx| {
        window.right_click(("database-connection", 1usize), cx);
    })
    .unwrap();
    h.settle(cx);
    for label in ["关闭连接", "编辑连接", "删除连接"] {
        cx.update_window(h.window.into(), |_, window, cx| {
            let mut menu = window.within("popup-menu");
            assert!(menu.try_find_by_label("新建组").is_none());
            let id = menu.find_by_label(label).path().last().unwrap().clone();
            menu.click(id, cx);
        })
        .unwrap();
        h.settle(cx);
        h.update(cx, |view, _, _| {
            assert!(view.database.form.is_none());
            assert!(view.database.connections[1].main.connected);
            assert!(view.database.connections[1].browse.tabs.tables[0].pending());
        });
    }
    cx.update_window(h.window.into(), |_, window, cx| {
        assert!(window.find("popup-menu").visible());
        window.press("escape", cx);
    })
    .unwrap();
    h.settle(cx);
    // Move the live session with its staged row, then delete only its local profile.
    cx.update_window(h.window.into(), |_, window, cx| {
        window.drag_to(
            ("database-connection", 1usize),
            "database-group-header-1",
            cx,
        );
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |view, _, _| {
        let connection = &view.database.connections[1];
        assert_eq!(
            connection.profile.group.as_ref(),
            Some(&view.database.groups[1].id)
        );
        assert!(connection.main.connected);
        assert_eq!(connection.browse.tabs.tables[0].token, token);
        assert!(connection.browse.tabs.tables[0].pending());
    });
    choose_tree_menu(&h, cx, "database-group-header-1", "删除组");
    assert!(h.confirmation(cx).unwrap().1.contains("未提交"));
    h.answer_confirmation(cx, "删除分组");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert_eq!(view.database.connections.len(), 2);
        assert!(view.database.connections[0].main.connected);
        assert_eq!(view.database.connections[1].profile.id, "offline");
    });
    assert_eq!(server.documents.lock().unwrap().len(), 1);
}

#[gpui_kit::test]
fn dameng_schema_arrow_only_appears_after_opening(cx: &mut TestAppContext) {
    use super::{Module, Node, Object};

    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let (row, arrow) = h.update(cx, |view, window, cx| {
        let mut connection = DatabaseConnection::new(
            ConnectionProfile {
                id: "dm".into(),
                name: "DM".into(),
                config: ConnectionConfig::Dameng {
                    show_system_objects: false,
                    server: ServerConfig {
                        host: "localhost".into(),
                        port: 5236,
                        user: "fixture".into(),
                        database: String::new(),
                        tls: false,
                    },
                },
                command: String::new(),
                group: None,
            },
            window,
            cx,
        );
        let schema = Node::new(Object::Database("APP".into()));
        let row = schema.element_id();
        let arrow = SharedString::from(format!("database-disclosure-{}", schema.id));
        connection.main.connected = true;
        connection.browse.catalog.expanded = true;
        connection.browse.catalog.nodes.push(schema);
        view.database.connections.push(connection);
        (row, arrow)
    });
    h.click(cx, ("module", Module::Database as usize));
    h.update(cx, |_, window, _| {
        assert!(window.find(row.clone()).visible());
        assert!(window.try_find(arrow.clone()).is_none());
    });
    double_click(&h, cx, row.clone());
    let tables = h.update(cx, |view, window, cx| {
        let connection = &mut view.database.connections[0];
        let children = connection.sql_sections("APP", Vec::new());
        let tables = children[0].element_id();
        let schema = &mut connection.browse.catalog.nodes[0];
        assert!(schema.expanded);
        assert!(window.try_find(arrow.clone()).is_none());
        schema.loaded = true;
        schema.children = children;
        cx.notify();
        tables
    });
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert!(window.find(tables.clone()).visible())
    });
    h.click(cx, arrow.clone());
    h.update(cx, |_, window, _| {
        assert!(window.find(arrow.clone()).visible());
        assert!(window.try_find(tables).is_none());
    });
    choose_tree_menu(&h, cx, row, "关闭模式");
    h.update(cx, |_, window, _| assert!(window.try_find(arrow).is_none()));
}

#[gpui_kit::test]
fn dameng_oracle_system_objects_toggle_independently(cx: &mut TestAppContext) {
    check_system_objects_toggle(cx, [("dameng", 5236), ("oracle", 1521)]);
}

#[gpui_kit::test]
fn mysql_postgres_system_objects_toggle_independently(cx: &mut TestAppContext) {
    check_system_objects_toggle(cx, [("mysql", 3306), ("postgres", 5432)]);
}

#[gpui_kit::test]
fn mariadb_kingbase_system_objects_toggle_independently(cx: &mut TestAppContext) {
    check_system_objects_toggle(cx, [("mariadb", 3306), ("kingbase", 54321)]);
}

fn check_system_objects_toggle(cx: &mut TestAppContext, drivers: [(&str, u16); 2]) {
    use super::{Node, Object};
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    h.click(cx, ("module", 1usize));
    let rows = h.update(cx, |v, w, cx| {
        let mut rows = Vec::new();
        for (driver, port) in drivers {
            let flat = matches!(driver, "mysql" | "mariadb" | "dameng");
            let config: ConnectionConfig = serde_json::from_value(serde_json::json!({
                "driver": driver, "settings": {"host": "localhost", "port": port,
                    "user": "fixture", "database": "service", "tls": false, "show_system_objects": false}
            }))
            .unwrap();
            let mut c = DatabaseConnection::new(
                ConnectionProfile {
                    id: driver.into(),
                    name: driver.into(),
                    group: None,
                    command: String::new(),
                    config,
                },
                w,
                cx,
            );
            c.main.connected = true;
            c.browse.catalog.expanded = true;
            let mut service = Node::new(Object::Database("service".into()));
            service.loaded = true;
            service.expanded = true;
            for (name, system) in [("SYS_APP", false), ("SYS", true)] {
                let mut n = Node::new(if flat {
                    Object::Database(name.into())
                } else {
                    Object::Schema {
                        database: "service".into(),
                        name: name.into(),
                    }
                });
                n.system = system;
                rows.push(n.element_id());
                if flat {
                    c.browse.catalog.nodes.push(n);
                } else {
                    service.children.push(n);
                }
            }
            if !flat {
                c.browse.catalog.nodes.push(service);
            }
            v.database.connections.push(c);
        }
        rows
    });
    h.settle(cx);
    for (toggle, first, second) in [
        (None, false, false),
        (Some(0), true, false),
        (Some(1), true, true),
        (Some(0), false, true),
    ] {
        if let Some(index) = toggle {
            choose_connection_menu(&h, cx, index, "显示系统对象");
        }
        h.update(cx, |_, w, _| {
            for (row, visible) in rows.iter().zip([true, first, true, second]) {
                assert_eq!(w.try_find(row.clone()).is_some(), visible);
            }
        });
    }
    h.reopen(cx).update(cx, |v, _, _| {
        assert!(!v.database.connections[0].shows_system_objects());
        assert!(v.database.connections[1].shows_system_objects());
    });
}

#[gpui_kit::test]
fn sql_server_system_objects_toggle_preserves_custom_schemas_and_preference(
    cx: &mut TestAppContext,
) {
    use super::{Node, Object};
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let icons = std::rc::Rc::new(std::cell::RefCell::new(std::collections::HashSet::new()));
    cx.update(|cx| {
        let icons = icons.clone();
        gpui_kit::component::set_icon_resolver(cx, move |path, _| {
            icons.borrow_mut().insert(path.to_owned());
            None
        });
    });
    h.click(cx, ("module", 1usize));
    let (database_row, schema_rows) = h.update(cx, |v, w, cx| {
        let config: ConnectionConfig = serde_json::from_value(serde_json::json!({
            "driver": "sql-server", "settings": {"server": {
                "host": "localhost", "port": 1433, "user": "fixture", "database": "", "tls": false
            }, "show_system_objects": false, "trust_server_certificate": false}
        }))
        .unwrap();
        for id in ["first", "second"] {
            let mut c = DatabaseConnection::new(
                ConnectionProfile {
                    id: id.into(),
                    name: id.into(),
                    group: None,
                    command: String::new(),
                    config: config.clone(),
                },
                w,
                cx,
            );
            c.main.connected = true;
            c.browse.catalog.expanded = true;
            let mut db = Node::new(Object::Database("master_data".into()));
            db.loaded = true;
            db.expanded = true;
            for (name, system) in [
                ("dbo", false),
                ("db_custom", false),
                ("sys_archive", false),
                ("sys", true),
                ("db_owner", true),
            ] {
                let mut n = Node::new(Object::Schema {
                    database: "master_data".into(),
                    name: name.into(),
                });
                n.system = system;
                db.children.push(n);
            }
            c.browse.catalog.nodes.push(db);
            v.database.connections.push(c);
        }
        let db = &v.database.connections[0].browse.catalog.nodes[0];
        (
            db.element_id(),
            db.children.iter().map(Node::element_id).collect::<Vec<_>>(),
        )
    });
    h.settle(cx);
    for show in [false, true, false] {
        h.click(cx, database_row.clone());
        h.update(cx, |v, w, _| {
            assert_eq!(v.database.connections[0].shows_system_objects(), show);
            assert!(!v.database.connections[1].shows_system_objects());
            for (i, id) in schema_rows.iter().enumerate() {
                assert_eq!(w.try_find(id.clone()).is_some(), i < 3 || show);
                assert_eq!(
                    w.try_find(("database-object-list-row", i)).is_some(),
                    i < 3 || show
                );
            }
        });
        icons.borrow_mut().clear();
        cx.update_window(h.window.into(), |_, w, cx| {
            w.right_click(("database-connection", 0usize), cx)
        })
        .unwrap();
        h.settle(cx);
        cx.update_window(h.window.into(), |_, w, cx| {
            let mut menu = w.within("popup-menu");
            let toggle = menu.find_by_label("显示系统对象");
            assert_eq!(toggle.checked().unwrap_or(false), show);
            let eye = if show {
                "icons/eye.svg"
            } else {
                "icons/eye-off.svg"
            };
            assert!(icons.borrow().contains(eye), "missing {eye}");
            assert_eq!(icons.borrow().contains("icons/check.svg"), show);
            menu.click(toggle.path().last().unwrap().clone(), cx);
        })
        .unwrap();
        h.settle(cx);
    }
    let reopened = h.reopen(cx);
    reopened.update(cx, |v, _, _| {
        assert!(v.database.connections[0].shows_system_objects());
        assert!(!v.database.connections[1].shows_system_objects());
    });
}

#[gpui_kit::test]
#[ignore = "requires a disposable SQL Server instance configured via DEVKIT_TEST_SQLSERVER_*"]
fn sql_server_schema_folders_open_functions_and_save_scoped_queries(cx: &mut TestAppContext) {
    use super::{Node, Object, Section, TableMode};
    use crate::ui::database::DatabaseState;
    use devkit::database::SavedDatabase;
    use gpui_kit::test::TestQueryExt;
    let setting = |key| std::env::var(format!("DEVKIT_TEST_SQLSERVER_{key}")).unwrap();
    let flag = |key| {
        std::env::var(format!("DEVKIT_TEST_SQLSERVER_{key}"))
            .is_ok_and(|v| v.parse::<bool>().unwrap())
    };
    let db = setting("DATABASE");
    let id = "sql-server-test";
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    h.update(cx, |v, w, cx| {
        let profile = ConnectionProfile {
            id: id.into(),
            name: "SQL Server".into(),
            group: None,
            command: String::new(),
            config: ConnectionConfig::SqlServer {
                show_system_objects: false,
                server: ServerConfig {
                    host: setting("HOST"),
                    port: setting("PORT").parse().unwrap(),
                    user: setting("USER"),
                    database: db.clone(),
                    tls: flag("TLS"),
                },
                trust_server_certificate: flag("TRUST_SERVER_CERTIFICATE"),
            },
        };
        let scoped_query = SqlDraft {
            id: 0,
            schema: Some("dbo".into()),
            database: db.clone(),
            name: Some("同名查询".into()),
            command: "SELECT 1".into(),
            ..Default::default()
        };
        let mut saved = SavedDatabase::default();
        saved.connections.push(profile);
        saved.queries.insert(id.into(), vec![scoped_query]);
        v.database = DatabaseState::new(saved, w, cx);
        v.database.connections[0].password = setting("PASSWORD");
        cx.notify();
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let system_rows = h.update(cx, |v, w, _| {
        let c = &v.database.connections[0];
        ["master", "model", "msdb", "tempdb"].map(|name| {
            let node = Node::find(&c.browse.catalog.nodes, &Object::Database(name.into())).unwrap();
            assert!(node.system, "{name}");
            let row = node.element_id();
            assert!(w.try_find(row.clone()).is_none(), "{name}");
            row
        })
    });
    choose_connection_menu(&h, cx, 0, "显示系统对象");
    h.update(cx, |_, w, _| {
        for row in &system_rows {
            assert!(w.find(row.clone()).visible());
        }
    });
    let select = |cx: &mut TestAppContext, object| {
        h.update(cx, |v, w, cx| {
            v.database_actions()
                .select_database_object(id.into(), object, true, w, cx)
        });
        h.settle(cx);
    };
    let database = Object::Database(db.clone());
    select(cx, database.clone());
    h.update(cx, |v, _, _| {
        let db_node =
            Node::find(&v.database.connections[0].browse.catalog.nodes, &database).unwrap();
        assert!(
            db_node.loaded
                && db_node
                    .children
                    .iter()
                    .all(|n| matches!(n.object, Object::Schema { .. }))
        );
        for name in [
            "dbo",
            "guest",
            "sys",
            "INFORMATION_SCHEMA",
            "db_owner",
            "db_accessadmin",
            "db_backupoperator",
            "db_datareader",
            "db_datawriter",
            "db_ddladmin",
            "db_denydatareader",
            "db_denydatawriter",
            "db_securityadmin",
        ] {
            let node = db_node
                .children
                .iter()
                .find(|n| n.object.name() == name)
                .unwrap();
            assert_eq!(node.system, name != "dbo", "{name}");
        }
    });
    let folder = |schema: &str, section| Object::PgFolder {
        database: db.clone(),
        schema: schema.into(),
        section,
    };
    for schema in ["dbo", "sys"] {
        let object = Object::Schema {
            database: db.clone(),
            name: schema.into(),
        };
        select(cx, object.clone());
        h.update(cx, |v, _, _| {
            let c = &v.database.connections[0];
            let node = Node::find(&c.browse.catalog.nodes, &object).unwrap();
            assert_eq!(
                node.children
                    .iter()
                    .map(|n| n.object.name())
                    .collect::<Vec<_>>(),
                ["表", "视图", "函数", "查询"]
            );
            let queries = Node::find(&node.children, &folder(schema, Section::Queries)).unwrap();
            assert_eq!(queries.children.len(), usize::from(schema == "dbo"));
        });
    }
    select(cx, folder("sys", Section::Functions));
    h.update(cx, |v, w, cx| {
        let c = &mut v.database.connections[0];
        let function = c
            .browse
            .catalog
            .listed_nodes()
            .iter()
            .find(|n| n.object.name() == "fn_varbintohexstr")
            .expect("missing system function")
            .object
            .clone();
        c.browse.catalog.list_selection = Some(function);
        v.database_actions()
            .open_list_selection(TableMode::Data, w, cx);
    });
    h.settle(cx);
    h.update(cx, |_, w, _| {
        assert!(w.find("pg-function-definition").visible())
    });
    press(&h, cx, "escape");
    select(cx, folder("sys", Section::Queries));
    h.click(cx, "object-new-query");
    let sql = "SELECT 42, @@SPID";
    h.update(cx, |v, w, cx| {
        let tab = &v.database.connections[0].query_tabs[&1];
        assert!(tab.connected, "{}", tab.message);
        tab.editor.update(cx, |e, cx| e.set_value(sql, w, cx));
    });
    h.click(cx, "database-execute");
    let spid = h.update(cx, |v, _, _| {
        let row = &v.database.connections[0].query_tabs[&1].execution.results[0].rows[0];
        assert_eq!(row[0].text(), "42");
        row[1].text().to_owned()
    });
    save_named_query(&h, cx, "同名查询");
    h.update(cx, |v, _, _| {
        let saved = v.database.snapshot();
        let records = &saved.queries[id];
        assert!(
            records
                .iter()
                .any(|q| q.schema.as_deref() == Some("dbo") && q.command == "SELECT 1")
        );
        assert!(records.iter().any(|q| q.schema.as_deref() == Some("sys")
            && q.command == sql
            && q.name.as_deref() == Some("同名查询")));
    });

    let choose_schema = |cx: &mut TestAppContext, name: &str| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !h.update(cx, |_, w, _| {
            w.try_find_by_label("选择模式")
                .is_some_and(|item| item.disabled() != Some(true))
        }) {
            assert!(
                std::time::Instant::now() < deadline,
                "schema picker did not become ready"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
            h.settle(cx);
        }
        cx.update_window(h.window.into(), |_, w, cx| {
            w.within("query-schema-picker").click("input", cx)
        })
        .unwrap();
        h.settle(cx);
        cx.update_window(h.window.into(), |_, w, cx| w.input(name, cx))
            .unwrap();
        h.settle(cx);
        press(&h, cx, "enter");
    };
    choose_schema(cx, "guest");
    h.update(cx, |v, _, cx| {
        let c = &v.database.connections[0];
        assert_eq!(c.queries.current[&1].schema.as_deref(), Some("guest"));
        assert!(c.query_is_dirty(1, cx));
        assert_eq!(c.queries.saved[&1].schema.as_deref(), Some("sys"));
        let pane = &c.query_tabs[&1];
        assert_eq!(pane.editor.read(cx).value().as_ref(), sql);
        assert_eq!(pane.execution.results[0].rows[0][1].text(), spid);
    });
    h.click(cx, "database-execute");
    h.click(cx, "query-save");
    h.update(cx, |v, _, cx| {
        let c = &v.database.connections[0];
        assert_eq!(
            c.query_tabs[&1].execution.results[0].rows[0][1].text(),
            spid
        );
        assert!(!c.query_is_dirty(1, cx));
        let saved = v.database.snapshot();
        assert!(
            saved.queries[id]
                .iter()
                .any(|q| q.id == 1 && q.schema.as_deref() == Some("guest") && q.command == sql)
        );
        assert!(
            Node::find(&c.browse.catalog.nodes, &folder("sys", Section::Queries))
                .unwrap()
                .children
                .is_empty()
        );
    });
    select(
        cx,
        Object::Schema {
            database: db.clone(),
            name: "guest".into(),
        },
    );
    h.update(cx, |v, _, _| {
        let c = &v.database.connections[0];
        let folder =
            Node::find(&c.browse.catalog.nodes, &folder("guest", Section::Queries)).unwrap();
        assert_eq!(folder.children[0].object.name(), "同名查询");
    });

    // Switching databases must also list schemas when the target tree node is closed.
    let other = if db == "tempdb" { "master" } else { "tempdb" };
    h.update(cx, |v, w, cx| {
        v.database_actions().open_sql_query(0, 1, w, cx)
    });
    h.settle(cx);
    cx.update_window(h.window.into(), |_, w, cx| {
        w.within("query-database-picker").click("input", cx)
    })
    .unwrap();
    h.settle(cx);
    cx.update_window(h.window.into(), |_, w, cx| w.input(other, cx))
        .unwrap();
    h.settle(cx);
    press(&h, cx, "enter");
    h.answer_confirmation(cx, "切换数据库");
    h.settle(cx);
    choose_schema(cx, "INFORMATION_SCHEMA");
    h.update(cx, |v, _, _| {
        let c = &v.database.connections[0];
        assert_eq!(c.queries.current[&1].database, other);
        assert_eq!(
            c.queries.current[&1].schema.as_deref(),
            Some("INFORMATION_SCHEMA")
        );
        assert!(
            !Node::find(&c.browse.catalog.nodes, &Object::Database(other.into()))
                .unwrap()
                .loaded
        );
        assert_eq!(c.queries.saved[&1].schema.as_deref(), Some("guest"));
    });
    choose_connection_menu(&h, cx, 0, "显示系统对象");
    h.update(cx, |v, w, cx| {
        let c = &v.database.connections[0];
        assert!(matches!(
            c.browse.tabs.page,
            super::DatabasePage::Query(Some(1))
        ));
        assert_eq!(c.queries.current[&1].database, other);
        assert_eq!(
            c.queries.current[&1].schema.as_deref(),
            Some("INFORMATION_SCHEMA")
        );
        assert_eq!(c.query_tabs[&1].editor.read(cx).value().as_ref(), sql);
        assert_eq!(
            w.find_by_label("选择模式").value(),
            Some("INFORMATION_SCHEMA")
        );
        for row in &system_rows {
            assert!(w.try_find(row.clone()).is_none());
        }
    });
    h.click(cx, "database-execute");
    h.update(cx, |v, _, _| {
        assert_eq!(
            v.database.connections[0].query_tabs[&1].execution.results[0].rows[0][0].text(),
            "42"
        )
    });
}

#[gpui_kit::test]
#[ignore = "requires a disposable Oracle service configured via DEVKIT_TEST_ORACLE_*"]
fn oracle_schema_folders_queries_and_session(cx: &mut TestAppContext) {
    use super::{Node, Object, Section};
    use gpui_kit::test::TestQueryExt;
    let var = |key| std::env::var(format!("DEVKIT_TEST_ORACLE_{key}")).unwrap();
    let database = var("DATABASE");
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    h.update(cx, |wb, w, cx| {
        let mut c = DatabaseConnection::new(
            ConnectionProfile {
                id: "oracle".into(),
                name: "Oracle".into(),
                group: None,
                command: String::new(),
                config: ConnectionConfig::Oracle {
                    server: ServerConfig {
                        host: var("HOST"),
                        port: var("PORT").parse().unwrap(),
                        user: var("USER"),
                        database: database.clone(),
                        tls: std::env::var("DEVKIT_TEST_ORACLE_TLS").is_ok_and(|v| v == "true"),
                    },
                    show_system_objects: true,
                },
            },
            w,
            cx,
        );
        let scoped_query = SqlDraft {
            id: 4,
            schema: Some(var("USER").to_uppercase()),
            database: database.clone(),
            name: Some("服务查询".into()),
            command: "SELECT 1 FROM DUAL".into(),
            ..Default::default()
        };
        c.password = var("PASSWORD");
        c.queries.current.insert(4, scoped_query.clone());
        c.queries.saved.insert(4, scoped_query);
        wb.database.connections.push(c);
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let select = |cx: &mut TestAppContext, object| {
        h.update(cx, |wb, w, cx| {
            wb.database_actions()
                .select_database_object("oracle".into(), object, true, w, cx)
        });
        h.settle(cx);
    };
    let db = Object::Database(database.clone());
    let schema = h.update(cx, |wb, _, _| {
        let c = &wb.database.connections[0];
        assert!(
            c.main.connected && c.browse.catalog.error.is_none(),
            "{} {:?}",
            c.main.message,
            c.browse.catalog.error
        );
        assert_eq!(c.browse.catalog.nodes.len(), 1);
        c.queries.saved[&4].schema.clone().unwrap()
    });
    select(cx, db.clone());
    let owner = Object::Schema {
        database: database.clone(),
        name: schema.clone(),
    };
    select(cx, owner.clone());
    let folder = |section| Object::PgFolder {
        database: database.clone(),
        schema: schema.clone(),
        section,
    };
    h.update(cx, |wb, _, _| {
        let nodes = &wb.database.connections[0].browse.catalog.nodes;
        assert!(
            Node::find(nodes, &db)
                .unwrap()
                .children
                .iter()
                .all(|n| matches!(n.object, Object::Schema { .. }))
        );
        let parent = Node::find(nodes, &owner).unwrap();
        assert!(parent.error.is_none(), "{:?}", parent.error);
        assert_eq!(
            parent
                .children
                .iter()
                .map(|n| n.object.name())
                .collect::<Vec<_>>(),
            ["表", "视图", "物化视图", "函数", "查询"]
        );
        assert_eq!(
            Node::find(nodes, &folder(Section::Queries))
                .unwrap()
                .children[0]
                .object
                .name(),
            "服务查询"
        );
    });
    for sec in [
        Section::Views,
        Section::MaterializedViews,
        Section::Functions,
    ] {
        let f = folder(sec);
        select(cx, f.clone());
        h.update(cx, |wb, _, _| {
            let n = Node::find(&wb.database.connections[0].browse.catalog.nodes, &f).unwrap();
            assert!(n.loaded && n.error.is_none(), "{:?}", n.error);
        });
    }
    select(cx, folder(Section::Queries));
    h.click(cx, "object-new-query");
    h.update(cx, |wb, w, cx| {
        let c = &wb.database.connections[0];
        let p = &c.query_tabs[&0];
        assert!(p.connected, "{}", p.message);
        assert_eq!(w.find_by_label("选择模式").value(), Some(schema.as_str()));
        p.editor.update(cx, |e, cx| {
            e.set_value(
                "SELECT SYS_CONTEXT('USERENV','CURRENT_SCHEMA') FROM DUAL",
                w,
                cx,
            )
        });
    });
    h.click(cx, "database-explain");
    h.update(cx, |wb, w, cx| {
        let pane = &wb.database.connections[0].query_tabs[&0];
        assert!(pane.execution.error.is_none(), "{}", pane.message);
        assert_eq!(w.find(("database-result", 0usize)).label(), Some("解释 1"));
        assert!(w.find("database-plan-document").visible());
        let plan = pane.query_report.as_ref().unwrap().plan.as_ref().unwrap();
        let text = plan.document.as_ref().unwrap().read(cx).value();
        assert!(text.contains("SELECT STATEMENT"));
    });
    h.click(cx, "database-explain-grid");
    h.update(cx, |wb, w, cx| {
        assert!(w.find("database-query-grid").visible());
        let pane = &wb.database.connections[0].query_tabs[&0];
        let grid = &pane.grid.read(cx).delegate().data;
        assert_eq!(grid.columns, ["PLAN_TABLE_OUTPUT"]);
        assert!(grid.rows == pane.execution.results[0].rows);
    });
    h.click(cx, "database-execute");
    h.update(cx, |wb, _, _| {
        assert_eq!(
            wb.database.connections[0].query_tabs[&0].execution.results[0].rows[0][0].text(),
            schema
        )
    });
    h.click(cx, "query-toggle-chat2db");
    h.update(cx, |wb, _, _| {
        assert!(wb.database.connections[0].query_tabs[&0].chat2db.is_some())
    });
    let other_name = h.update(cx, |wb, _, _| {
        let nodes = &wb.database.connections[0].browse.catalog.nodes;
        Node::find(nodes, &db)
            .unwrap()
            .children
            .iter()
            .map(|n| n.object.name())
            .filter(|n| *n != schema)
            .max_by_key(|n| n.len())
            .unwrap()
            .to_owned()
    });
    let other = other_name.as_str();
    cx.update_window(h.window.into(), |_, w, cx| {
        w.within("query-schema-picker").click("input", cx)
    })
    .unwrap();
    h.settle(cx);
    cx.update_window(h.window.into(), |_, w, cx| w.input(other, cx))
        .unwrap();
    h.settle(cx);
    press(&h, cx, "enter");
    h.settle(cx);
    h.update(cx, |wb, _, _| {
        let c = &wb.database.connections[0];
        assert_eq!(c.queries.current[&0].schema.as_deref(), Some(other));
        assert_eq!(
            c.query_tabs[&0].execution.results[0].rows[0][0].text(),
            schema
        );
    });
    h.click(cx, "database-execute");
    h.update(cx, |wb, _, _| {
        assert_eq!(
            wb.database.connections[0].query_tabs[&0].execution.results[0].rows[0][0].text(),
            other
        )
    });
    save_named_query(&h, cx, "模式查询");
    let reopened = h.reopen(cx);
    reopened.update(cx, |wb, _, _| {
        let saved = &wb.database.connections[0].queries.saved;
        assert_eq!(saved[&0].schema.as_deref(), Some(other));
        assert_eq!(saved[&4].command, "SELECT 1 FROM DUAL");
    });
}

#[gpui_kit::test]
#[ignore = "requires a disposable DM8 instance with read access to the SYS catalog"]
fn dameng_opens_schemas_and_browses_catalog_rows(cx: &mut TestAppContext) {
    use super::{Node, Object, Section};
    use devkit::database::catalog::TABLE_PAGE_SIZE;
    let setting = |key| std::env::var(format!("DEVKIT_TEST_DAMENG_{key}")).unwrap();
    let initial_schema = std::env::var("DEVKIT_TEST_DAMENG_SCHEMA").unwrap_or_default();
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    h.update(cx, |view, window, cx| {
        let profile = ConnectionProfile {
            id: "dm-test".into(),
            name: "DM8".into(),
            group: None,
            command: String::new(),
            config: ConnectionConfig::Dameng {
                show_system_objects: false,
                server: ServerConfig {
                    host: setting("HOST"),
                    port: setting("PORT").parse().unwrap(),
                    user: setting("USER"),
                    database: initial_schema.clone(),
                    tls: std::env::var("DEVKIT_TEST_DAMENG_TLS")
                        .is_ok_and(|v| v.parse::<bool>().unwrap()),
                },
            },
        };
        let mut connection = DatabaseConnection::new(profile, window, cx);
        let scoped_query = SqlDraft {
            id: 90,
            database: "SYS".into(),
            name: Some("已保存的 SQL".into()),
            command: "SELECT 1 FROM DUAL".into(),
            ..Default::default()
        };
        connection
            .queries
            .saved
            .insert(scoped_query.id, scoped_query.clone());
        connection
            .queries
            .current
            .insert(scoped_query.id, scoped_query);
        connection.password = setting("PASSWORD");
        view.database.connections.push(connection);
        cx.notify();
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let schema = Object::Database("SYS".into());
    h.update(cx, |v, w, _| {
        let c = &v.database.connections[0];
        assert!(c.main.connected, "{}", c.main.message);
        assert!(
            c.browse.catalog.error.is_none(),
            "{:?}",
            c.browse.catalog.error
        );
        assert!(
            Node::find(&c.browse.catalog.nodes, &schema).is_some(),
            "SYS missing from the catalog"
        );
        for name in ["SYS", "SYSDBA", "SYSSSO", "SYSAUDITOR", "CTISYS"] {
            if let Some(node) = Node::find(&c.browse.catalog.nodes, &Object::Database(name.into()))
            {
                assert!(node.system, "{name}");
                assert!(w.try_find(node.element_id()).is_none());
            }
        }
    });
    choose_connection_menu(&h, cx, 0, "显示系统对象");
    let schema_row = h.update(cx, |view, window, _| {
        let connection = &view.database.connections[0];
        let saved = &connection.queries.saved[&90];
        assert_eq!(saved.database, "SYS");
        assert_eq!(saved.command, "SELECT 1 FROM DUAL");
        assert_eq!(saved, &connection.queries.current[&90]);
        let browse = &view.database.connections[0].browse;
        assert!(browse.catalog.error.is_none(), "{:?}", browse.catalog.error);
        if !initial_schema.is_empty() {
            assert!(Node::find(&browse.catalog.nodes, &Object::Database(initial_schema)).is_some());
        }
        let count = browse
            .catalog
            .nodes
            .iter()
            .filter(|node| matches!(node.object, Object::Database(_)))
            .count();
        assert!(count > 0);
        assert!(Node::find(&browse.catalog.nodes, &Object::connection_queries()).is_none());
        let row = Node::find(&browse.catalog.nodes, &schema)
            .expect("schema missing from connection tree")
            .element_id();
        assert!(window.find(row.clone()).visible());
        row
    });
    double_click(&h, cx, schema_row);
    for (index, section, object) in [
        (0, Section::Tables, "SYSOBJECTS"),
        (1, Section::Views, "ALL_TABLES"),
    ] {
        let folder = h.update(cx, |v, _, _| {
            let browse = &v.database.connections[0].browse;
            let schema = Node::find(&browse.catalog.nodes, &schema).unwrap();
            assert!(schema.error.is_none(), "{:?}", schema.error);
            for expected in [
                Section::Tables,
                Section::Views,
                Section::MaterializedViews,
                Section::Functions,
                Section::Queries,
            ] {
                assert!(
                    Node::find(
                        &schema.children,
                        &Object::Folder {
                            database: "SYS".into(),
                            section: expected
                        }
                    )
                    .is_some()
                );
            }
            Node::find(
                &schema.children,
                &Object::Folder {
                    database: "SYS".into(),
                    section,
                },
            )
            .unwrap()
            .element_id()
        });
        h.click(cx, folder.clone());
        h.update(cx, |v, window, cx| {
            let c = &v.database.connections[0];
            let node = Node::find(
                &c.browse.catalog.nodes,
                c.browse.catalog.selected.as_ref().unwrap(),
            )
            .unwrap();
            assert!(node.error.is_none(), "{:?}", node.error);
            assert!(
                c.browse
                    .catalog
                    .listed_nodes()
                    .iter()
                    .any(|n| n.object.name() == object)
            );
            c.object_search
                .update(cx, |s, cx| s.set_value(object, window, cx));
        });
        h.settle(cx);
        let row = h.update(cx, |v, _, _| {
            v.database.connections[0]
                .browse
                .catalog
                .listed_nodes()
                .iter()
                .filter(|node| node.object.name().contains(object))
                .position(|node| node.object.name() == object)
                .unwrap()
        });
        double_click(&h, cx, ("database-object-list-row", row));
        h.update(cx, |v, _, cx| {
            let table = &v.database.connections[0].browse.tabs.tables[index];
            assert_eq!(table.object.name, object);
            assert_eq!(table.sql_view, index == 1);
            assert!(table.error.is_none(), "{:?}", table.error);
            let data = &table.grid.read(cx).delegate().data;
            assert!(!data.columns.is_empty() && !data.rows.is_empty());
            assert!(
                table
                    .edits
                    .draft()
                    .unwrap()
                    .metadata
                    .read_only_reason
                    .is_some()
            );
        });
        if index == 0 {
            h.click(cx, "database-table-next");
            h.update(cx, |v, _, _| {
                let table = &v.database.connections[0].browse.tabs.tables[0];
                let (result, page, _) = table.edits.data().unwrap();
                assert_eq!(*page, 1);
                assert_eq!(result.rows.len(), TABLE_PAGE_SIZE);
            });
            h.click(cx, folder);
            choose_tree_menu(&h, cx, ("database-object-list-row", row), "查看结构");
            h.update(cx, |v, _, _| {
                let table = &v.database.connections[0].browse.tabs.tables[0];
                assert!(table.error.is_none(), "{:?}", table.error);
                let (columns, _) = table.structure.as_ref().unwrap();
                assert!(columns.rows.iter().any(|row| row[0].text() == "NAME"));
            });
        }
    }
    choose_connection_menu(&h, cx, 0, "刷新");
    let schema_row = h.update(cx, |v, _, _| {
        let c = &v.database.connections[0];
        assert!(c.browse.catalog.error.is_none());
        let node = Node::find(&c.browse.catalog.nodes, &schema).unwrap();
        assert!(node.expanded && node.loaded);
        node.element_id()
    });
    choose_tree_menu(&h, cx, schema_row, "新建查询");
    choose_connection_menu(&h, cx, 0, "显示系统对象");
    h.click(cx, "query-toggle-chat2db");
    h.update(cx, |_, window, _| {
        assert!(window.find("query-chat2db").visible())
    });
    h.update(cx, |v, window, cx| {
        let pane = &v.database.connections[0].query_tabs[&0];
        assert!(pane.connected, "{}", pane.message);
        pane.editor.update(cx, |s, cx| {
            s.set_value(
                "SELECT SYS_CONTEXT('USERENV', 'CURRENT_SCHEMA') FROM DUAL",
                window,
                cx,
            )
        });
    });
    h.click(cx, "database-execute");
    h.update(cx, |v, _, _| {
        let result = &v.database.connections[0].query_tabs[&0].execution;
        assert!(result.error.is_none(), "{:?}", result.error);
        assert_eq!(result.results[0].rows[0][0].text(), "SYS");
    });
}

#[gpui_kit::test]
fn connection_commands_keep_their_order_online_and_offline(cx: &mut TestAppContext) {
    use super::super::{
        DriverKind, ElasticsearchConfig, MongoConfig, RedisConfig, RedisTopology, SqliteConfig,
        test_support::check_disabled_item,
    };
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    h.click(cx, ("module", 1usize));
    for (index, kind) in DriverKind::ALL.into_iter().enumerate() {
        h.update(cx, |view, window, cx| {
            let server = ServerConfig {
                host: "127.0.0.1".into(),
                port: kind.port(),
                user: "fixture".into(),
                database: kind.default_database().into(),
                tls: false,
            };
            let config = match kind {
                DriverKind::Mysql => ConnectionConfig::mysql(server),
                DriverKind::Postgres => ConnectionConfig::postgres(server),
                DriverKind::Dameng => ConnectionConfig::Dameng {
                    server,
                    show_system_objects: false,
                },
                DriverKind::SqlServer => ConnectionConfig::SqlServer {
                    server,
                    show_system_objects: false,
                    trust_server_certificate: false,
                },
                DriverKind::Oracle => ConnectionConfig::Oracle {
                    server,
                    show_system_objects: false,
                },
                DriverKind::Mongodb => ConnectionConfig::Mongodb(MongoConfig {
                    host: server.host,
                    port: server.port,
                    user: server.user,
                    database: server.database,
                    auth_database: "admin".into(),
                    tls: false,
                }),
                DriverKind::Redis => ConnectionConfig::Redis(RedisConfig {
                    host: server.host,
                    port: server.port,
                    user: server.user,
                    database: 0,
                    topology: RedisTopology::Standalone,
                    tls: false,
                }),
                DriverKind::Elasticsearch => ConnectionConfig::Elasticsearch(ElasticsearchConfig {
                    host: server.host,
                    port: server.port,
                    user: server.user,
                    tls: false,
                }),
                DriverKind::Sqlite => ConnectionConfig::Sqlite(SqliteConfig {
                    path: h.directory.path().join("menu.sqlite3"),
                }),
            };
            let profile = ConnectionProfile {
                id: format!("menu-{index}"),
                name: kind.name().into(),
                config,
                command: String::new(),
                group: None,
            };
            view.database
                .connections
                .push(DatabaseConnection::new(profile, window, cx));
            cx.notify();
        });
        h.settle(cx);
        let row = ("database-connection", index);
        let mut commands = Vec::new();
        for connected in [false, true] {
            h.update(cx, |v, _, cx| {
                let connection = &mut v.database.connections[index];
                connection.main.connected = connected;
                if connected {
                    connection.browse.catalog.expanded = true;
                    connection.browse.catalog.nodes = vec![connection.connection_queries()];
                }
                cx.notify();
            });
            h.settle(cx);
            cx.update_window(h.window.into(), |_, w, cx| w.right_click(row, cx))
                .unwrap();
            h.settle(cx);
            cx.update_window(h.window.into(), |_, w, cx| {
                let menu = w.within("popup-menu");
                assert_eq!(
                    menu.try_find_by_label("新建查询").is_some(),
                    kind == DriverKind::Elasticsearch,
                    "{kind:?}"
                );
                assert!(menu.try_find_by_label("HTTP 请求").is_none(), "{kind:?}");
                for label in [
                    if connected {
                        "关闭连接"
                    } else {
                        "打开连接"
                    },
                    "编辑连接",
                    "新建连接…",
                    "复制连接…",
                    "刷新",
                ] {
                    assert!(menu.find_by_label(label).visible(), "{kind:?}: {label}");
                }
                let labels: Vec<_> = menu
                    .elements()
                    .iter()
                    .filter_map(|e| e.label().map(str::to_owned))
                    .filter(|s| s != "打开连接" && s != "关闭连接")
                    .collect();
                if connected {
                    assert_eq!(commands, labels, "{kind:?}");
                } else {
                    commands = labels;
                }
                w.press("escape", cx);
            })
            .unwrap();
            h.settle(cx);
            if connected {
                h.update(cx, |view, window, _| {
                    let folder = &view.database.connections[index].browse.catalog.nodes[0];
                    assert_eq!(
                        window.try_find(folder.element_id()).is_some(),
                        kind == DriverKind::Elasticsearch,
                        "{kind:?}"
                    );
                    assert!(window.find("database-object-search").visible(), "{kind:?}");
                    for button in [
                        "object-open-query",
                        "object-new-query",
                        "object-delete-query",
                    ] {
                        assert!(window.try_find(button).is_none(), "{kind:?}: {button}");
                    }
                });
            } else {
                let mut unavailable = vec!["刷新"];
                if matches!(
                    kind,
                    DriverKind::Mysql | DriverKind::Postgres | DriverKind::Mongodb
                ) {
                    unavailable.push("新建数据库…");
                }
                if matches!(
                    kind,
                    DriverKind::Mysql
                        | DriverKind::Postgres
                        | DriverKind::Dameng
                        | DriverKind::Sqlite
                ) {
                    unavailable.push("运行 SQL 文件…");
                }
                if kind == DriverKind::Elasticsearch {
                    unavailable.push("新建查询");
                }
                for label in unavailable {
                    check_disabled_item(&h, cx, row, label);
                }
                h.update(cx, |v, _, _| {
                    assert!(
                        !v.database.connections[index].main.connected && v.database.form.is_none()
                    )
                });
            }
        }
    }
}

#[gpui_kit::test]
fn new_query_layout_for_all_drivers_keeps_the_editor_and_actions_visible(cx: &mut TestAppContext) {
    use super::super::{CommandPane, DriverKind, SqlDraft};
    use gpui_kit::{px, size};
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    h.click(cx, ("module", 1usize));
    for (index, kind) in DriverKind::ALL.into_iter().enumerate() {
        choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
        h.click(
            cx,
            ("database-form-driver", ConnectionType::from(kind) as usize),
        );
        h.update(cx, |view, window, cx| {
            let form = view.database.form.take().unwrap();
            if kind == DriverKind::Sqlite {
                form.sqlite_path.update(cx, |s, cx| {
                    s.set_value(
                        h.directory
                            .path()
                            .join("layout.db")
                            .to_string_lossy()
                            .to_string(),
                        window,
                        cx,
                    )
                });
            }
            if matches!(kind, DriverKind::SqlServer | DriverKind::Oracle) {
                form.user
                    .update(cx, |s, cx| s.set_value("reader", window, cx));
                form.database
                    .update(cx, |s, cx| s.set_value("TESTDB", window, cx));
            }
            let (profile, _) = form.values(cx).unwrap();
            let id = profile.id.clone();
            let mut connection = DatabaseConnection::new(profile, window, cx);
            connection.main.connected = true;
            if kind == DriverKind::SqlServer {
                let database = connection.profile.config.database();
                let mut node = super::Node::new(super::Object::Database(database.clone()));
                node.loaded = true;
                node.children = super::postgres::schema_nodes(
                    &database,
                    vec!["dbo".into(), "guest".into(), "sales".into()],
                );
                node.children[1].system = true;
                connection.browse.catalog.nodes.push(node);
            }
            connection.queries.insert(SqlDraft {
                database: connection.profile.config.database(),
                schema: match kind {
                    DriverKind::Postgres => Some("public".into()),
                    DriverKind::SqlServer => Some("dbo".into()),
                    _ => None,
                },
                command: String::new(),
                ..SqlDraft::default()
            });
            let mut pane = CommandPane::new(
                id,
                Some(0),
                kind.language(),
                String::new(),
                Some(view.database.tabs.allocate()),
                window,
                cx,
            );
            pane.connected = true;
            connection.query_tabs.insert(0, pane);
            view.database.connections.push(connection);
            view.database_actions().open_sql_query(index, 0, window, cx);
        });
        h.settle(cx);
        if kind == DriverKind::SqlServer {
            h.select(cx, "query-schema-picker", 1);
            h.update(cx, |view, _, _| {
                assert_eq!(
                    view.database.connections[index].queries.current[&0]
                        .schema
                        .as_deref(),
                    Some("sales")
                );
            });
        }
        h.update(cx, |_, window, _| {
            let actions = window.find("query-edit-toolbar").bounds();
            let run = window.find("query-execution-toolbar").bounds();
            let editor = window.find("query-editor").bounds();
            let sidebar = window.find("query-snippets").bounds();
            assert!(
                actions.bottom() <= run.top() && run.bottom() <= editor.top(),
                "{kind:?}"
            );
            assert!(
                editor.size.height > px(400.) && editor.right() <= sidebar.left() + px(1.),
                "{kind:?}"
            );
            assert!(
                window
                    .find("database-cancel")
                    .bounds()
                    .is_contained_within(&run)
            );
            assert!(window.try_find("database-result-tabs").is_none());
        });
        let supports_explain = matches!(
            kind,
            DriverKind::Mysql
                | DriverKind::Postgres
                | DriverKind::Dameng
                | DriverKind::Oracle
                | DriverKind::Sqlite
                | DriverKind::Mongodb
        );
        let supports_chat2db = supports_explain
            || matches!(
                kind,
                DriverKind::Elasticsearch | DriverKind::Redis | DriverKind::SqlServer
            );
        h.update(cx, |_, window, _| {
            assert_eq!(
                window.try_find("query-toggle-chat2db").is_some(),
                supports_chat2db
            );
            assert_eq!(
                window.try_find("query-database-picker").is_some(),
                matches!(
                    kind,
                    DriverKind::Mysql
                        | DriverKind::Postgres
                        | DriverKind::Dameng
                        | DriverKind::SqlServer
                        | DriverKind::Mongodb
                        | DriverKind::Redis
                ),
                "{kind:?}"
            );
            assert_eq!(
                window.try_find("database-explain").is_some(),
                supports_explain
            );
            assert!(window.try_find("query-chat2db").is_none());
        });
        if supports_chat2db {
            h.click(cx, "query-toggle-chat2db");
            h.update(cx, |_, window, _| {
                let editor = window.find("query-editor").bounds();
                let chat = window.find("query-chat2db").bounds();
                let toolbar = window.find("query-execution-toolbar").bounds();
                assert!(editor.size.width >= px(250.) && editor.right() <= chat.left() + px(1.));
                assert!(
                    window
                        .find("database-cancel")
                        .bounds()
                        .is_contained_within(&toolbar)
                );
                assert!(window.try_find("query-snippets").is_none());
            });
            h.click(cx, "query-toggle-snippets");
        }
        h.click(cx, ("query-snippet", 0usize));
        h.click(cx, "query-toggle-snippets");
        h.update(cx, |view, window, _| {
            let connection = &view.database.connections[index];
            assert_eq!(
                connection.queries.current[&0].command,
                match kind {
                    DriverKind::Oracle | DriverKind::Dameng => "SELECT 1 AS N FROM DUAL;",
                    DriverKind::SqlServer => "SELECT DB_NAME() AS database_name;",
                    DriverKind::Mongodb => r#"{"ping": 1}"#,
                    DriverKind::Redis => "PING",
                    DriverKind::Elasticsearch => "GET /",
                    _ => "SELECT 1 AS value;",
                }
            );
            assert!(window.try_find("query-snippets").is_none());
            assert!(window.try_find("database-result-tabs").is_none());
        });
    }
}

fn open_test_mongo_query(
    h: &Harness,
    cx: &mut TestAppContext,
    server: &nosql_server::Server,
    id: &str,
    source: &str,
) -> usize {
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: id.into(),
                name: "MongoDB".into(),
                config: ConnectionConfig::Mongodb(devkit::database::MongoConfig {
                    host: "127.0.0.1".into(),
                    port: server.port,
                    user: String::new(),
                    database: "test".into(),
                    auth_database: "admin".into(),
                    tls: false,
                }),
                command: String::new(),
                group: None,
            },
            window,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(h, cx, 0, "打开连接");
    let query = h.update(cx, |view, window, cx| {
        assert!(
            view.database.connections[0].main.connected,
            "{}",
            view.database.connections[0].main.message
        );
        view.database_actions()
            .open_query_text(id, "test", None, source.into(), window, cx)
            .unwrap()
    });
    h.settle(cx);
    query
}

#[gpui_kit::test]
fn mongo_query_editor_completes_and_formats_with_undo(cx: &mut TestAppContext) {
    use gpui_kit::component::input::{Rope, RopeExt};
    use std::time::{Duration, Instant};

    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let server = nosql_server::Server::new(nosql_server::mongo);
    let query = open_test_mongo_query(&h, cx, &server, "mongo-query-editor", "");
    let editor = h.update(cx, |view, window, cx| {
        let editor = view.database.connections[0].query_tabs[&query]
            .editor
            .clone();
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        editor
    });
    let set = |cx: &mut TestAppContext, source: &str, offset| {
        h.update(cx, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                editor.set_value(source, window, cx);
                editor.set_cursor_position(
                    Rope::from_str(source).offset_to_position(offset),
                    window,
                    cx,
                );
                editor.focus(window, cx);
            });
        });
        h.settle(cx);
    };
    let input = |cx: &mut TestAppContext, text| {
        cx.update_window(h.window.into(), |_, window, cx| window.input(text, cx))
            .unwrap();
        h.settle(cx);
    };
    let press = |cx: &mut TestAppContext, key| {
        cx.update_window(h.window.into(), |_, window, cx| window.press(key, cx))
            .unwrap();
        h.settle(cx);
    };
    let wait_for = |cx: &mut TestAppContext, label| {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            h.settle(cx);
            if h.update(cx, |_, window, cx| {
                let menu = editor.read(cx).completion_menu_state();
                menu.open
                    && window.try_find("completion-menu").is_some()
                    && menu.items.first().is_some_and(|item| item.label == label)
            }) {
                break;
            }
            assert!(Instant::now() < end, "missing MongoDB completion {label}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let value =
        |cx: &mut TestAppContext| h.update(cx, |_, _, cx| editor.read(cx).value().to_string());

    press(cx, "d");
    wait_for(cx, "db");
    press(cx, "enter");
    input(cx, ".");
    wait_for(cx, "items");
    press(cx, "tab");
    assert_eq!(value(cx), "db.items");
    input(cx, ".");
    press(cx, "f");
    wait_for(cx, "find");
    press(cx, "tab");
    assert_eq!(value(cx), "db.items.find({})");

    let source = "db.items.find({n:{}})";
    set(cx, source, "db.items.find({n:{".len());
    input(cx, "$");
    press(cx, "g");
    press(cx, "t");
    wait_for(cx, "$gt");
    press(cx, "enter");
    assert_eq!(value(cx), "db.items.find({n:{$gt: }})");

    let source = r#"{"find":"","filter":{}}"#;
    set(cx, source, r#"{"find":""#.len());
    input(cx, "i");
    wait_for(cx, "items");
    press(cx, "enter");
    assert_eq!(value(cx), r#"{"find":"items","filter":{}}"#);

    let source = "/* keep */db.items.find({n:{$gte:2}}).sort({_id:-1})";
    set(cx, source, source.len());
    h.click(cx, "query-format-mongo");
    assert!(value(cx).contains("\n    $gte: 2\n"));
    assert!(value(cx).starts_with("/* keep */ db.items.find("));
    press(
        cx,
        if cfg!(target_os = "macos") {
            "cmd-z"
        } else {
            "ctrl-z"
        },
    );
    assert_eq!(value(cx), source);

    let invalid = "db.items.find({";
    set(cx, invalid, invalid.len());
    h.click(cx, "query-format-mongo");
    assert_eq!(value(cx), invalid);
    h.update(cx, |view, _, _| {
        assert!(view.status.message.contains("美化脚本失败"))
    });
}

#[gpui_kit::test]
fn mongo_query_explain_shows_the_plan_and_can_be_stopped(cx: &mut TestAppContext) {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let server = nosql_server::Server::new(nosql_server::mongo);
    let source = r#"db.items.find({_id:{$oid:"507f1f77bcf86cd799439011"}})"#;
    let query = open_test_mongo_query(&h, cx, &server, "mongo-query-explain", source);
    h.update(cx, |_, window, _| {
        assert!(window.try_find("query-format-sql").is_none())
    });
    h.click(cx, "database-explain");
    let original_width = h.update(cx, |_, window, _| {
        assert_eq!(window.find("database-result-info").label(), Some("消息"));
        assert_eq!(
            window.find("database-explain-summary").label(),
            Some("摘要")
        );
        assert!(window.find("database-explain-visual-body").visible());
        let root = window.find(("database-explain-node", 0usize));
        let child = window.find(("database-explain-node", 1usize));
        assert_eq!(root.label(), Some("FETCH"));
        assert_eq!(child.label(), Some("IXSCAN"));
        assert!(child.bounds().left() > root.bounds().right());
        assert_eq!(child.bounds().center().y, root.bounds().center().y);
        root.bounds().size.width
    });
    h.click(cx, ("database-explain-node", 1usize));
    h.update(cx, |view, window, _| {
        assert_eq!(
            window.find("database-explain-detail-operation").label(),
            Some("IXSCAN"),
        );
        let plan = view.database.connections[0].query_tabs[&query]
            .query_report
            .as_ref()
            .unwrap()
            .plan
            .as_ref()
            .unwrap();
        assert_eq!(
            plan.nodes[plan.selected_node].index.as_deref(),
            Some("_id_")
        );
    });
    h.click(cx, "database-explain-zoom-in");
    h.update(cx, |_, window, _| {
        assert_eq!(
            window.find("database-explain-zoom-reset").label(),
            Some("125%")
        );
        assert!(
            window
                .find(("database-explain-node", 0usize))
                .bounds()
                .size
                .width
                > original_width
        );
        assert_eq!(
            window.find("database-explain-detail-operation").label(),
            Some("IXSCAN")
        );
    });
    h.click(cx, "database-explain-zoom-out");
    h.click(cx, "database-explain-zoom-out");
    h.update(cx, |_, window, _| {
        assert_eq!(
            window.find("database-explain-zoom-reset").label(),
            Some("75%")
        );
        assert!(
            window
                .find(("database-explain-node", 0usize))
                .bounds()
                .size
                .width
                < original_width
        );
    });
    h.click(cx, "database-explain-zoom-reset");
    h.update(cx, |_, window, _| {
        assert_eq!(
            window
                .find(("database-explain-node", 0usize))
                .bounds()
                .size
                .width,
            original_width
        );
    });
    h.click(cx, "database-explain-json");
    h.update(cx, |view, window, cx| {
        let pane = &view.database.connections[0].query_tabs[&query];
        assert!(pane.execution.error.is_none(), "{}", pane.message);
        assert_eq!(pane.editor.read(cx).value().as_ref(), source);
        assert_eq!(
            window.find(("database-result", 0usize)).label(),
            Some("解释 1")
        );
        assert!(window.find("database-plan-document").visible());
        assert!(window.try_find("database-copy-plan").is_none());
        assert!(
            window.find("database-plan-document").bounds().top()
                <= window.find("database-explain-tabs").bounds().bottom() + gpui_kit::px(1.)
        );
        assert!(window.try_find("database-query-grid").is_none());
        let document = pane
            .query_report
            .as_ref()
            .unwrap()
            .plan
            .as_ref()
            .unwrap()
            .document
            .as_ref()
            .unwrap()
            .read(cx)
            .value();
        assert!(document.contains("\n    \"winningPlan\": {"));
        let json: serde_json::Value = serde_json::from_str(document.as_ref()).unwrap();
        assert_eq!(json["ok"], 1.0);
        assert_eq!(json["queryPlanner"]["winningPlan"]["stage"], "FETCH");
        assert_eq!(
            json["queryPlanner"]["winningPlan"]["inputStage"]["indexName"],
            "_id_"
        );
    });
    h.click(cx, "database-result-info");
    h.update(cx, |_, window, _| {
        assert!(window.try_find("database-plan-document").is_none())
    });
    h.click(cx, ("database-result", 0usize));
    h.update(cx, |_, window, _| {
        assert!(window.find("database-plan-document").visible())
    });
    h.click(cx, "database-explain-grid");
    h.update(cx, |_, window, _| {
        assert!(window.find("database-query-grid").visible());
        assert!(window.try_find("database-copy-cell").is_none());
        assert!(window.try_find("database-copy-result").is_none());
        assert!(
            window.find("database-query-grid").bounds().top()
                <= window.find("database-explain-tabs").bounds().bottom() + gpui_kit::px(1.)
        );
    });
    for (action, body) in [
        (
            "database-explain-statistics",
            "database-explain-statistics-body",
        ),
        ("database-explain-info", "database-explain-info-body"),
        ("database-explain-summary", "database-explain-summary-body"),
    ] {
        h.click(cx, action);
        h.update(cx, |_, window, _| assert!(window.find(body).visible()));
    }
    assert!(
        !server
            .trace
            .lock()
            .unwrap()
            .iter()
            .any(|name| name == "find")
    );

    h.click(cx, "database-execute");
    h.update(cx, |view, window, _| {
        let pane = &view.database.connections[0].query_tabs[&query];
        assert_eq!(pane.execution.results[0].row_count, 2);
        let report = pane.query_report.as_ref().unwrap();
        assert!(!report.explain && report.plan.is_none());
        assert!(window.find("database-query-grid").visible());
        assert!(window.find("database-copy-cell").visible());
        assert!(window.find("database-copy-result").visible());
        assert_eq!(
            window.find(("database-result", 0usize)).label(),
            Some("结果 1 · 2 行")
        );
    });
    let set_command = |cx: &mut TestAppContext, command: &str| {
        h.update(cx, |view, window, cx| {
            view.database.connections[0].query_tabs[&query]
                .editor
                .update(cx, |editor, cx| {
                    editor.set_value(command, window, cx);
                });
        });
    };
    set_command(cx, r#"{"ping":1}"#);
    h.click(cx, "database-explain");
    h.update(cx, |view, _, _| {
        let pane = &view.database.connections[0].query_tabs[&query];
        assert!(pane.connected && pane.error && pane.selected_result.is_none());
        assert!(pane.message.contains("synthetic unknown command"));
    });

    set_command(cx, r#"{"find":"pending","filter":{}}"#);
    cx.update_window(h.window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("database-explain", cx);
    })
    .unwrap();
    server.wait_for(|name| name == "explain:pending");
    cx.update_window(h.window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("database-explain").disabled(), Some(true));
        assert_eq!(window.find("database-execute").disabled(), Some(true));
        assert_ne!(window.find("database-cancel").disabled(), Some(true));
    })
    .unwrap();
    h.click(cx, "database-cancel");
    h.update(cx, |view, window, _| {
        let pane = &view.database.connections[0].query_tabs[&query];
        assert!(pane.execution.cancelled && !pane.connected);
        assert!(pane.execution.results.is_empty());
        assert_eq!(window.find("database-explain").disabled(), Some(true));
    });
}

#[gpui_kit::test]
fn elasticsearch_new_query_runs_in_its_own_tab_and_reopens_after_refresh(cx: &mut TestAppContext) {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let server = nosql_crud_server::EsFixture::new();
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "search".into(),
                name: "验收集群".into(),
                config: server.config(),
                group: None,
                command: String::new(),
            },
            window,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let indices = h.update(cx, |view, window, _| {
        let nodes = &view.database.connections[0].browse.catalog.nodes;
        assert_eq!(nodes[1].object.name(), "indices");
        assert!(window.find(nodes[1].element_id()).visible());
        assert!(!nodes[1].expanded);
        assert_eq!(window.find(nodes[0].element_id()).label(), Some("查询"));
        nodes[1].element_id()
    });
    double_click(&h, cx, indices.clone());
    cx.update_window(h.window.into(), |_, window, cx| {
        window.right_click(indices, cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |_, window, _| {
        let menu = window.within("popup-menu");
        assert!(menu.try_find_by_label("新建查询").is_none());
        assert!(menu.find_by_label("刷新").visible());
    });
    press(&h, cx, "escape");
    choose_connection_menu(&h, cx, 0, "新建查询");
    h.update(cx, |v, w, cx| {
        let pane = &v.database.connections[0].query_tabs[&0];
        assert!(pane.connected, "{}", pane.message);
        assert!(
            v.database.connections[0].queries.current[&0]
                .database
                .is_empty()
        );
        pane.editor
            .update(cx, |s, cx| s.set_value("GET /items/_search", w, cx));
    });
    h.click(cx, "database-execute");
    h.settle(cx);
    h.update(cx, |v, window, _| {
        let c = &v.database.connections[0];
        assert_eq!(c.query_tabs[&0].execution.results.len(), 2);
        assert!(c.main.execution.results.is_empty() && c.profile.command.is_empty());
        assert!(
            window.find("database-result-tabs").bounds().top()
                >= window.find("query-editor").bounds().bottom() - gpui_kit::px(1.)
        );
    });
    h.click(cx, ("query-orientation", 1usize));
    h.click(cx, "database-result-info");
    h.update(cx, |v, window, _| {
        assert!(
            v.database.connections[0].query_tabs[&0]
                .selected_result
                .is_none()
        );
        assert!(
            window.find("database-result-tabs").bounds().left()
                >= window.find("query-editor").bounds().right() - gpui_kit::px(1.)
        );
    });
    h.click(cx, ("database-result", 1usize));
    save_named_query(&h, cx, "搜索草稿");
    h.click(cx, ("sql-query-close", 0usize));
    choose_connection_menu(&h, cx, 0, "刷新");
    let queries = h.update(cx, |v, window, _| {
        let nodes = &v.database.connections[0].browse.catalog.nodes;
        let indices = window.find(nodes[1].element_id());
        let queries = window.find(nodes[0].element_id());
        assert!(nodes[1].expanded && nodes[1].loaded);
        assert_eq!(nodes[1].children[0].object.name(), "items");
        assert!(indices.visible() && queries.visible());
        assert_eq!(queries.label(), Some("查询"));
        assert!(queries.bounds().top() >= indices.bounds().bottom());
        assert!(window.try_find(nodes[0].children[0].element_id()).is_none());
        nodes[0].element_id()
    });
    h.click(cx, queries);
    h.update(cx, |_, window, _| {
        for button in [
            "object-open-query",
            "object-new-query",
            "object-delete-query",
        ] {
            assert!(window.find(button).visible(), "{button}");
        }
    });
    let query = object_list_row(&h, cx, "搜索草稿");
    double_click(&h, cx, query);
    h.update(cx, |v, _, cx| {
        let c = &v.database.connections[0];
        assert_eq!(
            c.query_tabs[&0].editor.read(cx).value().to_string(),
            "GET /items/_search"
        );
        assert!(c.query_tabs[&0].execution.results.is_empty());
    });
}

#[gpui_kit::test]
fn middle_click_closes_only_the_target_database_tab(cx: &mut TestAppContext) {
    use super::{CommandPane, DatabasePage, SqlDraft, TableRef};
    use gpui_kit::{MouseButton, px, test::ClickOptions};

    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let archive = "archive_with_a_database_name_long_enough_to_truncate_the_table_tab";
    add_connection(&h, cx, "tabs");
    h.click(cx, ("module", 1usize));
    h.update(cx, |view, window, cx| {
        let connection = &mut view.database.connections[0];
        connection.main.connected = true;
        connection.queries.insert(SqlDraft {
            schema: None,
            database: "test-only".into(),
            command: "SELECT 42".into(),
            ..SqlDraft::default()
        });
        connection.queries.saved = connection.queries.current.clone();
        connection.query_tabs.insert(
            0,
            CommandPane::new(
                "tabs".into(),
                Some(0),
                "sql",
                "SELECT 42".into(),
                Some(view.database.tabs.allocate()),
                window,
                cx,
            ),
        );
        for database in ["test", archive] {
            view.database_actions().open_database_table(
                "tabs".into(),
                TableRef {
                    database: database.into(),
                    schema: None,
                    name: "bs_area".into(),
                },
                window,
                cx,
            );
        }
        cx.notify();
    });
    h.settle(cx);
    h.update(cx, |_, window, _| {
        for (i, title) in [
            "bs_area @test (127.0.0.1 3306) - 表".to_owned(),
            format!("bs_area @{archive} (127.0.0.1 3306) - 表"),
        ]
        .into_iter()
        .enumerate()
        {
            let tab = window.find(("database-table-page", i));
            assert_eq!(tab.label(), Some(title.as_str()));
            let painted = gpui_kit::base::test_support::texts(window)
                .into_iter()
                .find(|text| {
                    text.path().contains(&("database-table-page", i).into()) && text.text() == title
                })
                .expect("table title");
            let close = window.find(("database-close-table", i));
            assert!(painted.bounds().left() >= tab.bounds().left() + px(26.));
            assert!(painted.bounds().right() <= close.bounds().left());
            assert!(close.visible() && close.bounds().right() <= tab.bounds().right());
        }
    });
    h.click_with_button(cx, ("database-table-page", 0usize), MouseButton::Middle);
    h.update(cx, |view, _, _| {
        let browse = &view.database.connections[0].browse;
        assert_eq!(browse.tabs.tables.len(), 1);
        assert_eq!(browse.tabs.tables[0].object.database, archive);
        assert!(browse.tabs.page == DatabasePage::Table(0));
    });
    h.click(cx, ("sql-query-tab", 0usize));
    h.click_with_button(cx, ("database-close-table", 0usize), MouseButton::Middle);
    h.update(cx, |view, _, cx| {
        let connection = &mut view.database.connections[0];
        assert!(connection.browse.tabs.tables.is_empty());
        assert!(connection.browse.tabs.page == DatabasePage::Query(Some(0)));
        connection.query_tabs.get_mut(&0).unwrap().busy = true;
        cx.notify();
    });
    cx.update_window(h.window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click_with_options(
            ("sql-query-tab", 0usize),
            ClickOptions::new().with_button(MouseButton::Middle),
            cx,
        );
    })
    .unwrap();
    h.update(cx, |view, _, cx| {
        let pane = view.database.connections[0]
            .query_tabs
            .get_mut(&0)
            .expect("running query must stay open");
        pane.busy = false;
        cx.notify();
    });
    h.click_with_button(cx, ("sql-query-tab", 0usize), MouseButton::Middle);
    h.update(cx, |view, window, _| {
        let connection = &view.database.connections[0];
        assert!(window.find("database-objects").visible());
        assert!(connection.query_tabs.is_empty());
        assert_eq!(connection.queries.current[&0].command, "SELECT 42");
    });
}

fn choose_table_tab_menu(
    h: &Harness,
    cx: &mut TestAppContext,
    order: u64,
    index: usize,
    label: &str,
) {
    cx.update_window(h.window.into(), |_, window, cx| {
        window
            .within(("database-tab", order))
            .right_click(("database-table-page", index), cx);
    })
    .unwrap();
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, cx| {
        let mut menu = window.within("popup-menu");
        let item = menu.find_by_label(label);
        assert!(item.visible());
        menu.click(item.path().last().unwrap().clone(), cx);
    })
    .unwrap();
    h.settle(cx);
}

#[gpui_kit::test]
fn opening_existing_table_targets_its_own_connection(cx: &mut TestAppContext) {
    use super::{TableMode, TableRef};
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    add_connection(&h, cx, "target");
    add_connection(&h, cx, "active");
    let table = TableRef {
        database: "db".into(),
        schema: None,
        name: "items".into(),
    };
    h.update(cx, |view, window, cx| {
        for id in ["target", "active"] {
            view.database_actions()
                .open_database_table(id.into(), table.clone(), window, cx);
        }
        assert_eq!(view.database.active.as_deref(), Some("active"));
        view.database_actions().open_database_table_mode(
            "target".into(),
            table,
            TableMode::Structure,
            window,
            cx,
        );
        assert!(view.database.connections[0].browse.tabs.tables[0].mode == TableMode::Structure);
        assert!(view.database.connections[1].browse.tabs.tables[0].mode == TableMode::Data);
    });
}

#[gpui_kit::test]
fn closing_all_tabs_releases_elasticsearch_paging(cx: &mut TestAppContext) {
    use super::{Browser, ElasticsearchConfig, TableRef};
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let server = nosql_server::Server::new(nosql_server::elasticsearch);
    add_connection(&h, cx, "search");
    h.click(cx, ("module", 1usize));
    let order = h.update(cx, |view, window, cx| {
        let c = &mut view.database.connections[0];
        c.profile.config = ConnectionConfig::Elasticsearch(ElasticsearchConfig {
            host: "127.0.0.1".into(),
            port: server.port,
            user: String::new(),
            tls: false,
        });
        c.main.connected = true;
        c.browse.session = Some(Browser::new(c.profile.config.clone(), String::new()).unwrap());
        view.database_actions().open_database_table(
            "search".into(),
            TableRef {
                database: "indices".into(),
                schema: None,
                name: "pit-items".into(),
            },
            window,
            cx,
        );
        view.database.connections[0].browse.tabs.tables[0].tab_order
    });
    h.settle(cx);
    assert!(
        server
            .trace
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("POST /pit-items/_pit?")),
        "opening the table did not create a PIT"
    );
    choose_table_tab_menu(&h, cx, order, 0, "全部关闭");
    h.update(cx, |view, _, _| {
        assert!(view.database.connections[0].browse.tabs.tables.is_empty())
    });
    server.wait_for(|line| line.starts_with("DELETE /_pit "));
}

#[gpui_kit::test]
fn browser_operation_scope_protects_table_opens_and_connection_changes(cx: &mut TestAppContext) {
    use super::TableRef;
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    add_connection(&h, cx, "scope");
    h.update(cx, |view, window, cx| {
        let table = |database: &str, name: &str| TableRef {
            database: database.into(),
            schema: None,
            name: name.into(),
        };
        let connection = &mut view.database.connections[0];
        connection.main.connected = true;
        connection.browse.operations.changing_table = Some(table("alpha", "users"));
        assert!(!connection.can_manage(cx));
        assert!(view.database.submitting());
        for name in ["users", "orders"] {
            view.database_actions().open_database_table(
                "scope".into(),
                table("alpha", name),
                window,
                cx,
            );
        }
        let browse = &mut view.database.connections[0].browse;
        assert_eq!(browse.tabs.tables.len(), 1);
        assert_eq!(
            browse.tabs.active_table().unwrap().object,
            table("alpha", "orders")
        );

        browse.operations.changing_table = Some(table("alpha", ""));
        for database in ["alpha", "beta"] {
            view.database_actions().open_database_table(
                "scope".into(),
                table(database, "logs"),
                window,
                cx,
            );
        }
        let connection = &mut view.database.connections[0];
        assert_eq!(connection.browse.tabs.tables.len(), 2);
        assert_eq!(
            connection.browse.tabs.active_table().unwrap().object,
            table("beta", "logs")
        );
        connection.browse.operations.changing_table = None;
        connection.browse.operations.routine_loading = true;
        assert!(!connection.can_manage(cx));
        assert!(!view.database.submitting());
        view.database.connections[0]
            .browse
            .operations
            .routine_loading = false;
        assert!(view.database.connections[0].can_manage(cx));
    });
}

#[gpui_kit::test]
fn browser_closing_earlier_tab_preserves_active_table_and_pending_changes(cx: &mut TestAppContext) {
    use super::{DatabasePage, TableRef};
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    add_connection(&h, cx, "tabs");
    h.click(cx, ("module", 1usize));
    h.update(cx, |view, window, cx| {
        view.database.connections[0].main.connected = true;
        for name in ["first", "second"] {
            view.database_actions().open_database_table(
                "tabs".into(),
                TableRef {
                    database: "test-only".into(),
                    schema: None,
                    name: name.into(),
                },
                window,
                cx,
            );
        }
        let browse = &mut view.database.connections[0].browse;
        browse.tabs.tables[1].edits.simulate_unknown_write();
        assert!(browse.pending(cx));
        assert!(!browse.submitting());
    });
    h.settle(cx);
    h.click(cx, ("database-close-table", 0usize));
    h.update(cx, |view, _, cx| {
        let connection = &view.database.connections[0];
        assert!(connection.browse.tabs.page == DatabasePage::Table(0));
        assert_eq!(connection.browse.tabs.tables[0].object.name, "second");
        assert!(!connection.can_manage(cx));
    });
    h.click(cx, ("database-close-table", 0usize));
    h.update(cx, |view, _, cx| {
        let browse = &mut view.database.connections[0].browse;
        assert_eq!(browse.tabs.tables.len(), 1);
        assert!(browse.pending(cx));
        browse.tabs.tables[0].edits.revert();
    });
    h.click(cx, ("database-close-table", 0usize));
    h.update(cx, |view, _, cx| {
        let connection = &view.database.connections[0];
        assert!(connection.browse.tabs.page == DatabasePage::Objects);
        assert!(connection.can_manage(cx));
    });
}

#[gpui_kit::test]
fn database_tab_menu_closes_targets_in_cross_connection_display_order(cx: &mut TestAppContext) {
    use super::super::MongoConfig;
    use super::{DatabasePage, TableRef};
    use gpui_kit::{px, size};

    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    cx.simulate_window_resize(h.window.into(), size(px(1600.), px(900.)));
    add_connection(&h, cx, "a");
    add_connection(&h, cx, "b");
    h.click(cx, ("module", 1usize));
    let orders = h.update(cx, |view, window, cx| {
        view.database.connections[0].profile.config = ConnectionConfig::Mongodb(MongoConfig {
            host: "127.0.0.1".into(),
            port: 27017,
            user: String::new(),
            database: "test-only".into(),
            auth_database: "admin".into(),
            tls: false,
        });
        [
            ("a", "a_first"),
            ("b", "b_first"),
            ("a", "a_second"),
            ("b", "b_second"),
            ("b", "b_third"),
        ]
        .map(|(id, name)| {
            let index = view.database.connection_index(id).unwrap();
            view.database.connections[index].main.connected = true;
            view.database.active = Some(id.into());
            view.database_actions().open_database_table(
                id.into(),
                TableRef {
                    database: "test-only".into(),
                    schema: None,
                    name: name.into(),
                },
                window,
                cx,
            );
            view.database.connections[index]
                .browse
                .tabs
                .tables
                .last()
                .unwrap()
                .tab_order
        })
    });
    h.settle(cx);
    h.update(cx, |_, window, _| {
        let tab = window
            .within(("database-tab", orders[0]))
            .find(("database-table-page", 0usize));
        assert!(tab.label().unwrap().ends_with(" - 集合"));
    });

    let choose = |cx: &mut TestAppContext, order, index, label: &str| {
        choose_table_tab_menu(&h, cx, order, index, label);
    };
    choose(cx, orders[0], 0, "关闭");
    h.update(cx, |view, _, _| {
        assert_eq!(view.database.active.as_deref(), Some("b"));
        assert!(view.database.connections[1].browse.tabs.page == DatabasePage::Table(2));
        assert_eq!(
            view.database.connections[0].browse.tabs.tables[0]
                .object
                .name,
            "a_second"
        );
    });
    choose(cx, orders[2], 0, "关闭右侧");
    h.update(cx, |view, window, _| {
        let connection = &view.database.connections[1];
        assert_eq!(connection.browse.tabs.tables.len(), 1);
        assert_eq!(connection.browse.tabs.tables[0].object.name, "b_first");
        assert!(connection.browse.tabs.page == DatabasePage::Objects);
        assert!(window.find("database-objects-page").visible());
    });
    choose(cx, orders[2], 0, "关闭其它");
    h.update(cx, |view, _, _| {
        assert!(view.database.connections[1].browse.tabs.tables.is_empty());
        assert_eq!(view.database.connections[0].browse.tabs.tables.len(), 1);
    });
    choose(cx, orders[2], 0, "全部关闭");
    h.update(cx, |view, _, _| {
        assert!(view.database.connections[0].browse.tabs.tables.is_empty());
    });
}

#[gpui_kit::test]
fn query_save_keeps_edits_during_a_locked_write_and_retries_the_click_snapshot(
    cx: &mut TestAppContext,
) {
    use super::{CommandPane, DatabasePage};
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    add_connection(&h, cx, "queries");
    h.click(cx, ("module", 1usize));
    let editor = h.update(cx, |view, window, cx| {
        let connection = &mut view.database.connections[0];
        connection.main.connected = true;
        let query = connection.queries.insert(SqlDraft {
            command: "SELECT 1".into(),
            name: Some("snapshot".into()),
            ..SqlDraft::default()
        });
        assert_eq!(query, 0);
        connection.queries.saved = connection.queries.current.clone();
        let pane = CommandPane::new(
            "queries".into(),
            Some(query),
            "sql",
            "SELECT 2".into(),
            Some(view.database.tabs.allocate()),
            window,
            cx,
        );
        let editor = pane.editor.clone();
        connection.query_tabs.insert(query, pane);
        connection.browse.tabs.page = DatabasePage::Query(Some(query));
        view.persist(cx);
        editor
    });
    h.settle(cx);
    let path = h.directory.path().join("workspace.sqlite3");
    let lock = rusqlite::Connection::open(&path).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    for (next, expected) in [("SELECT 3", "SELECT 1"), ("SELECT 4", "SELECT 3")] {
        h.update(cx, |view, window, cx| {
            view.save_query("queries", 0, true, window, cx);
            assert!(view.saves.write.is_some());
            assert_eq!(
                view.database.connections[0].queries.saved[&0].command,
                "SELECT 1"
            );
            editor.update(cx, |state, cx| state.replace_all(next, window, cx));
        });
        h.settle(cx);
        h.update(cx, |view, _, cx| {
            let connection = &view.database.connections[0];
            assert_eq!(
                view.status.error,
                expected == "SELECT 1",
                "{}",
                view.status.message
            );
            assert_eq!(connection.queries.saved[&0].command, expected);
            assert!(connection.query_is_dirty(0, cx));
            assert_eq!(
                connection.query_tabs[&0].editor.read(cx).value().as_ref(),
                next
            );
        });
        if expected == "SELECT 1" {
            lock.execute_batch("ROLLBACK").unwrap();
        }
        let saved = devkit::workspace::Store::at(path.clone()).load().unwrap();
        assert_eq!(saved.database.queries["queries"][0].command, expected);
    }
}

#[gpui_kit::test]
fn database_tab_menu_preserves_saved_queries_and_protected_table_tabs(cx: &mut TestAppContext) {
    use super::{CommandPane, DatabasePage, SqlDraft, TableRef};

    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    add_connection(&h, cx, "tabs");
    h.click(cx, ("module", 1usize));
    h.update(cx, |view, window, cx| {
        let connection = &mut view.database.connections[0];
        connection.main.connected = true;
        connection.queries.insert(SqlDraft {
            command: "SELECT 1".into(),
            ..SqlDraft::default()
        });
        connection.queries.saved = connection.queries.current.clone();
        connection.query_tabs.insert(
            0,
            CommandPane::new(
                "tabs".into(),
                Some(0),
                "sql",
                "SELECT 2".into(),
                Some(view.database.tabs.allocate()),
                window,
                cx,
            ),
        );
        for name in ["clean", "protected"] {
            view.database_actions().open_database_table(
                "tabs".into(),
                TableRef {
                    database: "test-only".into(),
                    schema: None,
                    name: name.into(),
                },
                window,
                cx,
            );
        }
        view.database.connections[0].browse.tabs.tables[1]
            .edits
            .simulate_unknown_write();
        cx.notify();
    });
    h.settle(cx);

    let query_tab = ("sql-query-tab", 0usize);
    h.click(cx, query_tab);
    cx.update_window(h.window.into(), |_, window, cx| {
        window.right_click(query_tab, cx)
    })
    .unwrap();
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, cx| {
        let mut menu = window.within("popup-menu");
        assert!(menu.find_by_label("导出查询…").visible());
        let item = menu.find_by_label("关闭");
        menu.click(item.path().last().unwrap().clone(), cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert!(window.find("query-close-save").visible())
    });
    h.click(cx, "query-close-cancel");

    choose_tree_menu(&h, cx, query_tab, "全部关闭");
    let (_, detail) = h.confirmation(cx).unwrap();
    assert!(detail.contains("其中 1 个含有未保存") && detail.contains("有 1 个页签正在执行"));
    h.answer_confirmation(cx, "取消");
    h.settle(cx);
    h.update(cx, |view, _, cx| {
        let connection = &view.database.connections[0];
        assert_eq!(connection.browse.tabs.tables.len(), 2);
        assert!(connection.query_is_dirty(0, cx));
    });

    choose_tree_menu(&h, cx, query_tab, "全部关闭");
    h.answer_confirmation(cx, "不保存并关闭");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        let connection = &view.database.connections[0];
        assert!(connection.query_tabs.is_empty());
        assert_eq!(connection.queries.current[&0].command, "SELECT 1");
        assert_eq!(connection.queries.saved[&0].command, "SELECT 1");
        assert_eq!(connection.browse.tabs.tables.len(), 1);
        assert_eq!(connection.browse.tabs.tables[0].object.name, "protected");
        assert!(connection.browse.tabs.tables[0].edits.uncertain());
        assert!(connection.browse.tabs.page == DatabasePage::Objects);
    });

    choose_tree_menu(&h, cx, ("database-table-page", 0usize), "全部关闭");
    assert_eq!(h.confirmation(cx).unwrap().0, "部分数据库页签未关闭");
    h.answer_confirmation(cx, "知道了");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert_eq!(view.database.connections[0].browse.tabs.tables.len(), 1);
    });
}

#[gpui_kit::test]
fn connection_and_unopened_database_show_the_same_object_preview(cx: &mut TestAppContext) {
    use super::{DatabasePage, DriverKind, Node, Object};
    use gpui_kit::{base::test_support::texts, point, px, size};
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    cx.simulate_window_resize(h.window.into(), size(px(1550.), px(720.)));
    h.click(cx, ("module", 1usize));
    for (index, columns) in [
        &["名称", "行", "数据长度", "引擎", "修改日期", "注释"][..],
        &["名称", "行", "注释"][..],
        &[
            "名称",
            "类型",
            "文档数",
            "封顶",
            "数据大小",
            "存储大小",
            "索引数",
            "索引大小",
        ][..],
        &["名称", "数据库"][..],
        &["名称", "健康状态", "文档数", "存储大小"][..],
        &["名称", "有索引", "有触发器", "根页面"][..],
    ]
    .into_iter()
    .enumerate()
    {
        choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
        let kind = DriverKind::ALL[index];
        h.click(
            cx,
            ("database-form-driver", ConnectionType::from(kind) as usize),
        );
        h.update(cx, |view, window, cx| {
            let form = view.database.form.as_ref().unwrap();
            if kind == DriverKind::Sqlite {
                let path = h.directory.path().join("catalog-preview.sqlite");
                rusqlite::Connection::open(&path).unwrap();
                form.sqlite_path.update(cx, |state, cx| {
                    state.set_value(path.to_string_lossy().into_owned(), window, cx);
                });
            }
        });
        h.settle(cx);
        h.click(cx, "database-form-save");
        h.click(cx, ("database-connection", index));
        let create = match index {
            0 | 1 | 5 => Some("object-new-table"),
            2 => Some("mongo-new-collection"),
            _ => None,
        };
        let preview = |cx: &mut TestAppContext| {
            if let Some(create) = create {
                h.click(cx, create);
            }
            h.update(cx, |view, window, _| {
                assert!(view.database.connections[index].browse.tabs.page == DatabasePage::Objects);
                let painted: Vec<_> = texts(window)
                    .into_iter()
                    .filter(|text| {
                        text.path().contains(&"database-objects".into()) && text.visible()
                    })
                    .map(|text| text.text().to_owned())
                    .collect();
                assert_eq!(painted, columns);
                for action in [
                    "object-open-table",
                    "object-design-table",
                    "object-drop-table",
                    "object-import-data",
                    "object-export-data",
                ] {
                    assert_eq!(
                        window
                            .try_find(action)
                            .is_some_and(|button| button.visible()),
                        create.is_some()
                    );
                }
                assert!(window.try_find("object-new-query").is_none());
                assert!(
                    window
                        .try_find(("database-object-list-row", 0usize))
                        .is_none()
                );
                [
                    window.find("database-object-toolbar").bounds(),
                    window.find("database-object-search").bounds(),
                    window.find(("database-object-column", 0usize)).bounds(),
                ]
            })
        };
        let closed = preview(cx);
        let database = h.update(cx, |view, _, cx| {
            let connection = &mut view.database.connections[index];
            connection.main.connected = true;
            connection.browse.catalog.expanded = true;
            let node = Node::new(Object::Database("catalog_preview".into()));
            let database = node.element_id();
            connection.browse.catalog.nodes = vec![connection.connection_queries(), node];
            cx.notify();
            database
        });
        h.settle(cx);
        assert_eq!(preview(cx), closed);
        h.click(cx, database);
        h.update(cx, |view, _, _| {
            let browse = &view.database.connections[index].browse;
            let selected = browse.catalog.selected.as_ref().expect("selected database");
            assert!(matches!(selected, Object::Database(_)));
            assert!(!Node::find(&browse.catalog.nodes, selected).unwrap().loaded);
        });
        assert_eq!(preview(cx), closed);
        let width = cx
            .update_window(h.window.into(), |_, window, cx| {
                let header = window.find(("database-object-column", 0usize)).bounds();
                let handle = window.find(("database-object-column-resize", 0usize));
                assert!(handle.visible());
                let start = handle.bounds().center();
                window.drag(start, start + point(px(64.), px(0.)), cx);
                header.size.width
            })
            .unwrap();
        h.settle(cx);
        h.update(cx, |_, window, _| {
            let first = window.find(("database-object-column", 0usize)).bounds();
            let second = window.find(("database-object-column", 1usize)).bounds();
            assert_eq!(first.size.width, width + px(64.));
            assert_eq!(first.right(), second.left());
        });
    }
}

#[gpui_kit::test]
fn object_column_widths_are_saved_per_connection_and_restored_on_reopen(cx: &mut TestAppContext) {
    use gpui_kit::{point, px};
    use std::time::Duration;

    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let store = crate::ui::Store::at(h.directory.path().join("workspace.sqlite3"));
    for id in ["first", "second"] {
        add_connection(&h, cx, id);
    }
    let database = ("module", 1usize);
    h.click(cx, database);
    let resize = |h: &Harness, cx: &mut TestAppContext, delta| {
        cx.update_window(h.window.into(), |_, window, cx| {
            let start = window
                .find(("database-object-column-resize", 0usize))
                .bounds()
                .center();
            window.drag(start, start + point(px(delta), px(0.)), cx);
        })
        .unwrap();
        h.settle(cx);
    };
    for (index, id, delta, expected) in [(0usize, "first", 64., 294), (1, "second", -56., 174)] {
        h.click(cx, ("database-connection", index));
        resize(&h, cx, delta);
        cx.executor().advance_clock(Duration::from_millis(280));
        h.settle(cx);
        assert_eq!(
            store.load().unwrap().database.object_column_widths[id]["名称"],
            expected
        );
    }

    resize(&h, cx, 24.);
    assert_eq!(
        store.load().unwrap().database.object_column_widths["second"]["名称"],
        174
    );
    let reopened = h.reopen(cx);
    reopened.click(cx, database);
    for (index, expected) in [294., 198.].into_iter().enumerate() {
        reopened.click(cx, ("database-connection", index));
        reopened.update(cx, |_, window, _| {
            assert_eq!(
                window
                    .find(("database-object-column", 0usize))
                    .bounds()
                    .size
                    .width,
                px(expected)
            );
        });
    }
}

#[gpui_kit::test]
fn object_columns_fit_all_rows_on_double_click_and_restore_per_connection(cx: &mut TestAppContext) {
    use super::{Node, Object, Section, TableRef};
    use gpui_kit::{px, size};
    use std::time::Duration;

    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    cx.simulate_window_resize(h.window.into(), size(px(1550.), px(720.)));
    for id in ["first", "second"] {
        add_connection(&h, cx, id);
    }
    let database = ("module", 1usize);
    h.click(cx, database);
    h.click(cx, ("database-connection", 0usize));
    h.update(cx, |view, _, cx| {
        let tables = Object::Folder {
            database: "test".into(),
            section: Section::Tables,
        };
        let mut folder = Node::new(tables.clone());
        let table = |name| {
            Node::new(Object::Table(TableRef {
                database: "test".into(),
                schema: None,
                name,
            }))
        };
        folder.children = (0..40).map(|i| table(format!("t{i:02}"))).collect();
        let mut widest = table(format!("zz_{}_报表", "audit_report_".repeat(7)));
        widest.details = ["0", "", "InnoDB", "", "Note\nAccount archival rules"]
            .map(str::to_owned)
            .to_vec();
        folder.children.push(widest);
        let connection = &mut view.database.connections[0];
        connection.main.connected = true;
        connection.browse.catalog.selected = Some(tables);
        connection.browse.catalog.nodes.push(folder);
        cx.notify();
    });
    h.settle(cx);

    let width = |h: &Harness, cx: &mut TestAppContext, column| {
        h.update(cx, |_, window, _| {
            window
                .find(("database-object-column", column))
                .bounds()
                .size
                .width
        })
    };
    h.update(cx, |_, window, _| {
        assert!(window.find(("database-object-list-row", 0usize)).visible());
        assert!(
            window
                .try_find(("database-object-list-row", 40usize))
                .is_none()
        );
    });
    let comment_before = width(&h, cx, 5usize);
    double_click(&h, cx, ("database-object-column-resize", 5usize));
    let comment = width(&h, cx, 5usize);
    assert!(comment < comment_before && comment > px(70.));
    let name_before = width(&h, cx, 0usize);
    double_click(&h, cx, ("database-object-column-resize", 0usize));
    let name = width(&h, cx, 0usize);
    assert!(name > name_before);
    h.update(cx, |_, window, _| {
        let row = window.within(("database-object-list-row", 0usize));
        for (column, expected) in [(0usize, name), (5, comment)] {
            assert_eq!(
                row.find(("database-object-cell", column))
                    .bounds()
                    .size
                    .width,
                expected
            );
        }
    });
    cx.executor().advance_clock(Duration::from_millis(280));
    h.settle(cx);
    let saved = crate::ui::Store::at(h.directory.path().join("workspace.sqlite3"))
        .load()
        .unwrap();
    assert_eq!(
        px(f32::from(
            saved.database.object_column_widths["first"]["名称"]
        )),
        name
    );
    assert_eq!(
        px(f32::from(
            saved.database.object_column_widths["first"]["注释"]
        )),
        comment
    );

    h.click(cx, ("database-connection", 1usize));
    assert_eq!(width(&h, cx, 0usize), name_before);
    double_click(&h, cx, ("database-object-column-resize", 0usize));
    let header_only = width(&h, cx, 0usize);
    assert!(header_only < name_before);
    let reopened = h.reopen(cx);
    reopened.click(cx, database);
    assert_eq!(width(&reopened, cx, 0usize), header_only);
    reopened.click(cx, ("database-connection", 0usize));
    assert_eq!(width(&reopened, cx, 0usize), name);
    assert_eq!(width(&reopened, cx, 5usize), comment);
}

#[gpui_kit::test]
fn database_categories_show_objects_only_in_the_right_list(cx: &mut TestAppContext) {
    use super::{Node, Object, Section, TableRef};

    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    add_connection(&h, cx, "categories");
    h.click(cx, ("module", 1usize));
    let rows = h.update(cx, |view, _, cx| {
        let connection = &mut view.database.connections[0];
        connection.main.connected = true;
        connection.browse.catalog.expanded = true;
        let mut database = Node::new(Object::Database("catalog".into()));
        database.loaded = true;
        database.expanded = true;
        let objects = [
            Object::Table(TableRef {
                database: "catalog".into(),
                schema: None,
                name: "sample_table".into(),
            }),
            Object::CatalogItem {
                database: "catalog".into(),
                section: Section::Views,
                procedure: false,
                name: "sample_view".into(),
            },
            Object::CatalogItem {
                database: "catalog".into(),
                section: Section::Functions,
                procedure: false,
                name: "sample_function".into(),
            },
            Object::Query {
                database: "catalog".into(),
                index: 0,
                name: "sample_query".into(),
            },
        ];
        database.children = connection.sql_sections("catalog", Vec::new());
        let rows: Vec<_> = database
            .children
            .iter_mut()
            .zip(objects)
            .map(|(category, object)| {
                category.loaded = true;
                let item = Node::new(object);
                let ids = (
                    category.element_id(),
                    SharedString::from(format!("database-disclosure-{}", category.id)),
                    item.element_id(),
                    item.object.name().to_owned(),
                );
                category.children.push(item);
                ids
            })
            .collect();
        connection.browse.catalog.nodes.push(database);
        cx.notify();
        rows
    });
    h.settle(cx);

    for (category, disclosure, item, name) in rows {
        h.click(cx, category.clone());
        h.update(cx, |view, window, _| {
            let browse = &view.database.connections[0].browse;
            assert_eq!(browse.catalog.listed_nodes()[0].object.name(), name);
            assert!(window.find(("database-object-list-row", 0usize)).visible());
            assert!(window.try_find(disclosure.clone()).is_none());
        });
        double_click(&h, cx, category);
        h.update(cx, |_, window, _| {
            assert!(window.try_find(item).is_none());
            assert!(window.find(("database-object-list-row", 0usize)).visible());
        });
    }
}

#[gpui_kit::test]
fn elasticsearch_filter_and_sort_apply_on_the_server_and_follow_pagination(
    cx: &mut TestAppContext,
) {
    use devkit::database::catalog::TABLE_PAGE_SIZE;
    use serde_json::json;

    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let server = nosql_crud_server::EsFixture::new();
    {
        let mut documents = server.documents.lock().unwrap();
        for id in 2..=TABLE_PAGE_SIZE + 1 {
            documents.insert(id.to_string(), (json!({"name":"sample","counter":id}), 1));
        }
    }
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "es-find".into(),
                name: "索引筛选".into(),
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
    let indices = h.update(cx, |view, _, _| {
        view.database.connections[0].browse.catalog.nodes[1].element_id()
    });
    double_click(&h, cx, indices);
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "打开索引");
    h.click(cx, "database-table-next");
    assert_eq!(
        server.searches.lock().unwrap().last().unwrap()["from"],
        TABLE_PAGE_SIZE
    );
    h.click(cx, "database-table-find");
    h.update(cx, |_, window, _| {
        assert!(window.find("es-find-panel").visible())
    });

    let fill = |cx: &mut TestAppContext, index: usize, value: &str| {
        cx.update_window(h.window.into(), |_, window, cx| {
            let field = ("es-find-input", index);
            window.click(field, cx);
            window.press("ctrl-a", cx);
            window.input(value, cx);
        })
        .unwrap();
        h.settle(cx);
    };
    fill(cx, 0, "title contains sample");
    let count = server.searches.lock().unwrap().len();
    h.click(cx, "es-find-apply");
    assert_eq!(server.searches.lock().unwrap().len(), count);
    h.update(cx, |view, _, _| {
        assert!(
            view.database.connections[0].browse.tabs.tables[0]
                .error
                .as_ref()
                .unwrap()
                .contains("MUST")
        );
    });

    for (i, text) in [
        r#"title = sample, metadata.dirId term 260"#,
        r#"tag term "alpha, beta""#,
        "archived term true",
        "createdAt desc, id ASC",
    ]
    .into_iter()
    .enumerate()
    {
        fill(cx, i, text);
    }
    h.click(cx, "es-find-apply");
    let applied = json!({
        "query":{"bool":{
            "must":[{"match":{"title":"sample"}},{"term":{"metadata.dirId":260}}],
            "should":[{"term":{"tag":"alpha, beta"}}],
            "must_not":[{"term":{"archived":true}}]
        }},
        "sort":[{"createdAt":"desc"},{"id":"asc"}],
        "size":TABLE_PAGE_SIZE + 1, "from":0, "seq_no_primary_term":true
    });
    assert_eq!(server.searches.lock().unwrap().last(), Some(&applied));
    h.update(cx, |view, _, _| {
        let page = &view.database.connections[0].browse.tabs.tables[0];
        assert_eq!(page.edits.data().unwrap().1, 0);
        assert!(page.error.is_none());
    });

    fill(cx, 3, "not_sortable asc");
    h.click(cx, "es-find-apply");
    h.update(cx, |view, _, _| {
        let page = &view.database.connections[0].browse.tabs.tables[0];
        assert!(
            page.error
                .as_ref()
                .unwrap()
                .contains("synthetic unsortable field")
        );
        assert_eq!(page.edits.data().unwrap().0.rows.len(), TABLE_PAGE_SIZE);
    });
    h.click(cx, "database-table-next");
    let mut next = applied;
    next["from"] = TABLE_PAGE_SIZE.into();
    assert_eq!(server.searches.lock().unwrap().last(), Some(&next));
    h.click(cx, "database-table-refresh");
    assert_eq!(server.searches.lock().unwrap().last(), Some(&next));

    h.click(cx, "es-find-clear");
    let cleared = json!({
        "query":{"match_all":{}}, "size":TABLE_PAGE_SIZE + 1, "from":0, "seq_no_primary_term":true
    });
    assert_eq!(server.searches.lock().unwrap().last(), Some(&cleared));
    h.update(cx, |view, _, _| {
        let page = &view.database.connections[0].browse.tabs.tables[0];
        assert_eq!(page.edits.data().unwrap().1, 0);
        assert!(page.error.is_none());
    });
}

#[gpui_kit::test]
fn elasticsearch_index_details_width_tracks_drag_and_restores_after_reopen(
    cx: &mut TestAppContext,
) {
    use super::{Node, Object, Workspace};
    use devkit::preferences::DEFAULT_ES_INDEX_DETAILS_WIDTH;
    use gpui_kit::{point, px, size};

    let server = nosql_crud_server::EsFixture::new();
    let mut workspace = Workspace::default();
    workspace.database.connections.push(ConnectionProfile {
        id: "index-details-width".into(),
        name: "索引详情宽度".into(),
        config: server.config(),
        group: None,
        command: String::new(),
    });
    let h = Harness::with_workspace(cx, workspace);
    let wide_window = size(px(1440.), px(940.));
    let row = ("database-object-list-row", 0usize);
    let show_details = |h: &Harness, cx: &mut TestAppContext| {
        h.click(cx, ("module", 1usize));
        choose_connection_menu(h, cx, 0, "打开连接");
        let indices = h.update(cx, |view, _, _| {
            Node::find(
                &view.database.connections[0].browse.catalog.nodes,
                &Object::Database("indices".into()),
            )
            .unwrap()
            .element_id()
        });
        double_click(h, cx, indices);
        h.click(cx, row);
    };
    let width = |h: &Harness, cx: &mut TestAppContext| {
        h.update(cx, |_, window, _| {
            window.find("es-index-details").bounds().size.width
        })
    };
    cx.simulate_window_resize(h.window.into(), wide_window);
    show_details(&h, cx);
    assert_eq!(width(&h, cx), px(f32::from(DEFAULT_ES_INDEX_DETAILS_WIDTH)));

    for target in [380, 580] {
        cx.update_window(h.window.into(), |_, window, cx| {
            let handle = window.find("es-index-details-resize").bounds().center();
            let panel = window.find("es-index-details").bounds();
            window.drag(
                handle,
                point(panel.right() - px(f32::from(target)), handle.y),
                cx,
            );
        })
        .unwrap();
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(280));
        h.settle(cx);
        assert_eq!(width(&h, cx), px(f32::from(target)));
        h.update(cx, |view, _, _| {
            assert_eq!(view.store.load().unwrap().es_index_details_width, target);
        });
    }

    h.click(cx, "es-index-close");
    h.click(cx, row);
    assert_eq!(width(&h, cx), px(580.));
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    h.settle(cx);
    assert!(width(&h, cx) < px(580.));
    cx.simulate_window_resize(h.window.into(), wide_window);
    h.settle(cx);
    assert_eq!(width(&h, cx), px(580.));

    let reopened = h.reopen(cx);
    cx.simulate_window_resize(reopened.window.into(), wide_window);
    show_details(&reopened, cx);
    assert_eq!(width(&reopened, cx), px(580.));
}

#[gpui_kit::test]
fn elasticsearch_index_details_and_data_open_from_the_object_list(cx: &mut TestAppContext) {
    use super::{Cell, Object, TableDelegate};
    use serde_json::json;

    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let server = nosql_crud_server::EsFixture::new();
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "catalog".into(),
                name: "对象浏览".into(),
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
    let (row, arrow) = h.update(cx, |view, window, _| {
        let connection = &view.database.connections[0];
        assert!(connection.main.connected, "{}", connection.main.message);
        let node = &connection.browse.catalog.nodes[1];
        assert!(!node.loaded && !node.expanded && node.children.is_empty());
        assert!(window.find("database-objects").visible());
        assert!(window.try_find("database-query-page").is_none());
        let arrow = SharedString::from(format!("database-disclosure-{}", node.id));
        assert!(window.try_find(arrow.clone()).is_none());
        (node.element_id(), arrow)
    });
    h.click(cx, row.clone());
    h.update(cx, |view, window, _| {
        assert!(!view.database.connections[0].browse.catalog.nodes[1].loaded);
        assert!(window.try_find(arrow.clone()).is_none());
    });
    double_click(&h, cx, row);
    h.update(cx, |view, window, _| {
        let node = &view.database.connections[0].browse.catalog.nodes[1];
        assert!(node.loaded && node.expanded);
        assert!(window.try_find(arrow).is_none());
        assert_eq!(node.children[0].details, ["green", "1", "2kb", "open"]);
        assert!(window.try_find(node.children[0].element_id()).is_none());
    });
    server
        .documents
        .lock()
        .unwrap()
        .insert("2".into(), (json!({"name":"extra"}), 1));
    choose_tree_menu(&h, cx, "database-table-list-body", "刷新");
    h.update(cx, |view, _, _| {
        let browse = &view.database.connections[0].browse;
        assert_eq!(
            browse.catalog.selected.as_ref(),
            Some(&Object::Database("indices".into()))
        );
        assert_eq!(browse.catalog.listed_nodes()[0].details[1], "2");
    });
    server.documents.lock().unwrap().remove("2");
    h.click(cx, ("database-connection", 0usize));
    press(&h, cx, "f5");
    let indices = h.update(cx, |view, _, _| {
        let node = &view.database.connections[0].browse.catalog.nodes[1];
        assert!(node.loaded && node.expanded);
        assert_eq!(node.children[0].details[1], "1");
        node.element_id()
    });
    h.click(cx, indices);
    let row = ("database-object-list-row", 0usize);
    cx.update_window(h.window.into(), |_, window, cx| window.right_click(row, cx))
        .unwrap();
    h.settle(cx);
    h.update(cx, |_, window, _| {
        let menu = window.within("popup-menu");
        assert!(menu.try_find_by_label("查看结构").is_none());
        assert!(menu.find_by_label("打开索引").visible());
    });
    press(&h, cx, "escape");

    let await_details = |cx: &mut TestAppContext| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            h.settle(cx);
            if h.update(cx, |view, _, _| {
                view.database.connections[0]
                    .browse
                    .catalog
                    .index_panel
                    .as_ref()
                    .is_some_and(|pane| !pane.loading())
            }) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "index details did not load"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    h.click(cx, row);
    await_details(cx);
    h.update(cx, |view, window, _| {
        assert!(view.database.connections[0].browse.tabs.tables.is_empty());
        assert_eq!(window.find("es-index-name").label(), Some("items"));
        assert!(window.find("es-index-overview").visible());
        assert_eq!(
            window.find(("es-index-metric", 5usize)).label(),
            Some("活动分片 2")
        );
        let list = window.find("database-objects").bounds();
        let detail = window.find("es-index-details").bounds();
        assert!(list.right() <= detail.left());
    });
    for i in 1..=3usize {
        h.click(cx, ("es-index-tab", i));
        await_details(cx);
        h.update(cx, |_, window, _| {
            assert!(window.find("es-index-json").visible())
        });
    }
    h.click(cx, ("es-index-tab", 0usize));
    await_details(cx);
    h.click(cx, "es-add-alias");
    h.click(cx, "es-alias-cancel");
    assert!(
        !server
            .server
            .trace
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("POST /_aliases "))
    );
    h.click(cx, "es-add-alias");
    cx.update_window(h.window.into(), |_, window, cx| {
        window.input("items_current", cx);
    })
    .unwrap();
    h.settle(cx);
    h.click(cx, "es-alias-confirm");
    await_details(cx);
    h.update(cx, |_, window, _| {
        assert_eq!(
            window.find(("es-index-alias-value", 0usize)).label(),
            Some("items_current")
        );
    });
    let trace = server.server.trace.lock().unwrap().clone();
    for path in [
        "/_cluster/health/items?level=indices",
        "/items/_settings",
        "/items/_mapping",
        "/items/_stats",
    ] {
        assert!(
            trace
                .iter()
                .any(|line| line.starts_with(&format!("GET {path} "))),
            "{path}"
        );
    }
    assert_eq!(
        trace
            .iter()
            .filter(|line| line.starts_with("POST /_aliases "))
            .count(),
        1
    );
    h.click(cx, "es-index-close");
    h.update(cx, |_, window, _| {
        assert!(window.try_find("es-index-details").is_none())
    });
    {
        let mut documents = server.documents.lock().unwrap();
        documents.get_mut("1").unwrap().0 = json!({
            "id": 9223372036854775807i64,
            "metadata": {"dirId":260, "pages":[131,132], "nullable":null},
            "metadata.dirId": "literal key",
            "embedding":[-0.01, 0.02]
        });
        documents.insert(
            "2".into(),
            (json!({"metadata":{"dirId":510},"content":"second"}), 1),
        );
    }
    double_click(&h, cx, row);
    let assert_tab_alignment = |cx: &mut TestAppContext| {
        h.update(cx, |_, window, _| {
            let table = window.find(("database-table-page", 0usize)).bounds();
            let objects = window.find("database-objects-page").bounds();
            assert_eq!(objects.center().y, table.center().y);
        });
    };
    assert_tab_alignment(cx);
    h.update(cx, |view, window, cx| {
        let page = &view.database.connections[0].browse.tabs.tables[0];
        assert_eq!(
            page.edits.data().unwrap().0.columns,
            ["_id", "_source", "_seq_no", "_primary_term"]
        );
        let tables = page.grid.read(cx);
        let grid = tables.delegate();
        let expected = [
            "_id",
            "id",
            "metadata.dirId",
            "metadata.pages",
            "metadata.nullable",
            r"metadata\.dirId",
            "embedding",
            "content",
        ];
        assert_eq!(grid.data.columns, expected);
        let headers: Vec<_> = (0..grid.columns_count(cx))
            .map(|index| grid.column(index, cx).name.to_string())
            .collect();
        assert_eq!(headers, expected);
        assert_eq!(grid.data.rows[0][1].text(), "9223372036854775807");
        assert_eq!(grid.data.rows[0][3].text(), "[131,132]");
        assert_eq!(grid.data.rows[0][4], Cell::Null);
        assert_eq!(grid.data.rows[0][5].text(), "literal key");
        assert_eq!(grid.data.rows[1][3].text(), "—");
        assert_eq!(grid.visible_data(cx).columns, expected);
        assert_eq!(
            window.find(("database-table-page", 0usize)).label(),
            Some(format!("items @indices (127.0.0.1 {}) - 索引", server.server.port).as_str())
        );
    });
    for target in [
        ("database-grid-row-menu", 1usize),
        ("database-grid-cell", 1usize),
    ] {
        cx.update_window(h.window.into(), |_, window, cx| {
            window.right_click(target, cx)
        })
        .unwrap();
        h.settle(cx);
        h.update(cx, |_, window, _| {
            let menu = window.within("popup-menu");
            assert!(menu.try_find_by_label("查看文档…").is_none());
            assert!(menu.find_by_label("编辑文档…").visible());
        });
        press(&h, cx, "escape");
    }
    h.click(cx, "database-objects-page");
    assert_tab_alignment(cx);
    choose_connection_menu(&h, cx, 0, "新建查询");
    let query_tab = ("sql-query-tab", 0usize);
    h.click_with_button(cx, query_tab, gpui_kit::MouseButton::Middle);
    h.update(cx, |view, window, _| {
        assert!(view.database.connections[0].main.connected);
        assert!(window.find("database-objects").visible());
        assert!(window.try_find(query_tab).is_none());
        assert!(window.find(("database-table-page", 0usize)).visible());
    });
    choose_connection_menu(&h, cx, 0, "新建查询");
    let query_tab = ("sql-query-tab", 1usize);
    h.update(cx, |_, window, _| {
        assert!(window.find("query-editor").visible());
        let table = window.find(("database-table-page", 0usize)).bounds();
        let query = window.find(query_tab).bounds();
        assert_eq!(table.center().y, query.center().y);
        assert_eq!(table.right(), query.left());
    });
    choose_connection_menu(&h, cx, 0, "关闭连接");
    h.update(cx, |_, window, _| {
        assert!(window.find("database-objects").visible());
        assert!(window.try_find(query_tab).is_none());
        assert!(
            window
                .try_find(("database-object-list-row", 0usize))
                .is_none()
        );
    });
}

#[gpui_kit::test]
fn database_name_menu_closes_only_the_clicked_database(cx: &mut TestAppContext) {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let server = nosql_crud_server::MongoFixture::new();
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "catalog".into(),
                name: "目录测试".into(),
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
    let (target, sibling, arrow, generation) = h.update(cx, |view, window, _| {
        let connection = &view.database.connections[0];
        assert!(window.find("database-objects-page").visible());
        assert!(window.try_find("database-query-page").is_none());
        assert!(connection.query_tabs.is_empty());
        let nodes = &connection.browse.catalog.nodes[1..];
        assert_eq!(nodes[0].object.name(), "test");
        assert_eq!(nodes[1].object.name(), "archive");
        (
            nodes[0].element_id(),
            nodes[1].element_id(),
            SharedString::from(format!("database-disclosure-{}", nodes[0].id)),
            connection.generation,
        )
    });
    let choose_action = |cx: &mut TestAppContext, label: &str, absent: &str| {
        cx.update_window(h.window.into(), |_, window, cx| {
            window.right_click(target.clone(), cx)
        })
        .unwrap();
        h.settle(cx);
        cx.update_window(h.window.into(), |_, window, cx| {
            let mut menu = window.within("popup-menu");
            assert!(menu.try_find_by_label(absent).is_none());
            assert!(menu.try_find_by_label("关闭连接").is_none());
            let item = menu.find_by_label(label);
            menu.click(item.path().last().unwrap().clone(), cx);
        })
        .unwrap();
        h.settle(cx);
    };
    choose_action(cx, "打开数据库", "关闭数据库");
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "打开集合");
    let (table_token, folder_id) = h.update(cx, |view, _, _| {
        let browse = &view.database.connections[0].browse;
        (
            browse.tabs.tables[0].token,
            browse.catalog.nodes[1].children[0].id,
        )
    });
    h.click(cx, arrow.clone());
    double_click(&h, cx, sibling);
    choose_action(cx, "关闭数据库", "打开数据库");
    h.update(cx, |view, window, _| {
        let connection = &view.database.connections[0];
        assert!(connection.main.connected && connection.main.session.is_some());
        assert_eq!(connection.generation, generation);
        let browse = &connection.browse;
        let closed = &browse.catalog.nodes[1];
        assert!(!closed.loaded && !closed.expanded && closed.children.is_empty());
        assert_eq!(browse.catalog.selected.as_ref(), Some(&closed.object));
        assert!(browse.catalog.nodes[2].loaded && browse.catalog.nodes[2].expanded);
        assert_eq!(browse.tabs.tables[0].token, table_token);
        assert!(window.try_find(arrow.clone()).is_none());
        assert!(
            window
                .try_find(("database-object-list-row", 0usize))
                .is_none()
        );
    });
    h.click(cx, ("database-connection", 0usize));
    choose_tree_menu(&h, cx, "database-table-list-body", "新建查询");
    h.update(cx, |view, window, cx| {
        view.database.connections[0].query_tabs[&0]
            .editor
            .update(cx, |editor, cx| {
                editor.replace_all(r#"{"ping":1}"#, window, cx);
            });
        let connection = &view.database.connections[0];
        assert!(window.try_find("database-query-page").is_none());
        assert!(connection.queries.current[&0].database.is_empty());
        assert_eq!(
            connection.query_tabs[&0].editor.read(cx).value().as_ref(),
            r#"{"ping":1}"#
        );
        assert!(view.database.snapshot().queries.is_empty());
    });
    choose_query_database(&h, cx, "test");
    h.click(cx, "database-execute");
    h.update(cx, |view, _, _| {
        let connection = &view.database.connections[0];
        let query = &connection.query_tabs[&0];
        assert_eq!(connection.queries.current[&0].database, "test");
        assert!(!query.error, "{}", query.message);
        assert!(!query.execution.results.is_empty());
    });
    choose_action(cx, "打开数据库", "关闭数据库");
    h.update(cx, |view, window, _| {
        let nodes = &view.database.connections[0].browse.catalog.nodes[1..];
        assert!(nodes[0].loaded && nodes[0].expanded);
        assert_ne!(nodes[0].children[0].id, folder_id);
        assert!(nodes[1].loaded && nodes[1].expanded);
        assert!(window.find(arrow).visible());
        assert!(window.find(("database-object-list-row", 0usize)).visible());
    });
}

#[gpui_kit::test]
fn connection_row_menu_manages_the_clicked_profile_and_offline_rows_have_no_arrow(
    cx: &mut TestAppContext,
) {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let server = nosql_crud_server::EsFixture::new();
    h.update(cx, |view, window, cx| {
        let profile = ConnectionProfile {
            id: "target".into(),
            name: "目标连接".into(),
            config: server.config(),
            command: String::new(),
            group: None,
        };
        view.database
            .connections
            .push(DatabaseConnection::new(profile, window, cx));
    });
    add_connection(&h, cx, "other");
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "编辑连接");
    h.update(cx, |view, window, cx| {
        let form = view.database.form.as_ref().unwrap();
        assert_eq!(form.editing.as_deref(), Some("target"));
        form.name
            .update(cx, |state, cx| state.set_value("新名称", window, cx));
    });
    h.click(cx, "database-form-save");
    h.update(cx, |view, _, _| {
        assert_eq!(view.database.connections[0].profile.name, "新名称");
        assert!(view.database.connections[0].main.session.is_none());
    });
    cx.update_window(h.window.into(), |_, window, cx| {
        assert!(
            window
                .try_find(("database-expand-connection", 0usize))
                .is_none()
        );
        for id in [
            "database-connect",
            "database-disconnect",
            "database-edit",
            "database-remove",
        ] {
            assert!(window.try_find(id).is_none(), "{id}");
        }
        window.double_click(("database-connection", 0usize), cx);
    })
    .unwrap();
    h.settle(cx);
    h.click(cx, ("database-expand-connection", 0usize));
    choose_connection_menu(&h, cx, 0, "编辑连接");
    h.click(cx, "database-form-save");
    h.update(cx, |view, _, _| {
        assert!(view.database.connections[0].main.connected)
    });
    h.click(cx, ("database-connection", 1usize));
    choose_connection_menu(&h, cx, 0, "关闭连接");
    h.update(cx, |view, _, _| {
        let connection = &view.database.connections[0];
        assert!(!connection.main.connected);
        assert!(connection.main.session.is_none() && connection.browse.catalog.nodes.is_empty());
        assert_eq!(view.database.connections[1].generation, 0);
    });
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(
            window
                .try_find(("database-expand-connection", 0usize))
                .is_none()
        );
    })
    .unwrap();
    choose_connection_menu(&h, cx, 1, "删除连接");
    assert!(h.confirmation(cx).unwrap().0.contains("other"));
    h.answer_confirmation(cx, "删除连接");
    h.settle(cx);
    let saved = super::super::Store::at(h.directory.path().join("workspace.sqlite3"))
        .load()
        .unwrap();
    assert_eq!(saved.database.connections.len(), 1);
    assert_eq!(saved.database.connections[0].id, "target");
    assert_eq!(saved.database.active_connection.as_deref(), Some("target"));
    choose_connection_menu(&h, cx, 0, "新建连接…");
    h.update(cx, |v, _, cx| {
        let form = v.database.form.as_ref().unwrap();
        assert_eq!(form.connection_type, ConnectionType::Elasticsearch);
        assert!(form.editing.is_none() && form.name.read(cx).value().is_empty());
    });
    h.click(cx, "database-form-cancel");
    choose_connection_menu(&h, cx, 0, "复制连接…");
    h.click(cx, "database-form-save");
    h.update(cx, |v, _, _| {
        let profiles = &v.database.connections;
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[0].profile.name, "新名称");
        assert_eq!(profiles[1].profile.name, "新名称 - 副本");
        assert_ne!(profiles[0].profile.id, profiles[1].profile.id);
        assert_eq!(
            profiles[0].profile.config.endpoint(),
            profiles[1].profile.config.endpoint()
        );
        assert!(!profiles[1].main.connected);
    });
}

#[gpui_kit::test]
fn close_waits_for_alias_writes_and_query_execution(cx: &mut TestAppContext) {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    add_connection(&h, cx, "active");
    h.update(cx, |view, window, cx| {
        view.database.connections[0]
            .browse
            .operations
            .index_alias_write = true;
        view.request_close(window, cx);
        assert!(!view.saves.busy(), "exit started during alias write");
        let c = &mut view.database.connections[0];
        c.browse.operations.index_alias_write = false;
        let query = c.queries.insert(SqlDraft::default());
        let mut pane = super::CommandPane::new(
            "active".into(),
            Some(query),
            "sql",
            String::new(),
            Some(view.database.tabs.allocate()),
            window,
            cx,
        );
        pane.connected = true;
        pane.busy = true;
        c.query_tabs.insert(query, pane);
        view.request_close(window, cx);
        assert!(!view.saves.busy(), "exit started during query execution");
        view.database.connections[0]
            .query_tabs
            .get_mut(&query)
            .unwrap()
            .busy = false;
        view.request_close(window, cx);
        assert!(view.saves.busy());
    });
    crate::ui::test_support::wait_for_close(cx, h.window.into());
}

#[gpui_kit::test]
fn failed_connection_and_group_deletes_keep_the_session_and_drafts(cx: &mut TestAppContext) {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    add_connection(&h, cx, "member");
    h.click(cx, ("module", 1usize));
    h.update(cx, |view, _, cx| {
        view.database.groups.push(super::ConnectionGroup {
            id: "group".into(),
            name: "group".into(),
            collapsed: false,
        });
        let c = &mut view.database.connections[0];
        c.profile.group = Some("group".into());
        c.main.connected = true;
        c.queries.insert(SqlDraft {
            command: "SELECT 1".into(),
            ..Default::default()
        });
        c.queries.saved = c.queries.current.clone();
        view.persist(cx);
    });
    h.settle(cx);
    let path = h.directory.path().join("workspace.sqlite3");
    let reader = devkit::workspace::Store::at(path.clone());
    let before = reader.load().unwrap().database;
    let lock = rusqlite::Connection::open(path).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    for label in ["删除连接", "删除分组"] {
        if label == "删除连接" {
            h.update(cx, |view, window, cx| {
                view.database_actions()
                    .confirm_remove_database("member", window, cx)
            });
        } else {
            choose_tree_menu(&h, cx, "database-group-header-0", "删除组");
        }
        h.answer_confirmation(cx, label);
        h.settle(cx);
        h.update(cx, |view, _, _| {
            assert!(view.status.error);
            assert_eq!(view.database.snapshot(), before);
            assert!(view.database.connections[0].main.connected);
        });
        assert_eq!(reader.load().unwrap().database, before);
    }
    lock.execute_batch("ROLLBACK").unwrap();
    choose_tree_menu(&h, cx, "database-group-header-0", "删除组");
    h.answer_confirmation(cx, "删除分组");
    h.settle(cx);
    let saved = reader.load().unwrap().database;
    assert!(saved.connections.is_empty());
    assert!(saved.groups.is_empty());
    assert!(saved.queries.is_empty());
    assert!(saved.active_connection.is_none());
    h.update(cx, |view, _, _| {
        assert!(!view.status.error);
        assert_eq!(view.database.snapshot(), saved);
    });
}

#[gpui_kit::test]
fn delete_key_removes_only_the_focused_connection_after_confirmation(cx: &mut TestAppContext) {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    add_connection(&h, cx, "keep");
    add_connection(&h, cx, "target");
    h.click(cx, ("module", 1usize));
    let child = h.update(cx, |view, _, cx| {
        let c = &mut view.database.connections[1];
        c.main.connected = true;
        c.browse.catalog.expanded = true;
        let mut node = super::Node::new(super::Object::Database("catalog".into()));
        node.loaded = true;
        let child = node.element_id();
        c.browse.catalog.nodes.push(node);
        cx.notify();
        child
    });
    h.settle(cx);
    h.click(cx, child);
    press(&h, cx, "delete");
    assert!(h.confirmation(cx).is_none());

    let search = "database-connection-search";
    enter_name(&h, cx, search, "target");
    press(&h, cx, "ctrl-a");
    press(&h, cx, "delete");
    assert!(h.confirmation(cx).is_none());
    h.update(cx, |view, _, cx| {
        assert!(view.database.sidebar.search.read(cx).value().is_empty())
    });

    h.click(cx, ("database-connection", 1usize));
    press(&h, cx, "delete");
    assert!(h.confirmation(cx).unwrap().0.contains("target"));
    h.answer_confirmation(cx, "取消");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert_eq!(view.database.connections.len(), 2)
    });
    press(&h, cx, "delete");
    h.update(cx, |view, _, _| {
        view.database.connections[1].main.busy = true
    });
    h.answer_confirmation(cx, "删除连接");
    cx.run_until_parked();
    h.update(cx, |view, _, _| {
        assert_eq!(view.database.connections.len(), 2);
        view.database.connections[1].main.busy = false;
    });
    press(&h, cx, "delete");
    h.answer_confirmation(cx, "删除连接");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        let saved = view.store.load().unwrap().database;
        assert_eq!(saved.connections.len(), 1);
        assert_eq!(saved.connections[0].id, "keep");
        assert_eq!(saved.active_connection.as_deref(), Some("keep"));
    });
}

#[gpui_kit::test]
fn password_survives_reload_rotation_and_clear(cx: &mut TestAppContext) {
    use super::super::{DatabaseState, Store, Tool};
    use base64::{Engine, engine::general_purpose::STANDARD};
    let h = Harness::new(cx, Tool::Base64, "");
    let server = nosql_server::Server::new(nosql_server::elasticsearch);
    let path = h.directory.path().join("workspace.sqlite3");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    h.click(
        cx,
        (
            "database-form-driver",
            ConnectionType::Elasticsearch as usize,
        ),
    );
    for (step, password) in ["示例-first", "示例-updated", ""].into_iter().enumerate() {
        if step > 0 {
            choose_connection_menu(&h, cx, 0, "编辑连接");
        }
        h.update(cx, |view, window, cx| {
            let form = view.database.form.as_ref().unwrap();
            form.port.update(cx, |state, cx| {
                state.set_value(server.port.to_string(), window, cx)
            });
            form.user
                .update(cx, |state, cx| state.set_value("fixture", window, cx));
            form.password
                .update(cx, |state, cx| state.set_value(password, window, cx));
        });
        if step == 1 {
            let before = std::fs::read(&path).unwrap();
            h.update(cx, |view, _, _| {
                view.store = Store::at(path.join("invalid-destination"));
            });
            h.click(cx, "database-form-save");
            h.update(cx, |view, _, _| {
                let form = view.database.form.as_ref().unwrap();
                assert!(
                    form.feedback.is_error()
                        && form.feedback.message().contains("保存数据库连接失败")
                );
                assert!(view.database.connections[0].saved_password() == "示例-first");
                view.store = Store::at(path.clone());
            });
            assert!(std::fs::read(&path).unwrap() == before);
        }
        h.click(cx, "database-form-save");
        let loaded = Store::at(path.clone()).load().unwrap().database;
        assert_eq!(loaded.connections.len(), 1);
        assert_eq!(
            loaded
                .passwords
                .get(&loaded.connections[0].id)
                .map(|value| value.as_str()),
            (!password.is_empty()).then_some(password)
        );
        h.update(cx, |view, window, cx| {
            view.database = DatabaseState::new(loaded, window, cx);
            assert!(!view.database.connections[0].main.connected);
        });
        server.trace.lock().unwrap().clear();
        choose_connection_menu(&h, cx, 0, "打开连接");
        h.update(cx, |view, _, _| {
            let pane = &view.database.connections[0].main;
            assert!(pane.connected, "{}", pane.message);
        });
        let header = format!("Basic {}", STANDARD.encode(format!("fixture:{password}")));
        server.wait_for(|request| {
            request.lines().any(|line| {
                line.split_once(':').is_some_and(|(name, value)| {
                    name.eq_ignore_ascii_case("authorization") && value.trim() == header
                })
            })
        });
        choose_connection_menu(&h, cx, 0, "关闭连接");
        choose_connection_menu(&h, cx, 0, "编辑连接");
        h.update(cx, |view, _, cx| {
            assert!(
                view.database
                    .form
                    .as_ref()
                    .unwrap()
                    .password
                    .read(cx)
                    .value()
                    == password
            );
        });
        h.click(cx, "database-form-cancel");
    }
}
fn name_group(h: &Harness, cx: &mut TestAppContext, name: &str) {
    h.update(cx, |view, window, cx| {
        view.database
            .group_editor
            .as_ref()
            .unwrap()
            .name
            .update(cx, |state, cx| state.set_value(name, window, cx));
    });
    press(h, cx, "enter");
}
fn drag(h: &Harness, cx: &mut TestAppContext, target: impl Into<gpui_kit::ElementId>) {
    let target = target.into();
    cx.update_window(h.window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.drag_to(("database-connection", 0usize), target, cx);
    })
    .unwrap();
    h.settle(cx);
}

#[gpui_kit::test]
fn connection_search_filters_groups_and_root_connections_without_changing_selection(
    cx: &mut TestAppContext,
) {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    for name in ["Orders", "Warehouse", "Local"] {
        add_connection(&h, cx, name);
    }
    h.click(cx, ("module", 1usize));
    h.update(cx, |view, _, cx| {
        view.database.groups.push(super::ConnectionGroup {
            id: "team".into(),
            name: "开发组".into(),
            collapsed: true,
        });
        let connections = &mut view.database.connections;
        for c in &mut connections[..2] {
            c.profile.group = Some("team".into());
        }
        let ConnectionConfig::Mysql { server: config, .. } = &mut connections[0].profile.config
        else {
            unreachable!()
        };
        config.host = "Db.Example.test".into();
        config.user = "Analyst".into();
        connections[2].profile.config = ConnectionConfig::Sqlite(super::SqliteConfig {
            path: h.directory.path().join("sample.sqlite"),
        });
        cx.notify();
    });
    h.settle(cx);
    let field = "database-connection-search";
    for (query, rows, group_visible) in [
        (" oRDeRs ", [true, false, false], true),
        ("db.example.test:3306", [true, false, false], true),
        ("anaLYSt", [true, false, false], true),
        ("开发", [true, true, false], true),
        ("sample.SQLITE", [false, false, true], false),
        ("absent", [false; 3], false),
    ] {
        enter_name(&h, cx, field, query);
        h.settle(cx);
        h.update(cx, |view, window, _| {
            assert_eq!(
                window.try_find("database-group-header-0").is_some(),
                group_visible,
                "{query}"
            );
            for (i, visible) in rows.into_iter().enumerate() {
                assert_eq!(
                    window.try_find(("database-connection", i)).is_some(),
                    visible,
                    "{query}"
                );
            }
            assert_eq!(
                window.try_find("database-search-empty").is_some(),
                !group_visible && !rows.contains(&true)
            );
            assert_eq!(view.database.active.as_deref(), Some("Local"));
            assert!(view.database.groups[0].collapsed);
        });
    }
    press(&h, cx, "ctrl-a");
    press(&h, cx, "backspace");
    h.update(cx, |_, window, _| {
        assert!(window.find("database-group-header-0").visible());
        assert!(window.try_find(("database-connection", 0usize)).is_none());
        assert!(window.find(("database-connection", 2usize)).visible());
    });
}

#[gpui_kit::test]
fn collapse_all_folds_filtered_groups_and_cached_descendants(cx: &mut TestAppContext) {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    add_connection(&h, cx, "member");
    h.click(cx, ("module", 1usize));
    let (root_id, folder_id) = h.update(cx, |view, _, cx| {
        view.database.groups.push(super::ConnectionGroup {
            id: "g".into(),
            name: "Group".into(),
            collapsed: false,
        });
        let c = &mut view.database.connections[0];
        c.profile.group = Some("g".into());
        c.main.connected = true;
        c.browse.catalog.expanded = true;
        let mut root = super::Node::new(super::Object::Database("sample".into()));
        root.expanded = true;
        root.loaded = true;
        let mut folder = super::Node::new(super::Object::Folder {
            database: "sample".into(),
            section: super::Section::Tables,
        });
        folder.loaded = true;
        let ids = (root.element_id(), folder.element_id());
        c.browse.catalog.selected = Some(folder.object.clone());
        root.children.push(folder);
        c.browse.catalog.nodes.push(root);
        cx.notify();
        ids
    });
    enter_name(&h, cx, "database-connection-search", "member");
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert!(window.find(folder_id.clone()).visible())
    });
    h.click(cx, "database-collapse-all");
    h.update(cx, |view, window, _| {
        assert!(window.try_find(("database-connection", 0usize)).is_none());
        assert!(view.store.load().unwrap().database.groups[0].collapsed);
        let c = &view.database.connections[0];
        assert!(c.main.connected);
        assert_eq!(
            c.browse.catalog.selected.as_ref(),
            Some(&c.browse.catalog.nodes[0].children[0].object)
        );
        assert!(c.browse.catalog.nodes[0].loaded && c.browse.catalog.nodes[0].children[0].loaded);
        assert!(!c.browse.catalog.nodes[0].expanded);
    });
    h.click(cx, ("database-group-disclosure", 0usize));
    h.update(cx, |_, window, _| {
        assert!(window.try_find(root_id.clone()).is_none())
    });
    h.click(cx, ("database-expand-connection", 0usize));
    h.update(cx, |_, window, _| {
        assert!(window.find(root_id).visible());
        assert!(window.try_find(folder_id).is_none());
    });
}

#[gpui_kit::test]
fn database_sidebar_pin_reclaims_space_and_remembers_the_mode(cx: &mut TestAppContext) {
    use gpui_kit::{
        AppContext, ElementId, MouseButton, MouseExitEvent, PlatformInput, point, px,
        test::ClickOptions,
    };

    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    let database = ("module", 1usize);
    let sidebar = ("module-explorer", 1usize);
    let center = ("module-workspace", 1usize);
    let pin = "database-pin-sidebar";
    let edge = "database-sidebar-edge";
    let hover = |h: &Harness, cx: &mut TestAppContext, target: ElementId| {
        cx.update_window(h.window.into(), |_, window, cx| window.hover(target, cx))
            .unwrap();
        h.settle(cx);
    };
    let reveal = |h: &Harness, cx: &mut TestAppContext| hover(h, cx, edge.into());
    h.click(cx, database);
    let pinned_width = px(325.);
    cx.update_window(h.window.into(), |_, window, cx| {
        assert!(window.try_find(edge).is_none());
        let bounds = window.find(sidebar).bounds();
        window.drag(
            point(bounds.right(), bounds.center().y),
            point(bounds.left() + pinned_width, bounds.center().y),
            cx,
        );
    })
    .unwrap();
    h.settle(cx);
    h.click(cx, pin);
    let (full, saved) = h.update(cx, |view, window, _| {
        assert!(window.try_find(sidebar).is_none());
        let saved = view.store.load().unwrap();
        assert!(saved.database.sidebar_auto_hide);
        (window.find(center).bounds(), saved)
    });
    h.click(cx, database);
    h.update(cx, |_, window, _| {
        assert!(window.try_find(sidebar).is_none());
        let bounds = window.find(edge).bounds();
        assert!(bounds.left() < full.left() && bounds.right() > full.left());
        assert_eq!(bounds.top(), full.top());
        assert_eq!(bounds.bottom(), full.bottom());
    });
    reveal(&h, cx);
    h.update(cx, |_, window, _| {
        assert_eq!(window.find(sidebar).bounds().size.width, pinned_width);
        assert_eq!(window.find(center).bounds(), full);
    });
    hover(&h, cx, "database-connection-search".into());
    h.update(cx, |_, window, _| assert!(window.find(sidebar).visible()));
    h.click(cx, "database-connection-search");
    h.update(cx, |_, window, _| assert!(window.find(sidebar).visible()));
    let mut targets = vec!["database-objects".into(), database.into()];
    if h.update(cx, |_, w, _| w.try_find("title-bar").is_some()) {
        targets.push("title-bar".into());
    }
    for target in targets {
        hover(&h, cx, target);
        h.update(cx, |_, window, _| {
            assert!(window.try_find(sidebar).is_none())
        });
        reveal(&h, cx);
    }
    cx.update_window(h.window.into(), |_, window, cx| {
        let blank = window.find("database-tree-blank").bounds();
        window.click_with_options(
            "database-tree-blank",
            ClickOptions::new()
                .with_button(MouseButton::Right)
                .with_offset(point(blank.size.width - px(8.), px(20.))),
            cx,
        );
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert!(
            window.find("popup-menu").bounds().center().x > window.find(sidebar).bounds().right()
        );
    });
    hover(&h, cx, "popup-menu".into());
    h.update(cx, |_, window, _| {
        assert!(window.find("popup-menu").visible());
        assert!(window.find(sidebar).visible());
    });
    press(&h, cx, "escape");
    hover(&h, cx, "database-connection-search".into());
    cx.update_window(h.window.into(), |_, window, cx| {
        window.dispatch_event(
            PlatformInput::MouseExited(MouseExitEvent {
                position: point(px(-1.), px(100.)),
                ..Default::default()
            }),
            cx,
        );
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert!(window.try_find(sidebar).is_none())
    });
    reveal(&h, cx);
    h.click(cx, pin);
    hover(&h, cx, "database-objects".into());
    h.update(cx, |view, window, _| {
        assert_eq!(window.find(sidebar).bounds().size.width, pinned_width);
        assert_eq!(
            window.find(center).bounds().left(),
            full.left() + pinned_width
        );
        assert!(!view.store.load().unwrap().database.sidebar_auto_hide);
    });
    let reopened = Harness::with_workspace(cx, saved);
    reopened.click(cx, database);
    reopened.update(cx, |_, window, _| {
        assert!(window.try_find(sidebar).is_none())
    });
    reveal(&reopened, cx);
    reopened.update(cx, |_, window, _| {
        assert!(window.find(pin).visible());
        assert_eq!(window.find(sidebar).bounds().size.width, pinned_width);
    });
}

#[gpui_kit::test]
fn group_arrow_single_click_and_header_double_click_toggle_the_member_row(cx: &mut TestAppContext) {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    add_connection(&h, cx, "member");
    h.click(cx, ("module", 1usize));
    let header = "database-group-header-0";
    let arrow = ("database-group-disclosure", 0usize);
    let member = ("database-connection", 0usize);
    choose_tree_menu(&h, cx, "database-tree-blank", "新建组");
    name_group(&h, cx, "开发");
    drag(&h, cx, header);

    let assert_rows = |cx: &mut TestAppContext, group_selected: bool, collapsed: bool| {
        h.update(cx, |view, window, _| {
            assert_eq!(view.database.active.as_deref(), Some("member"));
            assert_eq!(view.database.groups[0].collapsed, collapsed);
            assert_eq!(window.try_find(member).is_none(), collapsed);
            let palette = super::super::Palette::new(view.workspace.dark);
            let quads = window.painted_quads();
            let row_color = |id: gpui_kit::ElementId| {
                let bounds = window.find(id).bounds();
                assert_eq!(bounds.size.height, gpui_kit::px(20.));
                let bounds = bounds.scale(window.scale_factor());
                quads
                    .iter()
                    .find(|q| q.bounds == bounds)
                    .unwrap()
                    .background
            };
            let color = |selected| {
                if selected {
                    palette.tint
                } else {
                    palette.background
                }
            };
            assert_eq!(row_color(header.into()), color(group_selected).into());
            if !collapsed {
                assert_eq!(row_color(member.into()), color(!group_selected).into());
            }
        });
    };
    h.click(cx, member);
    assert_rows(cx, false, false);
    h.click(cx, arrow);
    assert_rows(cx, true, true);
    h.click(cx, arrow);
    assert_rows(cx, true, false);
    h.click(cx, member);
    h.click(cx, header);
    assert_rows(cx, true, false);
    double_click(&h, cx, header);
    assert_rows(cx, true, true);
    h.click(cx, header);
    assert_rows(cx, true, true);
    double_click(&h, cx, header);
    assert_rows(cx, true, false);
    cx.update_window(h.window.into(), |_, window, cx| {
        window.right_click(member, cx)
    })
    .unwrap();
    h.settle(cx);
    press(&h, cx, "escape");
    assert_rows(cx, false, false);
    double_click(&h, cx, arrow);
    assert_rows(cx, true, true);
}

#[gpui_kit::test]
fn connection_group_submenus_move_the_clicked_profile(cx: &mut TestAppContext) {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    add_connection(&h, cx, "first");
    add_connection(&h, cx, "second");
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 1, "管理组");
    press(&h, cx, "enter");
    name_group(&h, cx, "测试组");
    h.update(cx, |w, _, _| {
        assert!(w.database.connections[0].profile.group.is_none());
        assert_eq!(
            w.database.connections[1].profile.group.as_ref(),
            Some(&w.database.groups[0].id)
        );
    });
    choose_connection_menu(&h, cx, 1, "管理组");
    press(&h, cx, "down");
    press(&h, cx, "down");
    press(&h, cx, "enter");
    h.update(cx, |w, _, _| {
        assert!(w.database.connections[1].profile.group.is_none())
    });
    choose_connection_menu(&h, cx, 0, "管理组");
    press(&h, cx, "down");
    press(&h, cx, "right");
    press(&h, cx, "enter");
    h.update(cx, |w, _, _| {
        assert_eq!(
            w.database.snapshot().connections[0].group.as_ref(),
            Some(&w.database.groups[0].id)
        )
    });
}

#[gpui_kit::test]
fn groups_support_native_drag_rename_remove_and_persistence_without_losing_sessions(
    cx: &mut TestAppContext,
) {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "原工具草稿");
    add_connection(&h, cx, "first");
    add_connection(&h, cx, "second");
    h.update(cx, |view, _, _| {
        for connection in &mut view.database.connections {
            let id = connection.queries.insert(SqlDraft {
                database: "test-only".into(),
                command: format!("SELECT '{}' AS draft", connection.profile.id),
                ..Default::default()
            });
            connection
                .queries
                .saved
                .insert(id, connection.queries.current[&id].clone());
        }
    });
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建组");
    name_group(&h, cx, "开发环境");
    drag(&h, cx, "database-group-header-0");
    let first_group = h.update(cx, |view, _, _| {
        let group = &view.database.groups[0];
        let connection = &view.database.connections[0];
        assert_eq!(connection.profile.group.as_deref(), Some(group.id.as_str()));
        assert_eq!(connection.password, "SYNTHETIC_GROUP_SESSION_PASSWORD");
        assert_eq!(connection.generation, 0);
        assert_eq!(
            connection.queries.saved[&0].command,
            "SELECT 'first' AS draft"
        );
        group.id.clone()
    });
    choose_tree_menu(&h, cx, "database-group-header-0", "重命名");
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(
            window
                .within(("database-group", 0usize))
                .find("database-group-editor")
                .visible()
        );
    })
    .unwrap();
    name_group(&h, cx, "测试环境");
    h.update(cx, |view, _, _| {
        assert_eq!(view.database.groups[0].id, first_group);
        assert_eq!(view.database.groups[0].name, "测试环境");
    });
    press(&h, cx, "f2");
    press(&h, cx, "delete");
    h.update(cx, |view, _, cx| {
        assert!(
            view.database
                .group_editor
                .as_ref()
                .unwrap()
                .name
                .read(cx)
                .value()
                .is_empty()
        )
    });
    assert!(!h.confirmation(cx).is_some());
    press(&h, cx, "escape");
    h.update(cx, |view, _, _| {
        assert!(view.database.group_editor.is_none());
        assert_eq!(view.database.groups[0].name, "测试环境");
    });
    choose_tree_menu(&h, cx, "database-tree-blank", "新建组");
    name_group(&h, cx, "");
    h.update(cx, |view, _, _| {
        assert!(
            view.database
                .group_editor
                .as_ref()
                .unwrap()
                .error
                .contains("不能为空")
        )
    });
    name_group(&h, cx, "测试环境");
    h.update(cx, |view, _, _| {
        assert!(
            view.database
                .group_editor
                .as_ref()
                .unwrap()
                .error
                .contains("已存在")
        )
    });
    name_group(&h, cx, "生产环境");
    h.update(cx, |view, _, cx| {
        view.database.groups[1].collapsed = true;
        cx.notify();
    });
    drag(&h, cx, "database-group-header-1");
    h.update(cx, |view, _, _| {
        assert!(view.database.groups[1].collapsed);
        assert_eq!(
            view.database.connections[0].profile.group.as_deref(),
            Some(view.database.groups[1].id.as_str())
        );
    });
    double_click(&h, cx, "database-group-header-1");
    drag(&h, cx, "database-tree-blank");
    h.update(cx, |view, _, _| {
        assert!(view.database.connections[0].profile.group.is_none())
    });
    drag(&h, cx, "database-group-header-1");
    add_connection(&h, cx, "third");
    cx.update_window(h.window.into(), |_, window, cx| {
        window.drag_to(
            ("database-connection", 2usize),
            "database-group-header-1",
            cx,
        );
    })
    .unwrap();
    h.settle(cx);
    choose_tree_menu(&h, cx, "database-group-header-1", "删除组");
    let (title, detail) = h.confirmation(cx).unwrap();
    assert!(title.contains("生产环境"));
    assert!(detail.contains("2 个本地连接配置"));
    h.answer_confirmation(cx, "取消");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert_eq!(view.database.groups.len(), 2);
        assert_eq!(view.database.connections.len(), 3);
        assert_eq!(
            view.database.connections[2].profile.group.as_ref(),
            Some(&view.database.groups[1].id)
        );
    });
    press(&h, cx, "delete");
    assert!(h.confirmation(cx).is_some());
    h.answer_confirmation(cx, "删除分组");
    h.settle(cx);
    h.update(cx, |view, _, cx| {
        assert_eq!(view.database.connections.len(), 1);
        assert_eq!(view.database.groups.len(), 1);
        assert!(view.database.connections[0].profile.group.is_none());
        assert_eq!(view.database.active.as_deref(), Some("second"));
        assert_eq!(
            view.database.connections[0].queries.saved[&0].command,
            "SELECT 'second' AS draft"
        );
        assert_eq!(view.tools.tabs[0].input.read(cx).value(), "原工具草稿");
    });
    let saved = super::super::Store::at(h.directory.path().join("workspace.sqlite3"))
        .load()
        .unwrap();
    assert_eq!(saved.database.groups[0].name, "测试环境");
    assert_eq!(saved.database.connections.len(), 1);
    assert_eq!(saved.database.connections[0].id, "second");
    assert!(saved.database.connections[0].group.is_none());
    assert!(
        !crate::ui::test_support::workspace_bytes_text(
            h.directory.path().join("workspace.sqlite3")
        )
        .contains("SYNTHETIC_GROUP_SESSION_PASSWORD")
    );
    h.click(cx, "database-group-header-0");
    press(&h, cx, "delete");
    assert!(h.confirmation(cx).unwrap().1.contains("为空"));
    h.answer_confirmation(cx, "删除分组");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert!(view.database.groups.is_empty());
        assert_eq!(view.database.active.as_deref(), Some("second"));
    });
}

#[gpui_kit::test]
fn group_delete_rechecks_members_and_running_operations_before_removing_anything(
    cx: &mut TestAppContext,
) {
    let h = Harness::new(cx, crate::ui::Tool::Base64, "");
    add_connection(&h, cx, "moving");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建组");
    name_group(&h, cx, "临时");
    press(&h, cx, "delete");
    assert!(h.confirmation(cx).unwrap().1.contains("为空"));
    h.update(cx, |view, _, cx| {
        view.move_database_connection("moving", Some(view.database.groups[0].id.clone()), cx);
    });
    h.answer_confirmation(cx, "删除分组");
    h.settle(cx);
    assert!(h.confirmation(cx).unwrap().1.contains("1 个本地连接配置"));
    h.update(cx, |view, _, _| {
        view.database.connections[0].main.busy = true
    });
    h.answer_confirmation(cx, "删除分组");
    cx.run_until_parked();
    assert!(h.confirmation(cx).unwrap().1.contains("正在进行"));
    h.answer_confirmation(cx, "知道了");
    h.update(cx, |view, _, _| {
        assert_eq!(view.database.connections.len(), 1);
        assert_eq!(view.database.groups.len(), 1);
        view.database.connections[0].main.busy = false;
    });
    h.settle(cx);
    h.click(cx, ("database-connection", 0usize));
    press(&h, cx, "f2");
    press(&h, cx, "delete");
    assert!(h.confirmation(cx).unwrap().0.contains("moving"));
    h.answer_confirmation(cx, "取消");
    h.update(cx, |view, _, _| {
        assert!(view.database.group_editor.is_none())
    });
}

#[gpui_kit::test]
#[ignore = "requires disposable MySQL and PostgreSQL servers"]
fn query_database_picker_changes_live_session_and_restores_draft(cx: &mut TestAppContext) {
    check_query_database_pickers(cx, &[ConnectionType::Mysql, ConnectionType::Postgres]);
}

#[gpui_kit::test]
#[ignore = "requires a disposable MariaDB instance"]
fn mariadb_system_objects_live(cx: &mut TestAppContext) {
    check_query_database_pickers(cx, &[ConnectionType::Mariadb]);
}

#[gpui_kit::test]
#[ignore = "requires a disposable KingbaseES instance with visible system catalogs"]
fn kingbase_system_objects_live(cx: &mut TestAppContext) {
    check_query_database_pickers(cx, &[ConnectionType::Kingbase]);
}

fn check_query_database_pickers(cx: &mut TestAppContext, types: &[ConnectionType]) {
    for &ty in types {
        let (prefix, system_db, config): (_, _, fn(ServerConfig) -> ConnectionConfig) = match ty {
            ConnectionType::Mariadb => (
                "DEVKIT_TEST_MARIADB",
                "information_schema",
                ConnectionConfig::mariadb,
            ),
            ConnectionType::Kingbase => (
                "DEVKIT_TEST_KINGBASE",
                "security",
                ConnectionConfig::kingbase,
            ),
            ConnectionType::Mysql => (
                "DEVKIT_TEST_MYSQL",
                "information_schema",
                ConnectionConfig::mysql,
            ),
            ConnectionType::Postgres => (
                "DEVKIT_TEST_POSTGRES",
                "postgres",
                ConnectionConfig::postgres,
            ),
            _ => unreachable!(),
        };
        let postgres = matches!(ty, ConnectionType::Kingbase | ConnectionType::Postgres);
        let value = |name| {
            std::env::var(format!("{prefix}_{name}"))
                .expect("missing disposable database configuration")
        };
        let h = Harness::new(cx, crate::ui::Tool::Base64, "");
        let original = value("DATABASE");
        let other = value("OTHER_DATABASE");
        h.update(cx, |v, w, cx| {
            let server = ServerConfig {
                host: value("HOST"),
                port: value("PORT").parse().unwrap(),
                user: value("USER"),
                database: original.clone(),
                tls: false,
            };
            let profile = ConnectionProfile {
                id: "scope".into(),
                name: "独立测试连接".into(),
                group: None,
                command: String::new(),
                config: config(server),
            };
            let mut c = DatabaseConnection::new(profile, w, cx);
            c.password = value("PASSWORD");
            v.database.connections.push(c);
            v.database_actions()
                .open_database_form(Some("scope"), None, w, cx);
            let form = v.database.form.as_ref().unwrap();
            assert_eq!(
                form.values(cx).unwrap().0.config.database(),
                if postgres { original.as_str() } else { "" }
            );
            v.database.form = None;
        });
        h.click(cx, ("module", 1usize));
        choose_connection_menu(&h, cx, 0, "打开连接");
        let schema_queries = if postgres {
            let [_, _, _, folder] = open_sql_folders(&h, cx, &original);
            choose_tree_menu(&h, cx, folder.clone(), "新建查询");
            Some(folder)
        } else {
            choose_tree_menu(&h, cx, "database-table-list-body", "新建查询");
            None
        };
        for show in [false, true, false] {
            if h.update(cx, |v, _, _| {
                v.database.connections[0].shows_system_objects()
            }) != show
            {
                choose_connection_menu(&h, cx, 0, "显示系统对象");
            }
            h.update(cx, |v, w, cx| {
                let c = &v.database.connections[0];
                if ty == ConnectionType::Kingbase || ty == ConnectionType::Mariadb {
                    assert!(
                        c.browse
                            .catalog
                            .nodes
                            .iter()
                            .any(|n| n.system && n.object.name().eq_ignore_ascii_case(system_db))
                    );
                    let business = super::Node::find(
                        &c.browse.catalog.nodes,
                        &super::Object::Database(original.clone()),
                    )
                    .unwrap();
                    assert!(!business.system && w.try_find(business.element_id()).is_some());
                }
                let picker = c.query_tabs[&0].database_picker.as_ref().unwrap();
                for node in c.browse.catalog.nodes.iter().filter(|n| {
                    n.object.name().eq_ignore_ascii_case(system_db)
                        || (postgres && n.object.name() == "template0")
                }) {
                    assert_eq!(w.try_find(node.element_id()).is_some(), show);
                    let name = SharedString::from(node.object.name().to_owned());
                    picker.update(cx, |state, cx| {
                        state.set_selected_value(&name, w, cx);
                        assert_eq!(state.selected_value().is_some(), show && node.can_open);
                    });
                }
                if postgres {
                    let catalog = if ty == ConnectionType::Kingbase {
                        "sys_catalog"
                    } else {
                        "pg_catalog"
                    };
                    let user_schema = (ty == ConnectionType::Kingbase)
                        .then(|| std::env::var("DEVKIT_TEST_KINGBASE_SCHEMA").ok())
                        .flatten();
                    let schemas = [("public", true), (catalog, show)]
                        .into_iter()
                        .chain(user_schema.as_deref().map(|name| (name, true)));
                    for (name, visible) in schemas {
                        let node = super::Node::find(
                            &c.browse.catalog.nodes,
                            &super::Object::Schema {
                                database: original.clone(),
                                name: name.into(),
                            },
                        )
                        .unwrap();
                        assert_eq!(w.try_find(node.element_id()).is_some(), visible);
                    }
                }
                c.refresh_database_pickers(w, cx);
            });
        }
        let inspect = if postgres {
            "SELECT current_database()"
        } else {
            "SELECT DATABASE(), @devkit_marker"
        };
        h.update(cx, |v, w, cx| {
            let pane = &v.database.connections[0].query_tabs[&0];
            assert!(pane.connected, "{}", pane.message);
            assert_eq!(
                pane.database_picker
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .selected_value()
                    .map(|s| s.as_ref()),
                postgres.then_some(original.as_str())
            );
            pane.editor.update(cx, |s, cx| {
                s.set_value(
                    if postgres {
                        inspect
                    } else {
                        "SELECT DATABASE(), @devkit_marker := 42"
                    },
                    w,
                    cx,
                )
            });
        });
        h.click(cx, "database-execute");
        h.update(cx, |v, w, cx| {
            let pane = &v.database.connections[0].query_tabs[&0];
            assert_eq!(
                pane.execution.results[0].rows[0][0].text(),
                if postgres { original.as_str() } else { "NULL" }
            );
            pane.editor.update(cx, |s, cx| s.set_value(inspect, w, cx));
        });
        choose_query_database(&h, cx, &other);
        if postgres {
            h.answer_confirmation(cx, "取消");
            h.settle(cx);
            h.update(cx, |v, _, _| {
                assert_eq!(
                    v.database.connections[0].queries.current[&0].database,
                    original
                )
            });
            choose_query_database(&h, cx, &other);
            h.answer_confirmation(cx, "切换数据库");
            h.settle(cx);
        }
        let missing = "devkit_missing_database_for_picker_test";
        h.update(cx, |v, w, cx| {
            let c = &mut v.database.connections[0];
            let pane = &c.query_tabs[&0];
            assert_eq!(c.queries.current[&0].database, other, "{}", pane.message);
            assert_eq!(pane.editor.read(cx).value().as_ref(), inspect);
            assert!(pane.execution.results.is_empty());
            // Simulate a database removed on the server after its name was listed.
            c.browse
                .catalog
                .nodes
                .push(super::Node::new(super::Object::Database(missing.into())));
            c.refresh_database_pickers(w, cx);
        });
        choose_query_database(&h, cx, missing);
        h.update(cx, |v, _, cx| {
            let c = &v.database.connections[0];
            let pane = &c.query_tabs[&0];
            assert!(pane.error && pane.connected, "{}", pane.message);
            assert_eq!(
                pane.database_picker
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .selected_value()
                    .unwrap()
                    .as_ref(),
                other
            );
            assert!(v.database.snapshot().queries.is_empty());
        });
        h.click(cx, "database-execute");
        h.update(cx, |v, _, _| {
            let pane = &v.database.connections[0].query_tabs[&0];
            assert_eq!(pane.execution.results[0].rows[0][0].text(), other);
            if !postgres {
                assert_eq!(pane.execution.results[0].rows[0][1].text(), "42");
            }
        });
        save_named_query(&h, cx, "选库查询");
        if let Some(folder) = schema_queries {
            choose_tree_menu(&h, cx, folder, "新建查询");
        } else {
            h.click(cx, ("database-connection", 0usize));
            h.click(cx, "database-objects-page");
            choose_tree_menu(&h, cx, "database-table-list-body", "新建查询");
        }
        h.update(cx, |v, _, _| {
            let c = &v.database.connections[0];
            assert_eq!(
                c.queries.current[&1].database,
                if postgres { original.as_str() } else { "" }
            );
            assert_eq!(
                c.queries.current[&1].schema.as_deref(),
                postgres.then_some("public")
            );
            assert_eq!(c.profile.config.database(), original);
        });
        if !postgres {
            let draft_sql = "SELECT '未选库草稿'";
            cx.update_window(h.window.into(), |_, w, cx| w.input(draft_sql, cx))
                .unwrap();
            h.settle(cx);
            save_named_query(&h, cx, "未选库查询");
            h.click(cx, ("sql-query-close", 1usize));
            choose_connection_menu(&h, cx, 0, "刷新");
            h.update(cx, |v, _, _| {
                let root = &v.database.connections[0].browse.catalog.nodes[0];
                assert_eq!(root.object, super::Object::connection_queries());
                assert_eq!(root.children[0].object.name(), "未选库查询");
            });
            h.update(cx, |v, w, cx| {
                let saved = v.database.snapshot();
                assert_eq!(saved.queries["scope"][1].command, draft_sql);
                let password = v.database.connections[0].password.clone();
                v.database = super::DatabaseState::new(saved, w, cx);
                v.database.connections[0].password = password;
                cx.notify();
            });
            choose_connection_menu(&h, cx, 0, "打开连接");
            let queries = h.update(cx, |v, _, _| {
                v.database.connections[0].browse.catalog.nodes[0].element_id()
            });
            h.click(cx, queries);
            choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "设计查询");
            h.update(cx, |v, _, cx| {
                let c = &v.database.connections[0];
                assert!(c.query_tabs[&1].connected);
                assert_eq!(
                    c.browse.catalog.nodes[0].object,
                    super::Object::connection_queries()
                );
                assert_eq!(c.query_tabs[&1].editor.read(cx).value().as_ref(), draft_sql);
            });
            // Restore the assigned tab as well after the simulated workspace restart.
            h.update(cx, |v, w, cx| {
                v.database_actions().open_sql_query(0, 0, w, cx)
            });
            h.settle(cx);
        }
        h.click(cx, ("sql-query-close", 0usize));
        h.update(cx, |v, w, cx| {
            v.database_actions().open_sql_query(0, 0, w, cx)
        });
        h.settle(cx);
        h.click(cx, "database-execute");
        h.update(cx, |v, _, _| {
            assert_eq!(
                v.database.connections[0].query_tabs[&0].execution.results[0].rows[0][0].text(),
                other
            )
        });
    }
}

#[gpui_kit::test]
#[ignore = "requires disposable servers with catalog fixtures"]
fn real_catalog_table_structure_paging_and_live_connection_drag(cx: &mut TestAppContext) {
    for (prefix, postgres) in [("DEVKIT_TEST_MYSQL", false), ("DEVKIT_TEST_POSTGRES", true)] {
        let value = |name| {
            std::env::var(format!("{prefix}_{name}"))
                .expect("missing disposable database configuration")
        };
        let h = Harness::new(cx, crate::ui::Tool::Base64, "工具区草稿");
        let saved_query = h.update(cx, |view, window, cx| {
            let server = ServerConfig {
                host: value("HOST"),
                port: value("PORT").parse().unwrap(),
                user: value("USER"),
                database: value("DATABASE"),
                tls: false,
            };
            let profile = ConnectionProfile {
                id: "catalog-connection".into(),
                name: "库表验收".into(),
                config: if postgres {
                    ConnectionConfig::postgres(server)
                } else {
                    ConnectionConfig::mysql(server)
                },
                command: String::new(),
                group: None,
            };
            let mut connection = DatabaseConnection::new(profile, window, cx);
            let query = connection.queries.insert(SqlDraft {
                database: value("DATABASE"),
                command: "SELECT 37 AS untouched".into(),
                ..Default::default()
            });
            connection
                .queries
                .saved
                .insert(query, connection.queries.current[&query].clone());
            connection.password = value("PASSWORD");
            view.database.connections.push(connection);
            view.database.active = Some("catalog-connection".into());
            cx.notify();
            query
        });
        h.click(cx, ("module", 1usize));
        choose_connection_menu(&h, cx, 0, "打开连接");
        let other = value("OTHER_DATABASE");
        let [tables, views, functions, queries] = open_sql_folders(&h, cx, &other);
        for (folder, expected) in [
            (views, "devkit_catalog_view"),
            (functions, "devkit_catalog_fn"),
        ] {
            h.click(cx, folder);
            h.update(cx, |view, _, _| {
                let browse = &view.database.connections[0].browse;
                let node = super::Node::find(
                    &browse.catalog.nodes,
                    browse.catalog.selected.as_ref().unwrap(),
                )
                .unwrap();
                assert!(node.error.is_none(), "{:?}", node.error);
                assert!(
                    node.children
                        .iter()
                        .any(|n| n.object.name().contains(expected))
                );
            });
        }
        choose_tree_menu(&h, cx, queries.clone(), "新建查询");
        h.update(cx, |view, window, cx| {
            let c = &view.database.connections[0];
            let pane = &c.query_tabs[&0];
            assert!(pane.connected, "{}", pane.message);
            assert!(pane.editor.read(cx).value().is_empty());
            pane.editor.update(cx, |s, cx| {
                s.set_value(
                    if postgres {
                        "SELECT current_database()"
                    } else {
                        "SELECT DATABASE()"
                    },
                    window,
                    cx,
                )
            });
        });
        h.click(cx, "database-execute");
        h.update(cx, |view, _, _| {
            assert_eq!(
                view.database.connections[0].query_tabs[&0]
                    .execution
                    .results[0]
                    .rows[0][0]
                    .text(),
                other
            )
        });
        choose_tree_menu(&h, cx, queries, "新建查询");
        h.update(cx, |view, _, cx| {
            let c = &view.database.connections[0];
            assert!(c.query_tabs[&1].editor.read(cx).value().is_empty());
            assert!(!c.query_tabs[&0].editor.read(cx).value().is_empty());
        });
        cx.update_window(h.window.into(), |_, window, cx| {
            window.input("SELECT 12", cx)
        })
        .unwrap();
        h.settle(cx);
        save_named_query(&h, cx, "第二个查询");
        h.click(cx, ("sql-query-close", 1usize));
        let draft = object_list_row(&h, cx, "第二个查询");
        double_click(&h, cx, draft);
        h.update(cx, |view, _, cx| {
            let connection = &view.database.connections[0];
            assert_eq!(
                connection.query_tabs[&1].editor.read(cx).value(),
                "SELECT 12"
            );
            assert!(connection.query_tabs[&1].execution.results.is_empty());
            assert_eq!(
                connection.query_tabs[&0].execution.results[0].rows[0][0].text(),
                other
            );
        });
        let table_category = if postgres {
            let schema_id = h.update(cx, |view, _, _| {
                super::Node::find(
                    &view.database.connections[0].browse.catalog.nodes,
                    &super::Object::Schema {
                        database: other.clone(),
                        name: "业务 \"schema".into(),
                    },
                )
                .unwrap()
                .element_id()
            });
            double_click(&h, cx, schema_id);
            h.update(cx, |view, _, _| {
                super::Node::find(
                    &view.database.connections[0].browse.catalog.nodes,
                    &super::Object::pg_tables(&other, "业务 \"schema"),
                )
                .unwrap()
                .element_id()
            })
        } else {
            tables
        };
        h.click(cx, table_category.clone());
        let table_row = object_list_row(&h, cx, "订单`\";记录");
        double_click(&h, cx, table_row);
        h.update(cx, |view, _, cx| {
            let connection = &view.database.connections[0];
            let table = &connection.browse.tabs.tables[0];
            assert!(table.error.is_none(), "{:?}", table.error);
            assert_eq!(table.grid.read(cx).delegate().data.rows.len(), 100);
            assert_eq!(table.grid.read(cx).delegate().data.rows[0][0].text(), "1");
            assert_eq!(
                connection.queries.saved[&saved_query].command,
                "SELECT 37 AS untouched"
            );
        });
        h.click(cx, "database-table-next");
        h.update(cx, |view, _, cx| {
            assert_eq!(
                view.database.connections[0].browse.tabs.tables[0]
                    .grid
                    .read(cx)
                    .delegate()
                    .data
                    .rows[0][0]
                    .text(),
                "101"
            )
        });
        h.click(cx, table_category.clone());
        choose_tree_menu(&h, cx, table_row, "设计表");
        h.update(cx, |view, w, _| {
            let table = &view.database.connections[0].browse.tabs.tables[0];
            assert!(table.error.is_none(), "{:?}", table.error);
            assert!(w.find(("design-field-row", 0usize)).visible());
        });
        h.click(cx, ("database-structure-part", 1usize));
        h.update(cx, |_, w, _| assert!(w.find("design-metadata").visible()));
        h.click(cx, table_category.clone());
        choose_tree_menu(&h, cx, table_row, "打开表");
        h.update(cx, |view, _, cx| {
            assert_eq!(
                view.database.connections[0].browse.tabs.tables[0]
                    .grid
                    .read(cx)
                    .delegate()
                    .data
                    .rows[0][0]
                    .text(),
                "101"
            )
        });
        h.click(cx, "database-table-refresh");
        h.click(cx, table_category);
        double_click(&h, cx, table_row);
        // Shared servers may list many databases; expose the drop target first.
        h.click(cx, ("database-expand-connection", 0usize));
        let generation = h.update(cx, |view, _, cx| {
            assert_eq!(view.database.connections[0].browse.tabs.tables.len(), 1);
            view.database.groups.push(super::super::ConnectionGroup {
                id: "live-group".into(),
                name: "在线连接".into(),
                collapsed: false,
            });
            cx.notify();
            view.database.connections[0].generation
        });
        drag(&h, cx, ("database-group", 0usize));
        h.update(cx, |view, _, cx| {
            let connection = &view.database.connections[0];
            assert!(connection.main.connected);
            assert_eq!(connection.generation, generation);
            assert_eq!(connection.profile.group.as_deref(), Some("live-group"));
            assert_eq!(
                connection.browse.tabs.tables[0]
                    .grid
                    .read(cx)
                    .delegate()
                    .data
                    .rows[0][0]
                    .text(),
                "101"
            );
        });
        h.click(cx, ("database-close-table", 0usize));
        h.click(cx, ("database-expand-connection", 0usize));
        let [_, _, _, folder] = open_sql_folders(&h, cx, &value("DATABASE"));
        h.click(cx, folder);
        let query_name = h.update(cx, |view, _, _| {
            let connection = &view.database.connections[0];
            super::query_object(saved_query, &connection.queries.saved[&saved_query])
                .name()
                .to_owned()
        });
        let query = object_list_row(&h, cx, &query_name);
        double_click(&h, cx, query);
        h.click(cx, "database-execute");
        h.update(cx, |view, _, _| {
            let connection = &view.database.connections[0];
            let pane = &connection.query_tabs[&saved_query];
            assert!(!pane.error, "{}", pane.message);
            assert_eq!(pane.execution.results[0].rows[0][0].text(), "37");
            assert!(connection.browse.tabs.tables.is_empty());
        });
        choose_connection_menu(&h, cx, 0, "关闭连接");
        h.update(cx, |view, _, _| {
            assert!(view.database.connections[0].browse.catalog.nodes.is_empty())
        });
    }
}
