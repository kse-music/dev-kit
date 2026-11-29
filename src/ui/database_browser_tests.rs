use super::super::super::tests::Harness;
use super::super::tests::{choose_connection_menu, choose_tree_menu};
use super::super::{ConnectionConfig, ConnectionProfile, DatabaseConnection, ServerConfig};
use gpui_kit::{AppContext, SharedString, TestAppContext, test::TestWindowExt};

#[path = "../../tests/support/nosql_crud_server.rs"]
#[allow(dead_code)]
pub(super) mod nosql_crud_server;
#[path = "../../tests/support/nosql_server.rs"]
#[allow(dead_code)]
mod nosql_server;

#[path = "database_table_action_tests.rs"]
mod table_actions;

#[path = "database_mongo_tests.rs"]
mod mongo_catalog;

#[gpui_kit::test]
fn empty_database_has_only_the_blank_tree_menu_in_both_themes(cx: &mut TestAppContext) {
    use gpui_kit::{px, size};
    let h = Harness::new(cx, super::super::Tool::Base64, "");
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
    use super::super::IndexPath;
    let server = nosql_crud_server::EsFixture::new();
    let h = Harness::new(cx, super::super::Tool::Base64, "");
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
        h.update(cx, |view, window, cx| {
            view.database
                .form
                .as_ref()
                .unwrap()
                .kind
                .update(cx, |state, cx| {
                    state.set_selected_index(Some(IndexPath::new(4)), window, cx);
                    cx.emit(super::super::SelectEvent::Confirm(
                        state.selected_value().cloned(),
                    ));
                });
        });
        h.settle(cx);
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
                connection.browse.error.is_none(),
                "{:?}",
                connection.browse.error
            );
            let group = expected_group.then(|| view.database.groups[0].id.as_str());
            assert_eq!(connection.profile.group.as_deref(), group);
        });
    }
    add_connection(&h, cx, "offline");
    h.update(cx, |view, window, cx| {
        view.database.active = Some(view.database.connections[1].profile.id.clone());
        view.open_database_table(
            view.database.active.clone().unwrap(),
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
    h.click(cx, "database-row-add");
    let token = h.update(cx, |view, _, cx| {
        for connection in &mut view.database.connections[..2] {
            connection.browse.nodes.clear();
        }
        cx.notify();
        let table = &view.database.connections[1].browse.tables[0];
        assert!(table.pending());
        table.token
    });
    choose_tree_menu(&h, cx, "database-group-header-0", "刷新");
    h.update(cx, |view, _, _| {
        assert_eq!(view.database.connections[0].browse.nodes.len(), 1);
        assert!(view.database.connections[1].browse.nodes.is_empty());
    });
    h.update(cx, |view, _, _| {
        view.database.connections[0].browse.nodes.clear()
    });
    h.click(cx, "database-group-header-0");
    press(&h, cx, "f5");
    h.update(cx, |view, _, _| {
        assert_eq!(view.database.connections[0].browse.nodes.len(), 1);
        assert!(view.database.connections[1].browse.nodes.is_empty());
    });
    choose_tree_menu(&h, cx, "database-tree-blank", "刷新");
    h.update(cx, |view, _, cx| {
        assert_eq!(view.database.connections[1].browse.nodes.len(), 1);
        let table = &view.database.connections[1].browse.tables[0];
        assert_eq!(table.token, token);
        assert!(table.pending());
        assert_eq!(table.grid.read(cx).delegate().data.rows.len(), 2);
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
            assert!(view.database.connections[1].browse.tables[0].pending());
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
        assert_eq!(connection.browse.tables[0].token, token);
        assert!(connection.browse.tables[0].pending());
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

#[gpui_kit::test]
fn middle_click_closes_only_the_target_database_tab(cx: &mut TestAppContext) {
    use super::{CommandPane, DatabasePage, SqlDraft, TableRef};
    use gpui_kit::{MouseButton, test::ClickOptions};

    let h = Harness::new(cx, super::super::Tool::Base64, "");
    add_connection(&h, cx, "tabs");
    h.click(cx, ("module", 1usize));
    h.update(cx, |view, window, cx| {
        let connection = &mut view.database.connections[0];
        connection.main.connected = true;
        connection.drafts.push(SqlDraft {
            schema: None,
            database: "test-only".into(),
            command: "SELECT 42".into(),
        });
        connection.query_tabs.insert(
            0,
            CommandPane::new(
                "tabs".into(),
                Some(0),
                "sql",
                "SELECT 42".into(),
                window,
                cx,
            ),
        );
        for name in ["first_table", "second_table"] {
            view.open_database_table(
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
        cx.notify();
    });
    h.click_with_button(cx, ("database-table-page", 0usize), MouseButton::Middle);
    h.update(cx, |view, _, _| {
        let browse = &view.database.connections[0].browse;
        assert_eq!(browse.tables.len(), 1);
        assert_eq!(browse.tables[0].object.name, "second_table");
        assert!(browse.page == DatabasePage::Table(0));
    });
    h.click(cx, ("sql-query-tab", 0usize));
    h.click_with_button(cx, ("database-close-table", 0usize), MouseButton::Middle);
    h.update(cx, |view, _, cx| {
        let connection = &mut view.database.connections[0];
        assert!(connection.browse.tables.is_empty());
        assert!(connection.browse.page == DatabasePage::Query(Some(0)));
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
        assert_eq!(connection.drafts[0].command, "SELECT 42");
    });
}

#[gpui_kit::test]
fn offline_objects_show_driver_columns_without_an_action_toolbar(cx: &mut TestAppContext) {
    use gpui_kit::{base::test_support::texts, px, size};
    let h = Harness::new(cx, super::super::Tool::Base64, "");
    cx.simulate_window_resize(h.window.into(), size(px(1550.), px(720.)));
    h.click(cx, ("module", 1usize));
    for (index, columns) in [
        &["名称", "行", "数据长度", "引擎", "修改日期", "注释"][..],
        &["名称", "模式", "类型", "注释"][..],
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
    ]
    .into_iter()
    .enumerate()
    {
        choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
        h.update(cx, |view, window, cx| {
            view.database
                .form
                .as_ref()
                .unwrap()
                .kind
                .update(cx, |state, cx| {
                    state.set_selected_index(Some(super::super::IndexPath::new(index)), window, cx);
                    cx.emit(super::super::SelectEvent::Confirm(
                        state.selected_value().cloned(),
                    ));
                });
        });
        h.settle(cx);
        h.click(cx, "database-form-save");
        h.click(cx, ("database-connection", index));
        h.update(cx, |_, window, _| {
            let painted: Vec<_> = texts(window)
                .into_iter()
                .filter(|text| text.path().contains(&"database-objects".into()) && text.visible())
                .map(|text| text.text().to_owned())
                .collect();
            assert_eq!(painted, columns);
            assert!(window.try_find("database-object-open").is_none());
            assert!(window.try_find("database-object-structure").is_none());
            assert!(window.try_find("database-query-page").is_none());
            assert!(
                window
                    .try_find(("database-object-list-row", 0usize))
                    .is_none()
            );
        });
    }
}

#[gpui_kit::test]
fn databases_open_on_demand_and_object_rows_open_structure_or_data(cx: &mut TestAppContext) {
    let h = Harness::new(cx, super::super::Tool::Base64, "");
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
        let node = &view.database.connections[0].browse.nodes[0];
        assert!(!node.loaded && !node.expanded && node.children.is_empty());
        assert!(window.find("database-objects").visible());
        let arrow = SharedString::from(format!("database-disclosure-{}", node.id));
        assert!(window.try_find(arrow.clone()).is_none());
        (node.element_id(), arrow)
    });
    h.click(cx, row.clone());
    h.update(cx, |view, window, _| {
        assert!(!view.database.connections[0].browse.nodes[0].loaded);
        assert!(window.try_find(arrow.clone()).is_none());
    });
    double_click(&h, cx, row);
    let child = h.update(cx, |view, window, _| {
        let node = &view.database.connections[0].browse.nodes[0];
        assert!(node.loaded && node.expanded);
        assert!(window.find(arrow.clone()).visible());
        assert_eq!(node.children[0].details, ["green", "1", "2kb"]);
        node.children[0].element_id()
    });
    h.click(cx, arrow.clone());
    h.update(cx, |view, window, _| {
        let node = &view.database.connections[0].browse.nodes[0];
        assert!(node.loaded && !node.expanded);
        assert!(window.find(arrow.clone()).visible());
        assert!(window.try_find(child.clone()).is_none());
    });
    h.click(cx, arrow);
    choose_tree_menu(&h, cx, ("database-object-list-row", 0usize), "查看结构");
    let assert_tab_alignment = |cx: &mut TestAppContext| {
        h.update(cx, |_, window, _| {
            let table = window.find(("database-table-page", 0usize)).bounds();
            for id in ["database-objects-page", "database-query-page"] {
                let tab = window.find(id).bounds();
                assert_eq!(tab.center().y, table.center().y, "{id}");
            }
        });
    };
    assert_tab_alignment(cx);
    h.update(cx, |view, _, _| {
        let page = &view.database.connections[0].browse.tables[0];
        assert!(page.structure.is_some() && page.data.is_none());
    });
    h.click(cx, "database-objects-page");
    assert_tab_alignment(cx);
    double_click(&h, cx, ("database-object-list-row", 0usize));
    h.update(cx, |view, _, _| {
        let tables = &view.database.connections[0].browse.tables;
        assert_eq!(tables.len(), 1);
        assert!(tables[0].data.is_some());
    });
    h.click(cx, "database-query-page");
    choose_connection_menu(&h, cx, 0, "关闭连接");
    h.update(cx, |_, window, _| {
        assert!(window.find("database-objects").visible());
        assert!(window.try_find("database-query-page").is_none());
        assert!(
            window
                .try_find(("database-object-list-row", 0usize))
                .is_none()
        );
    });
}

#[gpui_kit::test]
fn database_name_menu_closes_only_the_clicked_database(cx: &mut TestAppContext) {
    let h = Harness::new(cx, super::super::Tool::Base64, "");
    let server = nosql_crud_server::MongoFixture::new();
    h.update(cx, |view, window, cx| {
        view.database.connections.push(DatabaseConnection::new(
            ConnectionProfile {
                id: "catalog".into(),
                name: "目录测试".into(),
                config: server.config(),
                command: r#"{"ping":1}"#.into(),
                group: None,
            },
            window,
            cx,
        ));
    });
    h.click(cx, ("module", 1usize));
    choose_connection_menu(&h, cx, 0, "打开连接");
    let (target, sibling, arrow, generation) = h.update(cx, |view, _, _| {
        let connection = &view.database.connections[0];
        let nodes = &connection.browse.nodes;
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
        (browse.tables[0].token, browse.nodes[0].children[0].id)
    });
    h.click(cx, arrow.clone());
    double_click(&h, cx, sibling);
    choose_action(cx, "关闭数据库", "打开数据库");
    h.update(cx, |view, window, _| {
        let connection = &view.database.connections[0];
        assert!(connection.main.connected && connection.main.session.is_some());
        assert_eq!(connection.generation, generation);
        let browse = &connection.browse;
        let closed = &browse.nodes[0];
        assert!(!closed.loaded && !closed.expanded && closed.children.is_empty());
        assert_eq!(browse.selected.as_ref(), Some(&closed.object));
        assert!(browse.nodes[1].loaded && browse.nodes[1].expanded);
        assert_eq!(browse.tables[0].token, table_token);
        assert!(window.try_find(arrow.clone()).is_none());
        assert!(
            window
                .try_find(("database-object-list-row", 0usize))
                .is_none()
        );
    });
    h.click(cx, "database-query-page");
    h.click(cx, "database-execute");
    h.update(cx, |view, _, _| {
        let connection = &view.database.connections[0];
        assert!(!connection.main.error, "{}", connection.main.message);
        assert!(!connection.main.execution.results.is_empty());
    });
    choose_action(cx, "打开数据库", "关闭数据库");
    h.update(cx, |view, window, _| {
        let nodes = &view.database.connections[0].browse.nodes;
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
    let h = Harness::new(cx, super::super::Tool::Base64, "");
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
        assert!(connection.main.session.is_none() && connection.browse.nodes.is_empty());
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
    let saved = super::super::Store::at(h.directory.path().join("workspace.json"))
        .load()
        .unwrap();
    assert_eq!(saved.database.connections.len(), 1);
    assert_eq!(saved.database.connections[0].id, "target");
    assert_eq!(saved.database.active_connection.as_deref(), Some("target"));
}

#[cfg(windows)]
#[gpui_kit::test]
fn password_survives_reload_rotation_and_clear(cx: &mut TestAppContext) {
    use super::super::{DatabaseState, IndexPath, Store, Tool};
    use base64::{Engine, engine::general_purpose::STANDARD};
    let h = Harness::new(cx, Tool::Base64, "");
    let server = nosql_server::Server::new(nosql_server::elasticsearch);
    let path = h.directory.path().join("workspace.json");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    h.update(cx, |view, window, cx| {
        let form = view.database.form.as_ref().unwrap();
        form.kind.update(cx, |state, cx| {
            state.set_selected_index(Some(IndexPath::new(4)), window, cx);
            cx.emit(super::super::SelectEvent::Confirm(
                state.selected_value().cloned(),
            ));
        });
    });
    h.settle(cx);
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
                assert!(form.error && form.message.contains("保存数据库连接失败"));
                assert!(view.database.connections[0].saved_password().unwrap() == "示例-first");
                view.store = Store::at(path.clone());
            });
            assert!(std::fs::read(&path).unwrap() == before);
        }
        h.click(cx, "database-form-save");
        let contents = std::fs::read_to_string(&path).unwrap();
        assert!(!contents.contains("示例-"));
        let loaded = Store::at(path.clone()).load().unwrap().database;
        assert_eq!(loaded.connections.len(), 1);
        assert_eq!(loaded.protected_passwords.is_empty(), password.is_empty());
        if !password.is_empty() {
            let mut redirected = loaded.connections[0].clone();
            let ConnectionConfig::Elasticsearch(config) = &mut redirected.config else {
                panic!()
            };
            config.host = "different.example.test".into();
            assert!(
                loaded.protected_passwords[&redirected.id]
                    .open(&redirected)
                    .is_err()
            );
        }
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
fn press(h: &Harness, cx: &mut TestAppContext, key: &str) {
    cx.update_window(h.window.into(), |_, window, cx| window.press(key, cx))
        .unwrap();
    h.settle(cx);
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

fn double_click(h: &Harness, cx: &mut TestAppContext, target: impl Into<gpui_kit::ElementId>) {
    cx.update_window(h.window.into(), |_, window, cx| {
        window.double_click(target, cx);
    })
    .unwrap();
    h.settle(cx);
}

#[gpui_kit::test]
fn group_arrow_single_click_and_header_double_click_toggle_the_member_row(cx: &mut TestAppContext) {
    let h = Harness::new(cx, super::super::Tool::Base64, "");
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
                let bounds = window.find(id).bounds().scale(window.scale_factor());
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
fn groups_support_native_drag_rename_remove_and_persistence_without_losing_sessions(
    cx: &mut TestAppContext,
) {
    let h = Harness::new(cx, super::super::Tool::Base64, "原工具草稿");
    add_connection(&h, cx, "first");
    add_connection(&h, cx, "second");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建组");
    name_group(&h, cx, "开发环境");
    drag(&h, cx, "database-group-header-0");
    let first_group = h.update(cx, |view, _, cx| {
        let group = &view.database.groups[0];
        let connection = &view.database.connections[0];
        assert_eq!(connection.profile.group.as_deref(), Some(group.id.as_str()));
        assert_eq!(connection.password, "SYNTHETIC_GROUP_SESSION_PASSWORD");
        assert_eq!(connection.generation, 0);
        assert_eq!(
            connection.main.editor.read(cx).value(),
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
            view.database.connections[0].main.editor.read(cx).value(),
            "SELECT 'second' AS draft"
        );
        assert_eq!(view.tabs[0].input.read(cx).value(), "原工具草稿");
    });
    let saved = super::super::Store::at(h.directory.path().join("workspace.json"))
        .load()
        .unwrap();
    assert_eq!(saved.database.groups[0].name, "测试环境");
    assert_eq!(saved.database.connections.len(), 1);
    assert_eq!(saved.database.connections[0].id, "second");
    assert!(saved.database.connections[0].group.is_none());
    assert!(
        !std::fs::read_to_string(h.directory.path().join("workspace.json"))
            .unwrap()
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
    let h = Harness::new(cx, super::super::Tool::Base64, "");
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
    assert!(!h.confirmation(cx).is_some());
    h.update(cx, |view, _, _| {
        assert!(view.database.group_editor.is_none())
    });
}

#[gpui_kit::test]
fn missing_group_references_return_connections_to_root(cx: &mut TestAppContext) {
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

pub(in crate::ui::database) fn open_sql_folders(
    h: &Harness,
    cx: &mut TestAppContext,
    database: &str,
) -> [SharedString; 4] {
    let (id, expanded) = h.update(cx, |view, _, _| {
        let node = super::Node::find(
            &view.database.connections[0].browse.nodes,
            &super::Object::Database(database.into()),
        )
        .unwrap();
        (node.element_id(), node.expanded)
    });
    if !expanded {
        double_click(h, cx, id);
    }
    let schema = h.update(cx, |view, _, _| {
        let connection = &view.database.connections[0];
        if connection.profile.config.kind() != devkit::database::DriverKind::Postgres {
            return None;
        }
        let node = super::Node::find(
            &connection.browse.nodes,
            &super::Object::Schema {
                database: database.into(),
                name: "public".into(),
            },
        )
        .unwrap();
        Some((node.element_id(), node.expanded))
    });
    if let Some((schema, false)) = &schema {
        double_click(h, cx, schema.clone());
    }
    h.update(cx, |view, window, _| {
        assert!(window.try_find("database-query-page").is_none());
        let object = if schema.is_some() {
            super::Object::Schema {
                database: database.into(),
                name: "public".into(),
            }
        } else {
            super::Object::Database(database.into())
        };
        let node = super::Node::find(&view.database.connections[0].browse.nodes, &object).unwrap();
        assert!(node.error.is_none(), "{:?}", node.error);
        let names: Vec<_> = node.children.iter().map(|n| n.object.name()).collect();
        let expected = ["表", "视图", "函数", "查询"];
        for name in expected {
            assert!(names.contains(&name), "{names:?}");
        }
        expected.map(|name| {
            node.children
                .iter()
                .find(|n| n.object.name() == name)
                .unwrap()
                .element_id()
        })
    })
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
                let node =
                    super::Node::find(&browse.nodes, browse.selected.as_ref().unwrap()).unwrap();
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
        h.click(cx, ("sql-query-close", 1usize));
        let draft_node = h.update(cx, |view, _, _| {
            let connection = &view.database.connections[0];
            assert_eq!(connection.drafts[1].command, "SELECT 12");
            let draft = connection.browse.selected.as_ref().unwrap();
            super::Node::find(&connection.browse.nodes, draft)
                .unwrap()
                .element_id()
        });
        double_click(&h, cx, draft_node);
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
        if postgres {
            let schema_id = h.update(cx, |view, _, _| {
                super::Node::find(
                    &view.database.connections[0].browse.nodes,
                    &super::Object::Schema {
                        database: other.clone(),
                        name: "业务 \"schema".into(),
                    },
                )
                .unwrap()
                .element_id()
            });
            double_click(&h, cx, schema_id);
            let folder = h.update(cx, |view, _, _| {
                super::Node::find(
                    &view.database.connections[0].browse.nodes,
                    &super::Object::pg_tables(&other, "业务 \"schema"),
                )
                .unwrap()
                .element_id()
            });
            double_click(&h, cx, folder);
        } else {
            double_click(&h, cx, tables);
        }
        let table_id = h.update(cx, |view, _, _| {
            let browser = &view.database.connections[0].browse;
            let folder = super::Node::find(&browser.nodes, browser.selected.as_ref().unwrap()).unwrap();
            folder.children.iter().find(|node| matches!(&node.object, super::Object::Table(table) if table.name == "订单`\";记录")).unwrap().element_id()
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
        h.update(cx, |view, w, _| {
            let table = &view.database.connections[0].browse.tables[0];
            assert!(table.error.is_none(), "{:?}", table.error);
            assert!(w.find(("design-field-row", 0usize)).visible());
        });
        h.click(cx, ("database-structure-part", 1usize));
        h.update(cx, |_, w, _| assert!(w.find("design-metadata").visible()));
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
        // Shared servers may list many databases; expose the drop target first.
        h.click(cx, ("database-expand-connection", 0usize));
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
            assert!(connection.main.connected);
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
        h.click(cx, ("database-expand-connection", 0usize));
        let [_, _, _, folder] = open_sql_folders(&h, cx, &value("DATABASE"));
        double_click(&h, cx, folder);
        let legacy = h.update(cx, |view, _, _| {
            let browse = &view.database.connections[0].browse;
            let folder =
                super::Node::find(&browse.nodes, browse.selected.as_ref().unwrap()).unwrap();
            folder.children[0].element_id()
        });
        double_click(&h, cx, legacy);
        h.click(cx, "database-execute");
        h.update(cx, |view, _, _| {
            let connection = &view.database.connections[0];
            let pane = &connection.query_tabs[&2];
            assert!(!pane.error, "{}", pane.message);
            assert_eq!(pane.execution.results[0].rows[0][0].text(), "37");
            assert!(connection.browse.tables.is_empty());
        });
        choose_connection_menu(&h, cx, 0, "关闭连接");
        h.update(cx, |view, _, _| {
            assert!(view.database.connections[0].browse.nodes.is_empty())
        });
    }
}
