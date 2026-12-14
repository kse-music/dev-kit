use super::{Draft, Store, Tool, Workspace, test_support::Harness};
use devkit::workspace::Module;
use gpui_kit::{AppContext, TestAppContext, px, size, test::TestWindowExt};

fn assert_tool_start_visible(h: &Harness, cx: &mut TestAppContext) {
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.find("tools-start").visible());
        assert!(window.find("tools-explorer").visible());
        assert!(window.find("start-json-example").visible());
        for id in ["workspace-tabs", "tool-toolbar"] {
            assert!(
                window.try_find(id).is_none(),
                "unexpected startup content: {id}"
            );
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn all_modules_share_the_application_runtime_status(cx: &mut TestAppContext) {
    use std::time::Duration;

    let h = Harness::with_workspace(cx, Workspace::default());
    let mut start_time = None;
    for (module, label, elapsed) in [
        (Module::Tools, "已运行 0 秒", "0 秒"),
        (Module::Database, "已运行 1 分", "1 分 2 秒"),
        (Module::Http, "已运行 2 分", "2 分 4 秒"),
        (Module::Settings, "已运行 3 分", "3 分 6 秒"),
    ] {
        h.click(cx, ("module", module as usize));
        cx.update_window(h.window.into(), |_, window, cx| {
            let badge = window.find("application-runtime");
            assert_eq!(badge.label(), Some(label));
            assert!(badge.bounds().right() > window.viewport_size().width - px(20.));
            assert!(badge.bounds().bottom() > window.viewport_size().height - px(10.));
            assert!(window.try_find("application-runtime-start").is_none());
            window.hover("application-runtime", cx);
        })
        .unwrap();
        h.settle(cx);
        cx.update_window(h.window.into(), |_, window, cx| {
            let start = window.find("application-runtime-start");
            let current_start = start.label().unwrap();
            assert!(current_start.contains('年'));
            assert_eq!(
                start_time.get_or_insert_with(|| current_start.to_owned()),
                current_start
            );
            assert!(start.bounds().bottom() < window.find("application-runtime").bounds().top());
            assert_eq!(
                window.find("application-runtime-elapsed").label(),
                Some(elapsed)
            );
            window.hover("activity-rail", cx);
        })
        .unwrap();
        h.settle(cx);
        cx.executor().advance_clock(Duration::from_secs(62));
    }
    cx.run_until_parked();
    cx.update_window(h.window.into(), |_, window, _| {
        assert_eq!(
            window.find("application-runtime").label(),
            Some("已运行 4 分")
        );
        assert!(window.try_find("application-runtime-start").is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
fn settings_save_keeps_tool_edits_queries_and_unopened_api_outputs(cx: &mut TestAppContext) {
    use devkit::{
        api::{Container, Request, RequestOutput, Response},
        database::{ConnectionConfig, ConnectionProfile, SqlDraft, SqliteConfig},
        preferences::{Shortcut, Shortcuts},
    };
    let mut initial = Workspace::default();
    let project = Container::default();
    let request = Request {
        parent: Some(project.id.clone()),
        url: "https://example.test/items".into(),
        ..Default::default()
    };
    initial.api.containers.push(project);
    initial.api.request_outputs.insert(
        request.id.clone(),
        RequestOutput {
            response: Some(Response {
                status: 200,
                body: b"saved response".as_slice().into(),
                ..Default::default()
            }),
            ..Default::default()
        }
        .into(),
    );
    initial.api.requests.push(request);
    initial.database.connections.push(ConnectionProfile {
        id: "local".into(),
        name: "Local".into(),
        group: None,
        config: ConnectionConfig::Sqlite(SqliteConfig {
            path: "sample.db".into(),
        }),
        command: String::new(),
    });
    initial.database.active_connection = Some("local".into());
    initial.database.queries.insert(
        "local".into(),
        vec![SqlDraft {
            id: 1,
            name: Some("sample".into()),
            database: "main".into(),
            command: "SELECT 1".into(),
            ..Default::default()
        }],
    );
    let h = Harness::with_workspace(cx, initial.clone());
    h.click(cx, ("quick-tool", Tool::Json as usize));
    h.update(cx, |view, window, cx| {
        view.tools.tabs[0]
            .input
            .update(cx, |editor, cx| editor.replace_all("[42]", window, cx));
    });
    let mut shortcuts = Shortcuts::default();
    shortcuts
        .set(Shortcut::Theme, &gpui_kit::Keystroke::parse("f9").unwrap())
        .unwrap();
    h.update(cx, |view, window, cx| {
        view.save_shortcuts(shortcuts.clone(), window, cx);
    });
    h.settle(cx);
    let saved = Store::at(h.directory.path().join("workspace.sqlite3"))
        .load()
        .unwrap();
    assert_eq!(saved.shortcuts, shortcuts);
    assert_eq!(saved.tool_draft(Tool::Json).unwrap().input, "[42]");
    assert_eq!(saved.database, initial.database);
    assert_eq!(saved.api, initial.api);
}

#[gpui_kit::test]
fn draft_saves_coalesce_and_cannot_overwrite_a_manual_save(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "initial");
    let path = h.directory.path().join("workspace.sqlite3");
    let mut blocker = rusqlite::Connection::open(&path).unwrap();
    let lock = blocker
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    h.update(cx, |view, _, cx| {
        view.tools.tabs[0].draft.input = "older".into();
        view.persist(cx);
        assert!(view.saves.draft.is_some());
        view.tools.tabs[0].draft.input = "newest draft".into();
        view.persist(cx);
        assert!(view.saves.pending);
    });
    lock.rollback().unwrap();
    h.settle(cx);

    let reader = Store::at(path);
    let input = |workspace: &Workspace| workspace.tool_draft(Tool::Base64).unwrap().input.clone();
    assert_eq!(input(&reader.load().unwrap()), "newest draft");

    h.update(cx, |view, window, cx| {
        view.tools.tabs[0].draft.input = "queued draft".into();
        view.persist(cx);
        view.tools.tabs[0].draft.input = "manual save".into();
        let snapshot = view.workspace_snapshot();
        view.save_workspace(
            snapshot,
            super::WorkspaceWrite::Modal,
            window,
            cx,
            |_, result, _, _| {
                result.unwrap();
            },
        );
    });
    h.settle(cx);
    assert_eq!(input(&reader.load().unwrap()), "manual save");
}

#[gpui_kit::test]
fn failed_manual_write_does_not_drop_scheduled_tool_drafts(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "saved");
    h.update(cx, |view, window, cx| {
        view.tools.tabs[0].draft.input = "scheduled".into();
        view.schedule_save(window, cx);
        let snapshot = view.workspace_snapshot();
        view.submit_workspace(
            snapshot,
            super::WorkspaceWrite::Request,
            window,
            cx,
            |_, _| Err::<(), _>(anyhow::anyhow!("synthetic output read failed")),
            |_, result, _, _| assert!(result.is_err()),
        );
    });
    h.settle(cx);
    let saved = Store::at(h.directory.path().join("workspace.sqlite3"))
        .load()
        .unwrap();
    assert_eq!(saved.tool_draft(Tool::Base64).unwrap().input, "scheduled");
}

#[gpui_kit::test]
fn conflicting_saves_accumulate_distinct_edits_in_the_same_module(cx: &mut TestAppContext) {
    use devkit::api::{Container, Request};
    let mut initial = Workspace::default();
    let project = Container::default();
    for name in ["first", "second"] {
        initial.api.requests.push(Request {
            name: name.into(),
            parent: Some(project.id.clone()),
            ..Default::default()
        });
    }
    initial.api.containers.push(project);
    let h = Harness::with_workspace(cx, initial);
    let other = Store::at(h.directory.path().join("workspace.sqlite3"));
    let mut external = other.load().unwrap();
    external.api_sidebar_width = 325;
    other.save(&external).unwrap();

    for index in [0, 1] {
        h.update(cx, |view, window, cx| {
            let mut saved = view.api.snapshot();
            saved.requests[index].name.push_str("-edited");
            let snapshot = view.workspace_snapshot_with_api(saved);
            view.save_workspace(
                snapshot,
                super::WorkspaceWrite::Modal,
                window,
                cx,
                |_, result, _, _| {
                    assert!(result.unwrap_err().is::<super::SaveConflict>());
                },
            );
        });
        h.settle(cx);
    }
    h.update(cx, |view, window, cx| {
        view.offer_workspace_recovery(window, cx)
    });
    h.settle(cx);
    h.answer_confirmation(cx, "保留草稿并重新载入");
    h.settle(cx);
    let merged = other.load().unwrap();
    assert_eq!(merged.api.requests[0].name, "first-edited");
    assert_eq!(merged.api.requests[1].name, "second-edited");
    assert_eq!(merged.api_sidebar_width, 325);
}

#[gpui_kit::test]
fn exit_does_not_silently_drop_an_unapplied_conflicting_save(cx: &mut TestAppContext) {
    let h = Harness::with_workspace(cx, Workspace::default());
    h.update(cx, |view, _, cx| view.persist(cx));
    h.settle(cx);
    let other = Store::at(h.directory.path().join("workspace.sqlite3"));
    let mut disk = other.load().unwrap();
    disk.api_sidebar_width = 317;
    other.save(&disk).unwrap();

    h.update(cx, |view, window, cx| {
        let mut snapshot = view.workspace_snapshot();
        snapshot.database_sidebar_width = 370;
        view.save_workspace(
            snapshot,
            super::WorkspaceWrite::Modal,
            window,
            cx,
            |_, result, _, _| assert!(result.unwrap_err().is::<super::SaveConflict>()),
        );
    });
    h.settle(cx);
    h.update(cx, |view, window, cx| {
        assert!(view.saves.recovery.is_some());
        view.request_close(window, cx);
    });
    h.settle(cx);
    assert_eq!(h.confirmation(cx).unwrap().0, "恢复工作区");
    h.answer_confirmation(cx, "保留草稿并重新载入");
    h.settle(cx);
    let saved = other.load().unwrap();
    assert_eq!(saved.database_sidebar_width, 370);
    assert_eq!(saved.api_sidebar_width, 317);
}

#[gpui_kit::test]
fn recovery_includes_changes_queued_after_the_conflict(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "initial");
    let other = Store::at(h.directory.path().join("workspace.sqlite3"));
    let mut disk = other.load().unwrap();
    disk.api_sidebar_width = 321;
    other.save(&disk).unwrap();
    h.update(cx, |view, _, cx| {
        view.tools.tabs[0].draft.input = "local edit".into();
        view.persist(cx);
    });
    h.settle(cx);
    h.update(cx, |view, window, cx| {
        assert!(view.saves.recovery.is_some());
        view.workspace.database_sidebar_width = 369;
        view.schedule_save(window, cx);
        view.offer_workspace_recovery(window, cx);
    });
    h.settle(cx);
    h.answer_confirmation(cx, "保留草稿并重新载入");
    h.settle(cx);
    let restored = other.load().unwrap();
    assert_eq!(restored.database_sidebar_width, 369);
    assert_eq!(restored.api_sidebar_width, 321);
    assert_eq!(
        restored.tool_draft(Tool::Base64).unwrap().input,
        "local edit"
    );
}

#[gpui_kit::test]
fn exit_includes_a_draft_queued_during_the_final_save(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "initial");
    h.update(cx, |view, window, cx| {
        view.request_close(window, cx);
        view.tools.tabs[0].draft.input = "finished while saving".into();
        view.persist(cx);
        assert!(view.saves.pending);
    });
    super::test_support::wait_for_close(cx, h.window.into());
    let saved = Store::at(h.directory.path().join("workspace.sqlite3"))
        .load()
        .unwrap();
    assert_eq!(
        saved.tool_draft(Tool::Base64).unwrap().input,
        "finished while saving"
    );
}

#[gpui_kit::test]
fn close_waits_for_the_final_write_and_can_retry_after_a_lock(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "before");
    let path = h.directory.path().join("workspace.sqlite3");
    let lock = rusqlite::Connection::open(&path).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    h.update(cx, |view, window, cx| {
        view.tools.tabs[0].draft.input = "retained".into();
        view.request_close(window, cx);
        assert!(view.saves.write.is_some());
    });
    h.settle(cx);
    assert_eq!(h.confirmation(cx).unwrap().0, "工作区保存失败");
    lock.execute_batch("ROLLBACK").unwrap();
    h.answer_confirmation(cx, "继续编辑");
    let h = h.reopen(cx);
    h.update(cx, |view, _, _| {
        assert_eq!(
            view.workspace.tool_draft(Tool::Base64).unwrap().input,
            "retained"
        );
    });
}

#[gpui_kit::test]
fn close_after_a_conflict_recovers_the_editor_and_the_other_instances_changes(
    cx: &mut TestAppContext,
) {
    let h = Harness::new(cx, Tool::Base64, "before");
    let store = Store::at(h.directory.path().join("workspace.sqlite3"));
    let mut other = store.load().unwrap();
    other.api_sidebar_width = 340;
    store.save(&other).unwrap();
    h.update(cx, |view, window, cx| {
        view.tools.tabs[0].draft.input = "keep this edit".into();
        let mut second = super::Draft::new(Tool::Base64);
        second.input = "another draft".into();
        let tab = crate::ui::tools::Tab::new(second, window, cx);
        view.tools.tabs.push(tab);
        view.request_close(window, cx);
    });
    h.settle(cx);
    assert_eq!(h.confirmation(cx).unwrap().0, "恢复工作区");
    h.answer_confirmation(cx, "保留草稿并重新载入");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert_eq!(view.tools.tabs[0].draft.input, "keep this edit");
        assert_eq!(view.tools.tabs[1].draft.input, "another draft");
        assert_eq!(view.tools.index(), Some(0));
        assert_eq!(view.workspace.api_sidebar_width, 340);
        assert!(view.saves.recovery.is_none());
    });
    let saved = store.load().unwrap();
    assert_eq!(
        saved.tool_draft(Tool::Base64).unwrap().input,
        "keep this edit"
    );
    assert_eq!(saved.api_sidebar_width, 340);
}

#[gpui_kit::test]
fn storage_settings_select_and_switch_workspaces(cx: &mut TestAppContext) {
    use super::SettingsCategory;
    use gpui_kit::{ScrollDelta, point};

    let h = Harness::new(cx, Tool::Base64, "persisted draft");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    let target = tempfile::tempdir().unwrap();
    h.update(cx, |view, _, _| {
        view.store = Store::in_config_dir(h.directory.path().to_owned());
        view.store.load().unwrap();
    });
    h.click(cx, ("module", Module::Settings as usize));
    cx.update_window(h.window.into(), |_, window, cx| {
        let pane = ("settings-content", SettingsCategory::Preferences as usize);
        assert!(
            window
                .within(pane)
                .find("api-settings-form")
                .bounds()
                .bottom()
                < window.within(pane).find("settings-storage").bounds().top()
        );
        window.scroll(pane, ScrollDelta::Lines(point(0., -60.)), cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert!(window.try_find("settings-copy-workspace-path").is_none());
    });
    let choose = |cx: &mut TestAppContext| {
        h.click(cx, "settings-change-data-directory");
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|options| {
            assert!(!options.files && options.directories && !options.multiple);
            Some(vec![target.path().to_owned()])
        });
        h.settle(cx);
        assert_eq!(h.confirmation(cx).unwrap().0, "更改数据目录");
    };
    choose(cx);
    h.answer_confirmation(cx, "取消");
    h.settle(cx);
    assert!(!target.path().join("workspace.sqlite3").exists());
    choose(cx);
    h.answer_confirmation(cx, "复制并切换");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert_eq!(view.store.data_directory(), target.path());
        assert!(!view.settings.storage_feedback.as_ref().unwrap().1);
    });
    h.click(cx, "settings-copy-directory-path");
    h.update(cx, |_, _, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            target.path().to_str()
        );
    });
    let reopened = Store::in_config_dir(h.directory.path().to_owned());
    assert_eq!(reopened.data_directory(), target.path());
    let saved = reopened.load().unwrap();
    assert_eq!(
        saved.tool_draft(Tool::Base64).unwrap().input,
        "persisted draft"
    );
}

#[gpui_kit::test]
fn main_window_size_is_restored_after_close(cx: &mut TestAppContext) {
    use super::Workbench;

    cx.update(gpui_kit::init);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("workspace.sqlite3");
    let open = |cx: &mut TestAppContext| {
        cx.update(|cx| Workbench::open(Store::at(path.clone()), cx).unwrap())
    };
    let (window, view) = open(cx);
    cx.update_window(window, |_, window, _| {
        assert_eq!(window.bounds().size, size(px(1440.), px(940.)));
    })
    .unwrap();
    cx.simulate_window_resize(window, size(px(1500.), px(950.)));
    let last_size = size(px(1620.), px(1000.));
    cx.simulate_window_resize(window, last_size);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| view.request_close(window, cx));
    })
    .unwrap();
    super::test_support::wait_for_close(cx, window);

    let (reopened, _) = open(cx);
    cx.update_window(reopened, |_, window, cx| {
        let display = cx.primary_display().unwrap().visible_bounds();
        assert_eq!(window.bounds().size, last_size);
        assert_eq!(window.bounds().center(), display.center());
    })
    .unwrap();
}

#[gpui_kit::test]
fn main_window_size_respects_the_minimum_and_current_display(cx: &mut TestAppContext) {
    use super::Workbench;
    use devkit::workspace::WindowSize;

    cx.update(gpui_kit::init);
    let directory = tempfile::tempdir().unwrap();
    let display_size = cx.update(|cx| cx.primary_display().unwrap().visible_bounds().size);
    for (index, (width, height, expected)) in [
        (800., 500., size(px(1050.), px(700.))),
        (4000., 3000., display_size),
        (0., 800., size(px(1440.), px(940.))),
    ]
    .into_iter()
    .enumerate()
    {
        let path = directory.path().join(format!("workspace-{index}.sqlite3"));
        let store = Store::at(path.clone());
        store
            .save(&Workspace {
                window_size: Some(WindowSize { width, height }),
                ..Workspace::default()
            })
            .unwrap();
        let (window, view) = cx.update(|cx| Workbench::open(store, cx).unwrap());
        cx.update_window(window, |_, window, cx| {
            assert_eq!(window.bounds().size, expected);
            view.update(cx, |view, cx| view.request_close(window, cx));
        })
        .unwrap();
        super::test_support::wait_for_close(cx, window);
        let saved = Store::at(path.clone()).load().unwrap().window_size.unwrap();
        assert_eq!((saved.width, saved.height), (width, height));
    }
}

#[gpui_kit::test]
fn activity_rail_has_four_named_icon_buttons(cx: &mut TestAppContext) {
    let h = Harness::with_workspace(cx, Workspace::default());
    h.update(cx, |_, window, _| {
        let rail = window.within("activity-rail");
        assert_eq!(rail.find_all_by_role(gpui_kit::Role::Button).len(), 4);
        let bounds = window.find("activity-rail").bounds();
        assert_eq!(bounds.size.width, px(48.));
        let mut next_top = bounds.top() + px(8.);
        for module in [
            Module::Tools,
            Module::Database,
            Module::Http,
            Module::Settings,
        ] {
            let id = ("module", module as usize);
            let button = window.find(id);
            assert!(button.visible());
            let hitbox = button.bounds();
            assert_eq!(hitbox.size, size(px(36.), px(36.)));
            assert!((hitbox.center().x - bounds.center().x).abs() <= px(1.));
            if module == Module::Settings {
                assert_eq!(hitbox.bottom(), bounds.bottom() - px(8.));
            } else {
                assert_eq!(hitbox.top(), next_top);
                next_top = hitbox.bottom() + px(4.);
            }
            assert_eq!(button.label(), Some(module.name()));
            assert_eq!(button.description(), Some(module.name()));
            assert!(window.within(id).try_find("module-label").is_none());
        }
    });
}

#[test]
fn titlebar_requests_client_decorations_on_linux() {
    use gpui_kit::{Decorations, WindowBackgroundAppearance, WindowDecorations};

    let options = super::app_window_options();
    assert!(options.app_owns_titlebar_drag);
    assert!(super::show_app_titlebar(Decorations::Client {
        tiling: Default::default()
    }));
    if cfg!(target_os = "linux") {
        assert_eq!(options.window_decorations, Some(WindowDecorations::Client));
        assert_eq!(
            options.window_background,
            WindowBackgroundAppearance::Transparent
        );
        assert!(!super::show_app_titlebar(Decorations::Server));
    } else {
        assert_eq!(options.window_decorations, None);
        assert!(super::show_app_titlebar(Decorations::Server));
    }
}

#[gpui_kit::test]
fn titlebar_omits_theme_button_and_theme_shortcut_keeps_the_current_workspace(
    cx: &mut TestAppContext,
) {
    let h = Harness::with_workspace(cx, Workspace::default());
    for dimensions in [size(px(1440.), px(940.)), size(px(1050.), px(700.))] {
        cx.simulate_window_resize(h.window.into(), dimensions);
        super::test_support::assert_window_titlebar(cx, h.window.into());
        for module in [
            Module::Tools,
            Module::Database,
            Module::Http,
            Module::Settings,
        ] {
            h.click(cx, ("module", module as usize));
            cx.update_window(h.window.into(), |_, window, _| {
                assert!(window.try_find("tool-search").is_none());
                assert!(window.try_find("theme").is_none());
                assert!(window.try_find("titlebar-actions").is_none());
            })
            .unwrap();
            let was_dark = h.update(cx, |view, _, _| view.workspace.dark);
            cx.update_window(h.window.into(), |_, window, cx| {
                window.press("ctrl-shift-l", cx)
            })
            .unwrap();
            h.settle(cx);
            h.update(cx, |view, _, _| {
                assert_eq!(view.workspace.module, module);
                assert_eq!(
                    view.workspace.dark, !was_dark,
                    "theme shortcut in {module:?} at {dimensions:?}"
                );
                assert!(view.tools.tabs.is_empty());
            });
            let saved = Store::at(h.directory.path().join("workspace.sqlite3"))
                .load()
                .unwrap();
            assert_eq!(saved.dark, !was_dark);
        }
    }
}

#[gpui_kit::test]
fn settings_follow_system_theme_by_default_and_can_switch_to_a_fixed_theme(
    cx: &mut TestAppContext,
) {
    use gpui_kit::{WindowAppearance, component::Theme};

    let h = Harness::with_workspace(cx, Workspace::default());
    h.update(cx, |view, window, cx| {
        assert_eq!(window.appearance(), WindowAppearance::Light);
        assert!(!view.workspace.dark);
        assert!(!cx.global::<Theme>().mode.is_dark());
    });
    h.click(cx, ("module", Module::Settings as usize));
    h.update(cx, |view, window, _| {
        assert!(window.find("settings-theme").visible());
        assert_eq!(window.find("settings-theme").value(), Some("跟随系统"));
        assert_eq!(view.theme_preference(), None);
    });

    h.select(cx, "settings-theme", -2);
    h.update(cx, |view, window, cx| {
        assert!(!view.store.load().unwrap().follow_system_theme);
        view.system_appearance_changed(WindowAppearance::Dark, window, cx);
        assert!(!view.workspace.dark);
    });
    h.select(cx, "settings-theme", 2);
    let saved = h.directory.path().join("workspace.sqlite3");
    let selected_preference = std::fs::read(&saved).unwrap();
    h.update(cx, |view, _, _| {
        assert!(view.store.load().unwrap().follow_system_theme);
    });
    for (appearance, dark) in [
        (WindowAppearance::Dark, true),
        (WindowAppearance::Light, false),
    ] {
        h.update(cx, |view, window, cx| {
            view.system_appearance_changed(appearance, window, cx);
            assert_eq!(view.workspace.dark, dark);
            assert_eq!(cx.global::<Theme>().mode.is_dark(), dark);
            assert_eq!(view.theme_preference(), None);
        });
        h.settle(cx);
        assert_eq!(std::fs::read(&saved).unwrap(), selected_preference);
    }

    cx.update_window(h.window.into(), |_, window, cx| {
        window.press("ctrl-shift-l", cx)
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |view, window, cx| {
        let saved = view.store.load().unwrap();
        assert!(!saved.follow_system_theme);
        assert!(saved.dark);
        view.system_appearance_changed(WindowAppearance::Light, window, cx);
        assert!(view.workspace.dark);
    });
}

#[gpui_kit::test]
fn settings_rail_opens_categories_and_persists_workspace_preferences(cx: &mut TestAppContext) {
    use super::SettingsCategory;

    let h = Harness::new(cx, Tool::Base64, "existing draft");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    let settings = ("module", Module::Settings as usize);
    h.click(cx, settings);
    h.update(cx, |_, window, _| {
        let settings = window.find(settings);
        let nav = window.find("settings-navigation");
        let content = window.find(("settings-content", SettingsCategory::Preferences as usize));
        assert!(
            settings.bounds().top()
                > window
                    .find(("module", Module::Http as usize))
                    .bounds()
                    .bottom()
        );
        assert!(nav.visible() && content.visible());
        assert!(nav.bounds().right() <= content.bounds().left());
        assert!(
            window
                .try_find(("settings-database-sidebar", 0usize))
                .is_none()
        );
        assert!(
            window
                .try_find(("settings-database-sidebar", 1usize))
                .is_none()
        );
        let buttons = window
            .within("settings-navigation")
            .find_all_by_role(gpui_kit::Role::Button);
        let labels: Vec<_> = buttons
            .iter()
            .map(|button| button.label().unwrap())
            .collect();
        assert_eq!(labels, ["偏好设置", "模型管理", "快捷键", "关于"]);

        let label_inset = window.rem_size() + px(16.);
        for category in [
            SettingsCategory::Preferences,
            SettingsCategory::Models,
            SettingsCategory::Shortcuts,
            SettingsCategory::About,
        ] {
            let id = ("settings-category", category as usize);
            let button = window.find(id);
            let label = window.within(id).find("settings-category-label");
            assert!(label.visible());
            assert_eq!(label.bounds().left(), button.bounds().left() + label_inset);
        }
    });
    h.select(cx, "settings-theme", -2);
    let saved = h.update(cx, |view, _, _| view.store.load().unwrap());
    assert!(!saved.dark);
    assert_eq!(saved.module, Module::Tools);
    assert_eq!(
        saved.tool_draft(Tool::Base64).unwrap().input,
        "existing draft"
    );

    h.click(
        cx,
        ("settings-category", SettingsCategory::Shortcuts as usize),
    );
    h.update(cx, |_, window, _| {
        assert!(
            window
                .find(("settings-content", SettingsCategory::Shortcuts as usize))
                .visible()
        );
    });
    h.click(cx, ("settings-category", SettingsCategory::About as usize));
    h.update(cx, |view, window, _| {
        assert!(matches!(
            view.updates.check,
            super::about::ReleaseCheck::Idle
        ));
        assert_eq!(
            window.find("settings-about-version").label(),
            Some(concat!("v", env!("CARGO_PKG_VERSION")))
        );
        let build_time = window.find("settings-about-build-time");
        assert!(build_time.visible());
        assert!(
            chrono::NaiveDateTime::parse_from_str(build_time.label().unwrap(), "%Y-%m-%d %H:%M:%S")
                .is_ok()
        );
        assert!(window.find("settings-about-check").visible());
        assert_eq!(
            window.find("settings-about-releases").label(),
            Some("发布记录")
        );
        assert!(window.try_find("settings-about-latest-release").is_none());
    });
}

#[gpui_kit::test]
fn restart_shows_no_tool_tabs_and_loads_only_the_explicitly_opened_draft(cx: &mut TestAppContext) {
    for previous in [Module::Tools, Module::Database, Module::Http] {
        let mut first = Draft::new(Tool::Diff);
        first.input = "原始文本".into();
        first.secondary = "第一份草稿".into();
        let mut second = Draft::new(Tool::Json);
        second.input = "{\"draft\":2}".into();
        let mut workspace = Workspace {
            module: previous,
            ..Workspace::default()
        };
        workspace.remember_tool_draft(first);
        workspace.remember_tool_draft(second);
        let expected = workspace.clone();
        let h = Harness::with_workspace(cx, workspace);
        assert_tool_start_visible(&h, cx);
        h.update(cx, |view, _, _| {
            assert_eq!(view.workspace.module, Module::Tools);
            assert!(view.tools.active.is_none());
            assert!(view.tools.tabs.is_empty());
        });
        let store = Store::at(h.directory.path().join("workspace.sqlite3"));
        assert_eq!(store.load().unwrap(), expected);
        h.click(cx, ("quick-tool", Tool::Json as usize));
        h.update(cx, |view, window, cx| {
            assert_eq!(view.workspace.module, Module::Tools);
            assert_eq!(view.tools.tabs.len(), 1);
            assert!(
                view.tools.tabs[0]
                    .output
                    .read(cx)
                    .value()
                    .contains("\"draft\": 2")
            );
            view.tools.tabs[0].input.update(cx, |input, cx| {
                input.replace_all("{\"edited\":true}", window, cx)
            });
        });
        h.settle(cx);
        h.click(cx, ("module", Module::Database as usize));
        let reopened = h.reopen(cx);
        assert_tool_start_visible(&reopened, cx);
        reopened.update(cx, |view, window, _| {
            assert!(view.tools.active.is_none());
            assert!(view.tools.tabs.is_empty());
            assert!(window.try_find(("tab", 0usize)).is_none());
        });
        let json = super::TOOLS
            .iter()
            .position(|&tool| tool == Tool::Json)
            .unwrap();
        let diff = super::TOOLS
            .iter()
            .position(|&tool| tool == Tool::Diff)
            .unwrap();
        reopened.click(cx, ("tool-nav", json));
        reopened.update(cx, |view, _, cx| {
            assert_eq!(view.tools.tabs.len(), 1);
            assert_eq!(
                view.tools.tabs[0].input.read(cx).value(),
                "{\"edited\":true}"
            );
            assert!(
                view.tools.tabs[0]
                    .output
                    .read(cx)
                    .value()
                    .contains("\"edited\": true")
            );
        });
        reopened.click(cx, ("tool-nav", diff));
        reopened.update(cx, |view, _, cx| {
            assert_eq!(view.tools.tabs.len(), 2);
            assert_eq!(view.tools.tabs[1].input.read(cx).value(), "原始文本");
            assert_eq!(view.tools.tabs[1].draft.secondary, "第一份草稿");
        });
    }
}

#[gpui_kit::test]
fn tool_sidebar_header_aligns_with_other_workspaces(cx: &mut TestAppContext) {
    let h = Harness::with_workspace(cx, Workspace::default());
    h.click(cx, ("quick-tool", Tool::Json as usize));
    let header = h.update(cx, |_, window, _| {
        let header = window.find("tools-sidebar-header").bounds();
        assert_eq!(
            header.bottom(),
            window.find("workspace-tabs").bounds().bottom()
        );
        assert_eq!(
            header.bottom(),
            window.find("tools-explorer").bounds().top()
        );
        header
    });
    for (module, id) in [
        (Module::Database, "database-sidebar-header"),
        (Module::Http, "api-sidebar-header"),
    ] {
        h.click(cx, ("module", module as usize));
        h.update(cx, |_, window, _| {
            let other = window.find(id).bounds();
            assert_eq!(other.top(), header.top());
            assert_eq!(other.bottom(), header.bottom());
        });
    }
}

#[gpui_kit::test]
fn light_start_page_paints_a_pale_panel_and_blue_action(cx: &mut TestAppContext) {
    let h = Harness::with_workspace(
        cx,
        Workspace {
            follow_system_theme: false,
            dark: false,
            ..Workspace::default()
        },
    );
    h.update(cx, |_, window, _| {
        let hero = window.find("start-json-panel").bounds();
        let example = window.find("start-json-example").bounds();
        let button = window.find(("quick-tool", Tool::Json as usize)).bounds();
        assert!(example.is_contained_within(&hero));
        let quads = window.painted_quads();
        for (bounds, color) in [(hero, 0xeaf5fd), (button, 0x1664f4)] {
            let bounds = bounds.scale(window.scale_factor());
            assert!(
                quads.iter().any(|q| q.bounds.contains(&bounds.center())
                    && q.bounds
                        .is_contained_within(&bounds.dilate(px(2.).scale(window.scale_factor())))
                    && q.background == gpui_kit::solid_background(gpui_kit::rgb(color))),
                "missing {color:#08x} fill at {bounds:?}"
            );
        }
    });
}

#[gpui_kit::test]
fn maximizing_start_page_keeps_desktop_control_sizes(cx: &mut TestAppContext) {
    let h = Harness::with_workspace(cx, Workspace::default());
    let mut normal_sizes = None;
    for (width, height) in [(1280., 800.), (2560., 1440.), (3840., 2160.)] {
        cx.simulate_window_resize(h.window.into(), size(px(width), px(height)));
        h.settle(cx);
        h.update(cx, |_, window, _| {
            let hero = window.find("start-json-panel").bounds();
            let action = window.find(("quick-tool", Tool::Json as usize)).bounds();
            let card = window
                .find(("quick-tool", Tool::Markdown as usize))
                .bounds();
            assert!(
                hero.size.width <= px(960.) && hero.size.height <= px(204.),
                "{hero:?}"
            );
            assert!(action.size.height <= px(36.) && card.size.height <= px(72.));
            let sizes = (hero.size.height, action.size, card.size.height);
            assert_eq!(*normal_sizes.get_or_insert(sizes), sizes);
        });
    }
}

#[gpui_kit::test]
fn start_shortcuts_fit_minimum_window_and_return_after_closing(cx: &mut TestAppContext) {
    let h = Harness::with_workspace(cx, Workspace::default());
    for (width, columns) in [(1440., 3), (1050., 2)] {
        cx.simulate_window_resize(h.window.into(), size(px(width), px(700.)));
        h.settle(cx);
        h.update(cx, |_, window, _| {
            let tools = super::TOOLS.iter().filter(|&&tool| tool != Tool::Json);
            let cards: Vec<_> = tools
                .map(|&tool| window.find(("quick-tool", tool as usize)).bounds())
                .collect();
            assert_eq!(
                cards
                    .iter()
                    .filter(|card| card.top() == cards[0].top())
                    .count(),
                columns
            );
        });
    }
    for &tool in super::TOOLS {
        assert_tool_start_visible(&h, cx);
        let id = ("quick-tool", tool as usize);
        h.update(cx, |_, window, _| {
            let start = window.find("tools-start").bounds();
            let hero = window.find("start-json-panel").bounds();
            let shortcut = window.find(id);
            let label = if tool == Tool::Json {
                "打开 JSON 工具"
            } else {
                tool.name()
            };
            assert_eq!(shortcut.label(), Some(label));
            assert!(window.find("tools-explorer").bounds().right() <= start.left());
            assert!(hero.is_contained_within(&start));
            assert!(shortcut.bounds().is_contained_within(&start));
            if tool == Tool::Json {
                assert!(shortcut.bounds().is_contained_within(&hero));
            } else {
                assert!(shortcut.bounds().top() >= hero.bottom());
            }
        });
        h.click(cx, id);
        h.update(cx, |view, window, _| {
            assert_eq!(view.tools.tabs.len(), 1);
            assert_eq!(view.tools.tabs[0].draft.tool, tool);
            assert!(window.try_find("tools-start").is_none());
        });
        h.click(cx, ("close-tab", 0usize));
    }
    assert_tool_start_visible(&h, cx);
}

#[gpui_kit::test]
fn module_sidebars_remember_independent_widths_after_switching_and_reopening(
    cx: &mut TestAppContext,
) {
    use gpui_kit::{ElementId, point};

    let h = Harness::with_workspace(cx, Workspace::default());
    let sidebars = [
        (
            Module::Tools,
            ElementId::from("tools-explorer"),
            px(1.),
            px(300.),
        ),
        (
            Module::Database,
            ("module-explorer", Module::Database as usize).into(),
            px(0.),
            px(435.),
        ),
        (
            Module::Http,
            ("module-explorer", Module::Http as usize).into(),
            px(0.),
            px(365.),
        ),
    ];
    for (module, sidebar, border, width) in &sidebars {
        h.click(cx, ("module", *module as usize));
        cx.update_window(h.window.into(), |_, window, cx| {
            let bounds = window.find(sidebar.clone()).bounds();
            window.drag(
                point(bounds.right() + *border, bounds.center().y),
                point(bounds.left() + *width, bounds.center().y),
                cx,
            );
        })
        .unwrap();
        h.settle(cx);
        h.update(cx, |_, window, _| {
            assert_eq!(
                window.find(sidebar.clone()).bounds().size.width + *border,
                *width
            );
        });
    }
    let check_widths = |h: &Harness, cx: &mut TestAppContext| {
        for (module, sidebar, border, width) in &sidebars {
            h.click(cx, ("module", *module as usize));
            h.update(cx, |_, window, _| {
                assert_eq!(
                    window.find(sidebar.clone()).bounds().size.width + *border,
                    *width,
                    "{} sidebar",
                    module.name()
                );
            });
        }
    };
    check_widths(&h, cx);
    check_widths(&h.reopen(cx), cx);
}

#[gpui_kit::test]
fn module_workspaces_keep_their_navigation_and_tool_drafts_separate(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "独立工作区草稿");
    cx.update_window(h.window.into(), |_, window, _| {
        for index in 0..4usize {
            assert!(window.find(("module", index)).visible());
        }
        assert!(window.find(("module", Module::Settings as usize)).visible());
    })
    .unwrap();
    let original = h.update(cx, |view, _, cx| {
        (
            view.tools.active.clone(),
            view.tools.tabs[0].input.read(cx).value().to_string(),
            view.tools.tabs[0].output.read(cx).value().to_string(),
        )
    });
    assert!(
        !original.2.is_empty(),
        "expected a computed result before switching workspaces"
    );
    for (index, module) in [Module::Database, Module::Http].into_iter().enumerate() {
        h.click(cx, ("module", index + 1));
        cx.update_window(h.window.into(), |_, window, _| {
            assert!(window.find(("module-explorer", module as usize)).visible());
            assert!(window.find(("module-workspace", module as usize)).visible());
            for other in [Module::Database, Module::Http] {
                if other != module {
                    assert!(
                        window
                            .try_find(("module-explorer", other as usize))
                            .is_none()
                    );
                    assert!(
                        window
                            .try_find(("module-workspace", other as usize))
                            .is_none()
                    );
                }
            }
            for id in [
                "tools-explorer",
                "workspace-tabs",
                "tool-search",
                "project-picker",
                "back-to-tools",
            ] {
                assert!(
                    window.try_find(id).is_none(),
                    "unexpected shared control: {id}"
                );
            }
        })
        .unwrap();
        h.update(cx, |view, _, cx| {
            assert_eq!(view.workspace.module, module);
            assert_eq!(view.tools.active, original.0);
            assert_eq!(view.tools.tabs.len(), 1);
            assert_eq!(view.tools.tabs[0].input.read(cx).value(), original.1);
            assert_eq!(view.tools.tabs[0].output.read(cx).value(), original.2);
        });
    }
    h.click(cx, ("module", 0usize));
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.find("tools-explorer").visible());
        assert!(window.find("workspace-tabs").visible());
        assert!(window.try_find("tool-search").is_none());
        assert!(window.try_find("project-picker").is_none());
        assert!(window.try_find(("resource", 0usize)).is_none());
    })
    .unwrap();
    h.update(cx, |view, _, cx| {
        assert_eq!(view.tools.active, original.0);
        assert_eq!(view.tools.tabs[0].input.read(cx).value(), original.1);
        assert_eq!(view.tools.tabs[0].output.read(cx).value(), original.2);
    });
    let saved = Store::at(h.directory.path().join("workspace.sqlite3"))
        .load()
        .unwrap();
    assert_eq!(saved.module, Module::Tools);
    assert_eq!(saved.tool_draft(Tool::Base64).unwrap().input, original.1);
}
