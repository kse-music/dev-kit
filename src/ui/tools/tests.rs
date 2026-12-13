use super::{Draft, Store, Tool};
use crate::ui::test_support::Harness;
use gpui_kit::{AppContext, Focusable, MouseButton, TestAppContext, test::TestWindowExt};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

impl Harness {
    fn settle_live(&self, cx: &mut TestAppContext) {
        self.settle(cx);
        cx.executor().advance_clock(Duration::from_millis(280));
        self.settle(cx);
    }

    fn preview(&self, cx: &mut TestAppContext) -> (String, Option<PathBuf>, Value) {
        self.update(cx, |view, _, cx| {
            let tab = &view.tools.tabs[0];
            assert!(tab.error.is_none(), "{:?}", tab.error);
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
        ("开发", &[Tool::Json, Tool::Jwt, Tool::Mermaid]),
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
        }
    });
}

#[gpui_kit::test]
fn every_tool_starts_blank_and_mermaid_loads_templates_on_request(cx: &mut TestAppContext) {
    use super::{Module, TOOLS, Workspace};
    use gpui_kit::test::TestQueryExt;

    let h = Harness::with_workspace(cx, Workspace::default());
    h.click(cx, ("module", Module::Tools as usize));
    for (index, tool) in TOOLS.iter().enumerate() {
        h.click(cx, ("tool-nav", index));
        h.update(cx, |view, _, cx| {
            let tab = &view.tools.tabs[view.tools.index().unwrap()];
            assert!(tab.input.read(cx).value().is_empty(), "{}", tool.name());
            assert!(tab.secondary.read(cx).value().is_empty());
            assert!(tab.output.read(cx).value().is_empty());
        });
    }
    let mermaid = TOOLS
        .iter()
        .position(|tool| *tool == Tool::Mermaid)
        .unwrap();
    h.click(cx, ("tool-nav", mermaid));
    h.update(cx, |_, window, _| {
        assert_eq!(window.find_by_label("图表模板").value(), Some("请选择模板"));
    });
    h.select(cx, ("option", 0usize), 1);
    h.settle_live(cx);
    h.update(cx, |view, window, cx| {
        let tab = &view.tools.tabs[view.tools.index().unwrap()];
        assert!(tab.preview_ready);
        assert!(tab.input.read(cx).value().starts_with("flowchart TD"));
        assert_eq!(window.find_by_label("图表模板").value(), Some("流程图"));
    });
    h.click(cx, "tool-clear-input");
    h.update(cx, |view, window, cx| {
        let tab = &view.tools.tabs[view.tools.index().unwrap()];
        assert!(tab.input.read(cx).value().is_empty());
        assert!(!tab.preview_ready);
        assert!(tab.draft.option("template").is_empty());
        assert_eq!(window.find_by_label("图表模板").value(), Some("请选择模板"));
    });
    h.select(cx, ("option", 0usize), 1);
    h.settle_live(cx);
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[view.tools.index().unwrap()];
        assert!(tab.input.read(cx).value().starts_with("flowchart TD"));
        assert!(tab.preview_ready);
    });
    h.click(cx, "tool-clear-input");
    let index = h.update(cx, |view, _, _| view.tools.index().unwrap());
    h.click(cx, ("close-tab", index));
    h.click(cx, ("tool-nav", mermaid));
    h.update(cx, |view, window, cx| {
        assert!(
            view.tools.tabs[view.tools.index().unwrap()]
                .input
                .read(cx)
                .value()
                .is_empty()
        );
        assert_eq!(window.find_by_label("图表模板").value(), Some("请选择模板"));
    });
}

#[gpui_kit::test]
fn closed_tools_recover_their_drafts_and_editor_widths_after_restart(cx: &mut TestAppContext) {
    use super::{Module, TOOLS};
    use gpui_kit::{point, px};

    let h = Harness::new(cx, Tool::Json, "");
    let json = TOOLS.iter().position(|tool| *tool == Tool::Json).unwrap();
    let diff = TOOLS.iter().position(|tool| *tool == Tool::Diff).unwrap();
    h.update(cx, |view, window, cx| {
        let tab = &view.tools.tabs[0];
        tab.input.update(cx, |state, cx| {
            state.replace_all(r#"{"count":3}"#, window, cx)
        });
    });
    let width = |h: &Harness, cx: &mut TestAppContext| {
        h.update(cx, |_, window, _| {
            window.find("tool-input-header").bounds().size.width
        })
    };
    let drag = |h: &Harness, cx: &mut TestAppContext, dx| {
        cx.update_window(h.window.into(), |_, window, cx| {
            let input = window.find("tool-input-header").bounds();
            let start = point(input.right(), input.bottom() + px(60.));
            window.drag(start, start + point(dx, px(0.)), cx);
        })
        .unwrap();
        h.settle_live(cx);
    };
    let json_default = width(&h, cx);
    drag(&h, cx, px(70.));
    let json_width = width(&h, cx);
    assert!(json_width > json_default);

    h.click(cx, ("tool-nav", diff));
    h.update(cx, |view, window, cx| {
        let tab = &view.tools.tabs[view.tools.index().unwrap()];
        tab.input
            .update(cx, |state, cx| state.replace_all("before", window, cx));
        tab.secondary
            .update(cx, |state, cx| state.replace_all("after", window, cx));
    });
    let diff_default = width(&h, cx);
    drag(&h, cx, px(-60.));
    let diff_width = width(&h, cx);
    assert!(diff_width < diff_default);
    h.click(cx, ("tool-nav", json));
    assert!((width(&h, cx) - json_width).abs() <= px(1.));
    h.click(cx, ("close-tab", 0usize));
    assert!((width(&h, cx) - diff_width).abs() <= px(1.));
    h.click(cx, ("close-tab", 0usize));

    let h = h.reopen(cx);
    h.click(cx, ("module", Module::Tools as usize));
    h.click(cx, ("tool-nav", diff));
    assert!((width(&h, cx) - diff_width).abs() <= px(1.));
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[view.tools.index().unwrap()];
        assert_eq!(tab.input.read(cx).value(), "before");
        assert_eq!(tab.secondary.read(cx).value(), "after");
        assert_eq!(tab.output.read(cx).value(), "- before\n+ after");
    });
    h.click(cx, ("tool-nav", json));
    assert!((width(&h, cx) - json_width).abs() <= px(1.));
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[view.tools.index().unwrap()];
        assert_eq!(tab.input.read(cx).value(), r#"{"count":3}"#);
        assert_eq!(tab.output.read(cx).value(), "{\n  \"count\": 3\n}");
    });
}

#[gpui_kit::test]
fn preview_editors_use_the_standard_draggable_divider(cx: &mut TestAppContext) {
    use super::{Module, TOOLS, Theme, Workspace};
    use gpui_kit::{point, px};

    let h = Harness::with_workspace(cx, Workspace::default());
    h.click(cx, ("module", Module::Tools as usize));
    for tool in [Tool::Json, Tool::Markdown, Tool::Mermaid] {
        let index = TOOLS
            .iter()
            .position(|candidate| *candidate == tool)
            .unwrap();
        h.click(cx, ("tool-nav", index));

        let initial_width = cx
            .update_window(h.window.into(), |_, window, cx| {
                let header = window.find("tool-input-header").bounds();
                let scale = window.scale_factor();
                let border = cx.global::<Theme>().colors.border.into();
                assert!(
                    window.painted_quads().iter().any(|quad| {
                        (quad.bounds.left() - header.right().scale(scale)).0.abs() <= scale
                            && quad.bounds.top() == header.top().scale(scale)
                            && quad.bounds.size.width == px(1.).scale(scale)
                            && quad.bounds.size.height > px(100.).scale(scale)
                            && quad.background == border
                    }),
                    "{} should paint the standard idle divider",
                    tool.name()
                );
                let divider = point(header.right(), header.bottom() + px(60.));
                window.drag(divider, divider + point(px(60.), px(0.)), cx);
                header.size.width
            })
            .unwrap();
        h.settle(cx);
        h.update(cx, |_, window, _| {
            let width = window.find("tool-input-header").bounds().size.width;
            assert!(width > initial_width, "{} should resize", tool.name());
        });
    }
}

#[gpui_kit::test]
fn toolbars_keep_actions_and_inline_options_visible_at_supported_widths(cx: &mut TestAppContext) {
    use super::{Module, TOOLS, Workspace};
    use gpui_kit::{px, size};

    let h = Harness::with_workspace(cx, Workspace::default());
    h.click(cx, ("module", Module::Tools as usize));
    for width in [1440., 1050.] {
        cx.simulate_window_resize(h.window.into(), size(px(width), px(800.)));
        for (index, tool) in TOOLS.iter().enumerate() {
            h.click(cx, ("tool-nav", index));
            h.update(cx, |_, window, _| {
                let tabs = window.find("workspace-tabs").bounds();
                let input_header = window.find("tool-input-header").bounds();
                let editor = window.find("tool-primary-editor").bounds();
                let runtime = window.find("application-runtime").bounds();
                assert!(
                    (px(0.)..=px(8.)).contains(&(runtime.top() - editor.bottom())),
                    "{} at {width}px: the editor should reach the workbench status bar",
                    tool.name()
                );
                if matches!(tool, Tool::Json | Tool::Jwt | Tool::Markdown | Tool::Diff) {
                    assert!(window.try_find("tool-toolbar").is_none());
                    assert_eq!(input_header.top(), tabs.bottom());
                } else {
                    let toolbar = window.find("tool-toolbar").bounds();
                    assert_eq!(toolbar.top(), tabs.bottom(), "{}", tool.name());
                    let items = window.within("tool-toolbar");
                    let (primary, actions): (_, &[_]) = match tool {
                        Tool::Config | Tool::Base64 => ("转换", &[]),
                        Tool::Mermaid => ("渲染", &["fullscreen"]),
                        Tool::Json | Tool::Jwt | Tool::Markdown | Tool::Diff => unreachable!(),
                    };
                    assert!(items.try_find_by_label(primary).is_none());
                    for id in [
                        "tool-clear",
                        "tool-clear-input",
                        "tool-clear-secondary",
                        "tool-copy",
                        "tool-save",
                        "tool-action-swap",
                    ] {
                        assert!(items.try_find(id).is_none());
                    }
                    assert!(items.try_find_by_label("导入").is_none());
                    assert!(items.try_find_by_label("示例").is_none());
                    if *tool == Tool::Config {
                        assert!(items.find_by_label("源格式").visible());
                        assert!(items.find_by_label("目标格式").visible());
                        assert!(items.try_find_by_label("缩进").is_none());
                    }
                    let buttons = actions
                        .iter()
                        .map(|action| items.find(format!("tool-action-{action}")));
                    let options =
                        (0..tool.fields().len()).map(|index| items.find(("option", index)));
                    let export = (*tool == Tool::Mermaid).then(|| items.find("mermaid-export"));
                    let mut center_y = None;
                    for item in buttons.chain(export).chain(options) {
                        let bounds = item.bounds();
                        assert!(
                            item.visible()
                                && bounds.left() >= toolbar.left()
                                && bounds.right() <= toolbar.right()
                                && bounds.top() >= toolbar.top()
                                && bounds.bottom() <= toolbar.bottom(),
                            "{} at {width}px: {:?}",
                            tool.name(),
                            item.path()
                        );
                        if width == 1440. {
                            assert_eq!(
                                bounds.center().y,
                                *center_y.get_or_insert(bounds.center().y),
                                "{}",
                                tool.name()
                            );
                        }
                    }
                    if *tool == Tool::Mermaid {
                        assert!(items.try_find_by_label("整理源码").is_none());
                        assert!(items.try_find_by_label("重置模板").is_none());
                        assert!(items.find_by_label("图表模板").visible());
                        let template = items.find(("option", 0usize)).bounds();
                        let fullscreen = items.find("tool-action-fullscreen").bounds();
                        let export = items.find("mermaid-export").bounds();
                        assert!(template.right() < fullscreen.left());
                        assert!(fullscreen.right() <= export.left());
                        assert_eq!(fullscreen.center().y, export.center().y);
                        assert!(
                            (px(0.)..=window.rem_size())
                                .contains(&(toolbar.right() - export.right()))
                        );
                    }
                }

                let swap_header = match tool {
                    Tool::Json => Some(("tool-result-header", "用格式化结果替换输入")),
                    Tool::Config => Some(("tool-result-header", "用结果反向转换")),
                    Tool::Base64 => Some(("tool-result-header", "用结果切换编码／解码")),
                    Tool::Diff => Some(("tool-secondary-header", "交换左右文本")),
                    _ => None,
                };
                if let Some((header, label)) = swap_header {
                    let right = window.find(header).bounds();
                    let button = window.find("tool-action-swap");
                    let bounds = button.bounds();
                    assert!(button.visible());
                    assert_eq!(button.label(), Some(label));
                    if *tool != Tool::Diff {
                        assert_eq!(button.disabled(), Some(true));
                    }
                    assert_eq!(bounds.center().y, input_header.center().y);
                    assert!((bounds.center().x - right.left()).abs() <= px(1.));
                    assert!(bounds.left() < input_header.right() && bounds.right() > right.left());
                    assert!(window.find("tool-clear-input").bounds().right() <= bounds.left());
                } else {
                    assert!(window.try_find("tool-action-swap").is_none());
                }

                if *tool == Tool::Markdown {
                    let header = window.find("markdown-preview-header").bounds();
                    let export = window
                        .within("markdown-preview-header")
                        .find("tool-action-pdf");
                    let bounds = export.bounds();
                    let right_gap = header.right() - bounds.right();
                    assert_eq!(header.top(), input_header.top());
                    assert_eq!(export.label(), Some("导出 PDF"));
                    assert!(export.visible());
                    assert!(bounds.left() > header.center().x);
                    assert!((px(0.)..=window.rem_size()).contains(&right_gap));
                    assert!((bounds.center().y - header.center().y).abs() <= px(1.));
                }

                let clear = window.within("tool-input-header").find("tool-clear-input");
                let clear_label = match tool {
                    Tool::Markdown | Tool::Mermaid => "清空源码",
                    Tool::Diff => "清空原始文本",
                    _ => "清空输入",
                };
                assert_eq!(clear.label(), Some(clear_label));
                assert!(
                    clear.visible()
                        && clear.bounds().left() >= input_header.center().x
                        && clear.bounds().right() <= input_header.right()
                        && clear.bounds().top() >= input_header.top()
                        && clear.bounds().bottom() <= input_header.bottom(),
                    "{} at {width}px: clear input",
                    tool.name()
                );
                if *tool == Tool::Diff {
                    let clear_right = window
                        .within("tool-secondary-header")
                        .find("tool-clear-secondary");
                    assert!(clear_right.visible());
                    assert_eq!(clear_right.label(), Some("清空修改后文本"));
                }

                let (header_id, copy_label, save_label) = match tool {
                    Tool::Markdown | Tool::Mermaid => ("tool-input-header", "复制源码", "保存源码"),
                    Tool::Diff => ("tool-secondary-header", "复制结果", "保存结果"),
                    _ => ("tool-result-header", "复制结果", "保存结果"),
                };
                let header = window.find(header_id).bounds();
                let header_items = window.within(header_id);
                for (id, label) in [("tool-copy", copy_label), ("tool-save", save_label)] {
                    let item = header_items.find(id);
                    let bounds = item.bounds();
                    assert_eq!(item.label(), Some(label));
                    assert!(
                        item.visible()
                            && bounds.left() >= header.left()
                            && bounds.right() <= header.right()
                            && bounds.top() >= header.top()
                            && bounds.bottom() <= header.bottom(),
                        "{} at {width}px: {id}",
                        tool.name()
                    );
                }
            });
        }
    }
}

#[gpui_kit::test]
fn split_diff_swap_follows_the_divider_and_reverses_the_comparison(cx: &mut TestAppContext) {
    use gpui_kit::{point, px};

    let h = Harness::new(cx, Tool::Diff, "before");
    h.update(cx, |view, window, cx| {
        view.tools.tabs[0]
            .secondary
            .update(cx, |state, cx| state.replace_all("after", window, cx));
    });
    h.settle_live(cx);
    let divider = h.update(cx, |view, window, cx| {
        assert_eq!(
            view.tools.tabs[0].output.read(cx).value(),
            "- before\n+ after"
        );
        window.find("tool-secondary-header").bounds().left()
    });
    cx.update_window(h.window.into(), |_, window, cx| {
        let header = window.find("tool-secondary-header").bounds();
        let start = point(divider, header.bottom() + px(60.));
        window.drag(start, start + point(px(70.), px(0.)), cx);
    })
    .unwrap();
    h.settle(cx);
    let moved = h.update(cx, |_, window, _| {
        let right_header = window.find("tool-secondary-header").bounds();
        let button = window.find("tool-action-swap").bounds();
        assert!(right_header.left() > divider + px(40.));
        assert!((button.center().x - right_header.left()).abs() <= px(1.));
        right_header.left()
    });
    h.click(cx, "tool-action-swap");
    h.update(cx, |view, window, cx| {
        let tab = &view.tools.tabs[0];
        assert_eq!(tab.input.read(cx).value(), "after");
        assert_eq!(tab.secondary.read(cx).value(), "before");
        assert_eq!(tab.output.read(cx).value(), "- after\n+ before");
        assert_eq!(window.find("tool-secondary-header").bounds().left(), moved);
    });
}

#[gpui_kit::test]
fn diff_paints_change_blocks_and_scrolls_by_matching_lines(cx: &mut TestAppContext) {
    use super::Palette;
    use gpui_kit::{ScrollDelta, point, px};

    let common = (0..100)
        .map(|line| format!("context {line}\n"))
        .collect::<String>();
    let mut draft = Draft::new(Tool::Diff);
    draft.input = format!("start\nremove this\nkeep 1\nvalue old here\nkeep 2\n{common}");
    draft.secondary = format!("start\nkeep 1\nvalue new here\nkeep 2\nadd one\nadd two\n{common}");
    let h = Harness::with_tool_draft(cx, draft);
    h.update(cx, |view, window, cx| {
        let tab = &view.tools.tabs[0];
        let hunks: Vec<_> = tab
            .diff_hunks
            .iter()
            .map(|hunk| hunk.lines.clone())
            .collect();
        assert_eq!(hunks, [[1..2, 1..1], [3..4, 2..3], [5..5, 4..6]]);

        let scale = window.scale_factor();
        let color = Palette::new(view.workspace.dark)
            .accent
            .opacity(0.12)
            .into();
        let quads = window.painted_quads();
        for (editor, line, marks, word) in [
            (&tab.input, 3., &tab.left_marks, "old"),
            (&tab.secondary, 2., &tab.right_marks, "new"),
        ] {
            let state = editor.read(cx);
            let viewport = state.input_bounds();
            let line_height = state.line_height().unwrap();
            let top = viewport.top() + line_height * line;
            assert!(
                quads.iter().any(|quad| {
                    quad.background == color
                        && quad.bounds.left() == viewport.left().scale(scale)
                        && quad.bounds.top() == top.scale(scale)
                        && quad.bounds.size.width == viewport.size.width.scale(scale)
                        && quad.bounds.size.height == line_height.scale(scale)
                }),
                "missing full-width row highlight"
            );
            let text = state.value();
            let start = text.find(word).unwrap();
            assert_eq!(marks.get_ranges(cx), [start..start + word.len()]);
        }
    });

    let scroll = |cx: &mut TestAppContext, editor, delta| {
        cx.update_window(h.window.into(), |_, window, cx| {
            window.scroll(editor, ScrollDelta::Lines(point(0., delta)), cx);
        })
        .unwrap();
        h.settle(cx);
    };
    let assert_offsets = |cx: &mut TestAppContext, left_lines, right_lines| {
        h.update(cx, |view, _, cx| {
            let tab = &view.tools.tabs[0];
            for (editor, lines) in [(&tab.input, left_lines), (&tab.secondary, right_lines)] {
                let state = editor.read(cx);
                let expected = -state.line_height().unwrap() * lines;
                let actual = state.scroll_offset().y;
                assert!(
                    (actual - expected).abs() <= px(1.),
                    "{actual:?} vs {expected:?}"
                );
            }
        });
    };
    scroll(cx, "tool-primary-editor", -35.);
    assert_offsets(cx, 35., 36.);
    scroll(cx, "tool-secondary-editor", 8.);
    assert_offsets(cx, 27., 28.);
}

#[gpui_kit::test]
fn diff_draft_opens_in_two_panes_and_copies_only_the_current_diff(cx: &mut TestAppContext) {
    use gpui_kit::ClipboardItem;

    let mut draft = Draft::new(Tool::Diff);
    draft.input = "REVISED".into();
    draft.secondary = "revised".into();
    let h = Harness::with_tool_draft(cx, draft);
    h.update(cx, |view, window, cx| {
        assert!(window.try_find("tool-toolbar").is_none());
        assert!(window.try_find("tool-result-header").is_none());
        assert!(window.find("tool-clear-input").visible());
        assert!(window.find("tool-clear-secondary").visible());
        assert!(window.find("tool-action-swap").visible());
        let result = window.within("tool-secondary-header");
        assert!(result.find("tool-copy").visible());
        assert!(result.find("tool-save").visible());
        assert_eq!(
            view.tools.tabs[0].output.read(cx).value(),
            "- REVISED\n+ revised"
        );
        cx.write_to_clipboard(ClipboardItem::new_string("previous copy".into()));
        view.tools.tabs[0]
            .input
            .update(cx, |state, cx| state.replace_all("original", window, cx));
    });
    h.click(cx, "tool-copy");
    h.update(cx, |_, _, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("previous copy")
        );
    });
    h.settle_live(cx);
    h.click(cx, "tool-copy");
    h.update(cx, |view, _, cx| {
        let output = view.tools.tabs[0].output.read(cx).value();
        assert!(output.contains("original") && output.contains("revised"));
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(output.as_ref())
        );
    });
    h.click(cx, "tool-action-swap");
    h.update(cx, |view, _, cx| {
        assert_eq!(
            view.tools.tabs[0].output.read(cx).value(),
            "- revised\n+ original"
        );
    });
}

#[gpui_kit::test]
fn clear_input_removes_all_tool_results_and_previews(cx: &mut TestAppContext) {
    use super::{Module, TOOLS, Workspace};

    let h = Harness::with_workspace(cx, Workspace::default());
    h.click(cx, ("module", Module::Tools as usize));
    for (index, &tool) in TOOLS.iter().enumerate() {
        let source = match tool {
            Tool::Json => r#"{"ready":true}"#,
            Tool::Jwt => "eyJhbGciOiJub25lIn0.e30.",
            Tool::Mermaid => "flowchart LR\n  A --> B",
            Tool::Config => "ready: true",
            Tool::Base64 => "clear test",
            Tool::Diff => "original",
            Tool::Markdown => "# Preview",
        };
        h.click(cx, ("tool-nav", index));
        h.update(cx, |view, window, cx| {
            let tab = &view.tools.tabs[view.tools.index().unwrap()];
            tab.input
                .update(cx, |state, cx| state.replace_all(source, window, cx));
            if tool == Tool::Diff {
                tab.secondary
                    .update(cx, |state, cx| state.replace_all("revised", window, cx));
            }
        });
        h.settle_live(cx);
        h.update(cx, |view, _, cx| {
            let tab = &view.tools.tabs[view.tools.index().unwrap()];
            assert!(
                !tab.output.read(cx).value().is_empty(),
                "{}: {:?}",
                tool.name(),
                tab.error
            );
            assert_eq!(
                tab.preview_ready,
                matches!(tool, Tool::Markdown | Tool::Mermaid)
            );
            assert_eq!(tab.image.is_some(), tool == Tool::Mermaid);
        });
        h.click(cx, "tool-clear-input");
        h.settle_live(cx);
        h.update(cx, |view, _, cx| {
            let tab = &view.tools.tabs[view.tools.index().unwrap()];
            assert!(tab.input.read(cx).value().is_empty(), "{}", tool.name());
            assert!(tab.draft.input.is_empty());
            assert!(tab.output.read(cx).value().is_empty(), "{}", tool.name());
            assert!(tab.details.is_null());
            assert!(tab.image.is_none());
            assert!(!tab.preview_ready && !tab.busy && tab.error.is_none());
        });
    }
}

#[gpui_kit::test]
fn split_diff_clear_preserves_the_other_input_without_restoring_results(cx: &mut TestAppContext) {
    use super::Module;

    let h = Harness::new(cx, Tool::Diff, "original");
    h.update(cx, |view, window, cx| {
        view.tools.tabs[0]
            .secondary
            .update(cx, |state, cx| state.replace_all("revised", window, cx));
    });
    h.settle_live(cx);
    h.update(cx, |view, _, cx| {
        assert_eq!(
            view.tools.tabs[0].output.read(cx).value(),
            "- original\n+ revised"
        );
    });
    h.click(cx, "tool-clear-input");
    h.click(cx, ("module", Module::Database as usize));
    h.click(cx, ("module", Module::Tools as usize));
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        assert!(tab.input.read(cx).value().is_empty());
        assert_eq!(tab.secondary.read(cx).value(), "revised");
        assert!(tab.output.read(cx).value().is_empty());
        assert!(tab.details.is_null());
    });

    h.update(cx, |view, window, cx| {
        view.tools.tabs[0]
            .input
            .update(cx, |state, cx| state.replace_all("original", window, cx));
    });
    h.settle_live(cx);
    h.update(cx, |view, _, cx| {
        assert_eq!(
            view.tools.tabs[0].output.read(cx).value(),
            "- original\n+ revised"
        );
    });
    h.click(cx, "tool-clear-secondary");
    let h = h.reopen(cx);
    h.update(cx, |view, window, cx| {
        view.open_tool(Tool::Diff, window, cx)
    });
    h.settle(cx);
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        assert_eq!(tab.input.read(cx).value(), "original");
        assert!(tab.secondary.read(cx).value().is_empty());
        assert!(tab.output.read(cx).value().is_empty());
        assert!(tab.details.is_null());
    });
    cx.update_window(h.window.into(), |_, window, cx| {
        window.press("ctrl-enter", cx)
    })
    .unwrap();
    h.settle(cx);
    h.update(cx, |view, _, cx| {
        assert_eq!(view.tools.tabs[0].output.read(cx).value(), "- original");
    });
}

#[gpui_kit::test]
fn large_json_paste_keeps_the_full_input_editable_and_undoable(cx: &mut TestAppContext) {
    let original = r#"{"keep":true}"#;
    let h = Harness::new(cx, Tool::Json, original);
    let long_value = "x".repeat(2048);
    let rows = (0..19_998)
        .map(|row| {
            let suffix = if row == 0 { long_value.as_str() } else { "" };
            format!(r#"  "row{row:05}": "{row:07}{suffix}""#)
        })
        .collect::<Vec<_>>()
        .join(",\n");
    let expected = format!("{{\n{rows}\n}}");
    let source = expected.replace(": ", ":");
    assert_eq!(source.lines().count(), 20_000);
    assert!((450_000..550_000).contains(&source.len()));

    paste_tool_text(&h, cx, false, true, source.clone());
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        let input = tab.input.read(cx);
        assert!(input.value() == source, "editor must keep the entire paste");
        assert!(
            tab.draft.input == source,
            "draft must keep the entire paste"
        );
        assert!(!input.presentation().is_readonly());
        assert!(input.language_name().is_empty());
        assert_eq!(input.display_map().wrap_row_count(), 20_000);
        assert!(tab.error.is_none(), "{:?}", tab.error);
    });

    h.settle_live(cx);
    h.click(cx, "tool-copy");
    h.update(cx, |view, window, cx| {
        assert!(cx.read_from_clipboard().unwrap().text().unwrap() == expected);
        view.tools.tabs[0]
            .input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    });
    cx.update_window(h.window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.press("ctrl-z", cx);
    })
    .unwrap();
    h.settle_live(cx);
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        assert_eq!(tab.draft.input, original);
        assert_eq!(tab.input.read(cx).language_name(), "json");
        assert_eq!(tab.output_text(cx), "{\n  \"keep\": true\n}");
    });
}

#[gpui_kit::test]
fn oversized_tool_pastes_stop_before_replacing_editor_content(cx: &mut TestAppContext) {
    use super::{EDITOR_MAX_BYTES, EDITOR_MAX_LINE_BYTES, EDITOR_MAX_LINES, TOOLS};

    let h = Harness::new(cx, Tool::Json, r#"{"ready":true}"#);
    for (tool, secondary, original, oversized) in [
        (
            Tool::Json,
            false,
            r#"{"ready":true}"#,
            format!(
                "[\n{}null\n]",
                format!("{}\n", " ".repeat(1023)).repeat(EDITOR_MAX_BYTES / 1024)
            ),
        ),
        (
            Tool::Config,
            false,
            "ready: true",
            "x".repeat(EDITOR_MAX_LINE_BYTES),
        ),
        (Tool::Diff, true, "revised", "\n".repeat(EDITOR_MAX_LINES)),
    ] {
        let nav = TOOLS
            .iter()
            .position(|&candidate| candidate == tool)
            .unwrap();
        h.click(cx, ("tool-nav", nav));
        h.update(cx, |view, window, cx| {
            let tab = &view.tools.tabs[view.tools.index().unwrap()];
            let editor = if secondary {
                &tab.secondary
            } else {
                &tab.input
            };
            editor.update(cx, |state, cx| state.replace_all(original, window, cx));
        });
        h.settle_live(cx);
        let output = h.update(cx, |view, _, cx| {
            view.tools.tabs[view.tools.index().unwrap()].output_text(cx)
        });
        let select = tool != Tool::Config;
        paste_tool_text(&h, cx, secondary, select, oversized);
        h.update(cx, |view, _, cx| {
            let tab = &view.tools.tabs[view.tools.index().unwrap()];
            let editor = if secondary {
                &tab.secondary
            } else {
                &tab.input
            };
            assert_eq!(editor.read(cx).value(), original);
            assert!(
                tab.error
                    .as_deref()
                    .is_some_and(|error| error.contains("超出编辑器上限"))
            );
            assert_eq!(tab.output_text(cx), output);
            assert!(!tab.busy && tab.live.is_none());
        });
    }

    paste_tool_text(&h, cx, true, true, "之后\nupdated".into());
    h.settle_live(cx);
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[view.tools.index().unwrap()];
        assert_eq!(tab.draft.secondary, "之后\nupdated");
        assert_eq!(tab.output_text(cx), "+ 之后\n+ updated");
        assert!(tab.error.is_none());
    });
}

fn paste_tool_text(
    h: &Harness,
    cx: &mut TestAppContext,
    secondary: bool,
    select: bool,
    value: String,
) {
    h.update(cx, |view, window, cx| {
        let tab = &view.tools.tabs[view.tools.index().unwrap()];
        let editor = if secondary {
            &tab.secondary
        } else {
            &tab.input
        };
        editor.read(cx).focus_handle(cx).focus(window, cx);
    });
    cx.update_window(h.window.into(), |_, window, cx| {
        window.render_frame(cx);
        if select {
            window.press("ctrl-a", cx);
        }
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(value));
        window.press("ctrl-v", cx);
    })
    .unwrap();
    h.settle(cx);
}

#[gpui_kit::test]
fn json_input_and_result_stop_scrolling_at_the_last_line(cx: &mut TestAppContext) {
    use gpui_kit::{InputEvent as _, ScrollDelta, ScrollEvent, point, px};

    let source = serde_json::to_string_pretty(&(0..96).collect::<Vec<_>>()).unwrap();
    let h = Harness::new(cx, Tool::Json, &source);
    let editors = h.update(cx, |view, _, _| {
        let tab = &view.tools.tabs[0];
        [("input", tab.input.clone()), ("result", tab.output.clone())]
    });
    for (pane, editor) in editors {
        h.update(cx, |_, window, cx| {
            let state = editor.read(cx);
            assert_eq!(state.scroll_offset().y, px(0.));
            window.dispatch_event(
                ScrollEvent {
                    position: state.input_bounds().center(),
                    delta: ScrollDelta::Lines(point(0., -300.)),
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
        });
        h.settle(cx);
        h.update(cx, |_, _, cx| {
            let state = editor.read(cx);
            let viewport_height = state.input_bounds().size.height;
            let content_height =
                state.line_height().unwrap() * state.value().lines().count() as f32;
            assert!(content_height > viewport_height);
            let last_line_bottom = content_height + state.scroll_offset().y;
            assert!(
                (last_line_bottom - viewport_height).abs() <= px(1.),
                "{pane}: last line ends at {last_line_bottom:?} in a {viewport_height:?} viewport"
            );
        });
    }
}

#[gpui_kit::test]
fn interrupted_worker_releases_the_tab_and_preserves_the_input(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Json, "[42]");
    let (sender, jobs) = super::mpsc::channel();
    h.update(cx, |view, window, cx| {
        view.tools.worker = sender;
        view.run_action("format", window, cx);
    });
    drop(jobs.try_recv().unwrap());
    cx.run_until_parked();
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        assert!(!tab.busy);
        assert!(
            tab.error
                .as_deref()
                .unwrap()
                .contains("工具处理线程意外退出")
        );
        assert_eq!(tab.input.read(cx).value(), "[42]");
    });
}

#[gpui_kit::test]
fn json_live_edit_keeps_header_controls_stable_and_copies_current_input(cx: &mut TestAppContext) {
    use super::{Engine, Output, Value, mpsc};
    use gpui_kit::{ClipboardItem, ElementId};

    let h = Harness::new(cx, Tool::Json, r#"{"name":"synthetic"}"#);
    let (sender, jobs) = mpsc::channel();
    h.update(cx, |view, _, cx| {
        view.tools.worker = sender;
        cx.write_to_clipboard(ClipboardItem::new_string("previous clipboard".into()));
    });
    let controls = [
        ElementId::from(("tab", 0usize)),
        ("close-tab", 0usize).into(),
        "tool-input-header".into(),
        "tool-result-header".into(),
        "tool-action-swap".into(),
        "tool-copy".into(),
        "tool-save".into(),
    ];
    let snapshot = |cx: &mut TestAppContext| {
        cx.update_window(h.window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("tool-toolbar").is_none());
            controls.each_ref().map(|id| {
                let control = window.find(id.clone());
                (control.bounds(), control.disabled())
            })
        })
        .unwrap()
    };
    let initial = snapshot(cx);

    h.update(cx, |view, window, cx| {
        let editor = &view.tools.tabs[0].input;
        editor.read(cx).focus_handle(cx).focus(window, cx);
        editor.update(cx, |state, cx| {
            let end = state.value().rfind('"').unwrap();
            state.set_selected_range(end..end, cx);
        });
    });
    cx.update_window(h.window.into(), |_, window, cx| window.input("1", cx))
        .unwrap();
    assert_eq!(snapshot(cx), initial);
    cx.executor().advance_clock(Duration::from_millis(40));
    cx.run_until_parked();
    let preview = jobs.try_recv().unwrap();
    assert_eq!(snapshot(cx), initial);

    cx.update_window(h.window.into(), |_, window, cx| {
        window.click("tool-copy", cx)
    })
    .unwrap();
    let copy = jobs.try_recv().unwrap();
    assert!(preview.cancel.load(std::sync::atomic::Ordering::Relaxed));
    assert_eq!(copy.request.action, "format");
    preview
        .response
        .send(Ok(Output::text(r#"{"name":"older"}"#)))
        .unwrap();
    cx.run_until_parked();
    h.update(cx, |_, _, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("previous clipboard")
        );
    });
    copy.response
        .send(Engine::new().execute(&copy.request, copy.cancel))
        .unwrap();
    h.settle(cx);
    h.update(cx, |_, _, cx| {
        let text = cx.read_from_clipboard().unwrap().text().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap()["name"],
            "synthetic1"
        );
    });
    assert_eq!(snapshot(cx), initial);
}

#[gpui_kit::test]
fn json_live_preview_keeps_text_selection_and_viewport_while_editing(cx: &mut TestAppContext) {
    use gpui_kit::{point, px};
    use serde_json::json;

    let original = json!({"title": "旧🙂", "rows": (0..96).collect::<Vec<_>>()});
    let before = serde_json::to_string_pretty(&original).unwrap();
    let h = Harness::new(cx, Tool::Json, &original.to_string());
    h.update(cx, |view, _, cx| {
        view.tools.tabs[0].output.update(cx, |editor, cx| {
            let start = before.find("48,").unwrap();
            editor.set_selected_range_with_direction(start..start + 2, true, cx);
            editor.set_scroll_offset(point(px(0.), px(-620.)), cx);
        });
    });
    h.settle(cx);
    let (offset, row_height) = h.update(cx, |view, _, cx| {
        let editor = view.tools.tabs[0].output.read(cx);
        assert!(editor.scroll_offset().y < px(0.));
        (editor.scroll_offset(), editor.line_height().unwrap())
    });
    let edit = |cx: &mut TestAppContext, source: &str| {
        h.update(cx, |view, window, cx| {
            view.tools.tabs[0]
                .input
                .update(cx, |editor, cx| editor.replace_all(source, window, cx));
        });
        h.settle(cx);
    };
    let assert_preview = |cx: &mut TestAppContext, expected: &str, top| {
        h.update(cx, |view, _, cx| {
            let editor = view.tools.tabs[0].output.read(cx);
            assert_eq!(editor.value(), expected);
            assert_eq!(editor.selected_value(), "48");
            assert!(editor.is_selection_reversed());
            assert_eq!(editor.scroll_offset().y, top);
        });
    };

    let mut modified = original.clone();
    modified["title"] = json!("新😀😀");
    edit(cx, &modified.to_string());
    assert_preview(cx, &before, offset.y);
    cx.executor().advance_clock(Duration::from_millis(40));
    h.settle(cx);
    let after = serde_json::to_string_pretty(&modified).unwrap();
    assert_preview(cx, &after, offset.y);

    edit(cx, &format!("{}\n", modified));
    h.settle_live(cx);
    assert_preview(cx, &after, offset.y);

    edit(cx, "{\"title\":");
    h.settle_live(cx);
    assert_preview(cx, &after, offset.y);
    h.update(cx, |view, window, _| {
        let tab = &view.tools.tabs[0];
        assert!(
            tab.error
                .as_deref()
                .is_some_and(|error| error.contains("上次有效结果"))
        );
        for id in ["tool-copy", "tool-save", "tool-action-swap"] {
            assert_ne!(window.find(id).disabled(), Some(true));
        }
    });
    h.update(cx, |_, _, cx| {
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
            "before invalid copy".into(),
        ));
    });
    h.click(cx, "tool-copy");
    h.update(cx, |_, _, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("before invalid copy")
        );
    });

    let modified = json!({"added": true, "title": "新😀😀", "rows": original["rows"]});
    edit(cx, &modified.to_string());
    h.settle_live(cx);
    let after_insertion = serde_json::to_string_pretty(&modified).unwrap();
    assert_preview(cx, &after_insertion, offset.y - row_height);
    h.update(cx, |view, window, _| {
        assert!(view.tools.tabs[0].error.is_none());
        for id in ["tool-copy", "tool-save", "tool-action-swap"] {
            assert_ne!(window.find(id).disabled(), Some(true));
        }
    });
    h.click(cx, "tool-copy");
    h.update(cx, |_, _, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            after_insertion
        );
    });
}

#[gpui_kit::test]
fn jwt_draft_is_restored_after_restart_only_when_opened(cx: &mut TestAppContext) {
    use super::{Module, TOOLS};

    let token = "eyJhbGciOiJub25lIn0.eyJzdWIiOiJyZXN0YXJ0LXRlc3QifQ.";
    let jwt = TOOLS.iter().position(|&tool| tool == Tool::Jwt).unwrap();
    let h = Harness::new(cx, Tool::Jwt, "");
    paste_tool_text(&h, cx, false, false, token.into());
    let h = h.reopen(cx);
    h.click(cx, ("module", Module::Tools as usize));
    h.update(cx, |view, _, _| assert!(view.tools.tabs.is_empty()));
    h.click(cx, ("tool-nav", jwt));
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        assert_eq!(tab.input.read(cx).value(), token);
        let payload = tab.jwt_editors.as_ref().unwrap()[1].read(cx).value();
        assert_eq!(
            serde_json::from_str::<Value>(&payload).unwrap()["sub"],
            "restart-test"
        );
    });

    h.click(cx, "tool-clear-input");
    let h = h.reopen(cx);
    h.click(cx, ("module", Module::Tools as usize));
    h.click(cx, ("tool-nav", jwt));
    h.update(cx, |view, _, cx| {
        assert!(view.tools.tabs[0].input.read(cx).value().is_empty())
    });
}

#[gpui_kit::test]
fn jwt_result_cards_show_and_copy_each_json_object(cx: &mut TestAppContext) {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use gpui_kit::{InputEvent as _, ScrollDelta, ScrollEvent, point, px, size};
    use serde_json::json;

    let header = json!({"alg": "none", "typ": "JWT"});
    let payload = json!({"sub": "synthetic-user", "iat": 0, "exp": 3600});
    let token = format!(
        "{}.{}.",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(payload.to_string()),
    );
    let h = Harness::new(cx, Tool::Jwt, "");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    paste_tool_text(&h, cx, false, false, token);
    h.settle_live(cx);
    h.update(cx, |view, window, cx| {
        let first = window.find(("jwt-card", 0usize)).bounds();
        let second = window.find(("jwt-card", 1usize)).bounds();
        assert!(first.bottom() < second.top());
        assert_eq!(first.left(), second.left());
        assert_eq!(first.right(), second.right());
        let viewport = window.find("jwt-result").bounds();
        assert!(second.bottom() < viewport.bottom());
        for (editor, expected) in view.tools.tabs[0]
            .jwt_editors
            .as_ref()
            .unwrap()
            .iter()
            .zip([&header, &payload])
        {
            let editor = editor.read(cx);
            assert_eq!(
                editor.value(),
                serde_json::to_string_pretty(expected).unwrap()
            );
            assert!(editor.presentation().is_readonly());
            let content_height =
                editor.line_height().unwrap() * editor.display_map().wrap_row_count() as f32;
            assert!(content_height <= editor.input_bounds().size.height);
        }
    });
    for (index, expected) in [&header, &payload].into_iter().enumerate() {
        h.click(cx, ("jwt-copy-json", index));
        h.update(cx, |_, _, cx| {
            let copied = cx.read_from_clipboard().unwrap().text().unwrap();
            assert_eq!(copied, serde_json::to_string_pretty(expected).unwrap());
        });
    }
    h.click(cx, "tool-copy");
    let report = h.update(cx, |_, _, cx| {
        cx.read_from_clipboard().unwrap().text().unwrap()
    });
    let parsed: Value = serde_json::from_str(&report).unwrap();
    assert_eq!(parsed["header"], header);
    assert_eq!(parsed["payload"], payload);
    assert_eq!(parsed["signatureBytes"], 0);
    assert_eq!(parsed["claims"].as_array().unwrap().len(), 2);
    h.click(cx, "tool-save");
    let path = h.directory.path().join("jwt-report.json");
    h.save_to(cx, &path);
    assert_eq!(fs::read_to_string(path).unwrap(), report);

    paste_tool_text(&h, cx, false, true, "invalid".into());
    h.settle_live(cx);
    h.update(cx, |view, window, cx| {
        let tab = &view.tools.tabs[0];
        assert!(tab.error.is_some());
        assert!(tab.output_text(cx).is_empty());
        assert!(window.try_find("jwt-summary").is_none());
        for index in 0..2 {
            assert!(window.try_find(("jwt-card", index)).is_none());
            assert!(
                tab.jwt_editors.as_ref().unwrap()[index]
                    .read(cx)
                    .value()
                    .is_empty()
            );
        }
    });

    let long_payload = Value::Object(
        (0..30)
            .map(|index| (format!("field_{index}"), json!(index)))
            .collect(),
    );
    let token = format!(
        "{}.{}.",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(long_payload.to_string()),
    );
    paste_tool_text(&h, cx, false, true, token);
    h.settle_live(cx);
    h.update(cx, |view, window, cx| {
        let payload = view.tools.tabs[0].jwt_editors.as_ref().unwrap()[1].read(cx);
        window.dispatch_event(
            ScrollEvent {
                position: payload.input_bounds().center(),
                delta: ScrollDelta::Lines(point(0., -300.)),
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
    });
    h.settle(cx);
    h.update(cx, |view, _, cx| {
        let payload = view.tools.tabs[0].jwt_editors.as_ref().unwrap()[1].read(cx);
        let content_height =
            payload.line_height().unwrap() * payload.display_map().wrap_row_count() as f32;
        let scroll = payload.scroll_offset().y;
        assert!(scroll < px(0.));
        assert!((content_height + scroll - payload.input_bounds().size.height).abs() <= px(1.));
    });
}

#[gpui_kit::test]
fn jwt_summary_shows_signature_length_and_local_time_claims(cx: &mut TestAppContext) {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use chrono::{DateTime, Local};
    use gpui_kit::{InputEvent as _, ScrollDelta, ScrollEvent, point, px, size};

    let token = format!(
        "{}.{}.{}",
        URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","typ":"JWT"}"#),
        URL_SAFE_NO_PAD.encode(br#"{"iat":0,"nbf":4102444800,"exp":3600}"#),
        URL_SAFE_NO_PAD.encode([0; 32]),
    );
    let h = Harness::new(cx, Tool::Jwt, "");
    cx.simulate_window_resize(h.window.into(), size(px(1050.), px(700.)));
    paste_tool_text(&h, cx, false, false, token);
    h.settle_live(cx);
    h.update(cx, |_, window, cx| {
        let viewport = window.find("jwt-result").bounds();
        let payload = window.find(("jwt-card", 1usize)).bounds();
        let summary = window.find("jwt-summary").bounds();
        assert!(summary.top() > payload.bottom());
        assert!(summary.bottom() > viewport.bottom());
        window.dispatch_event(
            ScrollEvent {
                position: point(viewport.right() - px(6.), viewport.center().y),
                delta: ScrollDelta::Lines(point(0., -300.)),
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
    });
    h.settle(cx);
    h.update(cx, |_, window, _| {
        let viewport = window.find("jwt-result").bounds();
        assert!(window.find("jwt-summary").bounds().bottom() <= viewport.bottom());
        for (id, expected) in [
            ("jwt-summary-structure", "3 段结构有效"),
            ("jwt-summary-algorithm", "HS256"),
            ("jwt-summary-type", "JWT"),
            ("jwt-summary-signature", "32 字节"),
        ] {
            assert_eq!(window.find(id).label(), Some(expected));
        }
        for (index, (seconds, status)) in [
            (0, "时间声明"),
            (4_102_444_800, "尚未生效"),
            (3600, "已过期"),
        ]
        .into_iter()
        .enumerate()
        {
            let local = DateTime::from_timestamp_secs(seconds)
                .unwrap()
                .with_timezone(&Local)
                .format("%Y/%m/%d %H:%M:%S")
                .to_string();
            let unix = format!("Unix {seconds}");
            assert_eq!(
                window.find(("jwt-summary-status", index)).label(),
                Some(status)
            );
            assert_eq!(
                window.find(("jwt-summary-time", index)).label(),
                Some(local.as_str())
            );
            assert_eq!(
                window.find(("jwt-summary-unix", index)).label(),
                Some(unix.as_str())
            );
        }
    });
}

#[gpui_kit::test]
fn oversized_json_draft_and_result_keep_the_complete_text(cx: &mut TestAppContext) {
    use super::{EDITOR_MAX_LINE_BYTES, editor_preview};

    let body = "界".repeat(EDITOR_MAX_LINE_BYTES / 3 + 5);
    let source = format!(r#"{{"body":"{body}","after":true}}"#);
    let formatted = format!("{{\n  \"body\": \"{body}\",\n  \"after\": true\n}}");
    let h = Harness::new(cx, Tool::Json, &source);
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        assert!(tab.input.read(cx).presentation().is_readonly());
        assert_eq!(tab.input.read(cx).value(), editor_preview(&source));
        assert_eq!(tab.output.read(cx).value(), editor_preview(&formatted));
        assert_eq!(tab.draft.input, source);
    });

    h.click(cx, "tool-copy");
    h.update(cx, |view, _, cx| {
        assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), formatted);
        let saved = view.store.load().unwrap();
        assert_eq!(saved.tool_draft(Tool::Json).unwrap().input, source);
    });
    h.click(cx, "tool-save-source");
    let source_path = h.directory.path().join("original.json");
    h.save_to(cx, &source_path);
    assert_eq!(fs::read_to_string(source_path).unwrap(), source);
    h.click(cx, "tool-save");
    let result_path = h.directory.path().join("formatted.json");
    h.save_to(cx, &result_path);
    assert_eq!(fs::read_to_string(result_path).unwrap(), formatted);

    h.click(cx, "tool-action-swap");
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        assert_eq!(tab.draft.input, formatted);
        assert_eq!(tab.output_text(cx), formatted);
        assert_eq!(tab.input.read(cx).value(), editor_preview(&formatted));
        assert!(tab.input.read(cx).presentation().is_readonly());
    });

    h.click(cx, "tool-clear-input");
    h.update(cx, |view, _, cx| {
        assert!(
            !view.tools.tabs[0]
                .input
                .read(cx)
                .presentation()
                .is_readonly()
        );
        assert!(view.tools.tabs[0].output_text(cx).is_empty());
    });
    paste_tool_text(&h, cx, false, false, r#"{"small":true}"#.into());
    h.settle_live(cx);
    h.update(cx, |view, _, cx| {
        assert_eq!(
            view.tools.tabs[0].output_text(cx),
            "{\n  \"small\": true\n}"
        );
        assert!(view.tools.tabs[0].full_output.is_none());
    });
}

#[gpui_kit::test]
fn swapping_oversized_base64_result_uses_the_complete_result(cx: &mut TestAppContext) {
    use super::EDITOR_MAX_LINE_BYTES;

    let repetitions = EDITOR_MAX_LINE_BYTES / 4 + 1;
    let source = "abc".repeat(repetitions);
    let encoded = "YWJj".repeat(repetitions);
    let h = Harness::new(cx, Tool::Base64, &source);
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        assert!(tab.output.read(cx).value().len() < encoded.len());
        assert_eq!(tab.output_text(cx), encoded);
    });
    h.click(cx, "tool-action-swap");
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        assert_eq!(tab.draft.input, encoded);
        assert!(tab.input.read(cx).presentation().is_readonly());
        assert_eq!(tab.output_text(cx), source);
    });
}

#[gpui_kit::test]
fn large_markdown_paste_keeps_source_editable_and_bounds_live_preview(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Markdown, "");
    let source = format!(
        "{}- End of Markdown sample",
        "- **Markdown row** text.\n".repeat(19_999)
    );
    assert_eq!(source.lines().count(), 20_000);
    assert!((450_000..550_000).contains(&source.len()));

    paste_tool_text(&h, cx, false, false, source.clone());
    h.settle_live(cx);
    h.update(cx, |view, window, cx| {
        let tab = &view.tools.tabs[0];
        let input = tab.input.read(cx);
        assert!(input.text() == source.as_str());
        assert!(!input.presentation().is_readonly());
        assert!(input.language_name().is_empty());
        assert_eq!(input.display_map().wrap_row_count(), 20_000);
        let html = tab.full_output.as_deref().expect("full Markdown output");
        assert!(html.contains("<li>End of Markdown sample</li>"));
        assert!(window.try_find("markdown-document").is_none());
        assert!(tab.error.is_none(), "{:?}", tab.error);
    });

    paste_tool_text(&h, cx, false, true, "# Small Markdown".into());
    h.settle_live(cx);
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        assert_eq!(tab.input.read(cx).language_name(), "markdown");
        assert!(tab.full_output.is_none());
        assert!(tab.output_text(cx).contains("<h1>Small Markdown</h1>"));
    });
}

#[gpui_kit::test]
fn oversized_markdown_output_keeps_pdf_export_available(cx: &mut TestAppContext) {
    use super::EDITOR_MAX_LINE_BYTES;

    let source = "&".repeat(EDITOR_MAX_LINE_BYTES / "&amp;".len() + 1);
    let h = Harness::new(cx, Tool::Markdown, &source);
    h.update(cx, |view, window, _| {
        let tab = &view.tools.tabs[0];
        assert!(tab.full_output.is_some());
        assert!(window.try_find("markdown-document").is_none());
    });
    h.click(cx, "tool-action-pdf");
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| None);
    h.settle(cx);
}

#[gpui_kit::test]
fn large_diff_retains_the_full_export_and_marks_the_last_change(cx: &mut TestAppContext) {
    let common_lines = 19_999;
    let common = "same line in both inputs\n".repeat(common_lines);
    let mut draft = Draft::new(Tool::Diff);
    draft.input = format!("{common}before");
    draft.secondary = format!("{common}after");
    let h = Harness::with_tool_draft(cx, draft);
    h.update(cx, |view, window, cx| {
        let tab = &view.tools.tabs[0];
        assert!(tab.full_output.is_some());
        assert!(!tab.input.read(cx).presentation().is_readonly());
        assert!(!tab.secondary.read(cx).presentation().is_readonly());
        assert!(window.try_find("tool-result-header").is_none());
        assert_eq!(
            tab.diff_hunks[0].lines,
            [
                common_lines..common_lines + 1,
                common_lines..common_lines + 1
            ]
        );
        let expected = format!(
            "{}- before\n+ after",
            "  same line in both inputs\n".repeat(common_lines)
        );
        assert!(tab.output_text(cx) == expected);
    });
}

fn drop_tool_files(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, paths: &[PathBuf]) {
    use gpui_kit::{ExternalPaths, FileDropEvent, PlatformInput};

    let position = window.find("tool-primary-editor").bounds().center();
    window.dispatch_event(
        PlatformInput::FileDrop(FileDropEvent::Entered {
            position,
            paths: ExternalPaths(paths.iter().cloned().collect()),
        }),
        cx,
    );
    window.dispatch_event(
        PlatformInput::FileDrop(FileDropEvent::Submit { position }),
        cx,
    );
}

#[gpui_kit::test]
fn tool_file_drop_loads_json_and_markdown(cx: &mut TestAppContext) {
    for (tool, name, old, source, expected) in [
        (
            Tool::Json,
            "data.json",
            r#"{"old":true}"#,
            r#"{"例子":[1,2]}"#,
            "{\n  \"例子\": [\n    1,\n    2\n  ]\n}",
        ),
        (
            Tool::Markdown,
            "readme.md",
            "# Before",
            "# 拖入文件\r\n\r\n**内容**\r\n",
            "<h1>拖入文件</h1>",
        ),
    ] {
        let h = Harness::new(cx, tool, old);
        let path = h.directory.path().join(name);
        fs::write(&path, format!("\u{feff}{source}")).unwrap();
        cx.update_window(h.window.into(), |_, window, cx| {
            drop_tool_files(window, cx, &[path]);
        })
        .unwrap();
        h.settle_live(cx);
        cx.executor().advance_clock(Duration::from_millis(250));
        h.settle(cx);
        h.update(cx, |view, _, cx| {
            let tab = &view.tools.tabs[0];
            assert_eq!(tab.input.read(cx).value(), source);
            assert_eq!(tab.draft.input, source);
            assert!(!tab.input.read(cx).presentation().is_readonly());
            assert!(tab.error.is_none() && tab.file_error.is_none());
            let output = tab.output_text(cx);
            if tool == Tool::Json {
                assert_eq!(output, expected);
            } else {
                assert!(tab.preview_ready && output.contains(expected));
                assert!(output.contains("<strong>内容</strong>"));
            }
            let saved = view.store.load().unwrap();
            assert_eq!(saved.tool_draft(tool).unwrap().input, source);
        });
    }
}

#[gpui_kit::test]
fn tool_file_drop_preserves_input_and_result_on_read_errors(cx: &mut TestAppContext) {
    let source = r#"{"keep":true}"#;
    let h = Harness::new(cx, Tool::Json, source);
    let invalid = h.directory.path().join("invalid.json");
    fs::write(&invalid, [0xFF]).unwrap();
    let oversized = h.directory.path().join("oversized.json");
    fs::File::create(&oversized)
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    for (paths, expected) in [
        (vec![invalid.clone(), oversized.clone()], "一次拖入一个文件"),
        (vec![h.directory.path().to_owned()], "普通文件"),
        (vec![oversized], "16 MiB"),
        (vec![invalid], "UTF-8"),
    ] {
        cx.update_window(h.window.into(), |_, window, cx| {
            drop_tool_files(window, cx, &paths);
        })
        .unwrap();
        h.settle_live(cx);
        h.update(cx, |view, _, cx| {
            let tab = &view.tools.tabs[0];
            assert_eq!(tab.input.read(cx).value(), source);
            assert_eq!(tab.output_text(cx), "{\n  \"keep\": true\n}");
        });
        h.click(cx, "tool-error");
        let (_, detail) = h.confirmation(cx).unwrap();
        assert!(detail.contains(expected), "{detail}");
        h.answer_confirmation(cx, "确定");
        h.settle(cx);
    }
}

#[gpui_kit::test]
fn tool_file_drop_formats_full_text_and_respects_later_input(cx: &mut TestAppContext) {
    use super::{EDITOR_MAX_LINE_BYTES, editor_preview};

    let h = Harness::new(cx, Tool::Json, "");
    let path = h.directory.path().join("large.json");
    let body = "x".repeat(EDITOR_MAX_LINE_BYTES);
    let source = format!(r#"{{"body":"{body}","after":true}}"#);
    fs::write(&path, &source).unwrap();
    cx.update_window(h.window.into(), |_, window, cx| {
        drop_tool_files(window, cx, std::slice::from_ref(&path));
    })
    .unwrap();
    h.settle_live(cx);
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        assert_eq!(tab.draft.input, source);
        assert_eq!(tab.input.read(cx).value(), editor_preview(&source));
        assert!(tab.input.read(cx).presentation().is_readonly());
        assert_eq!(
            tab.output_text(cx),
            format!("{{\n  \"body\": \"{body}\",\n  \"after\": true\n}}")
        );
    });

    let empty = h.directory.path().join("empty.json");
    fs::write(&empty, "").unwrap();
    cx.update_window(h.window.into(), |_, window, cx| {
        drop_tool_files(window, cx, &[empty]);
    })
    .unwrap();
    h.settle_live(cx);
    let input = h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        assert!(tab.input.read(cx).value().is_empty());
        assert!(!tab.input.read(cx).presentation().is_readonly());
        assert!(tab.output_text(cx).is_empty());
        tab.input.clone()
    });

    let edited = r#"{"edited":true}"#;
    cx.update_window(h.window.into(), |_, window, cx| {
        drop_tool_files(window, cx, &[path]);
        input.update(cx, |state, cx| state.replace_all(edited, window, cx));
    })
    .unwrap();
    h.settle_live(cx);
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        assert_eq!(tab.input.read(cx).value(), edited);
        assert_eq!(tab.output_text(cx), "{\n  \"edited\": true\n}");
    });
}

#[gpui_kit::test]
fn json_workbench_formats_drafts_and_exports_only_the_current_result(cx: &mut TestAppContext) {
    let mut draft = Draft::new(Tool::Json);
    draft.input = r#"{"中文":1}"#.into();
    let h = Harness::with_tool_draft(cx, draft);
    h.update(cx, |view, window, cx| {
        assert!(window.try_find("tool-toolbar").is_none());
        assert_eq!(
            view.tools.tabs[0].output.read(cx).value(),
            "{\n  \"中文\": 1\n}"
        );
    });
    h.click(cx, "tool-action-swap");
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        assert_eq!(tab.input.read(cx).value(), "{\n  \"中文\": 1\n}");
        assert_eq!(tab.output.read(cx).value(), tab.input.read(cx).value());
    });

    let set_source = |cx: &mut TestAppContext, source: &'static str| {
        h.update(cx, |view, window, cx| {
            view.tools.tabs[0]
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
            view.tools.tabs[0].output.read(cx).value(),
            "{\n  \"auto\": true\n}"
        );
    });

    set_source(cx, r#"{"$schema":"example","ready":true}"#);
    cx.update_window(h.window.into(), |_, window, cx| {
        window.press("ctrl-enter", cx)
    })
    .unwrap();
    h.settle(cx);
    let formatted = "{\n  \"$schema\": \"example\",\n  \"ready\": true\n}";
    h.click(cx, "tool-copy");
    h.update(cx, |_, _, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(formatted)
        );
    });
    h.click(cx, "tool-save");
    let path = h.directory.path().join("formatted.json");
    cx.simulate_new_path_selection(|_| None);
    h.settle(cx);
    assert!(!path.exists());
    h.click(cx, "tool-save");
    h.save_to(cx, &path);
    assert_eq!(fs::read_to_string(path).unwrap(), formatted);
    h.click(cx, "tool-save");
    h.save_to(cx, h.directory.path());
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        assert!(
            tab.error
                .as_deref()
                .is_some_and(|error| error.starts_with("保存失败："))
        );
        assert_eq!(tab.output.read(cx).value(), formatted);
    });
    h.click(cx, "tool-error");
    let (title, detail) = h.confirmation(cx).unwrap();
    assert_eq!(title, "工具错误");
    assert!(detail.starts_with("保存失败："));
    h.answer_confirmation(cx, "确定");

    h.click(cx, "tool-clear-input");
    cx.executor().advance_clock(Duration::from_millis(280));
    h.settle(cx);
    h.update(cx, |view, window, cx| {
        let tab = &view.tools.tabs[0];
        assert!(tab.input.read(cx).value().is_empty());
        assert!(tab.output.read(cx).value().is_empty());
        assert!(tab.error.is_none() && !tab.busy);
        assert!(window.try_find("tool-error").is_none());
    });

    set_source(cx, "{\n  \"a\":\n}");
    h.settle_live(cx);
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        assert!(
            tab.error
                .as_deref()
                .is_some_and(|error| error.contains("第 3 行，第 1 列"))
        );
        assert!(tab.output.read(cx).value().is_empty());
    });
    h.click(cx, "tool-error");
    assert!(h.confirmation(cx).unwrap().1.contains("第 3 行，第 1 列"));
    h.answer_confirmation(cx, "确定");
    h.click(cx, "tool-copy");
    h.update(cx, |view, _, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some(formatted)
        );
        let saved = view.store.load().unwrap();
        assert_eq!(
            saved.tool_draft(Tool::Json).unwrap().input,
            "{\n  \"a\":\n}"
        );
    });
}

#[gpui_kit::test]
fn duplicate_tool_drafts_remain_individually_accessible(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "第一份草稿");
    h.update(cx, |view, window, cx| {
        let mut draft = Draft::new(Tool::Base64);
        draft.input = "第二份草稿".into();
        let tab = crate::ui::tools::Tab::new(draft, window, cx);
        view.tools.tabs.push(tab);
        cx.notify();
    });
    h.click(cx, ("tab", 1usize));
    let second = h.update(cx, |view, _, cx| {
        let index = view.tools.index().unwrap();
        assert_eq!(index, 1);
        assert_eq!(view.tools.tabs[index].input.read(cx).value(), "第二份草稿");
        view.tools.active.clone()
    });
    let navigation_index = super::TOOLS
        .iter()
        .position(|tool| *tool == Tool::Base64)
        .unwrap();
    h.click(cx, ("tool-nav", navigation_index));
    h.update(cx, |view, _, _| assert_eq!(view.tools.active, second));
    h.click(cx, ("tab", 0usize));
    h.update(cx, |view, _, cx| {
        assert_eq!(view.tools.index(), Some(0));
        assert_eq!(view.tools.tabs[0].input.read(cx).value(), "第一份草稿");
        assert_eq!(view.tools.tabs[1].input.read(cx).value(), "第二份草稿");
    });
    h.click(cx, ("close-tab", 0usize));
    h.update(cx, |view, _, cx| {
        assert_eq!(view.tools.tabs.len(), 1);
        assert_eq!(view.tools.active, second);
        assert_eq!(view.tools.tabs[0].input.read(cx).value(), "第二份草稿");
    });
}

#[gpui_kit::test]
fn middle_click_closes_only_the_target_tab_and_preserves_tool_drafts(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "保留当前草稿");
    h.update(cx, |view, window, cx| {
        for tool in [Tool::Config, Tool::Json] {
            view.open_tool(tool, window, cx);
        }
    });
    h.click(cx, ("tab", 0usize));
    let (ids, cancels, output) = h.update(cx, |view, _, cx| {
        (
            view.tools
                .tabs
                .iter()
                .map(|tab| tab.draft.id.clone())
                .collect::<Vec<_>>(),
            view.tools
                .tabs
                .iter()
                .map(|tab| tab.cancel.clone())
                .collect::<Vec<_>>(),
            view.tools.tabs[0].output.read(cx).value().to_string(),
        )
    });
    h.click_with_button(cx, ("tab", 1usize), MouseButton::Middle);
    h.update(cx, |view, _, cx| {
        assert_eq!(view.tools.tabs.len(), 2);
        assert_eq!(view.tools.tabs[0].draft.id, ids[0]);
        assert_eq!(view.tools.tabs[1].draft.id, ids[2]);
        assert_eq!(view.tools.active.as_ref(), Some(&ids[0]));
        assert_eq!(view.tools.tabs[0].input.read(cx).value(), "保留当前草稿");
        assert_eq!(view.tools.tabs[0].output.read(cx).value(), output);
    });
    assert!(cancels[1].load(std::sync::atomic::Ordering::Relaxed));
    assert!(!cancels[0].load(std::sync::atomic::Ordering::Relaxed));
    let saved = Store::at(h.directory.path().join("workspace.sqlite3"))
        .load()
        .unwrap();
    assert_eq!(
        saved.tool_draft(Tool::Base64).unwrap().input,
        "保留当前草稿"
    );
    assert!(saved.tool_draft(Tool::Config).is_some());
    assert!(saved.tool_draft(Tool::Json).is_some());

    h.click_with_button(cx, ("tab", 0usize), MouseButton::Middle);
    h.update(cx, |view, _, _| {
        assert_eq!(view.tools.tabs.len(), 1);
        assert_eq!(view.tools.active.as_ref(), Some(&ids[2]));
    });
    assert!(cancels[0].load(std::sync::atomic::Ordering::Relaxed));

    h.click_with_button(cx, ("close-tab", 0usize), MouseButton::Middle);
    h.update(cx, |view, _, _| {
        assert!(view.tools.tabs.is_empty());
        assert!(view.tools.active.is_none());
    });
    assert!(cancels[2].load(std::sync::atomic::Ordering::Relaxed));
    let saved = Store::at(h.directory.path().join("workspace.sqlite3"))
        .load()
        .unwrap();
    assert_eq!(
        saved.tool_draft(Tool::Base64).unwrap().input,
        "保留当前草稿"
    );
}

#[gpui_kit::test]
fn tool_tab_context_menu_closes_the_requested_tabs(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;

    let h = Harness::new(cx, Tool::Base64, "保留当前草稿");
    h.update(cx, |view, window, cx| {
        for tool in [Tool::Config, Tool::Json, Tool::Markdown, Tool::Diff] {
            view.open_tool(tool, window, cx);
        }
    });
    h.click(cx, ("tab", 0usize));
    let (ids, cancels): (Vec<_>, Vec<_>) = h.update(cx, |view, _, _| {
        view.tools
            .tabs
            .iter()
            .map(|tab| (tab.draft.id.clone(), tab.cancel.clone()))
            .unzip()
    });
    let store = Store::at(h.directory.path().join("workspace.sqlite3"));
    let assert_tabs = |cx: &mut TestAppContext, remaining: &[usize], active: Option<usize>| {
        let expected = remaining
            .iter()
            .map(|&index| &ids[index])
            .collect::<Vec<_>>();
        let active = active.map(|index| &ids[index]);
        h.update(cx, |view, _, cx| {
            let open = view
                .tools
                .tabs
                .iter()
                .map(|tab| &tab.draft.id)
                .collect::<Vec<_>>();
            assert_eq!(open, expected);
            assert_eq!(view.tools.active.as_ref(), active);
            if remaining.contains(&0) {
                assert_eq!(view.tools.tabs[0].input.read(cx).value(), "保留当前草稿");
            }
        });
        let saved = store.load().unwrap();
        assert_eq!(
            saved.tool_draft(Tool::Base64).unwrap().input,
            "保留当前草稿"
        );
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
            let focus = view.tools.index().map_or_else(
                || view.focus.clone(),
                |index| view.tools.tabs[index].input.read(cx).focus_handle(cx),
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
        view.tools.tabs.last().unwrap().cancel.clone()
    });
    h.click_with_button(cx, ("tab", 0usize), MouseButton::Right);
    choose(cx, "全部关闭");
    assert_tabs(cx, &[], None);
    assert!(reopened_cancel.load(Ordering::Relaxed));
}

#[gpui_kit::test]
fn config_conversion_finishes_after_switching_tools_and_can_swap(cx: &mut TestAppContext) {
    use super::TOOLS;

    let h = Harness::new(cx, Tool::Config, "count: 1");
    h.update(cx, |view, window, cx| {
        view.tools.tabs[0].input.update(cx, |state, cx| {
            state.replace_all("count: 2", window, cx);
            state.replace_all("count: 3", window, cx);
        });
    });
    let json = TOOLS.iter().position(|tool| *tool == Tool::Json).unwrap();
    h.click(cx, ("tool-nav", json));
    h.settle_live(cx);
    h.update(cx, |view, _, cx| {
        assert_ne!(view.tools.index(), Some(0));
        assert_eq!(
            view.tools.tabs[0].output.read(cx).value(),
            "{\n  \"count\": 3\n}"
        );
    });
    h.click(cx, ("tab", 0usize));
    h.click(cx, "tool-action-swap");
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        assert_eq!(tab.draft.option("from"), "json");
        assert_eq!(tab.draft.option("to"), "yaml");
        assert_eq!(tab.output.read(cx).value(), "count: 3");
    });
}

#[gpui_kit::test]
fn markdown_previews_saves_source_and_exports_pdf(cx: &mut TestAppContext) {
    let source = "# Markdown 工具验收\r\n\r\n第一行\r\n第二行\r\n\r\n- [x] 已完成\r\n- [ ] 待完成\r\n\r\n| 项目 | 状态 |\r\n| --- | --- |\r\n| MD-PREVIEW-OK | 通过 |\r\n\r\n```rust\r\nlet value = 42;\r\n```\r\n\r\n[验收链接](https://example.test/native-ui)\r\n";
    let h = Harness::new(cx, Tool::Markdown, "");
    h.update(cx, |view, window, cx| {
        view.tools.tabs[0]
            .input
            .update(cx, |state, cx| state.replace_all(source, window, cx));
    });
    let saved = h.artifact("markdown-source.md");
    h.click(cx, "tool-save");
    h.settle_live(cx);
    let preview = h.preview(cx);
    assert!(preview.0.contains("<h1>Markdown 工具验收</h1>"));
    assert!(preview.0.contains("MD-PREVIEW-OK") && preview.0.contains("☑"));
    h.update(cx, |view, _, _| {
        assert_eq!(view.tools.tabs[0].draft.input, source)
    });
    h.save_to(cx, &saved);
    assert_eq!(fs::read_to_string(saved).unwrap(), source);
    h.click(cx, "tool-action-pdf");
    cx.simulate_new_path_selection(|_| None);
    h.settle(cx);
    assert_eq!(h.preview(cx), preview);
    let pdf = h.artifact("markdown.pdf");
    h.click(cx, "tool-action-pdf");
    h.save_to(cx, &pdf);
    assert!(fs::read(pdf).unwrap().starts_with(b"%PDF-"));
    assert_eq!(h.preview(cx), preview);
}

#[gpui_kit::test]
fn mermaid_template_preview_keeps_workspace_layout_stable(cx: &mut TestAppContext) {
    use super::mermaid_template;
    use gpui_kit::test::TestQueryExt;

    let mut draft = Draft::new(Tool::Mermaid);
    draft.input = mermaid_template("flowchart");
    draft.options.insert("template".into(), "flowchart".into());
    let h = Harness::with_tool_draft(cx, draft);
    h.update(cx, |view, window, cx| {
        view.open_tool(Tool::Json, window, cx);
        view.open_tool(Tool::Mermaid, window, cx);
    });
    h.settle(cx);
    h.update(cx, |_, window, _| {
        assert_eq!(window.find_by_label("图表模板").value(), Some("流程图"));
    });
    let layout = |cx: &mut TestAppContext| {
        cx.update_window(h.window.into(), |_, window, cx| {
            window.render_frame(cx);
            [
                window.find("workspace-tabs").bounds(),
                window.find(("tab", 0usize)).bounds(),
                window.find(("tab", 1usize)).bounds(),
                window.find(("option", 0usize)).bounds(),
                window.find("tool-input-header").bounds(),
            ]
        })
        .unwrap()
    };
    let idle = layout(cx);
    h.click(cx, "zoom-in");
    h.update(cx, |view, _, _| assert!(view.tools.tabs[0].zoom > 1.));
    h.select(cx, ("option", 0usize), 1);
    h.update(cx, |view, window, cx| {
        let tab = &view.tools.tabs[0];
        assert_eq!(tab.input.read(cx).value(), mermaid_template("sequence"));
        assert_eq!(tab.zoom, 1.);
        assert!(tab.live.is_some());
        view.run_action("preview", window, cx);
        assert!(view.tools.tabs[0].busy);
    });
    assert_eq!(layout(cx), idle);
    h.update(cx, |_, window, _| {
        assert!(
            window
                .within("diagram-preview-header")
                .find("cancel-job")
                .visible()
        );
    });
    h.settle(cx);
    assert_eq!(layout(cx), idle);
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        assert!(tab.preview_ready);
        assert!(tab.output.read(cx).value().contains("<svg"));
    });
}

#[gpui_kit::test]
fn mermaid_export_menu_preserves_preview_and_offers_all_formats(cx: &mut TestAppContext) {
    let source =
        "---\r\ntitle: Mermaid 导出验收\r\n---\r\nflowchart LR\r\n  A[输入] --> B[输出]\r\n";
    let h = Harness::new(cx, Tool::Mermaid, source);
    let export = |cx: &mut TestAppContext, label| {
        h.click(cx, "mermaid-export");
        cx.update_window(h.window.into(), |_, window, cx| {
            let mut menu = window.within("popup-menu");
            for format in ["SVG", "PNG", "JPG", "PDF"] {
                assert!(menu.find_by_label(format).visible());
            }
            let item = menu.find_by_label(label);
            menu.click(item.path().last().unwrap().clone(), cx);
        })
        .unwrap();
        h.settle(cx);
    };
    let preview = h.preview(cx);
    assert!(preview.0.contains("Mermaid 导出验收"));
    assert!(preview.1.as_ref().unwrap().is_file());
    h.update(cx, |view, _, _| {
        assert_eq!(view.tools.tabs[0].draft.input, source);
        assert_eq!(view.tools.tabs[0].zoom, 1.);
    });
    h.click(cx, "tool-action-fullscreen");
    h.update(cx, |_, window, _| {
        assert!(window.try_find("tool-input-header").is_none());
        assert!(window.try_find("tool-clear-input").is_none());
        let toolbar = window.within("tool-toolbar");
        assert_eq!(toolbar.find("tool-copy").label(), Some("复制源码"));
        assert_eq!(toolbar.find("tool-save").label(), Some("保存源码"));
        let fullscreen = toolbar.find("tool-action-fullscreen");
        let export = toolbar.find("mermaid-export").bounds();
        assert_eq!(fullscreen.label(), Some("退出全屏"));
        assert!(fullscreen.bounds().right() <= export.left());
        assert!(export.right() >= window.find("tool-toolbar").bounds().right() - window.rem_size());
    });
    export(cx, "SVG");
    cx.simulate_new_path_selection(|_| None);
    h.settle(cx);
    h.click(cx, "tool-action-fullscreen");
    export(cx, "PDF");
    h.save_to(cx, h.directory.path());
    h.update(cx, |view, _, _| {
        assert!(view.tools.tabs[0].error.is_some());
        assert!(view.tools.tabs[0].preview_ready);
        assert_eq!(view.tools.tabs[0].image, preview.1);
        assert_eq!(view.tools.tabs[0].details, preview.2);
    });
    let pdf = h.artifact("mermaid.pdf");
    export(cx, "PDF");
    h.save_to(cx, &pdf);
    assert!(fs::read(pdf).unwrap().starts_with(b"%PDF-"));
    assert_eq!(h.preview(cx), preview);
    let svg = h.artifact("mermaid.svg");
    export(cx, "SVG");
    h.save_to(cx, &svg);
    assert!(
        fs::read_to_string(svg)
            .unwrap()
            .contains("Mermaid 导出验收")
    );
    assert_eq!(h.preview(cx), preview);
    h.click(cx, "tool-clear-input");
    h.settle_live(cx);
    h.update(cx, |view, _, cx| {
        let tab = &view.tools.tabs[0];
        assert!(tab.error.is_none(), "{:?}", tab.error);
        assert!(!tab.preview_ready && tab.image.is_none());
        assert!(tab.output.read(cx).value().is_empty());
    });
    h.click(cx, "mermaid-export");
    assert!(
        h.update(cx, |_, window, _| window.try_find("popup-menu").is_none()),
        "empty preview must disable export"
    );
}

#[gpui_kit::test]
fn stale_save_dialog_does_not_write_a_previous_draft(cx: &mut TestAppContext) {
    let source = "# 保留当前文档\n\nCURRENT-DRAFT";
    let h = Harness::new(cx, Tool::Markdown, source);
    let path = h.directory.path().join("stale.md");
    h.click(cx, "tool-save");
    assert!(cx.did_prompt_for_new_path());
    h.click(cx, "tool-clear-input");
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    h.settle(cx);
    assert!(!path.exists());
    h.update(cx, |view, _, cx| {
        assert!(view.tools.tabs[0].draft.input.is_empty());
        assert!(view.tools.tabs[0].output.read(cx).value().is_empty());
        assert!(!view.tools.tabs[0].preview_ready && view.tools.tabs[0].error.is_none());
    });
}

#[gpui_kit::test]
fn closing_before_autosave_commits_the_latest_editor_value(cx: &mut TestAppContext) {
    let h = Harness::new(cx, Tool::Base64, "initial");
    for value in ["first edit", "latest edit"] {
        h.update(cx, |view, window, cx| {
            view.tools.tabs[0]
                .input
                .update(cx, |input, cx| input.replace_all(value, window, cx));
        });
    }
    h.update(cx, |view, _, _| {
        assert_eq!(view.tools.tabs[0].draft.input, "latest edit");
        let saved = view.store.load().unwrap();
        assert_eq!(saved.tool_draft(Tool::Base64).unwrap().input, "initial");
    });
    let reopened = h.reopen(cx);
    reopened.update(cx, |view, window, cx| {
        view.open_tool(Tool::Base64, window, cx)
    });
    reopened.settle(cx);
    reopened.update(cx, |view, _, _| {
        assert_eq!(view.tools.tabs[0].draft.input, "latest edit")
    });
}
