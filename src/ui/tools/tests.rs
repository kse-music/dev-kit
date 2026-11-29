use super::{Draft, Store, Tool};
use crate::ui::test_support::Harness;
use gpui_kit::{MouseButton, TestAppContext};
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
    h.click_with_button(cx, ("tab", 1usize), MouseButton::Right);
    h.update(cx, |view, _, _| {
        assert_eq!(view.tabs.len(), 3);
        assert_eq!(view.workspace.active_tab.as_ref(), Some(&ids[0]));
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
