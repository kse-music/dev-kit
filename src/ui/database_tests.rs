use super::super::tests::Harness;
use super::{Cell, DatabaseState, IndexPath, Store, Tool};
use gpui_kit::TestAppContext;
use gpui_kit::{AppContext, px, size, test::TestWindowExt};

pub(super) fn choose_tree_menu(
    h: &Harness,
    cx: &mut TestAppContext,
    trigger: impl Into<gpui_kit::ElementId>,
    label: &str,
) {
    let trigger = trigger.into();
    cx.update_window(h.window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.right_click(trigger, cx);
    })
    .unwrap();
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, cx| {
        let target = window.within("popup-menu").find_by_label(label);
        assert!(target.visible());
        let id = target.path().last().unwrap().clone();
        window.within("popup-menu").click(id, cx);
    })
    .unwrap();
    h.settle(cx);
}

pub(super) fn check_disabled_item(
    h: &Harness,
    cx: &mut TestAppContext,
    trigger: impl Into<gpui_kit::ElementId>,
    label: &str,
) {
    choose_tree_menu(h, cx, trigger, label);
    cx.update_window(h.window.into(), |_, window, cx| {
        assert!(
            window.within("popup-menu").find_by_label(label).visible(),
            "disabled command dismissed the menu: {label}"
        );
        window.press("escape", cx);
    })
    .unwrap();
    h.settle(cx);
}

pub(super) fn choose_connection_menu(
    h: &Harness,
    cx: &mut TestAppContext,
    index: usize,
    label: &str,
) {
    choose_tree_menu(h, cx, ("database-connection", index), label);
}

pub(super) fn save_named_query(h: &Harness, cx: &mut TestAppContext, name: &str) {
    h.click(cx, "query-save");
    cx.update_window(h.window.into(), |_, window, cx| {
        assert!(window.find("query-name").visible());
        window.input(name, cx);
        window.press("enter", cx);
    })
    .unwrap();
    h.settle(cx);
}

pub(super) fn enter_catalog_definition(h: &Harness, cx: &mut TestAppContext, definition: &str) {
    cx.update_window(h.window.into(), |_, w, cx| {
        assert!(w.find("catalog-definition-editor").visible());
        assert!(w.try_find("catalog-save-name").is_none());
        w.click("catalog-definition-editor", cx);
        w.press("ctrl-a", cx);
        w.input(definition, cx);
    })
    .unwrap();
    h.settle(cx);
}

pub(super) fn save_new_catalog_object(h: &Harness, cx: &mut TestAppContext, name: &str) {
    h.click(cx, "catalog-editor-save");
    cx.update_window(h.window.into(), |_, w, cx| {
        assert!(w.find("catalog-save-name").visible());
        w.input(name, cx);
        w.press("enter", cx);
    })
    .unwrap();
    h.settle(cx);
}

pub(super) fn run_fixture_file(
    h: &Harness,
    cx: &mut TestAppContext,
    node: impl Into<gpui_kit::ElementId>,
    menu: &str,
    input: &str,
    expected: &str,
) {
    let path = h.directory.path().join("command-fixture.txt");
    std::fs::write(&path, input).unwrap();
    choose_tree_menu(h, cx, node, menu);
    let window = cx.update(|cx| {
        *cx.windows()
            .iter()
            .find(|w| w.window_id() != h.window.window_id())
            .unwrap()
    });
    let click = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click(id, cx)
        })
        .unwrap();
        cx.run_until_parked();
    };
    click(cx, "script-browse");
    h.choose_path(cx, &path);
    click(cx, "script-start");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        cx.run_until_parked();
        let message = cx
            .update_window(window, |_, w, cx| {
                w.render_frame(cx);
                w.find("script-log").label().unwrap().to_owned()
            })
            .unwrap();
        if message.contains(expected) {
            break;
        }
        assert!(std::time::Instant::now() < end, "{message}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    click(cx, "script-close");
}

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
                    ("select", form.kind.entity_id()).into(),
                    form.kind.focus_handle(cx),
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
fn connection_form_switches_driver_fields_defaults_and_fits_small_windows(cx: &mut TestAppContext) {
    use super::{ConnectionConfig, DriverKind};
    let h = Harness::new(cx, Tool::Base64, "");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    for dark in [true, false] {
        h.update(cx, |view, window, cx| {
            if view.workspace.dark != dark {
                view.theme(&super::super::SwitchTheme, window, cx);
            }
        });
        for (index, kind) in DriverKind::ALL.into_iter().enumerate() {
            h.update(cx, |view, window, cx| {
                view.database
                    .form
                    .as_ref()
                    .unwrap()
                    .kind
                    .update(cx, |state, cx| {
                        state.set_selected_index(Some(IndexPath::new(index)), window, cx);
                        cx.emit(super::SelectEvent::Confirm(state.selected_value().cloned()));
                    });
            });
            h.settle(cx);
            h.update(cx, |view, _, cx| {
                let form = view.database.form.as_ref().unwrap();
                assert_eq!(form.driver(cx), kind);
                assert_eq!(form.port.read(cx).value(), kind.port().to_string());
                assert_eq!(form.database.read(cx).value(), kind.default_database());
                if kind == DriverKind::Sqlite {
                    assert!(form.values(cx).is_err());
                    return;
                }
                let (profile, password) = form.values(cx).unwrap();
                assert!(password.is_empty());
                assert_eq!(profile.name, format!("127.0.0.1:{}", kind.port()));
                assert_eq!(profile.config.kind(), kind);
                assert!(!profile.config.endpoint().3, "{kind:?}");
                if let ConnectionConfig::Mongodb(config) = profile.config {
                    assert_eq!(config.auth_database, "admin");
                }
            });
            cx.update_window(h.window.into(), |_, window, _| {
                let panel = window.find("database-connection-form").bounds();
                let fields = window.within("database-connection-form").elements();
                assert!(
                    fields
                        .iter()
                        .any(|field| field.value() == Some(kind.name()))
                );
                assert!(
                    fields
                        .iter()
                        .all(|field| !matches!(field.value(), Some("关闭" | "TLS（验证证书）")))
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
                    kind == DriverKind::Postgres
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
                        DriverKind::Mysql | DriverKind::Postgres | DriverKind::Elasticsearch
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
        form.kind.update(cx, |state, cx| {
            state.set_selected_index(Some(IndexPath::new(3)), window, cx);
            cx.emit(super::SelectEvent::Confirm(state.selected_value().cloned()));
        });
    });
    h.settle(cx);
    h.update(cx, |view, window, cx| {
        let form = view.database.form.as_ref().unwrap();
        assert_eq!(form.port.read(cx).value(), "12345");
        form.redis_mode.update(cx, |state, cx| {
            state.set_selected_index(Some(IndexPath::new(2)), window, cx);
            cx.emit(super::SelectEvent::Confirm(state.selected_value().cloned()));
        });
    });
    h.settle(cx);
    h.update(cx, |view, window, cx| {
        let form = view.database.form.as_ref().unwrap();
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
        let id = view.database.connections.last().unwrap().profile.id.clone();
        view.open_database_form(Some(&id), None, window, cx);
        let form = view.database.form.as_ref().unwrap();
        assert_eq!(form.redis_mode(cx), "哨兵");
        assert_eq!(form.redis_nodes.read(cx).value(), "[::1]:26380");
        assert_eq!(form.sentinel_service.read(cx).value(), "cache");
        assert_eq!(form.values(cx).unwrap().0.config.database(), "0");
    });
}

#[gpui_kit::test]
fn legacy_redis_profile_preserves_its_database_and_switches_topologies(cx: &mut TestAppContext) {
    use super::{ConnectionConfig, ConnectionProfile, DatabaseConnection, RedisTopology};
    let h = Harness::new(cx, Tool::Base64, "");
    h.click(cx, ("module", 1usize));
    h.update(cx, |view, window, cx| {
        let profile = ConnectionProfile {
            id: "legacy".into(), name: "legacy".into(), command: "".into(), group: None,
            config: serde_json::from_str(r#"{"driver":"redis","settings":{"host":"127.0.0.1","port":6379,"user":"","database":7,"tls":true}}"#).unwrap(),
        };
        view.database.connections.push(DatabaseConnection::new(profile, window, cx));
        view.open_database_form(Some("legacy"), None, window, cx);
        let form = view.database.form.as_ref().unwrap();
        assert_eq!(form.redis_mode(cx), "单机");
        assert_eq!(form.values(cx).unwrap().0.config.database(), "7");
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
    h.update(cx, |view, window, cx| {
        view.save_database_form(window, cx);
        view.open_database_form(Some("legacy"), None, window, cx);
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
    for (index, kind) in super::DriverKind::ALL
        .into_iter()
        .enumerate()
        .filter(|(_, kind)| *kind != super::DriverKind::Sqlite)
    {
        h.update(cx, |view, window, cx| {
            let form = view.database.form.as_ref().unwrap();
            form.kind.update(cx, |state, cx| {
                state.set_selected_index(Some(IndexPath::new(index)), window, cx);
                cx.emit(super::SelectEvent::Confirm(state.selected_value().cloned()));
            });
        });
        h.settle(cx);
        h.update(cx, |view, window, cx| {
            let form = view.database.form.as_ref().unwrap();
            form.host.update(cx, |state, cx| {
                state.set_value(" db.example.test ", window, cx)
            });
            form.port
                .update(cx, |state, cx| state.set_value("15432", window, cx));
            for (name, expected) in [
                ("", "db.example.test:15432"),
                ("   ", "db.example.test:15432"),
                ("  本地开发库  ", "本地开发库"),
            ] {
                form.name
                    .update(cx, |state, cx| state.set_value(name, window, cx));
                let (profile, _) = form.values(cx).unwrap();
                assert_eq!(profile.name, expected, "{kind:?}: {name:?}");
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
        h.update(cx, |view, window, cx| {
            view.database
                .form
                .as_ref()
                .unwrap()
                .kind
                .update(cx, |state, cx| {
                    state.set_selected_index(Some(IndexPath::new(index)), window, cx);
                    cx.emit(super::SelectEvent::Confirm(state.selected_value().cloned()));
                });
        });
        h.settle(cx);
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
            let saved = serde_json::to_string(&profile).unwrap();
            assert!(!saved.contains("SYNTHETIC_NOSQL_SECRET"));
            assert!(!saved.contains("auth_database") || index == 2);
            if index == 4 {
                assert!(!saved.contains("\"database\""));
            }
            if index == 2 || index == 3 {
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
            let loaded: super::ConnectionProfile = serde_json::from_str(&saved).unwrap();
            assert_eq!(loaded.config.kind(), DriverKind::ALL[index]);
            let connection = super::DatabaseConnection::new(loaded, window, cx);
            assert!(connection.password.is_empty());
            assert_eq!(
                connection.main.editor.read(cx).language_name().as_ref(),
                DriverKind::ALL[index].language()
            );
        });
    }
}

#[gpui_kit::test]
fn connection_form_validates_before_saving_and_cancel_preserves_tools(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "工具草稿保留");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    h.update(cx, |view, window, cx| {
        let form = view.database.form.as_ref().unwrap();
        form.host
            .update(cx, |state, cx| state.set_value("", window, cx));
        form.password.update(cx, |state, cx| {
            state.set_value("SYNTHETIC_FORM_PASSWORD", window, cx)
        });
    });
    h.click(cx, "database-form-save");
    h.update(cx, |view, _, _| {
        assert!(view.database.connections.is_empty());
        let form = view.database.form.as_ref().unwrap();
        assert!(form.error);
        assert!(form.message.contains("主机不能为空"));
    });
    h.click(cx, "database-form-cancel");
    h.click(cx, ("module", 0usize));
    h.update(cx, |view, _, cx| {
        assert!(!view.database.form_open());
        assert!(view.database.connections.is_empty());
        assert_eq!(view.tabs[0].input.read(cx).value(), "工具草稿保留");
    });
    let contents = std::fs::read_to_string(h.directory.path().join("workspace.json")).unwrap();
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
        h.update(cx, |view, window, cx| {
            let form = view.database.form.as_ref().unwrap();
            form.kind.update(cx, |state, cx| {
                state.set_selected_index(Some(IndexPath::new(usize::from(postgres))), window, cx)
            });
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
            assert!(!form.error, "{}", form.message);
            assert!(form.message.starts_with("连接成功"));
        });
        h.click(cx, "database-form-save");
        choose_connection_menu(&h, cx, 0, "打开连接");
        let [_, _, _, folder] = super::browser::tests::open_sql_folders(&h, cx, &value("DATABASE"));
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
            assert_eq!(view.tabs[0].input.read(cx).value(), "工具区内容")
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
        let contents = std::fs::read_to_string(h.directory.path().join("workspace.json")).unwrap();
        assert!(!contents.contains(&password));
        let loaded = Store::at(h.directory.path().join("workspace.json"))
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
            #[cfg(windows)]
            assert!(connection.saved_password().unwrap() == password);
            assert!(connection.main.execution.results.is_empty());
            assert_eq!(connection.drafts[&0].command, "SELECT 99 AS recovered");
            assert!(connection.query_tabs.is_empty());
        });
        #[cfg(windows)]
        {
            choose_connection_menu(&h, cx, 0, "打开连接");
            h.update(cx, |view, _, _| {
                let pane = &view.database.connections[0].main;
                assert!(pane.connected, "{}", pane.message);
            });
        }
    }
}
