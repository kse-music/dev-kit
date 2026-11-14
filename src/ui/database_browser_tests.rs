use super::super::super::tests::Harness;
use super::super::{ConnectionConfig, ConnectionProfile, DatabaseConnection, ServerConfig};
use gpui_kit::{AppContext, SharedString, TestAppContext, test::TestWindowExt};

fn add_connection(h: &Harness, cx: &mut TestAppContext, id: &str) {
    h.update(cx, |view, window, cx| {
        let profile = ConnectionProfile {
            id: id.into(),
            name: id.into(),
            command: format!("SELECT '{id}' AS draft"),
            group: None,
            config: ConnectionConfig::Mysql(ServerConfig {
                host: "127.0.0.1".into(),
                port: 3306,
                user: "test-only".into(),
                database: "test-only".into(),
                tls: false,
            }),
        };
        let mut connection = DatabaseConnection::new(profile, window, cx);
        connection.password = "SYNTHETIC_GROUP_SESSION_PASSWORD".into();
        view.database.connections.push(connection);
        view.database.active = Some(id.into());
        cx.notify();
    });
    h.settle(cx);
}
fn name_group(h: &Harness, cx: &mut TestAppContext, name: &str) {
    h.update(cx, |view, window, cx| {
        view.database
            .group_form
            .as_ref()
            .unwrap()
            .name
            .update(cx, |state, cx| state.set_value(name, window, cx));
    });
    h.click(cx, "database-group-save");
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
fn groups_support_native_drag_rename_remove_and_persistence_without_losing_sessions(
    cx: &mut TestAppContext,
) {
    let h = Harness::new(cx, super::super::Tool::Base64, "原工具草稿");
    add_connection(&h, cx, "first");
    add_connection(&h, cx, "second");
    h.click(cx, ("module", 1usize));
    h.click(cx, "database-new-group");
    name_group(&h, cx, "开发环境");
    drag(&h, cx, ("database-group", 0usize));
    let first_group = h.update(cx, |view, _, cx| {
        let group = &view.database.groups[0];
        let connection = &view.database.connections[0];
        assert_eq!(connection.profile.group.as_deref(), Some(group.id.as_str()));
        assert_eq!(connection.password, "SYNTHETIC_GROUP_SESSION_PASSWORD");
        assert_eq!(connection.generation, 0);
        assert_eq!(
            connection.editor.read(cx).value(),
            "SELECT 'first' AS draft"
        );
        group.id.clone()
    });
    h.click(cx, ("database-rename-group", 0usize));
    name_group(&h, cx, "测试环境");
    h.update(cx, |view, _, _| {
        assert_eq!(view.database.groups[0].id, first_group);
        assert_eq!(view.database.groups[0].name, "测试环境");
    });
    h.click(cx, "database-new-group");
    name_group(&h, cx, "");
    h.update(cx, |view, _, _| {
        assert!(
            view.database
                .group_form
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
                .group_form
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
    drag(&h, cx, ("database-group", 1usize));
    h.update(cx, |view, _, _| {
        assert!(!view.database.groups[1].collapsed);
        assert_eq!(
            view.database.connections[0].profile.group.as_deref(),
            Some(view.database.groups[1].id.as_str())
        );
    });
    h.click(cx, "database-group-header-ungrouped");
    h.update(cx, |view, _, _| {
        assert!(view.database.ungrouped_collapsed);
    });
    drag(&h, cx, "database-ungrouped");
    h.update(cx, |view, _, _| {
        assert!(!view.database.ungrouped_collapsed);
        assert!(view.database.connections[0].profile.group.is_none())
    });
    drag(&h, cx, ("database-group", 1usize));
    h.click(cx, ("database-remove-group", 1usize));
    h.update(cx, |view, _, cx| {
        assert_eq!(view.database.connections.len(), 2);
        assert_eq!(view.database.groups.len(), 1);
        assert!(view.database.connections[0].profile.group.is_none());
        assert!(view.database.connections[1].profile.group.is_none());
        assert_eq!(
            view.database.connections[0].editor.read(cx).value(),
            "SELECT 'first' AS draft"
        );
        assert_eq!(view.tabs[0].input.read(cx).value(), "原工具草稿");
    });
    let saved = super::super::Store::at(h.directory.path().join("workspace.json"))
        .load()
        .unwrap();
    assert_eq!(saved.database.groups[0].name, "测试环境");
    assert_eq!(saved.database.connections.len(), 2);
    assert!(saved.database.connections[0].group.is_none());
    assert!(
        !std::fs::read_to_string(h.directory.path().join("workspace.json"))
            .unwrap()
            .contains("SYNTHETIC_GROUP_SESSION_PASSWORD")
    );
}

#[gpui_kit::test]
fn missing_group_references_return_connections_to_ungrouped(cx: &mut TestAppContext) {
    let h = Harness::new(cx, super::super::Tool::Base64, "");
    add_connection(&h, cx, "existing");
    h.update(cx, |view, window, cx| {
        let mut saved = view.database.snapshot();
        saved.connections[0].group = Some("removed-group".into());
        view.database = super::super::DatabaseState::new(saved, window, cx);
        assert!(view.database.connections[0].profile.group.is_none());
        assert_eq!(view.database.connections[0].profile.name, "existing");
    });
    h.click(cx, ("module", 1usize));
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.find(("database-connection", 0usize)).visible())
    })
    .unwrap();
}

#[gpui_kit::test]
#[ignore = "requires disposable servers with catalog fixtures"]
fn real_tree_double_click_table_structure_paging_and_live_connection_drag(cx: &mut TestAppContext) {
    for (prefix, postgres) in [("DEVKIT_TEST_MYSQL", false), ("DEVKIT_TEST_POSTGRES", true)] {
        let value = |name| {
            std::env::var(format!("{prefix}_{name}"))
                .expect("missing disposable database configuration")
        };
        let h = Harness::new(cx, super::super::Tool::Base64, "工具区草稿");
        h.update(cx, |view, window, cx| {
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
                    ConnectionConfig::Postgres(server)
                } else {
                    ConnectionConfig::Mysql(server)
                },
                command: "SELECT 37 AS untouched".into(),
                group: None,
            };
            let mut connection = DatabaseConnection::new(profile, window, cx);
            connection.password = value("PASSWORD");
            view.database.connections.push(connection);
            view.database.active = Some("catalog-connection".into());
            cx.notify();
        });
        h.click(cx, ("module", 1usize));
        h.click(cx, "database-connect");
        let other = value("OTHER_DATABASE");
        let database_id = h.update(cx, |view, _, _| {
            let connection = &view.database.connections[0];
            assert!(connection.connected, "{}", connection.message);
            assert!(
                connection.browse.error.is_none(),
                "{:?}",
                connection.browse.error
            );
            connection
                .browse
                .nodes
                .iter()
                .find(|node| node.object == super::Object::Database(other.clone()))
                .unwrap()
                .element_id()
        });
        h.click(cx, database_id);
        if postgres {
            let schema_id = h.update(cx, |view, _, _| {
                let database = view.database.connections[0].browse.nodes.iter().find(|node| node.object == super::Object::Database(other.clone())).unwrap();
                assert!(database.error.is_none(), "{:?}", database.error);
                database.children.iter().find(|node| matches!(&node.object, super::Object::Schema { name, .. } if name == "业务 \"schema")).unwrap().element_id()
            });
            h.click(cx, schema_id);
        }
        let table_id: SharedString = h.update(cx, |view, _, _| {
            let database = view.database.connections[0].browse.nodes.iter().find(|node| node.object == super::Object::Database(other.clone())).unwrap();
            let parent = if postgres { database.children.iter().find(|node| matches!(&node.object, super::Object::Schema { name, .. } if name == "业务 \"schema")).unwrap() } else { database };
            assert!(parent.error.is_none(), "{:?}", parent.error);
            parent.children.iter().find(|node| matches!(&node.object, super::Object::Table(table) if table.name == "订单`\";记录")).unwrap().element_id()
        });
        cx.update_window(h.window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.double_click(table_id.clone(), cx);
        })
        .unwrap();
        h.settle(cx);
        h.update(cx, |view, _, cx| {
            let connection = &view.database.connections[0];
            let table = &connection.browse.tables[0];
            assert!(table.error.is_none(), "{:?}", table.error);
            assert_eq!(table.grid.read(cx).delegate().data.rows.len(), 100);
            assert_eq!(table.grid.read(cx).delegate().data.rows[0][0].text(), "1");
            assert_eq!(connection.profile.command, "SELECT 37 AS untouched");
        });
        h.click(cx, "database-table-next");
        h.update(cx, |view, _, cx| {
            assert_eq!(
                view.database.connections[0].browse.tables[0]
                    .grid
                    .read(cx)
                    .delegate()
                    .data
                    .rows[0][0]
                    .text(),
                "101"
            )
        });
        h.click(cx, "database-table-structure");
        h.update(cx, |view, _, cx| {
            let table = &view.database.connections[0].browse.tables[0];
            assert!(table.error.is_none(), "{:?}", table.error);
            assert_eq!(table.grid.read(cx).delegate().data.columns[0], "字段");
            assert_eq!(table.grid.read(cx).delegate().data.rows[0][3].text(), "PRI");
        });
        h.click(cx, ("database-structure-part", 1usize));
        h.update(cx, |view, _, cx| {
            assert_eq!(
                view.database.connections[0].browse.tables[0]
                    .grid
                    .read(cx)
                    .delegate()
                    .data
                    .columns[0],
                "索引"
            )
        });
        h.click(cx, "database-table-data");
        h.update(cx, |view, _, cx| {
            assert_eq!(
                view.database.connections[0].browse.tables[0]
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
        cx.update_window(h.window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.double_click(table_id, cx);
        })
        .unwrap();
        h.settle(cx);
        let generation = h.update(cx, |view, _, cx| {
            assert_eq!(view.database.connections[0].browse.tables.len(), 1);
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
            assert!(connection.connected);
            assert_eq!(connection.generation, generation);
            assert_eq!(connection.profile.group.as_deref(), Some("live-group"));
            assert_eq!(
                connection.browse.tables[0]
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
        h.click(cx, "database-execute");
        h.update(cx, |view, _, _| {
            let connection = &view.database.connections[0];
            assert!(!connection.error, "{}", connection.message);
            assert_eq!(connection.execution.results[0].rows[0][0].text(), "37");
            assert!(connection.browse.tables.is_empty());
        });
        h.click(cx, "database-disconnect");
        h.update(cx, |view, _, _| {
            assert!(view.database.connections[0].browse.nodes.is_empty())
        });
    }
}
