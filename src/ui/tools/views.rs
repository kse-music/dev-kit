use super::diff::DIFF_GUTTER_INSET;
use super::*;
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use gpui_kit::component::resizable::resize_handle_appearance;

const TOOL_PANEL_HEADER_HEIGHT: Pixels = px(32.);
const SWAP_BUTTON_SIZE: Pixels = px(24.);
const SWAP_HEADER_INSET: Pixels = px(20.);

impl ToolView<'_> {
    pub(in crate::ui) fn tool_explorer(&self, cx: &mut Context<Workbench>) -> AnyElement {
        let p = Palette::new(self.dark);
        let body = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.background)
            .border_r_1()
            .border_color(p.border)
            .child(
                div()
                    .id("tools-sidebar-header")
                    .test_support()
                    .role(Role::Heading)
                    .aria_label(tr("工具箱"))
                    .h(WORKSPACE_HEADER_HEIGHT)
                    .flex_none()
                    .flex()
                    .items_center()
                    .px_2()
                    .border_b_1()
                    .border_color(p.border)
                    .child(tr("工具箱")),
            );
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
                        .when(index == 0, |heading| heading.pt_2())
                        .pb_2()
                        .text_size(ui_px(10.))
                        .text_color(p.muted)
                        .child(tr(group)),
                );
            }
            let active = self
                .tools
                .index()
                .is_some_and(|i| self.tools.tabs[i].draft.tool == tool);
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
                    .child(tool_icon(tool).size(px(14.)))
                    .child(div().text_size(ui_px(12.)).child(tr(tool.name())))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_tool(tool, window, cx)),
                    ),
            );
        }
        body.child(list).into_any_element()
    }
    fn tabbar(&self, cx: &mut Context<Workbench>) -> AnyElement {
        let p = Palette::new(self.dark);
        let mut tabs = div()
            .id("workspace-tabs")
            .test_support()
            .flex()
            .flex_none()
            .h(WORKSPACE_HEADER_HEIGHT)
            .overflow_x_scroll()
            .bg(p.background)
            .border_b_1()
            .border_color(p.border);
        let tab_count = self.tools.tabs.len();
        for (index, tab) in self.tools.tabs.iter().enumerate() {
            let same_tool = |other: &&Tab| other.draft.tool == tab.draft.tool;
            let label = if self.tools.tabs.iter().filter(same_tool).count() > 1 {
                format!(
                    "{} · {}",
                    tr(tab.draft.tool.name()),
                    self.tools.tabs[..=index].iter().filter(same_tool).count()
                )
            } else {
                tr(tab.draft.tool.name()).to_string()
            };
            let active = self.tools.active.as_ref() == Some(&tab.draft.id);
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
                    .child(tool_icon(tab.draft.tool).size(px(13.)))
                    .child(div().text_size(ui_px(11.)).child(label))
                    .when(
                        tab.busy && !matches!(tab.draft.tool, Tool::Json | Tool::Mermaid),
                        |el| el.child(div().text_color(p.accent).child("…")),
                    )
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
                        this.tools.active = Some(id.clone());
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
        cx: &mut Context<Workbench>,
    ) -> Option<AnyElement> {
        let tab = &self.tools.tabs[index];
        let p = Palette::new(self.dark);
        let mermaid = tab.draft.tool == Tool::Mermaid;
        let show_cancel =
            tab.busy && !matches!(tab.draft.tool, Tool::Json | Tool::Mermaid | Tool::Diff);
        if !mermaid && !show_cancel && tab.controls.is_empty() {
            return None;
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
            .when(show_cancel, |bar| bar.child(Self::cancel_tool_job(cx)))
            .when(!self.tools.preview_expanded, |bar| {
                bar.children(tab.controls.iter().enumerate().map(|(index, control)| {
                    let label = control.field.label;
                    let field = div().w(px(112.)).child(
                        Select::new(&control.state)
                            .small()
                            .w_full()
                            .accessibility_label(label)
                            .when(mermaid, |select| select.placeholder(tr("请选择模板"))),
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
            .when(mermaid, |bar| {
                bar.child(self.mermaid_toolbar_actions(tab, cx))
            })
            .into_any_element();
        Some(bar)
    }

    fn mermaid_toolbar_actions(&self, tab: &Tab, cx: &mut Context<Workbench>) -> Div {
        let view = cx.entity().downgrade();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .ml_auto()
            .when(self.tools.preview_expanded, |group| {
                group.child(Self::tool_transfer_buttons(true, true, false, cx))
            })
            .child(
                Button::new("tool-action-fullscreen")
                    .label(tr(if self.tools.preview_expanded {
                        "退出全屏"
                    } else {
                        "全屏"
                    }))
                    .small()
                    .disabled(tab.busy)
                    .on_click(
                        cx.listener(|this, _, window, cx| {
                            this.run_action("fullscreen", window, cx)
                        }),
                    ),
            )
            .child(
                Button::new("mermaid-export")
                    .small()
                    .label(tr("导出"))
                    .dropdown_caret(true)
                    .disabled(tab.busy || !tab.preview_ready)
                    .dropdown_menu(move |mut menu, _, _| {
                        for (action, label) in [
                            ("svg", "SVG"),
                            ("png", "PNG"),
                            ("jpeg", "JPG"),
                            ("pdf", "PDF"),
                        ] {
                            let view = view.clone();
                            menu = menu.item(PopupMenuItem::new(label).on_click(
                                move |_, window, cx| {
                                    let _ = view
                                        .update(cx, |this, cx| this.run_action(action, window, cx));
                                },
                            ));
                        }
                        menu
                    }),
            )
    }

    fn cancel_tool_job(cx: &mut Context<Workbench>) -> Button {
        Button::new("cancel-job")
            .label(tr("取消"))
            .small()
            .on_click(cx.listener(|this, _, window, cx| this.run_action("cancel", window, cx)))
    }

    fn tool_swap_button_builder(
        &self,
        index: usize,
        p: Palette,
        cx: &mut Context<Workbench>,
    ) -> Option<impl Fn() -> Button + 'static + use<>> {
        let tab = &self.tools.tabs[index];
        let tool = tab.draft.tool;
        let label = tr(match tool {
            Tool::Json => "用格式化结果替换输入",
            Tool::Config => "用结果反向转换",
            Tool::Base64 => "用结果切换编码／解码",
            Tool::Diff => "交换左右文本",
            _ => return None,
        });
        let disabled =
            (tool != Tool::Json && tab.busy) || (tool != Tool::Diff && !tab.has_output(cx));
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
        cx: &mut Context<Workbench>,
    ) -> Button {
        let label = tr(label);
        Button::new(id)
            .icon(Icon::new(assets::IconName::Eraser))
            .tooltip(label)
            .accessibility_label(label)
            .small()
            .ghost()
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.tools.clear_input(secondary, window, cx) {
                    this.persist(cx);
                    cx.notify();
                }
            }))
    }

    fn tool_transfer_buttons(
        source: bool,
        show_labels: bool,
        disabled: bool,
        cx: &mut Context<Workbench>,
    ) -> Div {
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
                    .disabled(disabled)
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
        tab: &Tab,
        p: Palette,
        cx: &mut Context<Workbench>,
    ) -> impl IntoElement + Styled + ParentElement + FluentBuilder + use<> {
        Self::tool_panel_header(
            "tool-result-header",
            label,
            Some(Self::tool_transfer_buttons(
                false,
                false,
                tab.draft.tool == Tool::Json && !tab.has_output(cx),
                cx,
            )),
            p,
        )
    }

    fn editor_panel(header: impl IntoElement, editor: impl IntoElement, p: Palette) -> AnyElement {
        div()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(p.panel)
            .child(header)
            .child(div().flex_1().min_h_0().child(editor))
            .into_any_element()
    }

    fn source_editor(&self, index: usize, secondary: bool, cx: &mut Context<Workbench>) -> Editor {
        let tab = &self.tools.tabs[index];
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
        let tool = tab.draft.tool;
        editor.on_paste(move |clipboard, window, cx| {
            let clipboard_bytes: usize = clipboard
                .entries()
                .iter()
                .filter_map(|entry| match entry {
                    ClipboardEntry::String(text) => Some(text.text().len()),
                    _ => None,
                })
                .sum();
            let candidate = if clipboard_bytes <= EDITOR_MAX_BYTES {
                clipboard.text().map(|text| {
                    let state = state.read(cx);
                    let selection = state.selected_range();
                    if selection.len() == state.text().len() {
                        return text;
                    }
                    let mut candidate = state.text().to_string();
                    candidate.replace_range(selection, &text);
                    candidate
                })
            } else {
                None
            };
            let too_large = clipboard_bytes > EDITOR_MAX_BYTES
                || candidate
                    .as_ref()
                    .is_some_and(|text| editable_source(text).len() < text.len());
            if too_large {
                let _ = view.update(cx, |this, cx| {
                    if let Some(tab) = this.tools.tabs.iter_mut().find(|tab| tab.draft.id == id) {
                        tab.error = Some(format!(
                            "粘贴后会超出编辑器上限（{} KiB、{} 行、单行 {} KiB），请缩小粘贴范围",
                            EDITOR_MAX_BYTES / 1024,
                            EDITOR_MAX_LINES,
                            EDITOR_MAX_LINE_BYTES / 1024,
                        ));
                        cx.notify();
                    }
                });
            } else if candidate.is_some_and(|text| editor_preview(&text).len() < text.len()) {
                state.update(cx, |state, cx| {
                    update_source_editor_mode(state, tool, true, window, cx);
                });
            }
            too_large
        })
    }

    fn save_full_source_button(secondary: bool, cx: &mut Context<Workbench>) -> Button {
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

    pub(in crate::ui) fn editors(&self, index: usize, cx: &mut Context<Workbench>) -> AnyElement {
        let tab = &self.tools.tabs[index];
        let p = Palette::new(self.dark);
        let tool = tab.draft.tool;
        let render_editor =
            |editor: Editor| editor.appearance(false).bordered(false).h(relative(1.));
        let swap = self.tool_swap_button_builder(index, p, cx);
        let source_tool = matches!(tool, Tool::Markdown | Tool::Mermaid);
        let supports_file_drop = matches!(tool, Tool::Json | Tool::Markdown);
        let input_limited = tab.input.read(cx).presentation().is_readonly();
        let secondary_limited = tab.secondary.read(cx).presentation().is_readonly();
        let output_limited = tab.full_output.is_some();
        let clear_label = match tool {
            Tool::Markdown | Tool::Mermaid => "清空源码",
            Tool::Diff => "清空原始文本",
            _ => "清空输入",
        };
        let input_error = match (&tab.file_error, &tab.error) {
            (Some(file), Some(tool)) => Some(format!("{file}\n\n{tool}")),
            (file, tool) => file.as_ref().or(tool.as_ref()).cloned(),
        };
        let input_actions = div()
            .flex()
            .flex_none()
            .gap_1()
            .when_some(input_error, |bar, error| {
                let label = tr("查看错误详情");
                bar.child(
                    Button::new("tool-error")
                        .small()
                        .ghost()
                        .icon(display::action_icon(assets::IconName::CircleAlert, true))
                        .accessibility_label(label)
                        .tooltip(label)
                        .on_click(move |_, window, cx| {
                            let _ = dialogs::confirm(
                                tr("工具错误"),
                                error.clone(),
                                None,
                                "确定",
                                window,
                                cx,
                            );
                        }),
                )
            })
            .when(source_tool, |bar| {
                bar.child(Self::tool_transfer_buttons(true, false, false, cx))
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
        let left = Self::editor_panel(
            Self::tool_panel_header(
                "tool-input-header",
                if tab.file_load.is_some() {
                    tr("正在读取文件…")
                } else if input_limited {
                    "输入（部分预览）"
                } else if supports_file_drop {
                    if source_tool {
                        tr("源码 · 可拖入文件")
                    } else {
                        tr("输入 · 可拖入文件")
                    }
                } else {
                    tr(tool.input_label())
                },
                Some(input_actions),
                p,
            )
            .when(swap.is_some(), |header| header.pr(SWAP_HEADER_INSET)),
            div()
                .id("tool-primary-editor")
                .test_support()
                .size_full()
                .when(tool == Tool::Diff, |body| body.pr(DIFF_GUTTER_INSET))
                .when(supports_file_drop, |body| {
                    let id = tab.draft.id.clone();
                    body.drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(p.tint))
                        .on_drop(cx.listener(move |this, paths: &ExternalPaths, window, cx| {
                            this.tool_actions().drop_tool_file(&id, paths, window, cx);
                        }))
                })
                .child(render_editor(self.source_editor(index, false, cx))),
            p,
        );
        let right = match tool {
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
                        .id("diagram-preview-header")
                        .test_support()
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
                        .when(tab.busy, |header| header.child(Self::cancel_tool_job(cx)))
                        .child(Button::new("zoom-out").label("−").small().ghost().on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(i) = this.tools.index() {
                                    this.tools.tabs[i].zoom =
                                        ((this.tools.tabs[i].zoom * 10. - 1.).round() / 10.)
                                            .max(0.5);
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
                                    if let Some(i) = this.tools.index() {
                                        this.tools.tabs[i].zoom = 1.;
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(Button::new("zoom-in").label("+").small().ghost().on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(i) = this.tools.index() {
                                    this.tools.tabs[i].zoom =
                                        ((this.tools.tabs[i].zoom * 10. + 1.).round() / 10.)
                                            .min(2.);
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
                        Self::tool_transfer_buttons(false, false, false, cx)
                            .when(tab.busy, |bar| bar.child(Self::cancel_tool_job(cx)))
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
                div()
                    .id("tool-secondary-editor")
                    .test_support()
                    .size_full()
                    .pl(DIFF_GUTTER_INSET)
                    .child(render_editor(self.source_editor(index, true, cx))),
                p,
            ),
            Tool::Jwt => Self::editor_panel(
                Self::tool_result_header("处理结果", tab, p, cx),
                jwt::result_cards(tab, p, cx),
                p,
            ),
            _ => Self::editor_panel(
                Self::tool_result_header(
                    if output_limited {
                        "处理结果（部分预览）"
                    } else {
                        "处理结果"
                    },
                    tab,
                    p,
                    cx,
                )
                .when(swap.is_some(), |header| header.pl(SWAP_HEADER_INSET)),
                render_editor(Editor::new(&tab.output).readonly(true)),
                p,
            ),
        };
        if tool == Tool::Mermaid && self.tools.preview_expanded {
            return right;
        }
        let memory = self.memory.get(&tool);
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
                this.remember_tool_sizes(tool, state, window, cx);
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
        div()
            .relative()
            .size_full()
            .child(pair)
            .when(
                tool == Tool::Diff && !tab.diff_hunks.is_empty(),
                |editors| editors.child(tab.diff_overlay(p, self.dark)),
            )
            .into_any_element()
    }
    pub(in crate::ui) fn tool_center(&self, cx: &mut Context<Workbench>) -> AnyElement {
        let Some(index) = self.tools.index() else {
            return self.tool_start(cx);
        };
        div()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(Palette::new(self.dark).panel)
            .child(self.tabbar(cx))
            .children(self.toolbar(index, cx))
            .child(div().flex_1().min_h_0().child(self.editors(index, cx)))
            .into_any_element()
    }
}

impl Workbench {
    fn remember_tool_sizes(
        &mut self,
        tool: Tool,
        state: &Entity<ResizableState>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let [first, second] = state.read(cx).sizes().as_slice() else {
            return;
        };
        let sizes = Some([first.as_f32(), second.as_f32()]);
        let memory = self.workspace.tool_memory_mut(tool);
        let saved = &mut memory.editor_sizes;
        if *saved != sizes {
            *saved = sizes;
            self.schedule_save(window, cx);
        }
    }
}
