use super::{Draft, Store, Tool};
use crate::ui::test_support::Harness;
use gpui_kit::{AppContext, Focusable, MouseButton, TestAppContext, test::TestWindowExt};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

impl Harness {
    fn import(&self, cx: &mut TestAppContext, path: &Path) {
        self.click(cx, ("common-action", 0usize));
        self.choose_path(cx, path);
    }

    fn preview(&self, cx: &mut TestAppContext) -> (String, Option<PathBuf>, Value) {
        self.update(cx, |view, _, cx| {
            let tab = &view.tabs[0];
            assert!(!tab.error, "{}", tab.message);
            assert!(tab.preview_ready);
            (
                tab.output.read(cx).value().to_string(),
                tab.image.clone(),
                tab.details.clone(),
            )
        })
    }

    fn artifact(&self, name: &str) -> PathBuf {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join(".work/native-ui-qa");
        fs::create_dir_all(&directory).unwrap();
        directory.join(name)
    }
}

#[gpui_kit::test]
fn tool_sidebar_groups_are_in_display_order(cx: &mut TestAppContext) {
    use super::{Module, TOOLS};
    use gpui_kit::Role;

    let h = Harness::with_workspace(cx, super::Workspace::default());
    h.click(cx, ("module", Module::Tools as usize));
    let groups: [(&str, &[Tool]); 3] = [
        ("开发", &[Tool::Json, Tool::Html, Tool::Jwt, Tool::Mermaid]),
        ("转化器", &[Tool::Config, Tool::Base64]),
        ("文本", &[Tool::Diff, Tool::Markdown]),
    ];
    h.update(cx, |_, window, _| {
        let mut bottom = window.find("tools-explorer").bounds().top();
        let sidebar = window.within("tools-explorer");
        assert_eq!(sidebar.find_all_by_role(Role::Heading).len(), groups.len());
        for (group, tools) in groups {
            let heading = sidebar.find_by_label(group);
            assert!(heading.visible() && heading.bounds().top() >= bottom);
            bottom = heading.bounds().bottom();
            for tool in tools {
                let index = TOOLS
                    .iter()
                    .position(|candidate| candidate == tool)
                    .unwrap();
                let entry = sidebar.find(("tool-nav", index));
                assert!(entry.visible() && entry.bounds().top() >= bottom);
                bottom = entry.bounds().bottom();
            }
            let matching: Vec<_> = TOOLS
                .iter()
                .copied()
                .filter(|tool| tool.matches(group))
                .collect();
            assert_eq!(matching.as_slice(), tools);
        }
    });
}

#[gpui_kit::test]
fn tool_actions_start_directly_below_the_tabs(cx: &mut TestAppContext) {
    use super::{Module, TOOLS, Workspace};

    let h = Harness::with_workspace(cx, Workspace::default());
    h.click(cx, ("module", Module::Tools as usize));
    for (index, tool) in TOOLS.iter().enumerate() {
        h.click(cx, ("tool-nav", index));
        h.update(cx, |_, window, _| {
            let tabs = window.find("workspace-tabs");
            let first_action = window.find(("tool-action", 0usize));
            assert!(first_action.visible());
            assert_eq!(
                first_action.bounds().top() - tabs.bounds().bottom(),
                window.rem_size() / 2.,
                "{}",
                tool.name()
            );
        });
    }
}

#[gpui_kit::test]
fn json_workbench_formats_legacy_drafts_and_exports_only_the_current_result(
    cx: &mut TestAppContext,
) {
    use super::{Module, Workspace};
    use gpui_kit::test::TestQueryExt;
    use std::time::Duration;

    let mut draft = Draft::new(Tool::Json);
    draft.input = r#"{"中文":1}"#.into();
    draft.secondary = r#"{"type":"object"}"#.into();
    draft.options.insert("mode".into(), "schema".into());
    draft.options.insert("indent".into(), "4".into());
    let h = Harness::with_workspace(
        cx,
        Workspace {
            active_tab: Some(draft.id.clone()),
            tabs: vec![draft],
            ..Workspace::default()
        },
    );
    h.click(cx, ("module", Module::Tools as usize));
    h.update(cx, |view, window, cx| {
        assert_eq!(window.find(("tool-action", 0usize)).label(), Some("格式化"));
        assert!(window.try_find(("tool-action", 1usize)).is_none());
        assert!(window.try_find_by_label("工作模式").is_none());
        assert_eq!(view.tabs[0].controls.len(), 1);
        assert_eq!(view.tabs[0].controls[0].field().key, "indent");
        assert_eq!(
            view.tabs[0].output.read(cx).value(),
            "{\n    \"中文\": 1\n}"
        );
    });

    let set_source = |cx: &mut TestAppContext, source: &'static str| {
        h.update(cx, |view, window, cx| {
            view.tabs[0]
                .input
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
        });
        cx.update_window(h.window.into(), |_, window, cx| {
            window.press("ctrl-a", cx);
            window.input(source, cx);
        })
        .unwrap();
    };
    set_source(cx, r#"{"auto":true}"#);
    h.settle(cx);
    cx.executor().advance_clock(Duration::from_millis(180));
    h.settle(cx);
    h.update(cx, |view, _, cx| {
        assert_eq!(
            view.tabs[0].output.read(cx).value(),
            "{\n    \"auto\": true\n}"
        );
    });

    set_source(cx, r#"{"$schema":"example","ready":true}"#);
    cx.update_window(h.window.into(), |_, window, cx| {
        window.press("ctrl-enter", cx)
    })
    .unwrap();
    h.settle(cx);
    let formatted = "{\n    \"$schema\": \"example\",\n    \"ready\": true\n}";
    h.click(cx, ("common-action", 1usize));
    h.update(cx, |_, _, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(formatted)
        );
    });
    h.click(cx, ("common-action", 2usize));
    let path = h.directory.path().join("formatted.json");
    h.save_to(cx, &path);
    assert_eq!(fs::read_to_string(path).unwrap(), formatted);

    set_source(cx, "{\n  \"a\":\n}");
    h.click(cx, ("tool-action", 0usize));
    h.update(cx, |view, _, cx| {
        let tab = &view.tabs[0];
        assert!(
            tab.error && tab.message.contains("第 3 行，第 1 列"),
            "{}",
            tab.message
        );
        assert!(tab.output.read(cx).value().is_empty());
    });
    h.click(cx, ("common-action", 1usize));
    h.update(cx, |view, _, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(formatted)
        );
        let saved = view.store.load().unwrap();
        assert!(!saved.tabs[0].options.contains_key("mode"));
        assert_eq!(saved.tabs[0].secondary, r#"{"type":"object"}"#);
    });
}

#[gpui_kit::test]
fn duplicate_tool_drafts_remain_individually_accessible(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "第一份草稿");
    h.update(cx, |view, window, cx| {
        let mut draft = Draft::new(Tool::Base64);
        draft.input = "第二份草稿".into();
        let tab = view.make_tab(draft, window, cx);
        view.tabs.push(tab);
        cx.notify();
    });
    h.click(cx, ("tab", 1usize));
    let second = h.update(cx, |view, _, cx| {
        let index = view.index().unwrap();
        assert_eq!(index, 1);
        assert_eq!(view.tabs[index].input.read(cx).value(), "第二份草稿");
        view.workspace.active_tab.clone()
    });
    let navigation_index = super::TOOLS
        .iter()
        .position(|tool| *tool == Tool::Base64)
        .unwrap();
    h.click(cx, ("tool-nav", navigation_index));
    h.update(cx, |view, _, _| {
        assert_eq!(view.workspace.active_tab, second)
    });
    h.click(cx, ("tab", 0usize));
    h.update(cx, |view, _, cx| {
        assert_eq!(view.index(), Some(0));
        assert_eq!(view.tabs[0].input.read(cx).value(), "第一份草稿");
        assert_eq!(view.tabs[1].input.read(cx).value(), "第二份草稿");
    });
    h.click(cx, ("close-tab", 0usize));
    h.update(cx, |view, _, cx| {
        assert_eq!(view.tabs.len(), 1);
        assert_eq!(view.workspace.active_tab, second);
        assert_eq!(view.tabs[0].input.read(cx).value(), "第二份草稿");
    });
}

#[gpui_kit::test]
fn middle_click_closes_only_the_target_tab_and_persists_the_remaining_tabs(
    cx: &mut TestAppContext,
) {
    let h = Harness::new(cx, Tool::Base64, "保留当前草稿");
    h.update(cx, |view, window, cx| {
        for tool in [Tool::Config, Tool::Json] {
            view.open_tool(tool, window, cx);
        }
    });
    h.click(cx, ("tab", 0usize));
    let (ids, cancels, output) = h.update(cx, |view, _, cx| {
        (
            view.tabs
                .iter()
                .map(|tab| tab.draft.id.clone())
                .collect::<Vec<_>>(),
            view.tabs
                .iter()
                .map(|tab| tab.cancel.clone())
                .collect::<Vec<_>>(),
            view.tabs[0].output.read(cx).value().to_string(),
        )
    });
    h.click_with_button(cx, ("tab", 1usize), MouseButton::Middle);
    h.update(cx, |view, _, cx| {
        assert_eq!(view.tabs.len(), 2);
        assert_eq!(view.tabs[0].draft.id, ids[0]);
        assert_eq!(view.tabs[1].draft.id, ids[2]);
        assert_eq!(view.workspace.active_tab.as_ref(), Some(&ids[0]));
        assert_eq!(view.tabs[0].input.read(cx).value(), "保留当前草稿");
        assert_eq!(view.tabs[0].output.read(cx).value(), output);
    });
    assert!(cancels[1].load(std::sync::atomic::Ordering::Relaxed));
    assert!(!cancels[0].load(std::sync::atomic::Ordering::Relaxed));
    let saved = Store::at(h.directory.path().join("workspace.json"))
        .load()
        .unwrap();
    assert_eq!(
        saved.tabs.iter().map(|tab| &tab.id).collect::<Vec<_>>(),
        vec![&ids[0], &ids[2]]
    );
    assert_eq!(saved.active_tab.as_ref(), Some(&ids[0]));

    h.click_with_button(cx, ("tab", 0usize), MouseButton::Middle);
    h.update(cx, |view, _, _| {
        assert_eq!(view.tabs.len(), 1);
        assert_eq!(view.workspace.active_tab.as_ref(), Some(&ids[2]));
    });
    assert!(cancels[0].load(std::sync::atomic::Ordering::Relaxed));

    h.click_with_button(cx, ("close-tab", 0usize), MouseButton::Middle);
    h.update(cx, |view, _, _| {
        assert!(view.tabs.is_empty());
        assert!(view.workspace.active_tab.is_none());
    });
    assert!(cancels[2].load(std::sync::atomic::Ordering::Relaxed));
    let saved = Store::at(h.directory.path().join("workspace.json"))
        .load()
        .unwrap();
    assert!(saved.tabs.is_empty());
    assert!(saved.active_tab.is_none());
}

#[gpui_kit::test]
fn tool_tab_context_menu_closes_the_requested_tabs(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;

    let h = Harness::new(cx, Tool::Base64, "保留当前草稿");
    h.update(cx, |view, window, cx| {
        for tool in [Tool::Config, Tool::Json, Tool::Html, Tool::Diff] {
            view.open_tool(tool, window, cx);
        }
    });
    h.click(cx, ("tab", 0usize));
    let (ids, cancels): (Vec<_>, Vec<_>) = h.update(cx, |view, _, _| {
        view.tabs
            .iter()
            .map(|tab| (tab.draft.id.clone(), tab.cancel.clone()))
            .unzip()
    });
    let store = Store::at(h.directory.path().join("workspace.json"));
    let assert_tabs = |cx: &mut TestAppContext, remaining: &[usize], active: Option<usize>| {
        let expected = remaining
            .iter()
            .map(|&index| &ids[index])
            .collect::<Vec<_>>();
        let active = active.map(|index| &ids[index]);
        h.update(cx, |view, _, cx| {
            let open = view
                .tabs
                .iter()
                .map(|tab| &tab.draft.id)
                .collect::<Vec<_>>();
            assert_eq!(open, expected);
            assert_eq!(view.workspace.active_tab.as_ref(), active);
            if remaining.contains(&0) {
                assert_eq!(view.tabs[0].input.read(cx).value(), "保留当前草稿");
            }
        });
        let saved = store.load().unwrap();
        let saved_ids = saved.tabs.iter().map(|tab| &tab.id).collect::<Vec<_>>();
        assert_eq!(saved_ids, expected);
        assert_eq!(saved.active_tab.as_ref(), active);
        for (index, cancel) in cancels.iter().enumerate() {
            assert_eq!(cancel.load(Ordering::Relaxed), !remaining.contains(&index));
        }
    };
    let choose = |cx: &mut TestAppContext, label: &str| {
        cx.update_window(h.window.into(), |_, window, cx| {
            let mut menu = window.within("popup-menu");
            let item = menu.find_by_label(label);
            assert!(item.visible());
            menu.click(item.path().last().unwrap().clone(), cx);
        })
        .unwrap();
        h.settle(cx);
        h.update(cx, |view, window, cx| {
            let focus = view.index().map_or_else(
                || view.focus.clone(),
                |index| view.tabs[index].input.read(cx).focus_handle(cx),
            );
            assert!(focus.is_focused(window));
        });
    };

    h.click_with_button(cx, ("tab", 1usize), MouseButton::Right);
    assert_tabs(cx, &[0, 1, 2, 3, 4], Some(0));
    choose(cx, "关闭");
    assert_tabs(cx, &[0, 2, 3, 4], Some(0));

    h.click(cx, ("tab", 3usize));
    h.click_with_button(cx, ("tab", 2usize), MouseButton::Right);
    choose(cx, "关闭右侧");
    assert_tabs(cx, &[0, 2, 3], Some(3));

    h.click_with_button(cx, ("tab", 1usize), MouseButton::Right);
    choose(cx, "关闭其它");
    assert_tabs(cx, &[2], Some(2));

    h.click_with_button(cx, ("tab", 0usize), MouseButton::Right);
    cx.update_window(h.window.into(), |_, window, cx| {
        for label in ["关闭右侧", "关闭其它"] {
            let mut menu = window.within("popup-menu");
            let item = menu.find_by_label(label);
            assert!(item.visible());
            menu.click(item.path().last().unwrap().clone(), cx);
            assert!(
                window.within("popup-menu").find_by_label(label).visible(),
                "disabled command dismissed the menu: {label}"
            );
        }
        window.press("escape", cx);
    })
    .unwrap();
    assert_tabs(cx, &[2], Some(2));
    let reopened_cancel = h.update(cx, |view, window, cx| {
        view.open_tool(Tool::Diff, window, cx);
        view.tabs.last().unwrap().cancel.clone()
    });
    h.click_with_button(cx, ("tab", 0usize), MouseButton::Right);
    choose(cx, "全部关闭");
    assert_tabs(cx, &[], None);
    assert!(reopened_cancel.load(Ordering::Relaxed));
}

#[gpui_kit::test]
fn html_saves_the_formatted_result_and_handles_cancel_and_write_failure(cx: &mut TestAppContext) {
    let source = "<!doctype html><html><body><h1>界面保存验收</h1><script>const n={a:1};</script></body></html>";
    let h = Harness::new(cx, Tool::Html, source);
    h.click(cx, ("tool-action", 0usize));
    let formatted = h.update(cx, |view, _, cx| {
        assert!(!view.tabs[0].error, "{}", view.tabs[0].message);
        view.tabs[0].output.read(cx).value().to_string()
    });
    assert_ne!(formatted, source);
    assert!(formatted.contains("界面保存验收") && formatted.contains("const n ="));
    h.click(cx, ("common-action", 2usize));
    cx.simulate_new_path_selection(|_| None);
    h.settle(cx);
    let saved = h.artifact("formatted.html");
    h.click(cx, ("common-action", 2usize));
    h.save_to(cx, &saved);
    assert_eq!(fs::read_to_string(&saved).unwrap(), formatted);
    h.update(cx, |view, _, _| {
        assert!(!view.tabs[0].error);
        assert!(view.tabs[0].message.starts_with("已保存 "));
        assert_eq!(view.tabs[0].draft.input, source);
    });
    h.click(cx, ("common-action", 2usize));
    h.save_to(cx, h.directory.path());
    h.update(cx, |view, _, cx| {
        assert!(view.tabs[0].error);
        assert!(view.tabs[0].message.starts_with("保存失败："));
        assert_eq!(view.tabs[0].output.read(cx).value(), formatted);
    });
}

#[gpui_kit::test]
fn markdown_imports_bom_previews_saves_source_and_exports_pdf(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Markdown, "");
    let source = "# Markdown 导入验收\r\n\r\n第一行\r\n第二行\r\n\r\n- [x] 已完成\r\n- [ ] 待完成\r\n\r\n| 项目 | 状态 |\r\n| --- | --- |\r\n| MD-IMPORT-OK | 通过 |\r\n\r\n```rust\r\nlet value = 42;\r\n```\r\n\r\n[验收链接](https://example.test/native-ui)\r\n";
    let path = h.directory.path().join("中文 Markdown.md");
    fs::write(&path, format!("\u{feff}{source}")).unwrap();
    h.import(cx, &path);
    let preview = h.preview(cx);
    assert!(preview.0.contains("<h1>Markdown 导入验收</h1>"));
    assert!(preview.0.contains("MD-IMPORT-OK") && preview.0.contains("☑"));
    h.update(cx, |view, _, _| {
        assert_eq!(view.tabs[0].draft.input, source)
    });
    let saved = h.artifact("markdown-source.md");
    h.click(cx, ("common-action", 2usize));
    h.save_to(cx, &saved);
    assert_eq!(fs::read_to_string(saved).unwrap(), source);
    h.click(cx, ("tool-action", 1usize));
    cx.simulate_new_path_selection(|_| None);
    h.settle(cx);
    assert_eq!(h.preview(cx), preview);
    let pdf = h.artifact("markdown.pdf");
    h.click(cx, ("tool-action", 1usize));
    h.save_to(cx, &pdf);
    assert!(fs::read(pdf).unwrap().starts_with(b"%PDF-"));
    assert_eq!(h.preview(cx), preview);
    h.import(cx, &h.directory.path().join("missing.md"));
    h.update(cx, |view, _, _| {
        assert!(view.tabs[0].error);
        assert!(view.tabs[0].message.starts_with("读取文件失败："));
        assert_eq!(view.tabs[0].draft.input, source);
        assert!(view.tabs[0].preview_ready);
    });
}

#[gpui_kit::test]
fn mermaid_imports_bom_and_exports_without_losing_preview(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Mermaid, "");
    let source =
        "---\r\ntitle: Mermaid 导入验收\r\n---\r\nflowchart LR\r\n  A[输入] --> B[输出]\r\n";
    let path = h.directory.path().join("中文 Mermaid.mmd");
    fs::write(&path, format!("\u{feff}{source}")).unwrap();
    h.import(cx, &path);
    let preview = h.preview(cx);
    assert!(preview.0.contains("Mermaid 导入验收"));
    assert!(preview.1.as_ref().unwrap().is_file());
    h.update(cx, |view, _, _| {
        assert_eq!(view.tabs[0].draft.input, source);
        assert_eq!(view.tabs[0].zoom, 1.);
    });
    h.click(cx, ("tool-action", 6usize));
    h.save_to(cx, h.directory.path());
    h.update(cx, |view, _, _| {
        assert!(view.tabs[0].error);
        assert!(view.tabs[0].preview_ready);
        assert_eq!(view.tabs[0].image, preview.1);
        assert_eq!(view.tabs[0].details, preview.2);
    });
    let pdf = h.artifact("mermaid.pdf");
    h.click(cx, ("tool-action", 6usize));
    h.save_to(cx, &pdf);
    assert!(fs::read(pdf).unwrap().starts_with(b"%PDF-"));
    assert_eq!(h.preview(cx), preview);
    let svg = h.artifact("mermaid.svg");
    h.click(cx, ("tool-action", 3usize));
    h.save_to(cx, &svg);
    assert!(
        fs::read_to_string(svg)
            .unwrap()
            .contains("Mermaid 导入验收")
    );
    assert_eq!(h.preview(cx), preview);
    h.click(cx, ("common-action", 3usize));
    h.click(cx, ("tool-action", 0usize));
    h.update(cx, |view, _, cx| {
        let tab = &view.tabs[0];
        assert!(!tab.error, "{}", tab.message);
        assert!(!tab.preview_ready && tab.image.is_none());
        assert!(tab.output.read(cx).value().is_empty());
    });
    h.click(cx, ("tool-action", 6usize));
    assert!(
        !cx.did_prompt_for_new_path(),
        "empty preview must disable PDF"
    );
}

#[gpui_kit::test]
fn import_cancellation_and_stale_dialog_do_not_replace_the_current_draft(cx: &mut TestAppContext) {
    let source = "# 保留当前文档\n\nCURRENT-DRAFT";
    let h = Harness::new(cx, Tool::Markdown, source);
    let preview = h.preview(cx);
    h.click(cx, ("common-action", 0usize));
    cx.simulate_path_prompt_response(|_| None);
    h.settle(cx);
    assert_eq!(h.preview(cx), preview);
    let path = h.directory.path().join("stale.md");
    fs::write(&path, "# 不应覆盖新草稿").unwrap();
    h.click(cx, ("common-action", 0usize));
    h.click(cx, ("common-action", 3usize));
    cx.simulate_path_prompt_response(|_| Some(vec![path]));
    h.settle(cx);
    h.update(cx, |view, _, cx| {
        assert!(view.tabs[0].draft.input.is_empty());
        assert!(view.tabs[0].output.read(cx).value().is_empty());
        assert!(!view.tabs[0].preview_ready && !view.tabs[0].error);
    });
}
