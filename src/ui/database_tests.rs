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
                let (profile, password) = form.values(cx).unwrap();
                assert!(password.is_empty());
                assert_eq!(profile.name, format!("127.0.0.1:{}", kind.port()));
                assert_eq!(profile.config.kind(), kind);
                if let ConnectionConfig::Mongodb(config) = profile.config {
                    assert_eq!(config.auth_database, "admin");
                }
            });
            cx.update_window(h.window.into(), |_, window, _| {
                let panel = window.find("database-connection-form").bounds();
                assert!(panel.left() >= px(0.) && panel.right() <= px(1050.));
                assert!(panel.top() >= px(0.) && panel.bottom() <= px(700.));
                for id in [
                    "database-form-save",
                    "database-form-cancel",
                    "database-test",
                    "database-form-host",
                    "database-form-user",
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
                    kind != DriverKind::Elasticsearch
                );
                assert_eq!(
                    !window.find_all("database-form-auth-database").is_empty(),
                    kind == DriverKind::Mongodb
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
        form.database
            .update(cx, |state, cx| state.set_value("not-a-number", window, cx));
        assert!(
            form.values(cx)
                .unwrap_err()
                .to_string()
                .contains("非负整数")
        );
    });
}

#[gpui_kit::test]
fn connection_form_uses_host_and_port_for_blank_names(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "");
    h.click(cx, ("module", 1usize));
    choose_tree_menu(&h, cx, "database-tree-blank", "新建连接…");
    for (index, kind) in super::DriverKind::ALL.into_iter().enumerate() {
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
            let loaded: super::ConnectionProfile = serde_json::from_str(&saved).unwrap();
            assert_eq!(loaded.config.kind(), DriverKind::ALL[index]);
            let connection = super::DatabaseConnection::new(loaded, window, cx);
            assert!(connection.password.is_empty());
            assert_eq!(
                connection.editor.read(cx).language_name().as_ref(),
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
                (&form.database, value("DATABASE")),
                (&form.password, password.clone()),
            ] {
                state.update(cx, |state, cx| state.set_value(text, window, cx));
            }
        });
        h.click(cx, "database-test");
        h.update(cx, |view, _, _| {
            let form = view.database.form.as_ref().unwrap();
            assert!(!form.error, "{}", form.message);
            assert!(form.message.starts_with("连接成功"));
        });
        h.click(cx, "database-form-save");
        h.update(cx, |view, window, cx| {
            assert!(!view.database.form_open());
            let connection = &view.database.connections[0];
            assert!(connection.connected, "{}", connection.message);
            connection.editor.update(cx, |state, cx| state.set_value("SELECT 42 AS answer, '中文结果' AS label, NULL AS optional_value; SELECT 7 AS second_result;", window, cx));
        });
        h.click(cx, "database-execute");
        h.update(cx, |view, _, _| {
            let connection = &view.database.connections[0];
            assert!(!connection.error, "{}", connection.message);
            assert_eq!(connection.execution.results.len(), 2);
            assert_eq!(connection.selected_result, Some(1));
        });
        h.click(cx, ("database-result", 0usize));
        h.update(cx, |view, _, cx| {
            let connection = &view.database.connections[0];
            let grid = connection.grid.read(cx);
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
            connection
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
            view.database.connections[0].editor.update(cx, |state, cx| {
                state.set_value("SELECT * FROM devkit_ui_missing_table", window, cx)
            });
        });
        h.click(cx, "database-execute");
        h.update(cx, |view, _, _| {
            let connection = &view.database.connections[0];
            assert!(connection.error);
            assert!(connection.connected);
            assert!(connection.execution.results.is_empty());
            assert!(connection.selected_result.is_none());
        });
        h.update(cx, |view, window, cx| {
            view.database.connections[0].editor.update(cx, |state, cx| {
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
                view.database.connections[0]
                    .grid
                    .read(cx)
                    .delegate()
                    .data
                    .rows[0][0],
                Cell::Text("99".into())
            );
        });
        h.click(cx, "database-disconnect");
        h.update(cx, |view, _, _| {
            assert!(!view.database.connections[0].connected)
        });
        let contents = std::fs::read_to_string(h.directory.path().join("workspace.json")).unwrap();
        assert!(!contents.contains(&password));
        let loaded = Store::at(h.directory.path().join("workspace.json"))
            .load()
            .unwrap();
        assert_eq!(loaded.database.connections.len(), 1);
        assert_eq!(
            loaded.database.connections[0].command,
            "SELECT 99 AS recovered"
        );
        h.update(cx, |view, window, cx| {
            view.database = DatabaseState::new(loaded.database, window, cx);
            let connection = &view.database.connections[0];
            assert!(!connection.connected);
            assert!(connection.password.is_empty());
            assert!(connection.execution.results.is_empty());
            assert_eq!(connection.editor.read(cx).value(), "SELECT 99 AS recovered");
        });
    }
}
