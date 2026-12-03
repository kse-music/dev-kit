use super::*;
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use gpui_kit::component::resizable::resize_handle_appearance;

const TOOL_PANEL_HEADER_HEIGHT: Pixels = px(32.);
const SWAP_BUTTON_SIZE: Pixels = px(24.);
const SWAP_HEADER_INSET: Pixels = px(20.);

impl Workbench {
    pub(in crate::ui) fn tool_explorer(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let body = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.background)
            .border_r_1()
            .border_color(p.border);
        let mut list = div()
            .id("tools-explorer")
            .test_support()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .pb_3();
        for (index, &tool) in TOOLS.iter().enumerate() {
            let group = tool.group();
            if index == 0 || TOOLS[index - 1].group() != group {
                list = list.child(
                    div()
                        .id(("tool-group", index))
                        .test_support()
                        .role(Role::Heading)
                        .aria_label(tr(group))
                        .px_2()
                        .pt_5()
                        .pb_2()
                        .text_size(ui_px(10.))
                        .text_color(p.muted)
                        .child(tr(group)),
                );
            }
            let active = self.workspace.module == Module::Tools
                && self
                    .index()
                    .is_some_and(|i| self.tabs[i].draft.tool == tool);
            list = list.child(
                div()
                    .id(("tool-nav", index))
                    .test_support()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1p5()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(if active { p.tint } else { p.background })
                    .text_color(if active { p.accent } else { p.text })
                    .child(Icon::new(tool_icon(tool)).size(px(14.)))
                    .child(div().text_size(ui_px(12.)).child(tr(tool.name())))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_tool(tool, window, cx)),
                    ),
            );
        }
        body.child(list).into_any_element()
    }
    fn tabbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let mut tabs = div()
            .id("workspace-tabs")
            .test_support()
            .flex()
            .flex_none()
            .min_h(px(37.))
            .overflow_x_scroll()
            .bg(p.background)
            .border_b_1()
            .border_color(p.border);
        let tab_count = self.tabs.len();
        for (index, tab) in self.tabs.iter().enumerate() {
            let same_tool = |other: &&Tab| other.draft.tool == tab.draft.tool;
            let label = if self.tabs.iter().filter(same_tool).count() > 1 {
                format!(
                    "{} · {}",
                    tr(tab.draft.tool.name()),
                    self.tabs[..=index].iter().filter(same_tool).count()
                )
            } else {
                tr(tab.draft.tool.name()).to_string()
            };
            let active = self.workspace.module == Module::Tools
                && self.workspace.active_tab.as_ref() == Some(&tab.draft.id);
            let id = tab.draft.id.clone();
            let close_id = id.clone();
            let middle_close_id = id.clone();
            let menu_id = id.clone();
            let view = cx.entity().downgrade();
            tabs = tabs.child(
                div()
                    .id(("tab", index))
                    .test_support()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .pl_3()
                    .pr_1()
                    .py_1()
                    .border_r_1()
                    .border_color(p.border)
                    .border_t_2()
                    .border_color(if active { p.accent } else { p.background })
                    .bg(if active { p.panel } else { p.background })
                    .text_color(if active { p.text } else { p.muted })
                    .cursor_pointer()
                    .child(Icon::new(tool_icon(tab.draft.tool)).size(px(13.)))
                    .child(div().text_size(ui_px(11.)).child(label))
                    .when(tab.busy, |el| {
                        el.child(div().text_color(p.accent).child("…"))
                    })
                    .child(
                        Button::new(("close-tab", index))
                            .label("×")
                            .ghost()
                            .small()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_tabs(&close_id, TabClose::This, window, cx);
                            })),
                    )
                    .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if event.is_middle_click() {
                            cx.stop_propagation();
                            this.close_tabs(&middle_close_id, TabClose::This, window, cx);
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.workspace.module = Module::Tools;
                        this.workspace.active_tab = Some(id.clone());
                        this.focus_current(window, cx);
                        this.restore_output(window, cx);
                        this.persist(cx);
                        cx.notify();
                    }))
                    .context_menu(move |menu, _, _| {
                        let view = view.clone();
                        let id = menu_id.clone();
                        tab_close_menu(menu, index, tab_count, move |close, window, cx| {
                            let _ =
                                view.update(cx, |this, cx| this.close_tabs(&id, close, window, cx));
                        })
                    }),
            );
        }
        tabs.into_any_element()
    }
    pub(in crate::ui) fn toolbar(
        &self,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tab = &self.tabs[index];
        let p = Palette::new(self.workspace.dark);
        let tool = tab.draft.tool;
        let has_actions = !tool.toolbar_actions().is_empty() || tab.busy;
        if !has_actions && tab.controls.is_empty() {
            return None;
        }
        let export_format = |action: &str| matches!(action, "svg" | "png" | "jpeg" | "pdf");
        let mut actions = div().flex().flex_none().items_center().gap_2();
        let mut preview_actions = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .ml_auto()
            .when(tool == Tool::Mermaid && self.preview_expanded, |group| {
                group.child(Self::tool_transfer_buttons(true, true, cx))
            });
        for &(action, label) in tool.toolbar_actions() {
            if tool == Tool::Mermaid && export_format(action) {
                continue;
            }
            let button = Button::new(format!("tool-action-{action}"))
                .label(tr(if action == "fullscreen" && self.preview_expanded {
                    "退出全屏"
                } else {
                    label
                }))
                .small()
                .disabled(tab.busy)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.run_action(action, window, cx)),
                );
            if action == "fullscreen" {
                preview_actions = preview_actions.child(button);
            } else {
                actions = actions.child(button);
            }
        }
        if tool == Tool::Mermaid {
            let view = cx.entity().downgrade();
            preview_actions = preview_actions.child(
                Button::new("mermaid-export")
                    .small()
                    .label(tr("导出"))
                    .dropdown_caret(true)
                    .disabled(tab.busy || !tab.preview_ready)
                    .dropdown_menu(move |mut menu, _, _| {
                        for &(action, label) in tool.toolbar_actions() {
                            if export_format(action) {
                                let view = view.clone();
                                menu = menu.item(PopupMenuItem::new(label).on_click(
                                    move |_, window, cx| {
                                        let _ = view.update(cx, |this, cx| {
                                            this.run_action(action, window, cx);
                                        });
                                    },
                                ));
                            }
                        }
                        menu
                    }),
            );
        }
        if tab.busy {
            actions = actions.child(
                Button::new("cancel-job")
                    .label(tr("取消"))
                    .small()
                    .on_click(
                        cx.listener(|this, _, window, cx| this.run_action("cancel", window, cx)),
                    ),
            );
        }
        let bar = div()
            .id("tool-toolbar")
            .test_support()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_3()
            .gap_y_2()
            .px_3()
            .py_2()
            .flex_none()
            .border_b_1()
            .border_color(p.border)
            .when(has_actions, |bar| bar.child(actions))
            .when(!self.preview_expanded, |bar| {
                bar.children(tab.controls.iter().enumerate().map(|(index, control)| {
                    let label = control.field.label;
                    let field = div().w(px(112.)).child(
                        Select::new(&control.state)
                            .small()
                            .w_full()
                            .accessibility_label(label),
                    );
                    div()
                        .id(("option", index))
                        .test_support()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().text_color(p.muted).text_size(ui_px(11.)).child(label))
                        .child(field)
                }))
            })
            .when(tool == Tool::Mermaid, |bar| bar.child(preview_actions))
            .into_any_element();
        Some(bar)
    }

    fn tool_swap_button_builder(
        &self,
        index: usize,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<impl Fn() -> Button + 'static + use<>> {
        let tab = &self.tabs[index];
        let tool = tab.draft.tool;
        let label = tr(match tool {
            Tool::Config => "用结果反向转换",
            Tool::Base64 => "用结果切换编码／解码",
            Tool::Diff => "交换左右文本",
            _ => return None,
        });
        let no_result = tab.full_output.is_none() && tab.output.read(cx).value().is_empty();
        let disabled = tab.busy || (tool != Tool::Diff && no_result);
        let view = cx.entity().downgrade();
        Some(move || {
            let view = view.clone();
            Button::new("tool-action-swap")
                .icon(Icon::new(assets::IconName::ArrowRightLeft))
                .accessibility_label(label)
                .tooltip(label)
                .small()
                .size(SWAP_BUTTON_SIZE)
                .outline()
                .bg(p.panel)
                .disabled(disabled)
                .on_click(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.run_action("swap", window, cx));
                })
        })
    }

    fn tool_clear_button(
        id: &'static str,
        label: &'static str,
        secondary: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let label = tr(label);
        Button::new(id)
            .icon(Icon::new(assets::IconName::Eraser))
            .tooltip(label)
            .accessibility_label(label)
            .small()
            .ghost()
            .on_click(
                cx.listener(move |this, _, window, cx| {
                    this.clear_tool_input(secondary, window, cx)
                }),
            )
    }

    fn tool_transfer_buttons(source: bool, show_labels: bool, cx: &mut Context<Self>) -> Div {
        let (copy_label, save_label, save_action) = if source {
            ("复制源码", "保存源码", "save-source")
        } else {
            ("复制结果", "保存结果", "save")
        };
        div().flex().flex_none().gap_1().children(
            [
                ("tool-copy", "copy", copy_label, assets::IconName::Copy),
                (
                    "tool-save",
                    save_action,
                    save_label,
                    assets::IconName::Download,
                ),
            ]
            .into_iter()
            .map(|(id, action, label, icon)| {
                let label = tr(label);
                Button::new(id)
                    .icon(Icon::new(icon))
                    .accessibility_label(label)
                    .when(show_labels, |button| button.label(label))
                    .when(!show_labels, |button| button.tooltip(label))
                    .small()
                    .ghost()
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.run_action(action, window, cx)),
                    )
            }),
        )
    }

    fn tool_panel_header(
        id: &'static str,
        label: &'static str,
        actions: Option<Div>,
        p: Palette,
    ) -> impl IntoElement + Styled + ParentElement + FluentBuilder + use<> {
        div()
            .id(id)
            .test_support()
            .h(TOOL_PANEL_HEADER_HEIGHT)
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .px_3()
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_ellipsis()
                    .text_size(ui_px(11.))
                    .text_color(p.muted)
                    .child(label),
            )
            .children(actions)
    }

    fn tool_result_header(
        label: &'static str,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + Styled + ParentElement + FluentBuilder + use<> {
        Self::tool_panel_header(
            "tool-result-header",
            label,
            Some(Self::tool_transfer_buttons(false, false, cx)),
            p,
        )
    }

    fn editor_panel(header: impl IntoElement, editor: Editor, p: Palette) -> AnyElement {
        div()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(p.panel)
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(editor.appearance(false).bordered(false).h(relative(1.))),
            )
            .into_any_element()
    }

    fn source_editor(&self, index: usize, secondary: bool, cx: &mut Context<Self>) -> Editor {
        let tab = &self.tabs[index];
        let state = if secondary {
            &tab.secondary
        } else {
            &tab.input
        };
        let editor = Editor::new(state);
        if state.read(cx).presentation().is_readonly() {
            return editor.readonly(true);
        }
        let state = state.clone();
        let view = cx.entity().downgrade();
        let id = tab.draft.id.clone();
        editor.on_paste(move |clipboard, _, cx| {
            let clipboard_bytes: usize = clipboard
                .entries()
                .iter()
                .filter_map(|entry| match entry {
                    ClipboardEntry::String(text) => Some(text.text().len()),
                    _ => None,
                })
                .sum();
            let too_large = clipboard_bytes > EDITOR_MAX_BYTES
                || clipboard.text().is_some_and(|text| {
                    let state = state.read(cx);
                    let mut candidate = state.value().to_string();
                    candidate.replace_range(state.selected_range(), &text);
                    editor_preview(&candidate).len() < candidate.len()
                });
            if too_large {
                let _ = view.update(cx, |this, cx| {
                    if let Some(tab) = this.tabs.iter_mut().find(|tab| tab.draft.id == id) {
                        tab.message = format!(
                            "粘贴后会超出编辑器上限（{} KiB、{} 行、单行 {} KiB），请缩小粘贴范围",
                            EDITOR_MAX_BYTES / 1024,
                            EDITOR_MAX_LINES,
                            EDITOR_MAX_LINE_BYTES / 1024,
                        );
                        tab.error = true;
                        cx.notify();
                    }
                });
            }
            too_large
        })
    }

    fn save_full_source_button(secondary: bool, cx: &mut Context<Self>) -> Button {
        let (id, action, label) = if secondary {
            (
                "tool-save-secondary",
                "save-secondary",
                "保存完整修改后文本",
            )
        } else {
            ("tool-save-source", "save-source", "保存完整输入")
        };
        Button::new(id)
            .icon(Icon::new(assets::IconName::Download))
            .accessibility_label(label)
            .tooltip(label)
            .small()
            .ghost()
            .on_click(cx.listener(move |this, _, window, cx| this.run_action(action, window, cx)))
    }

    fn unified_diff(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let tab = &self.tabs[index];
        let text_preview = tab.diff_uses_text_preview();
        let label = if tab.full_output.is_some() {
            "差异文本（部分预览）"
        } else if text_preview {
            "差异文本"
        } else {
            "差异结果"
        };
        let header = Self::tool_result_header(label, p, cx).children(
            self.tool_swap_button_builder(index, p, cx)
                .map(|button| button()),
        );
        if text_preview {
            return Self::editor_panel(header, Editor::new(&tab.output).readonly(true), p);
        }
        let mut elements = Vec::new();
        if let Some(rows) = tab.details["rows"].as_array() {
            for row in rows {
                let sides: Vec<(&str, Hsla, &str)> = if row["type"] == "equal" {
                    vec![("right", p.muted, " ")]
                } else {
                    let mut parts = vec![];
                    if row.get("left").is_some_and(|v| !v.is_null()) {
                        parts.push(("left", rgb(0xe3949e).into(), "−"));
                    }
                    if row.get("right").is_some_and(|v| !v.is_null()) {
                        parts.push(("right", rgb(0x67bb9c).into(), "+"));
                    }
                    parts
                };
                for (side, color, prefix) in sides {
                    elements.push(
                        div()
                            .flex()
                            .gap_3()
                            .px_3()
                            .py_1()
                            .border_b_1()
                            .border_color(p.border)
                            .child(
                                div().w(px(28.)).text_color(p.muted).child(
                                    row[side]["number"]
                                        .as_u64()
                                        .map(|n| n.to_string())
                                        .unwrap_or_default(),
                                ),
                            )
                            .child(div().w(px(12.)).text_color(color).child(prefix))
                            .child(
                                div()
                                    .flex_1()
                                    .text_color(color)
                                    .child(row[side]["text"].as_str().unwrap_or("").to_string()),
                            )
                            .into_any_element(),
                    );
                }
            }
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id("unified-diff")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .font_family("Cascadia Code")
                    .text_size(ui_px(12.))
                    .children(elements),
            )
            .into_any_element()
    }
    fn remember_tool_sizes(
        &mut self,
        tool: Tool,
        axis: Axis,
        state: &Entity<ResizableState>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let [first, second] = state.read(cx).sizes().as_slice() else {
            return;
        };
        let sizes = Some([first.as_f32(), second.as_f32()]);
        let memory = self.workspace.tool_memory_mut(tool);
        let saved = match axis {
            Axis::Horizontal => &mut memory.editor_sizes,
            Axis::Vertical => &mut memory.diff_sizes,
        };
        if *saved != sizes {
            *saved = sizes;
            self.schedule_save(window, cx);
        }
    }

    pub(in crate::ui) fn editors(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let tab = &self.tabs[index];
        let p = Palette::new(self.workspace.dark);
        let tool = tab.draft.tool;
        if tool == Tool::Diff && tab.draft.option("view") == "unified" {
            return self.unified_diff(index, cx);
        }
        let swap = self.tool_swap_button_builder(index, p, cx);
        let source_tool = matches!(tool, Tool::Markdown | Tool::Mermaid);
        let input_limited = tab.input.read(cx).presentation().is_readonly();
        let secondary_limited = tab.secondary.read(cx).presentation().is_readonly();
        let output_limited = tab.full_output.is_some();
        let clear_label = match tool {
            Tool::Markdown | Tool::Mermaid => "清空源码",
            Tool::Diff => "清空原始文本",
            _ => "清空输入",
        };
        let input_actions = div()
            .flex()
            .flex_none()
            .gap_1()
            .when(source_tool, |bar| {
                bar.child(Self::tool_transfer_buttons(true, false, cx))
            })
            .when(input_limited && !source_tool, |bar| {
                bar.child(Self::save_full_source_button(false, cx))
            })
            .child(Self::tool_clear_button(
                "tool-clear-input",
                clear_label,
                false,
                cx,
            ));
        let mut left = Self::editor_panel(
            Self::tool_panel_header(
                "tool-input-header",
                if input_limited {
                    "输入（部分预览）"
                } else {
                    tr(tool.input_label())
                },
                Some(input_actions),
                p,
            )
            .when(swap.is_some(), |header| header.pr(SWAP_HEADER_INSET)),
            self.source_editor(index, false, cx),
            p,
        );
        let mut right = match tool {
            Tool::Markdown => div()
                .size_full()
                .flex()
                .flex_col()
                .child(Self::tool_panel_header(
                    "markdown-preview-header",
                    "实时预览",
                    Some(
                        div().flex_none().child(
                            Button::new("tool-action-pdf")
                                .icon(Icon::new(assets::IconName::Download))
                                .tooltip(tr("导出 PDF"))
                                .accessibility_label(tr("导出 PDF"))
                                .small()
                                .ghost()
                                .disabled(tab.busy || tab.live.is_some())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.run_action("pdf", window, cx)
                                })),
                        ),
                    ),
                    p,
                ))
                .child(
                    div()
                        .id("markdown-preview")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p_5()
                        .when(output_limited, |preview| {
                            preview
                                .text_color(p.muted)
                                .child(tr("文档预览过大，可导出 PDF"))
                        })
                        .when(!output_limited, |preview| {
                            preview.child(TextView::html(
                                "markdown-document",
                                tab.output.read(cx).value(),
                            ))
                        }),
                )
                .into_any_element(),
            Tool::Mermaid => {
                let mut pane = div().size_full().flex().flex_col().child(
                    div()
                        .h(px(34.))
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .border_b_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .flex_1()
                                .text_size(ui_px(11.))
                                .text_color(p.muted)
                                .child(tr("图表预览")),
                        )
                        .child(Button::new("zoom-out").label("−").small().ghost().on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(i) = this.index() {
                                    this.tabs[i].zoom =
                                        ((this.tabs[i].zoom * 10. - 1.).round() / 10.).max(0.5);
                                }
                                cx.notify();
                            }),
                        ))
                        .child(
                            Button::new("zoom-reset")
                                .label(format!("{:.0}%", tab.zoom * 100.))
                                .small()
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(i) = this.index() {
                                        this.tabs[i].zoom = 1.;
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(Button::new("zoom-in").label("+").small().ghost().on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(i) = this.index() {
                                    this.tabs[i].zoom =
                                        ((this.tabs[i].zoom * 10. + 1.).round() / 10.).min(2.);
                                }
                                cx.notify();
                            }),
                        )),
                );
                pane = pane.child(if let Some(path) = &tab.image {
                    let natural_width = tab.details["width"].as_f64().unwrap_or(640.) as f32;
                    let natural_height = tab.details["height"].as_f64().unwrap_or(480.) as f32;
                    let scale = (920. / natural_width).min(1.) * tab.zoom;
                    let width = natural_width * scale;
                    let height = natural_height * scale;
                    div()
                        .id("diagram-preview")
                        .flex_1()
                        .min_h_0()
                        .overflow_scroll()
                        .p_3()
                        .child(
                            div()
                                .w(px(width))
                                .min_w_full()
                                .min_h_full()
                                .flex()
                                .justify_center()
                                .items_center()
                                .child(
                                    img(Arc::<std::path::Path>::from(path.as_path()))
                                        .w(px(width))
                                        .h(px(height))
                                        .flex_none(),
                                ),
                        )
                        .into_any_element()
                } else {
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(p.muted)
                        .child(tr("输入 Mermaid 源码查看预览"))
                        .into_any_element()
                });
                pane.into_any_element()
            }
            Tool::Diff => Self::editor_panel(
                Self::tool_panel_header(
                    "tool-secondary-header",
                    if secondary_limited {
                        "修改后文本（部分预览）"
                    } else {
                        tr(tool.secondary_label())
                    },
                    Some(
                        div()
                            .flex()
                            .flex_none()
                            .gap_1()
                            .when(secondary_limited, |bar| {
                                bar.child(Self::save_full_source_button(true, cx))
                            })
                            .child(Self::tool_clear_button(
                                "tool-clear-secondary",
                                "清空修改后文本",
                                true,
                                cx,
                            )),
                    ),
                    p,
                )
                .pl(SWAP_HEADER_INSET),
                self.source_editor(index, true, cx),
                p,
            ),
            _ => Self::editor_panel(
                Self::tool_result_header(
                    if output_limited {
                        "处理结果（部分预览）"
                    } else {
                        "处理结果"
                    },
                    p,
                    cx,
                )
                .when(swap.is_some(), |header| header.pl(SWAP_HEADER_INSET)),
                Editor::new(&tab.output).readonly(true),
                p,
            ),
        };
        if tool == Tool::Diff {
            let source = tab.input.clone();
            let target = tab.secondary.clone();
            left = div()
                .id("diff-left-scroll")
                .size_full()
                .child(left)
                .on_scroll(cx.listener(move |_, _, window, cx| {
                    let source = source.clone();
                    let target = target.clone();
                    cx.defer_in(window, move |_, _, cx| {
                        let offset = source.read(cx).scroll_offset();
                        target.update(cx, |state, cx| state.set_scroll_offset(offset, cx));
                    });
                }))
                .into_any_element();
            let source = tab.secondary.clone();
            let target = tab.input.clone();
            right = div()
                .id("diff-right-scroll")
                .size_full()
                .child(right)
                .on_scroll(cx.listener(move |_, _, window, cx| {
                    let source = source.clone();
                    let target = target.clone();
                    cx.defer_in(window, move |_, _, cx| {
                        let offset = source.read(cx).scroll_offset();
                        target.update(cx, |state, cx| state.set_scroll_offset(offset, cx));
                    });
                }))
                .into_any_element();
        }
        if tool == Tool::Mermaid && self.preview_expanded {
            return right;
        }
        let memory = self.workspace.tool_memory(tool);
        let usable = |sizes: &[f32; 2]| sizes.iter().all(|&size| size.is_finite() && size > 0.);
        let editor_sizes = memory.and_then(|memory| memory.editor_sizes).filter(usable);
        let pair = h_resizable(("editors", tool as usize))
            .when_some(swap, |pair, button| {
                let divider = resize_handle_appearance();
                pair.with_handle_appearance(Rc::new(move |handle, window, cx| {
                    Some(
                        div()
                            .relative()
                            .w(px(1.))
                            .h_full()
                            .children(divider(handle, window, cx))
                            .child(
                                div()
                                    .absolute()
                                    .left((px(1.) - SWAP_BUTTON_SIZE) * 0.5)
                                    .top((TOOL_PANEL_HEADER_HEIGHT - SWAP_BUTTON_SIZE) * 0.5)
                                    .size(SWAP_BUTTON_SIZE)
                                    .occlude()
                                    .child(button()),
                            )
                            .into_any_element(),
                    )
                }))
            })
            .on_resize(cx.listener(move |this, state, window, cx| {
                this.remember_tool_sizes(tool, Axis::Horizontal, state, window, cx);
            }))
            .child(
                resizable_panel()
                    .when_some(editor_sizes, |panel, [left, _]| panel.size(px(left)))
                    .child(left),
            )
            .child(
                resizable_panel()
                    .when_some(editor_sizes, |panel, [_, right]| panel.size(px(right)))
                    .child(right),
            );
        if tool == Tool::Diff {
            let diff_sizes = memory.and_then(|memory| memory.diff_sizes).filter(usable);
            v_resizable("diff-result-layout")
                .on_resize(cx.listener(move |this, state, window, cx| {
                    this.remember_tool_sizes(tool, Axis::Vertical, state, window, cx);
                }))
                .child(
                    resizable_panel()
                        .when_some(diff_sizes, |panel, [top, _]| panel.size(px(top)))
                        .child(pair),
                )
                .child(
                    resizable_panel()
                        .size(px(diff_sizes.map_or(180., |[_, bottom]| bottom)))
                        .child(Self::editor_panel(
                            Self::tool_result_header(
                                if output_limited {
                                    "差异文本（部分预览）"
                                } else {
                                    "处理结果 / 差异文本"
                                },
                                p,
                                cx,
                            ),
                            Editor::new(&tab.output).readonly(true),
                            p,
                        )),
                )
                .into_any_element()
        } else {
            pair.into_any_element()
        }
    }
    pub(in crate::ui) fn tool_center(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let mut center = div().size_full().min_w_0().flex().flex_col().bg(p.panel);
        center = center.child(self.tabbar(cx));
        let Some(index) = self.index() else {
            return center
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .items_center()
                        .justify_center()
                        .child(div().text_size(ui_px(22.)).child(tr("开始一个本地任务")))
                        .child(
                            div().text_color(p.muted).child(
                                tr("从左侧选择工具，或按 {key} 搜索")
                                    .replace("{key}", &self.shortcut_label(Shortcut::Search)),
                            ),
                        ),
                )
                .into_any_element();
        };
        let tab = &self.tabs[index];
        center = center.children(self.toolbar(index, cx));
        center = center
            .child(div().flex_1().min_h_0().child(self.editors(index, cx)))
            .child(
                div()
                    .min_h(px(28.))
                    .max_h(px(70.))
                    .id("task-status")
                    .overflow_y_scroll()
                    .flex_none()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(p.border)
                    .text_size(ui_px(11.))
                    .text_color(if tab.error {
                        rgb(0xe58b98).into()
                    } else {
                        p.muted
                    })
                    .child(if tab.message.is_empty() {
                        if tab.draft.tool == Tool::Jwt {
                            "本地解析，不验证签名真实性".to_string()
                        } else {
                            "数据在本地处理".to_string()
                        }
                    } else {
                        tab.message.clone()
                    }),
            );
        center.into_any_element()
    }
}
