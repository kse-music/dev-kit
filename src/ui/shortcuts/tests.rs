use super::{Module, SettingsCategory, Shortcut, Shortcuts, Store, Workspace};
use crate::ui::test_support::Harness;
use gpui_kit::{AppContext, TestAppContext, test::TestWindowExt};

fn settings(h: &Harness, cx: &mut TestAppContext) {
    h.click(cx, ("module", Module::Settings as usize));
    h.click(
        cx,
        ("settings-category", SettingsCategory::Shortcuts as usize),
    );
}

fn press(h: &Harness, cx: &mut TestAppContext, key: &str) {
    cx.update_window(h.window.into(), |_, window, cx| window.press(key, cx))
        .unwrap();
    h.settle(cx);
}

#[gpui_kit::test]
fn shortcut_groups_use_two_columns_and_wrap_in_a_narrow_pane(cx: &mut TestAppContext) {
    use devkit::preferences::Language;
    use gpui_kit::{px, size};

    let mut workspace = Workspace::default();
    workspace.general.sidebar_width = 360;
    workspace.general.language = Language::English;
    let h = Harness::with_workspace(cx, workspace);
    settings(&h, cx);
    for (width, two_columns) in [(1440., true), (1050., false)] {
        cx.simulate_window_resize(h.window.into(), size(px(width), px(1050.)));
        h.settle(cx);
        h.update(cx, |_, window, _| {
            let page = window.find("settings-page-header").bounds();
            let workbench = window.find("settings-workbench-shortcuts").bounds();
            let database = window.find("settings-database-shortcuts").bounds();
            assert!(workbench.bottom() < database.top());
            for (group, actions) in [
                (workbench, &Shortcut::ALL[..4]),
                (database, &Shortcut::ALL[4..]),
            ] {
                assert_eq!(group.left(), page.left());
                assert_eq!(group.right(), page.right());
                let keys: Vec<_> = actions
                    .iter()
                    .map(|action| {
                        window
                            .find(("settings-shortcut", *action as usize))
                            .bounds()
                    })
                    .collect();
                for key in &keys {
                    assert!(key.is_contained_within(&group));
                    assert_eq!(key.size.width, keys[0].size.width);
                }
                for pair in keys.chunks_exact(2) {
                    assert_eq!(pair[0].left(), keys[0].left());
                    if two_columns {
                        assert_eq!(pair[0].top(), pair[1].top());
                        assert!(pair[0].right() < pair[1].left());
                        assert_eq!(pair[1].right(), keys[1].right());
                    } else {
                        assert!(pair[0].bottom() < pair[1].top());
                        assert_eq!(pair[0].right(), pair[1].right());
                    }
                }
                assert!(keys[1].bottom() < keys[2].top());
            }
        });
    }
}

#[gpui_kit::test]
fn shortcut_recorder_rejects_conflicts_and_replaces_live_and_saved_keys(cx: &mut TestAppContext) {
    let mut workspace = Workspace::default();
    workspace.general.sidebar_width = 300;
    let h = Harness::with_workspace(cx, workspace);
    settings(&h, cx);
    let was_dark = h.update(cx, |view, _, _| view.workspace.dark);
    let search = ("settings-shortcut", Shortcut::Search as usize);
    h.click(cx, search);
    press(&h, cx, "ctrl-shift-l");
    h.update(cx, |view, window, _| {
        assert_eq!(view.workspace.dark, was_dark);
        assert!(
            window
                .find("shortcut-feedback")
                .label()
                .unwrap()
                .contains(Shortcut::Theme.label())
        );
        assert_eq!(view.store.load().unwrap().shortcuts, Shortcuts::default());
    });
    for key in ["k", "ctrl-c"] {
        press(&h, cx, key);
        h.update(cx, |view, window, _| {
            assert!(
                window
                    .find("shortcut-feedback")
                    .label()
                    .unwrap()
                    .contains("文本编辑键")
            );
            assert_eq!(view.workspace.shortcuts.key(Shortcut::Search), "ctrl-k");
        });
    }
    h.click(cx, search);
    h.update(cx, |view, _, _| assert!(view.shortcut_recorder.is_none()));
    h.click(cx, search);
    press(&h, cx, "ctrl-shift-j");
    h.update(cx, |view, window, _| {
        assert!(view.shortcut_recorder.is_none());
        assert!(
            window
                .find(search)
                .label()
                .unwrap()
                .contains(&view.shortcut_label(Shortcut::Search))
        );
        assert_eq!(
            view.store.load().unwrap().shortcuts.key(Shortcut::Search),
            "ctrl-shift-j"
        );
    });
    h.click(cx, ("settings-shortcut", Shortcut::Close as usize));
    press(&h, cx, "f8");
    h.click(cx, ("module", Module::Home as usize));
    press(&h, cx, "ctrl-k");
    h.update(cx, |view, _, _| assert!(!view.command_open));
    press(&h, cx, "ctrl-shift-j");
    h.update(cx, |view, window, _| {
        assert!(view.command_open);
        assert_eq!(window.find("close-command").label(), Some("F8"));
    });
    press(&h, cx, "f8");
    h.update(cx, |view, _, _| assert!(!view.command_open));
    let h = h.reopen(cx);
    press(&h, cx, "ctrl-shift-j");
    h.update(cx, |view, _, _| assert!(view.command_open));
    press(&h, cx, "f8");
    settings(&h, cx);
    h.click(cx, "settings-shortcuts-reset");
    h.update(cx, |view, _, _| {
        let saved = view.store.load().unwrap();
        assert_eq!(saved.shortcuts, Shortcuts::default());
        assert_eq!(saved.general.sidebar_width, 300);
    });
    h.click(cx, ("module", Module::Home as usize));
    press(&h, cx, "ctrl-shift-j");
    h.update(cx, |view, _, _| assert!(!view.command_open));
    press(&h, cx, "ctrl-k");
    h.update(cx, |view, _, _| assert!(view.command_open));
}

#[gpui_kit::test]
fn shortcut_delete_uses_the_focused_database_group_and_confirmation(cx: &mut TestAppContext) {
    let mut workspace = Workspace::default();
    workspace
        .database
        .groups
        .push(devkit::database::ConnectionGroup {
            id: "test-group".into(),
            name: "测试组".into(),
            collapsed: false,
        });
    let h = Harness::with_workspace(cx, workspace);
    settings(&h, cx);
    h.click(cx, ("settings-shortcut", Shortcut::Delete as usize));
    press(&h, cx, "f9");
    press(&h, cx, "f9");
    assert!(h.confirmation(cx).is_none());
    h.click(cx, ("module", Module::Database as usize));
    h.click(cx, "database-group-header-0");
    press(&h, cx, "delete");
    assert!(h.confirmation(cx).is_none());
    press(&h, cx, "f9");
    assert_eq!(h.confirmation(cx).unwrap().0, "删除分组“测试组”？");
    h.answer_confirmation(cx, "取消");
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert_eq!(view.store.load().unwrap().database.groups.len(), 1)
    });
}

#[gpui_kit::test]
fn shortcut_failed_save_keeps_the_previous_binding(cx: &mut TestAppContext) {
    let h = Harness::with_workspace(cx, Workspace::default());
    settings(&h, cx);
    let was_dark = h.update(cx, |view, _, _| view.workspace.dark);
    let other = Store::at(h.directory.path().join("workspace.sqlite3"));
    let mut changed = other.load().unwrap();
    changed.general.sidebar_width = 320;
    other.save(&changed).unwrap();
    h.click(cx, ("settings-shortcut", Shortcut::Theme as usize));
    press(&h, cx, "f9");
    h.update(cx, |view, window, _| {
        assert!(
            window
                .find("shortcut-feedback")
                .label()
                .unwrap()
                .contains("保存快捷键失败")
        );
        assert_eq!(view.workspace.shortcuts, Shortcuts::default());
        assert_eq!(other.load().unwrap(), changed);
    });
    h.click(
        cx,
        ("settings-category", SettingsCategory::Preferences as usize),
    );
    press(&h, cx, "f9");
    h.update(cx, |view, _, _| assert_eq!(view.workspace.dark, was_dark));
    press(&h, cx, "ctrl-shift-l");
    h.update(cx, |view, _, _| assert_ne!(view.workspace.dark, was_dark));
}

#[gpui_kit::test]
fn shortcut_recording_can_be_left_by_keyboard_and_consumes_held_keys(cx: &mut TestAppContext) {
    use gpui_kit::{InputEvent, KeyDownEvent, KeyUpEvent, Keystroke};
    let h = Harness::with_workspace(cx, Workspace::default());
    settings(&h, cx);
    let was_dark = h.update(cx, |view, _, _| view.workspace.dark);
    let theme = ("settings-shortcut", Shortcut::Theme as usize);
    for cancel in ["escape", "tab"] {
        h.click(cx, theme);
        press(&h, cx, cancel);
        h.update(cx, |view, _, _| {
            assert!(view.shortcut_recorder.is_none(), "{cancel}");
            assert_eq!(view.workspace.shortcuts, Shortcuts::default());
        });
    }
    h.click(cx, theme);
    let key = Keystroke::parse("f8").unwrap();
    cx.update_window(h.window.into(), |_, window, cx| {
        for is_held in [false, true] {
            window.dispatch_event(
                KeyDownEvent {
                    keystroke: key.clone(),
                    is_held,
                    prefer_character_input: false,
                }
                .to_platform_input(),
                cx,
            );
        }
        window.dispatch_event(KeyUpEvent { keystroke: key }.to_platform_input(), cx);
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |view, _, _| {
        assert_eq!(view.workspace.dark, was_dark);
        assert_eq!(view.workspace.shortcuts.key(Shortcut::Theme), "f8");
    });
    press(&h, cx, "f8");
    h.update(cx, |view, _, _| assert_ne!(view.workspace.dark, was_dark));
}
