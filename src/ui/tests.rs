use super::{Draft, Store, Tool, Workspace, test_support::Harness};
use devkit::workspace::Module;
use gpui_kit::{AppContext, TestAppContext, px, size, test::TestWindowExt};

fn assert_home_visible(h: &Harness, cx: &mut TestAppContext) {
    cx.update_window(h.window.into(), |_, window, _| {
        assert!(window.find("home-workspace").visible());
        for id in [
            "tools-explorer",
            "workspace-tabs",
            "tool-options",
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
fn titlebar_only_shows_theme_and_persists_it_without_changing_workspace(cx: &mut TestAppContext) {
    let h = Harness::with_workspace(cx, Workspace::default());
    for dimensions in [size(px(1440.), px(940.)), size(px(1050.), px(700.))] {
        cx.simulate_window_resize(h.window.into(), dimensions);
        for module in [Module::Home, Module::Tools, Module::Database, Module::Http] {
            h.click(cx, ("module", module as usize));
            cx.update_window(h.window.into(), |_, window, _| {
                assert!(window.try_find("tool-search").is_none());
            })
            .unwrap();
            let was_dark = h.update(cx, |view, _, _| view.workspace.dark);
            h.click(cx, "theme");
            h.update(cx, |view, _, _| {
                assert_eq!(view.workspace.module, module);
                assert_eq!(view.workspace.dark, !was_dark);
                assert!(view.tabs.is_empty());
                assert!(!view.command_open);
            });
            let saved = Store::at(h.directory.path().join("workspace.json"))
                .load()
                .unwrap();
            assert_eq!(saved.dark, !was_dark);
        }
    }
}

#[gpui_kit::test]
fn startup_always_shows_home_and_preserves_saved_drafts_until_opened(cx: &mut TestAppContext) {
    for previous in [Module::Tools, Module::Database, Module::Http, Module::Home] {
        let mut first = Draft::new(Tool::Json);
        first.input = "{\"draft\":1}".into();
        first.secondary = "第一份草稿".into();
        let mut second = Draft::new(Tool::Json);
        second.input = "{\"draft\":2}".into();
        second.options.insert("indent".into(), "4".into());
        let active = second.id.clone();
        let workspace = Workspace {
            module: previous,
            active_tab: Some(active.clone()),
            tabs: vec![first, second],
            ..Workspace::default()
        };
        let expected = serde_json::to_value(workspace.disk_snapshot()).unwrap();
        let h = Harness::with_workspace(cx, workspace);
        assert_home_visible(&h, cx);
        h.update(cx, |view, _, cx| {
            assert_eq!(view.workspace.module, Module::Home);
            assert_eq!(view.workspace.active_tab.as_deref(), Some(active.as_str()));
            assert_eq!(view.tabs.len(), 2);
            for tab in &view.tabs {
                assert!(!tab.busy);
                assert_eq!(tab.generation, 0, "startup must not compute a hidden draft");
                assert!(tab.output.read(cx).value().is_empty());
            }
        });
        let store = Store::at(h.directory.path().join("workspace.json"));
        assert_eq!(
            serde_json::to_value(store.load().unwrap()).unwrap(),
            expected
        );
        h.click(cx, ("home-tool", Tool::Json as usize));
        h.update(cx, |view, window, cx| {
            assert_eq!(view.workspace.module, Module::Tools);
            assert_eq!(view.workspace.active_tab.as_deref(), Some(active.as_str()));
            assert_eq!(view.tabs.len(), 2);
            assert_eq!(view.tabs[0].draft.secondary, "第一份草稿");
            assert_eq!(view.tabs[1].draft.option("indent"), "4");
            assert!(
                view.tabs[1]
                    .output
                    .read(cx)
                    .value()
                    .contains("\"draft\": 2")
            );
            view.tabs[1].input.update(cx, |input, cx| {
                input.replace_all("{\"edited\":true}", window, cx)
            });
        });
        h.settle(cx);
        h.click(cx, ("module", Module::Home as usize));
        assert_home_visible(&h, cx);
        let saved = store.load().unwrap();
        assert_eq!(saved.tabs.len(), 2);
        assert_eq!(saved.active_tab.as_deref(), Some(active.as_str()));
        assert_eq!(saved.tabs[1].input, "{\"edited\":true}");
        let reopened = Harness::with_workspace(cx, saved);
        assert_home_visible(&reopened, cx);
        reopened.click(cx, ("home-module", Module::Tools as usize));
        reopened.update(cx, |view, _, cx| {
            assert_eq!(view.workspace.active_tab.as_deref(), Some(active.as_str()));
            assert_eq!(view.tabs.len(), 2);
            assert_eq!(view.tabs[1].input.read(cx).value(), "{\"edited\":true}");
        });
    }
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
            for module in [Module::Tools, Module::Database, Module::Http] {
                let card = window.find(("home-module", module as usize));
                assert!(card.visible());
                let bounds = card.bounds();
                assert!(bounds.left() >= home.left() && bounds.right() <= home.right());
                assert!(bounds.top() >= home.top() && bounds.bottom() <= home.bottom());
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
}

#[gpui_kit::test]
fn module_workspaces_keep_their_navigation_and_tool_drafts_separate(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "独立工作区草稿");
    cx.update_window(h.window.into(), |_, window, _| {
        for index in 0..4usize {
            assert!(window.find(("module", index)).visible());
        }
        assert!(window.try_find(("module", 4usize)).is_none());
    })
    .unwrap();
    let original = h.update(cx, |view, _, cx| {
        (
            view.workspace.active_tab.clone(),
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
            assert_eq!(view.workspace.active_tab, original.0);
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
        assert_eq!(view.workspace.active_tab, original.0);
        assert_eq!(view.tabs[0].input.read(cx).value(), original.1);
        assert_eq!(view.tabs[0].output.read(cx).value(), original.2);
    });
    let saved = Store::at(h.directory.path().join("workspace.json"))
        .load()
        .unwrap();
    assert_eq!(saved.module, Module::Tools);
    assert_eq!(saved.active_tab, original.0);
    assert_eq!(saved.tabs[0].input, original.1);
}
