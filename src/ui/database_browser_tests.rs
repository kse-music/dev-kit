use super::super::super::tests::Harness;
use super::super::tests::choose_tree_menu;
use super::super::{ConnectionConfig, ConnectionProfile, DatabaseConnection, ServerConfig};
use gpui_kit::{AppContext, SharedString, TestAppContext, test::TestWindowExt};

#[path = "../../tests/support/nosql_crud_server.rs"]
#[allow(dead_code)]
mod nosql_crud_server;
#[path = "../../tests/support/nosql_server.rs"]
#[allow(dead_code)]
mod nosql_server;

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
            view.database.active_group = Some(view.database.groups[1].id.clone());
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
        h.click(cx, "database-form-save");
        h.update(cx, |view, _, _| {
            let connection = view.database.connections.last().unwrap();
            assert!(connection.connected, "{}", connection.message);
            assert!(
                connection.browse.error.is_none(),
                "{:?}",
                connection.browse.error
            );
            let group = expected_group.then(|| view.database.groups[0].id.as_str());
            assert_eq!(connection.profile.group.as_deref(), group);
            if expected_group {
                assert!(!view.database.groups[0].collapsed);
            }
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
        assert!(!view.database.connections[2].connected);
        assert!(view.database.connections[2].session.is_none());
    });
    assert_eq!(server.documents.lock().unwrap().len(), 1);
    // A connection row must not accidentally open the enclosing blank/folder menu.
    cx.update_window(h.window.into(), |_, window, cx| {
        window.right_click(("database-connection", 1usize), cx);
    })
    .unwrap();
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.try_find("popup-menu").is_none());
    })
    .unwrap();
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
        assert!(connection.connected);
        assert_eq!(connection.browse.tables[0].token, token);
        assert!(connection.browse.tables[0].pending());
    });
    choose_tree_menu(&h, cx, "database-group-header-1", "删除组");
    assert!(cx.pending_prompt().unwrap().1.contains("未提交"));
    cx.simulate_prompt_answer("删除分组");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert_eq!(view.database.connections.len(), 2);
        assert!(view.database.connections[0].connected);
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
            connection.editor.read(cx).value(),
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
    assert!(!cx.has_pending_prompt());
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
        assert!(!view.database.groups[1].collapsed);
        assert_eq!(
            view.database.connections[0].profile.group.as_deref(),
            Some(view.database.groups[1].id.as_str())
        );
    });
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
    let (title, detail) = cx.pending_prompt().unwrap();
    assert!(title.contains("生产环境"));
    assert!(detail.contains("2 个本地连接配置"));
    cx.simulate_prompt_answer("取消");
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
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("删除分组");
    h.settle(cx);
    h.update(cx, |view, _, cx| {
        assert_eq!(view.database.connections.len(), 1);
        assert_eq!(view.database.groups.len(), 1);
        assert!(view.database.connections[0].profile.group.is_none());
        assert_eq!(view.database.active.as_deref(), Some("second"));
        assert_eq!(
            view.database.connections[0].editor.read(cx).value(),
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
    assert!(cx.pending_prompt().unwrap().1.contains("为空"));
    cx.simulate_prompt_answer("删除分组");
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
    assert!(cx.pending_prompt().unwrap().1.contains("为空"));
    h.update(cx, |view, _, cx| {
        view.move_database_connection("moving", Some(view.database.groups[0].id.clone()), cx);
    });
    cx.simulate_prompt_answer("删除分组");
    h.settle(cx);
    assert!(cx.pending_prompt().unwrap().1.contains("1 个本地连接配置"));
    h.update(cx, |view, _, _| view.database.connections[0].busy = true);
    cx.simulate_prompt_answer("删除分组");
    cx.run_until_parked();
    assert!(cx.pending_prompt().unwrap().1.contains("正在进行"));
    cx.simulate_prompt_answer("知道了");
    h.update(cx, |view, _, _| {
        assert_eq!(view.database.connections.len(), 1);
        assert_eq!(view.database.groups.len(), 1);
        view.database.connections[0].busy = false;
    });
    h.settle(cx);
    h.click(cx, ("database-connection", 0usize));
    press(&h, cx, "f2");
    press(&h, cx, "delete");
    assert!(!cx.has_pending_prompt());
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
