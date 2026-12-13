use super::test_support::*;
use super::{Cell, ConnectionConfig, ConnectionType, DatabaseState, IndexPath, Store, Tool};
use crate::ui::test_support::Harness;
use gpui_kit::TestAppContext;
use gpui_kit::{AppContext, ScrollDelta, point, px, size, test::TestWindowExt};

#[test]
fn nosql_json_preview_fits_one_line_without_changing_cell_contents() {
    let text = "{\n  \"name\": \"第一行\\n第二行\",\n  \"items\": [1, 2]\n}";
    let mut grid = super::ResultGrid {
        data: super::ResultSet {
            columns: vec!["document".into()],
            rows: vec![vec![Cell::Text(text.into())]],
            ..Default::default()
        },
        compact_json: true,
        ..Default::default()
    };
    let preview = grid.cell_preview(0, 0);
    assert!(!preview.contains(['\r', '\n']));
    assert!(preview.contains("第一行\\n第二行"));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&preview).unwrap(),
        serde_json::from_str::<serde_json::Value>(text).unwrap()
    );
    assert_eq!(grid.data.rows[0][0].text(), text);
    grid.compact_json = false;
    assert_eq!(grid.cell_preview(0, 0), text);
}

#[gpui_kit::test]
fn form_focus_keeps_the_normal_field_border_in_both_themes(cx: &mut TestAppContext) {
    use gpui_kit::{ElementId, Focusable};
    let h = Harness::new(cx, Tool::Base64, "");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    h.click(cx, ("database-form-driver", ConnectionType::Redis as usize));
    for dark in [true, false] {
        let fields = h.update(cx, |view, window, cx| {
            if view.workspace.dark != dark {
                view.theme(&super::super::SwitchTheme, window, cx);
            }
            let form = view.database.form.as_ref().unwrap();
            [
                (
                    ElementId::from("database-form-name"),
                    form.name.focus_handle(cx),
                ),
                (
                    ("select", form.redis_mode.entity_id()).into(),
                    form.redis_mode.focus_handle(cx),
                ),
            ]
        });
        for (id, focus) in fields {
            h.update(cx, |_, window, cx| focus.focus(window, cx));
            h.settle(cx);
            h.update(cx, |_, window, cx| {
                assert!(focus.is_focused(window));
                let field = window.find(id).bounds();
                let area = field.dilate(px(8.)).scale(window.scale_factor());
                let center = field.center().scale(window.scale_factor());
                let borders: Vec<_> = window
                    .painted_quads()
                    .into_iter()
                    .filter(|quad| {
                        quad.bounds.contains(&center)
                            && quad.bounds.is_contained_within(&area)
                            && quad.border_widths.top > 0.0.into()
                    })
                    .map(|quad| (quad.border_widths.top, quad.border_color))
                    .collect();
                let normal = (
                    px(1.).scale(window.scale_factor()),
                    cx.global::<super::Theme>().input,
                );
                assert!(
                    !borders.is_empty() && borders.iter().all(|border| *border == normal),
                    "{borders:?}"
                );
            });
        }
        h.update(cx, |_, window, _| {
            let button = window
                .find("database-form-save")
                .bounds()
                .scale(window.scale_factor());
            let accent = super::Palette::new(dark).accent.into();
            let fills: Vec<_> = window
                .painted_quads()
                .iter()
                .filter(|quad| {
                    quad.bounds
                        .is_contained_within(&button.dilate(px(2.).scale(window.scale_factor())))
                        && quad.bounds.contains(&button.center())
                })
                .map(|quad| quad.background)
                .collect();
            assert!(fills.contains(&accent), "Save button fills: {fills:?}");
        });
        h.click(cx, "database-form-name");
        cx.update_window(h.window.into(), |_, window, cx| {
            window.input("x", cx);
            window.press("tab", cx);
        })
        .unwrap();
        h.settle(cx);
        h.update(cx, |view, window, cx| {
            let form = view.database.form.as_ref().unwrap();
            assert!(form.name.read(cx).value().ends_with('x'));
            assert!(!form.name.focus_handle(cx).is_focused(window));
        });
    }
}

#[gpui_kit::test]
fn connection_form_password_toggle_follows_the_value(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    h.click(cx, ("database-form-driver", ConnectionType::Mysql as usize));
    let check = |cx: &mut TestAppContext, expected: &str, masked: bool| {
        h.update(cx, |view, window, cx| {
            let password = view.database.form.as_ref().unwrap().password.read(cx);
            assert_eq!(password.value(), expected);
            assert_eq!(password.presentation().is_masked(), masked);
            let toggle = window.try_find("toggle-mask");
            if expected.is_empty() {
                assert!(toggle.is_none());
            } else {
                let toggle = toggle.expect("密码框应显示查看按钮");
                assert!(toggle.visible());
                let field = window.find("database-form-password").bounds();
                assert!(toggle.bounds().is_contained_within(&field));
                assert!(toggle.bounds().left() > field.center().x);
            }
        });
    };
    check(cx, "", true);
    h.click(cx, "database-form-password");
    cx.update_window(h.window.into(), |_, window, cx| window.input("x", cx))
        .unwrap();
    h.settle(cx);
    check(cx, "x", true);
    h.click(cx, "toggle-mask");
    check(cx, "x", false);
    h.click(cx, "toggle-mask");
    check(cx, "x", true);
    h.click(cx, "toggle-mask");
    h.click(cx, "database-form-save");
    choose_connection_menu(&h, cx, 0, "编辑连接");
    check(cx, "x", true);
    h.click(cx, "toggle-mask");
    h.click(cx, "database-form-password");
    cx.update_window(h.window.into(), |_, window, cx| {
        window.press("backspace", cx)
    })
    .unwrap();
    h.settle(cx);
    check(cx, "", true);
    cx.update_window(h.window.into(), |_, window, cx| window.input("y", cx))
        .unwrap();
    h.settle(cx);
    check(cx, "y", true);
}

#[gpui_kit::test]
fn connection_form_switches_driver_fields_defaults_and_fits_small_windows(cx: &mut TestAppContext) {
    use super::{ConnectionConfig, DriverKind};
    let h = Harness::new(cx, Tool::Base64, "");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    let (initial_panel, initial_save) = h.update(cx, |_, window, _| {
        (
            window.find("database-connection-form").bounds(),
            window.find("database-form-save").bounds(),
        )
    });
    assert!(initial_panel.size.height >= px(600.));
    for dark in [true, false] {
        h.update(cx, |view, window, cx| {
            if view.workspace.dark != dark {
                view.theme(&super::super::SwitchTheme, window, cx);
            }
        });
        for connection_type in ConnectionType::ALL {
            let kind = connection_type.driver();
            h.click(cx, ("database-form-driver", connection_type as usize));
            h.update(cx, |view, window, cx| {
                let form = view.database.form.as_ref().unwrap();
                assert_eq!(form.connection_type, connection_type);
                assert_eq!(
                    form.port.read(cx).value(),
                    connection_type.port().to_string()
                );
                assert_eq!(form.database.read(cx).value(), kind.default_database());
                if kind == DriverKind::Sqlite {
                    assert!(form.values(cx).is_err());
                    return;
                }
                if matches!(kind, DriverKind::Oracle | DriverKind::SqlServer) {
                    form.user.update(cx, |s, cx| s.set_value("", window, cx));
                    assert!(form.values(cx).is_err());
                    form.user
                        .update(cx, |s, cx| s.set_value("reader", window, cx));
                    if kind == DriverKind::Oracle {
                        assert!(form.values(cx).is_err());
                        form.database
                            .update(cx, |s, cx| s.set_value("TESTPDB", window, cx));
                    }
                }
                let (profile, password) = form.values(cx).unwrap();
                assert!(password.is_empty());
                assert_eq!(
                    profile.name,
                    format!("127.0.0.1:{}", connection_type.port())
                );
                assert_eq!(profile.config.kind(), kind);
                assert_eq!(profile.config.connection_type(), connection_type);
                assert!(!profile.config.endpoint().3, "{kind:?}");
                if let ConnectionConfig::Mongodb(config) = profile.config {
                    assert_eq!(config.auth_database, "admin");
                }
            });
            cx.update_window(h.window.into(), |_, window, _| {
                let panel = window.find("database-connection-form").bounds();
                let rail = window.find("database-form-driver-list").bounds();
                let body = window.find("database-form-body").bounds();
                let selected = window.find(("database-form-driver", connection_type as usize));
                assert_eq!(panel, initial_panel, "{connection_type:?}");
                assert_eq!(window.find("database-form-save").bounds(), initial_save);
                assert!(selected.visible());
                assert_eq!(selected.checked(), Some(true));
                assert!(selected.bounds().is_contained_within(&rail));
                assert!(rail.right() <= body.left());
                let diagram = window.find("database-form-connection-diagram");
                assert!(diagram.bounds().is_contained_within(&body));
                assert!(
                    diagram.bounds().bottom() <= window.find("database-form-name").bounds().top()
                );
                let labels: Vec<_> = gpui_kit::base::test_support::texts(window)
                    .into_iter()
                    .filter(|text| text.visible() && text.path().starts_with(diagram.path()))
                    .collect();
                assert_eq!(labels.len(), 2, "{connection_type:?}");
                assert_eq!(labels[0].text(), "DevKit");
                assert_eq!(labels[1].text(), "数据库");
                let client = labels[0].bounds();
                let database = labels[1].bounds();
                assert!(client.right() < database.left());
                assert_eq!(client.top(), database.top());
                let gap = gpui_kit::Bounds::from_corners(
                    point(client.right(), diagram.bounds().top()),
                    point(database.left(), client.top()),
                )
                .scale(window.scale_factor());
                assert!(window.painted_quads().iter().any(|quad| {
                    quad.bounds.is_contained_within(&gap)
                        && quad.bounds.size.width > quad.bounds.size.height * 10.
                }));
                assert!(window.try_find("database-form-driver-heading").is_none());
                assert_eq!(
                    !window.find_all("database-form-tls").is_empty(),
                    kind != DriverKind::Sqlite
                );
                assert!(panel.left() >= px(0.) && panel.right() <= px(1050.));
                assert!(panel.top() >= px(0.) && panel.bottom() <= px(700.));
                for id in [
                    "database-form-save",
                    "database-form-cancel",
                    "database-test",
                    if kind == DriverKind::Sqlite {
                        "database-form-sqlite-path"
                    } else {
                        "database-form-host"
                    },
                    if kind == DriverKind::Sqlite {
                        "database-form-sqlite-browse"
                    } else if matches!(kind, DriverKind::Mongodb | DriverKind::Redis) {
                        "database-form-auth-mode"
                    } else {
                        "database-form-user"
                    },
                ] {
                    let element = window.find(id);
                    assert!(element.visible(), "{kind:?}: {id}");
                    let bounds = element.bounds();
                    assert!(
                        bounds.top() >= panel.top() && bounds.bottom() <= panel.bottom(),
                        "{kind:?}: {id} outside dialog"
                    );
                }
                assert_eq!(
                    !window.find_all("database-form-database").is_empty(),
                    matches!(
                        kind,
                        DriverKind::Postgres
                            | DriverKind::Dameng
                            | DriverKind::SqlServer
                            | DriverKind::Oracle
                    )
                );
                assert_eq!(
                    !window.find_all("database-form-redis-mode").is_empty(),
                    kind == DriverKind::Redis
                );
                assert!(window.find_all("database-form-auth-database").is_empty());
                assert_eq!(
                    !window.find_all("database-form-password").is_empty(),
                    matches!(
                        kind,
                        DriverKind::Mysql
                            | DriverKind::Postgres
                            | DriverKind::Dameng
                            | DriverKind::SqlServer
                            | DriverKind::Oracle
                            | DriverKind::Elasticsearch
                    )
                );
            })
            .unwrap();
        }
    }
    h.update(cx, |view, window, cx| {
        let form = view.database.form.as_ref().unwrap();
        form.port
            .update(cx, |state, cx| state.set_value("12345", window, cx));
    });
    h.click(cx, ("database-form-driver", ConnectionType::Redis as usize));
    h.update(cx, |view, window, cx| {
        let form = view.database.form.as_ref().unwrap();
        assert_eq!(form.port.read(cx).value(), "12345");
        form.redis_mode.update(cx, |state, cx| {
            state.set_selected_index(Some(IndexPath::new(2)), window, cx);
            cx.emit(super::SelectEvent::Confirm(state.selected_value().cloned()));
        });
        form.redis_auth.update(cx, |state, cx| {
            state.set_selected_value(&"用户名和密码".into(), window, cx);
            cx.emit(super::SelectEvent::Confirm(state.selected_value().cloned()));
        });
    });
    h.settle(cx);
    let (name, save) = cx
        .update_window(h.window.into(), |_, window, cx| {
            let name = window.find("database-form-name").bounds();
            let save = window.find("database-form-save").bounds();
            window.scroll(
                "database-form-body",
                ScrollDelta::Lines(point(0., -28.)),
                cx,
            );
            (name, save)
        })
        .unwrap();
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert!(window.find("database-form-name").bounds().top() < name.top());
        assert_eq!(window.find("database-form-save").bounds(), save);
        assert!(window.find("database-form-tls").visible());
    });
    h.click(
        cx,
        ("database-form-driver", ConnectionType::Postgres as usize),
    );
    h.click(cx, ("database-form-driver", ConnectionType::Redis as usize));
    h.update(cx, |_, window, _| {
        assert!(window.find("database-form-name").visible());
    });
    h.update(cx, |view, window, cx| {
        let form = view.database.form.as_ref().unwrap();
        form.redis_auth.update(cx, |state, cx| {
            state.set_selected_value(&"无认证".into(), window, cx);
        });
        assert_eq!(form.port.read(cx).value(), "12345");
        assert!(
            form.values(cx)
                .unwrap_err()
                .to_string()
                .contains("主服务名")
        );
        form.sentinel_service
            .update(cx, |state, cx| state.set_value("cache", window, cx));
        form.redis_nodes.update(cx, |state, cx| {
            state.set_value("[::1]:26380, other.test:0", window, cx)
        });
        assert!(form.values(cx).unwrap_err().to_string().contains("端口"));
        form.redis_nodes
            .update(cx, |state, cx| state.set_value("[::1]:26380", window, cx));
        view.save_database_form(window, cx);
        assert!(view.database.connections.is_empty());
    });
    h.settle(cx);
    h.update(cx, |view, window, cx| {
        let id = view.database.connections.last().unwrap().profile.id.clone();
        view.database_actions()
            .open_database_form(Some(&id), None, window, cx);
        let form = view.database.form.as_ref().unwrap();
        assert_eq!(form.redis_mode(cx), "哨兵");
        assert_eq!(form.redis_nodes.read(cx).value(), "[::1]:26380");
        assert_eq!(form.sentinel_service.read(cx).value(), "cache");
        assert_eq!(form.values(cx).unwrap().0.config.database(), "0");
    });
}

#[gpui_kit::test]
fn changing_driver_preserves_table_widths_and_invalidates_old_results(cx: &mut TestAppContext) {
    use devkit::database::{TableColumnWidths, catalog::TableRef};
    let h = Harness::new(cx, Tool::Base64, "");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    h.click(cx, "database-form-save");
    let id = h.update(cx, |view, window, cx| {
        let connection = &mut view.database.connections[0];
        connection.generation = 1;
        connection.table_widths.push(TableColumnWidths {
            table: TableRef {
                database: "test".into(),
                schema: None,
                name: "example".into(),
            },
            widths: [("id".into(), 145)].into(),
        });
        let id = connection.profile.id.clone();
        view.database_actions()
            .open_database_form(Some(&id), None, window, cx);
        id
    });
    h.settle(cx);
    h.click(
        cx,
        ("database-form-driver", ConnectionType::Postgres as usize),
    );
    h.click(cx, "database-form-save");
    let saved = Store::at(h.directory.path().join("workspace.sqlite3"))
        .load()
        .unwrap();
    assert!(matches!(
        saved.database.connections[0].config,
        ConnectionConfig::Postgres { .. }
    ));
    assert_eq!(saved.database.table_widths[&id][0].widths["id"], 145);
    h.update(cx, |view, _, _| {
        assert!(view.database.current_connection_mut(&id, 1).is_none());
        assert_eq!(
            view.database.connections[0].table_widths,
            saved.database.table_widths[&id]
        );
    });
}

#[gpui_kit::test]
fn connection_form_saves_tls_and_cancel_keeps_the_saved_setting(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    h.click(cx, "database-form-tls");
    h.update(cx, |view, _, cx| {
        assert!(
            view.database
                .form
                .as_ref()
                .unwrap()
                .values(cx)
                .unwrap()
                .0
                .config
                .endpoint()
                .3
        );
    });
    h.click(cx, "database-form-save");
    let store = Store::at(h.directory.path().join("workspace.sqlite3"));
    let id = store.load().unwrap().database.connections[0].id.clone();
    h.update(cx, |view, window, cx| {
        view.database_actions()
            .open_database_form(Some(&id), None, window, cx);
        assert!(view.database.form.as_ref().unwrap().tls);
    });
    h.settle(cx);
    h.click(cx, "database-form-tls");
    h.update(cx, |view, _, cx| {
        assert!(
            !view
                .database
                .form
                .as_ref()
                .unwrap()
                .values(cx)
                .unwrap()
                .0
                .config
                .endpoint()
                .3
        );
    });
    h.click(cx, "database-form-cancel");
    assert!(
        store.load().unwrap().database.connections[0]
            .config
            .endpoint()
            .3
    );
}

#[gpui_kit::test]
fn sql_server_connection_form_remembers_explicit_certificate_trust(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    h.click(
        cx,
        ("database-form-driver", ConnectionType::SqlServer as usize),
    );
    h.update(cx, |view, window, cx| {
        let form = view.database.form.as_ref().unwrap();
        assert!(!form.trust_server_certificate);
        form.user
            .update(cx, |s, cx| s.set_value("reader", window, cx));
    });
    h.click(cx, "database-form-tls");
    h.click(cx, "database-form-trust-server-certificate");
    h.click(cx, "database-form-save");
    let store = Store::at(h.directory.path().join("workspace.sqlite3"));
    let profile = store.load().unwrap().database.connections.remove(0);
    assert!(
        matches!(&profile.config, ConnectionConfig::SqlServer {server, trust_server_certificate: true, ..} if server.tls)
    );
    h.update(cx, |v, w, cx| {
        v.database_actions()
            .open_database_form(Some(&profile.id), None, w, cx)
    });
    h.settle(cx);
    h.update(cx, |v, _, _| {
        assert!(v.database.form.as_ref().unwrap().trust_server_certificate)
    });
    h.click(cx, "database-form-tls");
    h.update(cx, |v,_,cx| assert!(matches!(v.database.form.as_ref().unwrap().values(cx).unwrap().0.config, ConnectionConfig::SqlServer {server, trust_server_certificate: false, ..} if !server.tls)));
}

#[gpui_kit::test]
fn dameng_form_restores_custom_endpoint_schema_and_saved_password(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    h.click(
        cx,
        ("database-form-driver", ConnectionType::Dameng as usize),
    );
    h.update(cx, |view, window, cx| {
        let form = view.database.form.as_ref().unwrap();
        assert_eq!(form.port.read(cx).value(), "5236");
        for (field, value) in [
            (&form.port, "15236"),
            (&form.user, "test_user"),
            (&form.database, "Test Schema"),
            (&form.password, "SYNTHETIC_DM_PASSWORD"),
        ] {
            field.update(cx, |input, cx| input.set_value(value, window, cx));
        }
    });
    h.click(cx, "database-form-tls");
    h.click(cx, "database-form-save");
    let saved = Store::at(h.directory.path().join("workspace.sqlite3"))
        .load()
        .unwrap()
        .database;
    let profile = &saved.connections[0];
    let ConnectionConfig::Dameng { server, .. } = &profile.config else {
        panic!("expected a DM8 profile")
    };
    assert_eq!(
        (
            server.port,
            server.user.as_str(),
            server.database.as_str(),
            server.tls
        ),
        (15236, "test_user", "Test Schema", true)
    );
    assert!(
        !serde_json::to_string(&profile.config)
            .unwrap()
            .contains("SYNTHETIC_DM_PASSWORD")
    );
    let password = &saved.passwords[&profile.id];
    assert_eq!(password.as_str(), "SYNTHETIC_DM_PASSWORD");
    assert!(!format!("{password:?}").contains(password.as_str()));
    let db = rusqlite::Connection::open(h.directory.path().join("workspace.sqlite3")).unwrap();
    let plaintext: String = db
        .query_row(
            "SELECT password FROM db_connections WHERE id = ?1",
            [&profile.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(plaintext, password.as_str());
    h.update(cx, |view, window, cx| {
        view.database_actions()
            .open_database_form(Some(&profile.id), None, window, cx);
        let (edited, secret) = view.database.form.as_ref().unwrap().values(cx).unwrap();
        assert_eq!(edited.config, profile.config);
        assert_eq!(secret, "SYNTHETIC_DM_PASSWORD");
    });
}

#[gpui_kit::test]
fn redis_connection_switches_topologies_and_uses_database_zero(cx: &mut TestAppContext) {
    use super::RedisTopology;
    let h = Harness::new(cx, Tool::Base64, "");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    h.click(cx, ("database-form-driver", ConnectionType::Redis as usize));
    h.update(cx, |view, _, cx| {
        let form = view.database.form.as_mut().unwrap();
        assert_eq!(form.redis_mode(cx), "单机");
        assert_eq!(form.values(cx).unwrap().0.config.database(), "0");
        form.tls = true;
    });
    for (index, port) in [(2, "26379"), (1, "6379")] {
        h.update(cx, |view, window, cx| {
            let form = view.database.form.as_ref().unwrap();
            form.redis_mode.update(cx, |state, cx| {
                state.set_selected_index(Some(IndexPath::new(index)), window, cx);
                cx.emit(super::SelectEvent::Confirm(state.selected_value().cloned()));
            });
        });
        h.settle(cx);
        h.update(cx, |view, window, cx| {
            let form = view.database.form.as_ref().unwrap();
            assert_eq!(form.port.read(cx).value(), port);
            assert!(window.find_all("database-form-database").is_empty());
            assert!(!window.find_all("database-form-redis-nodes").is_empty());
            assert_eq!(
                !window.find_all("database-form-sentinel-service").is_empty(),
                index == 2
            );
        });
    }
    h.click(cx, "database-form-save");
    choose_connection_menu(&h, cx, 0, "编辑连接");
    h.update(cx, |view, _, cx| {
        let form = view.database.form.as_ref().unwrap();
        let ConnectionConfig::Redis(config) = form.values(cx).unwrap().0.config else {
            panic!()
        };
        assert!(matches!(config.topology, RedisTopology::Cluster { .. }));
        assert_eq!(config.database, 0);
        assert!(config.tls);
    });
}

#[gpui_kit::test]
fn network_connection_form_uses_host_and_port_for_blank_names(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    for connection_type in ConnectionType::ALL
        .into_iter()
        .filter(|kind| *kind != ConnectionType::Sqlite)
    {
        h.click(cx, ("database-form-driver", connection_type as usize));
        h.update(cx, |view, window, cx| {
            let form = view.database.form.as_ref().unwrap();
            form.host.update(cx, |state, cx| {
                state.set_value(" db.example.test ", window, cx)
            });
            form.port
                .update(cx, |state, cx| state.set_value("15432", window, cx));
            if matches!(
                connection_type,
                ConnectionType::Oracle | ConnectionType::SqlServer
            ) {
                form.user
                    .update(cx, |s, cx| s.set_value("reader", window, cx));
                form.database
                    .update(cx, |s, cx| s.set_value("TESTDB", window, cx));
            }
            for (name, expected) in [
                ("", "db.example.test:15432"),
                ("   ", "db.example.test:15432"),
                ("  本地开发库  ", "本地开发库"),
            ] {
                form.name
                    .update(cx, |state, cx| state.set_value(name, window, cx));
                let (profile, _) = form.values(cx).unwrap();
                assert_eq!(profile.name, expected, "{connection_type:?}: {name:?}");
                assert_eq!(profile.config.endpoint().0, "db.example.test");
                assert_eq!(profile.config.endpoint().1, 15432);
            }
        });
    }
}

#[gpui_kit::test]
fn nosql_profiles_round_trip_without_password_or_sql_only_fields(cx: &mut TestAppContext) {
    use super::DriverKind;
    let h = Harness::new(cx, Tool::Base64, "");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    for index in 2..5 {
        h.click(
            cx,
            (
                "database-form-driver",
                ConnectionType::from(DriverKind::ALL[index]) as usize,
            ),
        );
        h.update(cx, |view, window, cx| {
            let form = view.database.form.as_ref().unwrap();
            if index == 2 || index == 3 {
                let (auth, mode) = if index == 2 {
                    (&form.mongo_auth, "密码")
                } else {
                    (&form.redis_auth, "用户名和密码")
                };
                auth.update(cx, |s, cx| s.set_selected_value(&mode.into(), window, cx));
            }
            form.password.update(cx, |state, cx| {
                state.set_value("SYNTHETIC_NOSQL_SECRET", window, cx)
            });
            form.user
                .update(cx, |state, cx| state.set_value("synthetic", window, cx));
            let (profile, password) = form.values(cx).unwrap();
            assert_eq!(password, "SYNTHETIC_NOSQL_SECRET");
            let saved = serde_json::to_string(&profile.config).unwrap();
            assert!(!saved.contains("SYNTHETIC_NOSQL_SECRET"));
            assert!(!saved.contains("auth_database") || index == 2);
            if index == 4 {
                assert!(!saved.contains("\"database\""));
            }
            if index == 2 || index == 3 {
                assert_eq!(
                    profile.config.database(),
                    if index == 2 { "test" } else { "0" }
                );
                let auth = if index == 2 {
                    &form.mongo_auth
                } else {
                    &form.redis_auth
                };
                auth.update(cx, |state, cx| {
                    state.set_selected_value(&"无认证".into(), window, cx)
                });
                let (anonymous, secret) = form.values(cx).unwrap();
                assert!(secret.is_empty() && anonymous.config.endpoint().2.is_empty());
            }
            let config: ConnectionConfig = serde_json::from_str(&saved).unwrap();
            assert_eq!(config, profile.config);
            assert_eq!(config.kind(), DriverKind::ALL[index]);
            let connection = super::DatabaseConnection::new(profile, window, cx);
            assert!(connection.password.is_empty());
            assert_eq!(
                connection.main.editor.read(cx).language_name().as_ref(),
                DriverKind::ALL[index].language()
            );
        });
    }
}

#[gpui_kit::test]
fn postgres_optional_database_round_trips_through_the_form(cx: &mut TestAppContext) {
    check_optional_database_profile(cx, ConnectionType::Postgres, "5432", "postgres");
}

#[gpui_kit::test]
fn kingbase_optional_database_round_trips_through_the_form(cx: &mut TestAppContext) {
    check_optional_database_profile(cx, ConnectionType::Kingbase, "54321", "system");
}

fn check_optional_database_profile(
    cx: &mut TestAppContext,
    connection_type: ConnectionType,
    port: &str,
    user: &str,
) {
    let h = Harness::new(cx, Tool::Base64, "");
    let workspace = h.directory.path().join("workspace.sqlite3");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    h.click(cx, ("database-form-driver", connection_type as usize));
    h.update(cx, |view, window, cx| {
        let form = view.database.form.as_ref().unwrap();
        assert!(form.database.read(cx).value().is_empty());
        assert_eq!(form.port.read(cx).value(), port);
        assert_eq!(form.user.read(cx).value(), user);
        form.user
            .update(cx, |s, cx| s.set_value("reader", window, cx));
    });
    for (input, saved, target) in [
        ("  ", "", "reader"),
        ("reporting", "reporting", "reporting"),
    ] {
        h.update(cx, |view, window, cx| {
            let form = view.database.form.as_ref().unwrap();
            form.database
                .update(cx, |s, cx| s.set_value(input, window, cx));
        });
        h.click(cx, "database-form-save");
        let database = Store::at(workspace.clone()).load().unwrap().database;
        let [profile] = database.connections.as_slice() else {
            panic!("expected one saved connection");
        };
        assert_eq!(profile.config.connection_type(), connection_type);
        let (ConnectionConfig::Postgres { server, .. } | ConnectionConfig::Kingbase { server, .. }) =
            &profile.config
        else {
            panic!("expected a PostgreSQL-compatible connection");
        };
        assert_eq!(server.database, saved);
        assert_eq!(profile.config.database(), target);
        choose_connection_menu(&h, cx, 0, "编辑连接");
        h.update(cx, |view, _, cx| {
            let form = view.database.form.as_ref().unwrap();
            assert_eq!(form.connection_type, connection_type);
            assert_eq!(form.database.read(cx).value(), saved);
        });
    }
    h.click(cx, "database-form-cancel");
    choose_connection_menu(&h, cx, 0, "复制连接…");
    h.click(cx, "database-form-save");
    let saved = Store::at(workspace).load().unwrap().database;
    assert_eq!(saved.connections.len(), 2);
    assert_eq!(saved.connections[0].config, saved.connections[1].config);
}

#[gpui_kit::test]
#[ignore = "requires a disposable PostgreSQL server"]
fn postgres_optional_database_tests_and_opens_the_chosen_database(cx: &mut TestAppContext) {
    check_pg_connection(cx, ConnectionType::Postgres, "DEVKIT_TEST_POSTGRES");
}

#[gpui_kit::test]
#[ignore = "requires a disposable KingbaseES PostgreSQL-compatible endpoint"]
fn kingbase_tests_and_opens_the_chosen_database(cx: &mut TestAppContext) {
    check_pg_connection(cx, ConnectionType::Kingbase, "DEVKIT_TEST_KINGBASE");
}

fn check_pg_connection(cx: &mut TestAppContext, connection_type: ConnectionType, prefix: &str) {
    let setting = |name| std::env::var(format!("{prefix}_{name}")).unwrap();
    let database = setting("DATABASE");
    let user = setting("USER");
    let expected = if database.is_empty() {
        &user
    } else {
        &database
    };
    let h = Harness::new(cx, Tool::Base64, "");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    h.click(cx, ("database-form-driver", connection_type as usize));
    h.update(cx, |view, window, cx| {
        let form = view.database.form.as_ref().unwrap();
        for (field, value) in [
            (&form.host, setting("HOST")),
            (&form.port, setting("PORT")),
            (&form.user, user.clone()),
            (&form.password, setting("PASSWORD")),
            (&form.database, database.clone()),
        ] {
            field.update(cx, |s, cx| s.set_value(value, window, cx));
        }
    });
    h.click(cx, "database-test");
    h.update(cx, |view, _, _| {
        let form = view.database.form.as_ref().unwrap();
        assert!(
            form.feedback
                .message()
                .starts_with(&format!("连接成功 · {} ", connection_type.name())),
            "{}",
            form.feedback.message()
        );
    });
    h.click(cx, "database-form-save");
    choose_connection_menu(&h, cx, 0, "打开连接");
    h.update(cx, |view, _, _| {
        let connection = &view.database.connections[0];
        assert_eq!(connection.profile.config.connection_type(), connection_type);
        let session = connection.main.session.as_ref().unwrap();
        let response = session.execute("SELECT current_database()".into()).unwrap();
        let result = futures::executor::block_on(response).unwrap();
        assert!(result.error.is_none(), "{:?}", result.error);
        assert_eq!(result.results[0].rows[0][0].text(), expected.as_str());
    });
    super::browser::test_support::open_sql_folders(&h, cx, expected);
}

#[gpui_kit::test]
fn saved_mariadb_row_loads_its_product_icon_before_opening_the_form(cx: &mut TestAppContext) {
    use super::{ConnectionProfile, Image, ImageFormat, ServerConfig, Workspace};
    use std::sync::Arc;

    let mut workspace = Workspace::default();
    workspace.database.connections.push(ConnectionProfile {
        id: "example".into(),
        name: "Example".into(),
        config: ConnectionConfig::mariadb(ServerConfig {
            host: "localhost".into(),
            port: 3306,
            user: String::new(),
            database: String::new(),
            tls: false,
        }),
        group: None,
        command: String::new(),
    });
    let h = Harness::with_workspace(cx, workspace);
    let image = |bytes: &[u8]| Arc::new(Image::from_bytes(ImageFormat::Png, bytes.to_vec()));
    let maria = image(include_bytes!("../../../assets/database-icons/mariadb.png"));
    let mysql = image(include_bytes!("../../../assets/database-icons/mysql.png"));
    h.click(cx, ("module", 1usize));
    h.update(cx, |_, window, cx| {
        assert!(window.find(("database-connection", 0usize)).visible());
        assert!(maria.get_render_image(window, cx).is_some());
        assert!(mysql.clone().get_render_image(window, cx).is_none());
    });
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    h.update(cx, |_, window, cx| {
        assert!(mysql.get_render_image(window, cx).is_some());
    });
}

#[gpui_kit::test]
fn mysql_and_mariadb_keep_distinct_types_through_save_edit_and_copy(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "");
    let workspace = h.directory.path().join("workspace.sqlite3");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    h.click(cx, ("database-form-driver", ConnectionType::Mysql as usize));
    h.update(cx, |view, window, cx| {
        let form = view.database.form.as_mut().unwrap();
        form.port
            .update(cx, |state, cx| state.set_value("13306", window, cx));
        form.tls = true;
        cx.notify();
    });
    h.click(cx, "database-form-save");
    choose_connection_menu(&h, cx, 0, "编辑连接");
    h.update(cx, |view, _, cx| {
        let form = view.database.form.as_ref().unwrap();
        assert_eq!(form.connection_type, ConnectionType::Mysql);
        assert_eq!(form.port.read(cx).value(), "13306");
        assert!(form.values(cx).unwrap().0.config.database().is_empty());
        assert!(form.tls);
    });
    h.click(cx, "database-form-cancel");

    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    h.click(
        cx,
        ("database-form-driver", ConnectionType::Mariadb as usize),
    );
    h.update(cx, |view, window, cx| {
        let form = view.database.form.as_ref().unwrap();
        assert_eq!(form.port.read(cx).value(), "3306");
        assert_eq!(form.user.read(cx).value(), "root");
        form.name
            .update(cx, |state, cx| state.set_value("MariaDB 示例", window, cx));
    });
    h.click(cx, "database-form-save");

    choose_connection_menu(&h, cx, 1, "编辑连接");
    h.update(cx, |view, _, _| {
        assert_eq!(
            view.database.form.as_ref().unwrap().connection_type,
            ConnectionType::Mariadb
        );
    });
    h.click(cx, "database-form-cancel");
    choose_connection_menu(&h, cx, 1, "新建连接…");
    h.update(cx, |view, _, _| {
        assert_eq!(
            view.database.form.as_ref().unwrap().connection_type,
            ConnectionType::Mariadb
        );
    });
    h.click(cx, "database-form-cancel");
    choose_connection_menu(&h, cx, 1, "复制连接…");
    h.click(cx, "database-form-save");

    let stored = Store::at(workspace).load().unwrap().database;
    assert_eq!(stored.connections.len(), 3);
    assert_eq!(
        stored.connections[0].config.connection_type(),
        ConnectionType::Mysql
    );
    assert_eq!(stored.connections[0].config.endpoint().1, 13306);
    for profile in &stored.connections[1..] {
        assert!(matches!(profile.config, ConnectionConfig::Mariadb { .. }));
        assert_eq!(profile.config.kind(), super::DriverKind::Mysql);
        assert_eq!(
            serde_json::to_value(&profile.config).unwrap()["driver"],
            "mariadb"
        );
    }
    assert_eq!(stored.connections[1].config, stored.connections[2].config);
    assert_ne!(stored.connections[1].id, stored.connections[2].id);
}

#[gpui_kit::test]
fn connection_form_only_expires_the_latest_success(cx: &mut TestAppContext) {
    use std::time::Duration;

    let h = Harness::new(cx, Tool::Base64, "");
    let path = h.directory.path().join("connection-test.sqlite");
    super::SqliteConfig::create_file(&path).unwrap();
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    h.click(
        cx,
        ("database-form-driver", ConnectionType::Sqlite as usize),
    );
    let (neutral, passed, failed) = h.update(cx, |view, _, cx| {
        let theme = cx.global::<super::Theme>();
        (
            super::Palette::new(view.workspace.dark).muted.opacity(0.45),
            theme.success,
            theme.danger.opacity(0.55),
        )
    });
    let check_line = |cx: &mut TestAppContext, color: gpui_kit::Hsla, warning: bool| {
        h.update(cx, |_, window, _| {
            let line = window.find("database-form-connection-line").bounds();
            let area = line.dilate(px(1.)).scale(window.scale_factor());
            let segments = window
                .painted_quads()
                .into_iter()
                .filter(|quad| {
                    quad.background == color.into() && quad.bounds.is_contained_within(&area)
                })
                .count();
            assert_eq!(segments, if warning { 2 } else { 1 });
            let marker = window.try_find("database-form-connection-warning");
            assert_eq!(marker.is_some(), warning);
            if let Some(marker) = marker {
                assert!(marker.visible());
                assert_eq!(marker.bounds().center(), line.center());
            }
        });
    };
    check_line(cx, neutral, false);
    h.click(cx, "database-test");
    check_line(cx, failed, true);
    h.update(cx, |view, window, cx| {
        view.database
            .form
            .as_ref()
            .unwrap()
            .sqlite_path
            .update(cx, |field, cx| {
                field.set_value(path.to_string_lossy().into_owned(), window, cx)
            });
    });
    let advance = |cx: &mut TestAppContext, ms| {
        cx.executor().advance_clock(Duration::from_millis(ms));
        h.settle(cx);
    };
    let message = |cx: &mut TestAppContext| {
        h.update(cx, |view, window, _| {
            window.try_find("database-form-message").map(|_| {
                view.database
                    .form
                    .as_ref()
                    .unwrap()
                    .feedback
                    .message()
                    .to_owned()
            })
        })
    };
    h.click(cx, "database-test");
    let success = message(cx).unwrap();
    assert!(success.starts_with("连接成功 · SQLite"));
    check_line(cx, passed, false);
    advance(cx, 2000);
    h.click(cx, "database-test");
    advance(cx, 2999);
    assert_eq!(message(cx).as_deref(), Some(success.as_str()));
    advance(cx, 1);
    assert_eq!(message(cx), None);
    check_line(cx, passed, false);

    h.click(cx, "database-test");
    assert_eq!(message(cx).as_deref(), Some(success.as_str()));
    std::fs::write(&path, b"invalid SQLite test fixture").unwrap();
    h.click(cx, "database-test");
    let failure = message(cx).unwrap();
    assert!(failure.contains("无法读取 SQLite 数据库目录"), "{failure}");
    check_line(cx, failed, true);
    h.click(cx, "database-form-name");
    cx.update_window(h.window.into(), |_, window, cx| window.input("local", cx))
        .unwrap();
    advance(cx, 6000);
    assert_eq!(message(cx).as_deref(), Some(failure.as_str()));
    h.click(cx, "database-form-message-close");
    assert_eq!(message(cx), None);
    check_line(cx, failed, true);
    h.click(cx, "database-form-sqlite-path");
    cx.update_window(h.window.into(), |_, window, cx| window.input(".bak", cx))
        .unwrap();
    h.settle(cx);
    check_line(cx, neutral, false);
}

#[gpui_kit::test]
fn connection_form_long_error_floats_over_the_parameters(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    h.click(
        cx,
        ("database-form-driver", ConnectionType::Oracle as usize),
    );
    let layout = |window: &gpui_kit::Window| {
        [
            "database-form-driver-list",
            "database-form-body",
            "database-test",
            "database-form-save",
        ]
        .map(|id| window.find(id).bounds())
    };
    h.update(cx, |view, window, cx| {
        let form = view.database.form.as_ref().unwrap();
        form.name
            .update(cx, |name, cx| name.set_value("本地测试连接", window, cx));
    });
    h.settle(cx);
    let before = h.update(cx, |view, window, cx| {
        let form = view.database.form.as_mut().unwrap();
        form.feedback =
            super::ConnectionFeedback::TestError("测试连接失败，无法加载测试客户端。\n".repeat(20));
        cx.notify();
        layout(window)
    });
    h.settle(cx);
    let message_bounds = |window: &gpui_kit::Window| {
        gpui_kit::base::test_support::texts(window)
            .into_iter()
            .find(|text| {
                text.text()
                    .starts_with("测试连接失败，无法加载测试客户端。")
            })
            .unwrap()
            .bounds()
    };
    let (start, close_bounds) = cx
        .update_window(h.window.into(), |_, window, cx| {
            let after = layout(window);
            assert_eq!(after, before);
            let last = window.find((
                "database-form-driver",
                ConnectionType::Elasticsearch as usize,
            ));
            assert!(last.bounds().is_contained_within(&after[0]));
            let feedback = window.find("database-form-message");
            assert!(feedback.visible());
            assert!(feedback.bounds().is_contained_within(&after[1]));
            let close = window.find("database-form-message-close");
            assert!(close.visible());
            assert_eq!(close.label(), Some("关闭提示"));
            let bounds = close.bounds();
            assert!(bounds.is_contained_within(&feedback.bounds()));
            assert!(bounds.top() - feedback.bounds().top() <= px(8.));
            assert!(feedback.bounds().right() - bounds.right() <= px(8.));
            let text = message_bounds(window);
            assert!(text.right() <= bounds.left());
            assert!(text.bottom() > feedback.bounds().bottom());
            window.scroll(
                "database-form-message",
                ScrollDelta::Lines(point(0., -60.)),
                cx,
            );
            (text, bounds)
        })
        .unwrap();
    h.settle(cx);
    h.update(cx, |_, window, _| {
        let end = message_bounds(window);
        assert!(end.top() < start.top());
        assert!(end.bottom() <= window.find("database-form-message").bounds().bottom());
        assert_eq!(
            window.find("database-form-message-close").bounds(),
            close_bounds
        );
        assert_eq!(layout(window), before);
    });
    h.click(cx, "database-form-message-close");
    h.update(cx, |view, window, cx| {
        assert!(window.try_find("database-form-message").is_none());
        let form = view.database.form.as_ref().unwrap();
        assert_eq!(form.connection_type, ConnectionType::Oracle);
        assert_eq!(form.name.read(cx).value(), "本地测试连接");
        assert_eq!(layout(window), before);
    });
}

#[gpui_kit::test]
fn connection_form_validates_before_saving_and_cancel_preserves_tools(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "工具草稿保留");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    let (panel, test_button) = h.update(cx, |_, window, _| {
        (
            window.find("database-connection-form").bounds(),
            window.find("database-test").bounds(),
        )
    });
    h.update(cx, |view, window, cx| {
        let form = view.database.form.as_ref().unwrap();
        form.host
            .update(cx, |state, cx| state.set_value("", window, cx));
        form.password.update(cx, |state, cx| {
            state.set_value("SYNTHETIC_FORM_PASSWORD", window, cx)
        });
    });
    h.click(cx, "database-form-save");
    h.update(cx, |view, window, _| {
        assert!(view.database.connections.is_empty());
        let form = view.database.form.as_ref().unwrap();
        assert!(form.feedback.is_error());
        assert!(form.feedback.message().contains("主机不能为空"));
        let feedback = window.find("database-form-message");
        assert!(feedback.visible());
        assert_eq!(window.find("database-connection-form").bounds(), panel);
        assert_eq!(window.find("database-test").bounds(), test_button);
        assert!(feedback.bounds().bottom() <= window.find("database-test").bounds().top());
    });
    h.click(cx, "database-form-host");
    cx.update_window(h.window.into(), |_, window, cx| {
        window.input("localhost", cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |view, window, _| {
        assert!(
            view.database
                .form
                .as_ref()
                .unwrap()
                .feedback
                .message()
                .is_empty()
        );
        assert!(window.try_find("database-form-message").is_none());
    });
    h.click(cx, "database-form-cancel");
    h.click(cx, ("module", 0usize));
    h.update(cx, |view, _, cx| {
        assert!(!view.database.form_open());
        assert!(view.database.connections.is_empty());
        assert_eq!(view.tools.tabs[0].input.read(cx).value(), "工具草稿保留");
    });
    let contents =
        crate::ui::test_support::workspace_bytes_text(h.directory.path().join("workspace.sqlite3"));
    assert!(!contents.contains("SYNTHETIC_FORM_PASSWORD"));
}

#[gpui_kit::test]
#[ignore = "requires disposable MySQL and PostgreSQL servers"]
fn database_buttons_use_real_connections_results_and_clipboard(cx: &mut TestAppContext) {
    for (prefix, postgres) in [("DEVKIT_TEST_MYSQL", false), ("DEVKIT_TEST_POSTGRES", true)] {
        let value = |name| {
            std::env::var(format!("{prefix}_{name}"))
                .expect("missing disposable database test configuration")
        };
        let password = value("PASSWORD");
        let h = Harness::new(cx, Tool::Base64, "工具区内容");
        h.click(cx, ("module", 1usize));
        choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
        if postgres {
            h.click(
                cx,
                ("database-form-driver", ConnectionType::Postgres as usize),
            );
        }
        h.update(cx, |view, window, cx| {
            let form = view.database.form.as_ref().unwrap();
            for (state, text) in [
                (&form.name, "数据库界面验收".into()),
                (&form.host, value("HOST")),
                (&form.port, value("PORT")),
                (&form.user, value("USER")),
                (&form.password, password.clone()),
            ] {
                state.update(cx, |state, cx| state.set_value(text, window, cx));
            }
            if postgres {
                form.database
                    .update(cx, |s, cx| s.set_value(value("DATABASE"), window, cx));
            }
        });
        h.click(cx, "database-test");
        h.update(cx, |view, _, _| {
            let form = view.database.form.as_ref().unwrap();
            assert!(!form.feedback.is_error(), "{}", form.feedback.message());
            assert!(form.feedback.message().starts_with("连接成功"));
        });
        h.click(cx, "database-form-save");
        choose_connection_menu(&h, cx, 0, "打开连接");
        let [_, _, _, folder] =
            super::browser::test_support::open_sql_folders(&h, cx, &value("DATABASE"));
        choose_tree_menu(&h, cx, folder, "新建查询");
        h.update(cx, |view, window, cx| {
            assert!(!view.database.form_open());
            let connection = &view.database.connections[0];
            assert!(connection.query_tabs[&0].connected, "{}", connection.query_tabs[&0].message);
            connection.query_tabs[&0].editor.update(cx, |state, cx| state.set_value("SELECT 42 AS answer, '中文结果' AS label, NULL AS optional_value; SELECT 7 AS second_result;", window, cx));
        });
        h.click(cx, "database-execute");
        h.update(cx, |view, _, _| {
            let connection = &view.database.connections[0];
            assert!(
                !connection.query_tabs[&0].error,
                "{}",
                connection.query_tabs[&0].message
            );
            assert_eq!(connection.query_tabs[&0].execution.results.len(), 2);
            assert_eq!(connection.query_tabs[&0].selected_result, Some(1));
        });
        h.click(cx, ("database-result", 0usize));
        h.update(cx, |view, _, cx| {
            let connection = &view.database.connections[0];
            let grid = connection.query_tabs[&0].grid.read(cx);
            assert_eq!(
                grid.delegate().data.columns,
                ["answer", "label", "optional_value"]
            );
            assert_eq!(
                grid.delegate().data.rows[0],
                [
                    Cell::Text("42".into()),
                    Cell::Text("中文结果".into()),
                    Cell::Null
                ]
            );
            connection.query_tabs[&0]
                .grid
                .update(cx, |grid, cx| grid.set_selected_cell(0, 1, cx));
        });
        h.settle(cx);
        h.click(cx, "database-copy-cell");
        cx.update(|cx| {
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().unwrap(),
                "中文结果"
            )
        });
        h.click(cx, "database-copy-result");
        cx.update(|cx| {
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().unwrap(),
                "answer\tlabel\toptional_value\r\n42\t中文结果\tNULL"
            )
        });
        h.update(cx, |view, window, cx| {
            view.database.connections[0].query_tabs[&0]
                .editor
                .update(cx, |state, cx| {
                    state.set_value("SELECT * FROM devkit_ui_missing_table", window, cx)
                });
        });
        h.click(cx, "database-execute");
        h.update(cx, |view, _, _| {
            let connection = &view.database.connections[0];
            assert!(connection.query_tabs[&0].error);
            assert!(connection.query_tabs[&0].connected);
            assert!(connection.query_tabs[&0].execution.results.is_empty());
            assert!(connection.query_tabs[&0].selected_result.is_none());
        });
        h.update(cx, |view, window, cx| {
            view.database.connections[0].query_tabs[&0]
                .editor
                .update(cx, |state, cx| {
                    state.set_value("SELECT 99 AS recovered", window, cx)
                });
        });
        h.click(cx, "database-execute");
        h.click(cx, ("module", 0usize));
        h.update(cx, |view, _, cx| {
            assert_eq!(view.tools.tabs[0].input.read(cx).value(), "工具区内容")
        });
        h.click(cx, ("module", 1usize));
        h.update(cx, |view, _, cx| {
            assert_eq!(
                view.database.connections[0].query_tabs[&0]
                    .grid
                    .read(cx)
                    .delegate()
                    .data
                    .rows[0][0],
                Cell::Text("99".into())
            );
        });
        save_named_query(&h, cx, "已恢复的查询");
        choose_connection_menu(&h, cx, 0, "关闭连接");
        h.update(cx, |view, _, _| {
            assert!(!view.database.connections[0].main.connected)
        });
        let loaded = Store::at(h.directory.path().join("workspace.sqlite3"))
            .load()
            .unwrap();
        assert_eq!(loaded.database.connections.len(), 1);
        assert_eq!(
            loaded.database.queries[&loaded.database.connections[0].id][0].command,
            "SELECT 99 AS recovered"
        );
        h.update(cx, |view, window, cx| {
            view.database = DatabaseState::new(loaded.database, window, cx);
            let connection = &view.database.connections[0];
            assert!(!connection.main.connected);
            assert!(connection.saved_password() == password);
            assert!(connection.main.execution.results.is_empty());
            assert_eq!(
                connection.queries.current[&0].command,
                "SELECT 99 AS recovered"
            );
            assert!(connection.query_tabs.is_empty());
        });
        {
            choose_connection_menu(&h, cx, 0, "打开连接");
            h.update(cx, |view, _, _| {
                let pane = &view.database.connections[0].main;
                assert!(pane.connected, "{}", pane.message);
            });
        }
    }
}
