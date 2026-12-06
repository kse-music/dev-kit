use super::{Draft, Store, Tool, Workspace, test_support::Harness};
use devkit::workspace::Module;
use gpui_kit::{AppContext, TestAppContext, px, size, test::TestWindowExt};

fn assert_home_visible(h: &Harness, cx: &mut TestAppContext) {
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.find("home-workspace").visible());
        for id in [
            "tools-explorer",
            "workspace-tabs",
            "tool-toolbar",
            "home-search-results",
        ] {
            assert!(
                window.try_find(id).is_none(),
                "unexpected startup content: {id}"
            );
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn main_modules_share_the_application_runtime_status(cx: &mut TestAppContext) {
    use std::time::Duration;

    let h = Harness::with_workspace(cx, Workspace::default());
    let mut start_time = None;
    for (module, label, elapsed) in [
        (Module::Home, "已运行 0 秒", "0 秒"),
        (Module::Tools, "已运行 1 分", "1 分 2 秒"),
        (Module::Database, "已运行 2 分", "2 分 4 秒"),
        (Module::Http, "已运行 3 分", "3 分 6 秒"),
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
fn draft_saves_coalesce_and_cannot_overwrite_a_manual_save(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "initial");
    let path = h.directory.path().join("workspace.sqlite3");
    let mut blocker = rusqlite::Connection::open(&path).unwrap();
    let lock = blocker
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    h.update(cx, |view, _, cx| {
        view.tabs[0].draft.input = "older".into();
        view.persist(cx);
        assert!(view.draft_save.is_some());
        view.tabs[0].draft.input = "newest draft".into();
        view.persist(cx);
        assert!(view.draft_save.as_ref().unwrap().pending);
    });
    lock.rollback().unwrap();
    h.settle(cx);

    let reader = Store::at(path);
    let input = |workspace: &Workspace| workspace.tool_draft(Tool::Base64).unwrap().input.clone();
    assert_eq!(input(&reader.load().unwrap()), "newest draft");

    h.update(cx, |view, _, cx| {
        view.tabs[0].draft.input = "queued draft".into();
        view.persist(cx);
        view.tabs[0].draft.input = "manual save".into();
        view.save_workspace(view.database.snapshot()).unwrap();
    });
    h.settle(cx);
    assert_eq!(input(&reader.load().unwrap()), "manual save");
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
        view.tabs[0].draft.input = "keep this edit".into();
        assert!(!view.request_close(window, cx));
    });
    assert_eq!(h.confirmation(cx).unwrap().0, "恢复工作区");
    h.answer_confirmation(cx, "保留草稿并重新载入");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert_eq!(view.tabs[0].draft.input, "keep this edit");
        assert_eq!(view.workspace.api_sidebar_width, 340);
        assert!(view.recovery_draft.is_none());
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
        assert!(!view.storage_feedback.as_ref().unwrap().1);
    });
    h.click(cx, "settings-copy-directory-path");
    h.update(cx, |_, _, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            target.path().to_str()
        );
    });
    h.click(cx, "settings-copy-workspace-path");
    h.update(cx, |view, _, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            view.store.path().to_str()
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
        assert!(view.update(cx, |view, cx| view.request_close(window, cx)));
        window.remove_window();
    })
    .unwrap();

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
            assert!(view.update(cx, |view, cx| view.request_close(window, cx)));
            window.remove_window();
        })
        .unwrap();
        let saved = Store::at(path.clone()).load().unwrap().window_size.unwrap();
        assert_eq!((saved.width, saved.height), (width, height));
    }
}

#[gpui_kit::test]
fn activity_rail_shows_menu_labels_only_on_hover(cx: &mut TestAppContext) {
    use gpui_kit::{App, Window, base::TooltipDefaults, component::Theme};

    let h = Harness::with_workspace(cx, Workspace::default());
    let tooltip_is_visible = |window: &mut Window, cx: &mut App| {
        let rail = window
            .find("activity-rail")
            .bounds()
            .scale(window.scale_factor());
        let background = cx.global::<Theme>().tokens.popover.into();
        window.painted_quads().iter().any(|quad| {
            quad.background == background
                && quad.bounds.left() > rail.right()
                && quad.bounds.left() < rail.right() + px(24.).scale(window.scale_factor())
                && quad.bounds.size.height < px(36.).scale(window.scale_factor())
        })
    };
    let timings = h.update(cx, |_, window, cx| {
        assert_eq!(window.find("activity-rail").bounds().size.width, px(48.));
        assert!(!tooltip_is_visible(window, cx));
        TooltipDefaults::global(cx)
    });

    for module in [
        Module::Home,
        Module::Tools,
        Module::Database,
        Module::Http,
        Module::Settings,
    ] {
        let id = ("module", module as usize);
        cx.update_window(h.window.into(), |_, window, cx| {
            let button = window.find(id);
            assert_eq!(button.bounds().size, size(px(36.), px(36.)));
            assert_eq!(button.label(), Some(module.name()));
            window.hover(id, cx);
        })
        .unwrap();
        h.settle(cx);
        cx.executor().advance_clock(timings.show_delay());
        h.settle(cx);
        h.update(cx, |_, window, cx| assert!(tooltip_is_visible(window, cx)));

        cx.update_window(h.window.into(), |_, window, cx| {
            window.hover("activity-rail", cx);
        })
        .unwrap();
        h.settle(cx);
        cx.executor().advance_clock(timings.grace_period());
        h.settle(cx);
        h.update(cx, |_, window, cx| assert!(!tooltip_is_visible(window, cx)));
    }
}

#[gpui_kit::test]
fn titlebar_omits_theme_button_and_theme_shortcut_keeps_the_current_workspace(
    cx: &mut TestAppContext,
) {
    let h = Harness::with_workspace(cx, Workspace::default());
    for dimensions in [size(px(1440.), px(940.)), size(px(1050.), px(700.))] {
        cx.simulate_window_resize(h.window.into(), dimensions);
        for module in [
            Module::Home,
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
                assert_eq!(view.workspace.dark, !was_dark);
                assert!(view.tabs.is_empty());
                assert!(!view.command_open);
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
    assert_eq!(saved.module, Module::Home);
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
            view.release_check,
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
    for previous in [Module::Tools, Module::Database, Module::Http, Module::Home] {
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
        assert_home_visible(&h, cx);
        h.update(cx, |view, _, _| {
            assert_eq!(view.workspace.module, Module::Home);
            assert!(view.active_tool_tab.is_none());
            assert!(view.tabs.is_empty());
        });
        let store = Store::at(h.directory.path().join("workspace.sqlite3"));
        assert_eq!(store.load().unwrap(), expected);
        h.click(cx, ("home-tool", Tool::Json as usize));
        h.update(cx, |view, window, cx| {
            assert_eq!(view.workspace.module, Module::Tools);
            assert_eq!(view.tabs.len(), 1);
            assert!(
                view.tabs[0]
                    .output
                    .read(cx)
                    .value()
                    .contains("\"draft\": 2")
            );
            view.tabs[0].input.update(cx, |input, cx| {
                input.replace_all("{\"edited\":true}", window, cx)
            });
        });
        h.settle(cx);
        h.click(cx, ("module", Module::Home as usize));
        assert_home_visible(&h, cx);
        let reopened = h.reopen(cx);
        assert_home_visible(&reopened, cx);
        reopened.click(cx, ("home-module", Module::Tools as usize));
        reopened.update(cx, |view, window, _| {
            assert!(view.active_tool_tab.is_none());
            assert!(view.tabs.is_empty());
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
            assert_eq!(view.tabs.len(), 1);
            assert_eq!(view.tabs[0].input.read(cx).value(), "{\"edited\":true}");
            assert!(
                view.tabs[0]
                    .output
                    .read(cx)
                    .value()
                    .contains("\"edited\": true")
            );
        });
        reopened.click(cx, ("tool-nav", diff));
        reopened.update(cx, |view, _, cx| {
            assert_eq!(view.tabs.len(), 2);
            assert_eq!(view.tabs[1].input.read(cx).value(), "原始文本");
            assert_eq!(view.tabs[1].draft.secondary, "第一份草稿");
        });
    }
}

#[gpui_kit::test]
fn command_search_results_are_left_aligned_and_open_the_clicked_tool(cx: &mut TestAppContext) {
    use super::TOOLS;

    let h = Harness::with_workspace(cx, Workspace::default());
    h.click(cx, "home-search");
    cx.update_window(h.window.into(), |_, window, cx| window.press("ctrl-k", cx))
        .unwrap();
    h.settle(cx);
    h.update(cx, |_, window, _| {
        let label_inset = window.rem_size() + px(16.);
        for (index, tool) in TOOLS.iter().enumerate() {
            let id = ("command-tool", index);
            let button = window.find(id);
            let expected = format!("{}　·　{}", tool.name(), tool.group());
            assert_eq!(button.label(), Some(expected.as_str()));
            let label = window.within(id).find("command-tool-label");
            assert!(label.visible());
            assert_eq!(label.bounds().left(), button.bounds().left() + label_inset);
        }
    });

    let index = TOOLS.iter().position(|tool| *tool == Tool::Base64).unwrap();
    h.click(cx, ("command-tool", index));
    h.update(cx, |view, _, _| {
        assert!(!view.command_open);
        assert_eq!(view.workspace.module, Module::Tools);
        assert_eq!(view.tabs[0].draft.tool, Tool::Base64);
    });
}

#[gpui_kit::test]
fn home_search_only_opens_an_explicit_matching_selection(cx: &mut TestAppContext) {
    let h = Harness::with_workspace(cx, Workspace::default());
    assert_home_visible(&h, cx);
    h.click(cx, "home-search");
    cx.update_window(h.window.into(), |_, window, cx| window.press("enter", cx))
        .unwrap();
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert_eq!(view.workspace.module, Module::Home);
        assert!(view.tabs.is_empty());
    });
    h.update(cx, |view, window, cx| {
        view.home_search
            .update(cx, |input, cx| input.set_value("不存在的工具", window, cx));
    });
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, cx| {
        assert!(window.find("home-search-empty").visible());
        window.press("enter", cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |view, window, cx| {
        assert!(view.tabs.is_empty());
        view.home_search
            .update(cx, |input, cx| input.set_value(" Base64 ", window, cx));
    });
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, _| {
        let search = window.find("home-search").bounds();
        let results = window.find("home-search-results");
        assert!(results.visible());
        assert_eq!(results.bounds().left(), search.left());
        assert!(results.bounds().top() >= search.bottom());
        assert!(results.bounds().right() <= window.find("home-example").bounds().left());
    })
    .unwrap();
    h.click(cx, ("home-result", Tool::Base64 as usize));
    h.update(cx, |view, _, _| {
        assert_eq!(view.workspace.module, Module::Tools);
        assert_eq!(view.tabs.len(), 1);
        assert_eq!(view.tabs[0].draft.tool, Tool::Base64);
    });
    h.click(cx, ("module", Module::Home as usize));
    h.update(cx, |view, window, cx| {
        assert!(view.home_search.read(cx).value().is_empty());
        view.open_command(&super::OpenCommand, window, cx);
        assert!(view.command_open);
        assert_eq!(view.workspace.module, Module::Home);
    });
    h.settle(cx);
    h.click(cx, "close-command");
    h.click(cx, "home-search");
    h.update(cx, |view, window, cx| {
        view.home_search
            .update(cx, |input, cx| input.set_value("文本比较", window, cx));
    });
    h.settle(cx);
    cx.update_window(h.window.into(), |_, window, cx| window.press("enter", cx))
        .unwrap();
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert_eq!(view.tabs.len(), 2);
        assert_eq!(view.tabs[view.index().unwrap()].draft.tool, Tool::Diff);
    });
}

#[gpui_kit::test]
fn home_entries_fit_minimum_window_and_do_not_create_default_tool(cx: &mut TestAppContext) {
    let h = Harness::with_workspace(cx, Workspace::default());
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    for dark in [true, false] {
        h.update(cx, |view, window, cx| {
            if view.workspace.dark != dark {
                view.theme(&super::SwitchTheme, window, cx);
            }
        });
        h.settle(cx);
        cx.update_window(h.window.into(), |_, window, _| {
            let home = window.find("home-workspace").bounds();
            let overview = window.find("home-overview").bounds();
            let search = window.find("home-search").bounds();
            let example = window.find("home-example");
            assert!(example.visible());
            let example = example.bounds();
            assert!(search.right() < example.left());
            assert!(search.size.width > example.size.width);
            assert!(example.right() < overview.right() && example.bottom() < overview.bottom());

            let mut previous_right = home.left();
            let mut cards_bottom = overview.bottom();
            for module in [Module::Tools, Module::Database, Module::Http] {
                let card = window.find(("home-module", module as usize));
                assert!(card.visible());
                assert_eq!(card.label(), Some(module.name()));
                let bounds = card.bounds();
                assert!(bounds.left() >= previous_right && bounds.right() <= home.right());
                assert!(bounds.top() >= overview.bottom() && bounds.bottom() <= home.bottom());
                previous_right = bounds.right();
                cards_bottom = cards_bottom.max(bounds.bottom());
            }

            let all_tools = window.find("home-all-tools");
            assert!(all_tools.visible());
            assert!(all_tools.bounds().top() >= cards_bottom);
            let mut previous_right = home.left();
            for tool in [Tool::Json, Tool::Diff, Tool::Base64, Tool::Markdown] {
                let shortcut = window.find(("home-tool", tool as usize));
                assert!(shortcut.visible());
                assert_eq!(shortcut.label(), Some(tool.name()));
                let bounds = shortcut.bounds();
                assert!(bounds.left() >= previous_right && bounds.right() <= home.right());
                assert!(bounds.top() >= all_tools.bounds().bottom());
                assert!(bounds.bottom() <= home.bottom());
                previous_right = bounds.right();
            }
        })
        .unwrap();
    }
    for module in [Module::Tools, Module::Database, Module::Http] {
        h.click(cx, ("home-module", module as usize));
        h.update(cx, |view, _, _| {
            assert_eq!(view.workspace.module, module);
            assert!(view.tabs.is_empty());
        });
        h.click(cx, ("module", Module::Home as usize));
        assert_home_visible(&h, cx);
    }
    h.click(cx, "home-all-tools");
    h.update(cx, |view, _, _| {
        assert_eq!(view.workspace.module, Module::Tools);
        assert!(view.tabs.is_empty());
    });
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
            view.active_tool_tab.clone(),
            view.tabs[0].input.read(cx).value().to_string(),
            view.tabs[0].output.read(cx).value().to_string(),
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
        h.update(cx, |view, window, cx| {
            assert_eq!(view.workspace.module, module);
            view.open_command(&super::OpenCommand, window, cx);
            assert!(!view.command_open);
            assert_eq!(view.workspace.module, module);
            assert_eq!(view.active_tool_tab, original.0);
            assert_eq!(view.tabs.len(), 1);
            assert_eq!(view.tabs[0].input.read(cx).value(), original.1);
            assert_eq!(view.tabs[0].output.read(cx).value(), original.2);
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
        assert_eq!(view.active_tool_tab, original.0);
        assert_eq!(view.tabs[0].input.read(cx).value(), original.1);
        assert_eq!(view.tabs[0].output.read(cx).value(), original.2);
    });
    let saved = Store::at(h.directory.path().join("workspace.sqlite3"))
        .load()
        .unwrap();
    assert_eq!(saved.module, Module::Tools);
    assert_eq!(saved.tool_draft(Tool::Base64).unwrap().input, original.1);
}
