use super::*;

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
        for group in ["数据处理", "密码与编码"] {
            list = list.child(
                div()
                    .px_2()
                    .pt_5()
                    .pb_2()
                    .text_size(px(10.))
                    .text_color(p.muted)
                    .child(group),
            );
            for (index, &tool) in TOOLS
                .iter()
                .enumerate()
                .filter(|(_, tool)| tool.group() == group)
            {
                let active = self.workspace.module == Module::Tools
                    && self
                        .index()
                        .is_some_and(|i| self.tabs[i].draft.tool == tool);
                list =
                    list.child(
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
                            .child(div().text_size(px(12.)).child(tool.name()))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_tool(tool, window, cx)
                            })),
                    );
            }
        }
        body.child(list)
            .child(
                div()
                    .p_3()
                    .border_t_1()
                    .border_color(p.border)
                    .text_size(px(10.))
                    .text_color(p.muted)
                    .child("工具草稿自动保存在本机"),
            )
            .into_any_element()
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
        for (index, tab) in self.tabs.iter().enumerate() {
            let same_tool = |other: &&Tab| other.draft.tool == tab.draft.tool;
            let label = if self.tabs.iter().filter(same_tool).count() > 1 {
                format!(
                    "{} · {}",
                    tab.draft.tool.name(),
                    self.tabs[..=index].iter().filter(same_tool).count()
                )
            } else {
                tab.draft.tool.name().to_string()
            };
            let active = self.workspace.module == Module::Tools
                && self.workspace.active_tab.as_ref() == Some(&tab.draft.id);
            let id = tab.draft.id.clone();
            let close_id = id.clone();
            let middle_close_id = id.clone();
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
                    .child(div().text_size(px(11.)).child(label))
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
                                this.close_tab(&close_id, window, cx)
                            })),
                    )
                    .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if event.is_middle_click() {
                            cx.stop_propagation();
                            this.close_tab(&middle_close_id, window, cx);
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.workspace.module = Module::Tools;
                        this.workspace.active_tab = Some(id.clone());
                        this.focus_current(window, cx);
                        this.restore_output(window, cx);
                        this.persist(cx);
                        cx.notify();
                    })),
            );
        }
        tabs.into_any_element()
    }
    fn fields(&self, index: usize, _cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let tab = &self.tabs[index];
        div()
            .id("tool-options")
            .flex()
            .flex_wrap()
            .gap_3()
            .px_3()
            .py_2()
            .bg(p.background)
            .border_b_1()
            .border_color(p.border)
            .max_h(px(158.))
            .overflow_y_scroll()
            .children(
                tab.controls
                    .iter()
                    .enumerate()
                    .map(|(field_index, control)| {
                        let mut field = div()
                            .w(px(if control.field().choices.is_empty() {
                                205.
                            } else {
                                160.
                            }))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_color(p.muted)
                                    .text_size(px(10.))
                                    .child(control.field().label),
                            );
                        field = match control {
                            Control::Text(_, state) => field.child(Input::new(state).small()),
                            Control::Choice(_, state) => field.child(
                                Select::new(state)
                                    .small()
                                    .w_full()
                                    .accessibility_label(control.field().label),
                            ),
                        };
                        field.id(("option", field_index)).into_any_element()
                    }),
            )
            .into_any_element()
    }
    pub(in crate::ui) fn toolbar(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let tab = &self.tabs[index];
        let p = Palette::new(self.workspace.dark);
        let tool = tab.draft.tool;
        let mut bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .flex_none()
            .border_b_1()
            .border_color(p.border);
        for (action_index, &(action, label)) in tool.actions().iter().enumerate() {
            let button = Button::new(("tool-action", action_index))
                .label(if action == "fullscreen" && self.preview_expanded {
                    "退出全屏"
                } else {
                    label
                })
                .small()
                .disabled(
                    tab.busy && action != "disconnect"
                        || matches!(action, "svg" | "png" | "jpeg" | "pdf") && !tab.preview_ready,
                )
                .on_click(
                    cx.listener(move |this, _, window, cx| this.run_action(action, window, cx)),
                );
            bar = bar.child(if action_index == 0 {
                button.primary()
            } else {
                button
            });
        }
        if tab.busy {
            bar = bar.child(Button::new("cancel-job").label("取消").small().on_click(
                cx.listener(|this, _, window, cx| this.run_action("cancel", window, cx)),
            ));
        }
        if tab.controls.iter().any(|c| c.field().secret) {
            bar = bar.child(
                Button::new("reveal-keys")
                    .label(if tab.reveal_secrets {
                        "隐藏密钥"
                    } else {
                        "显示密钥"
                    })
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run_action("reveal-keys", window, cx)
                    })),
            );
        }
        bar = bar.child(div().flex_1());
        for (action_index, (action, label, icon)) in [
            ("import", "导入", assets::IconName::Upload),
            (
                "copy",
                if matches!(tool, Tool::Markdown | Tool::Mermaid) {
                    "复制源码"
                } else {
                    "复制"
                },
                assets::IconName::Copy,
            ),
            (
                if matches!(tool, Tool::Markdown | Tool::Mermaid) {
                    "save-source"
                } else {
                    "save"
                },
                if matches!(tool, Tool::Markdown | Tool::Mermaid) {
                    "保存源码"
                } else {
                    "保存结果"
                },
                assets::IconName::Download,
            ),
            ("clear", "清空", assets::IconName::Eraser),
        ]
        .into_iter()
        .enumerate()
        {
            bar = bar.child(
                Button::new(("common-action", action_index))
                    .label(label)
                    .icon(Icon::new(icon))
                    .small()
                    .ghost()
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.run_action(action, window, cx)),
                    ),
            );
        }
        bar.into_any_element()
    }
    fn editor_panel(
        label: impl Into<SharedString>,
        state: &Entity<EditorState>,
        readonly: bool,
        p: Palette,
    ) -> AnyElement {
        div()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(p.panel)
            .child(
                div()
                    .h(px(32.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px_3()
                    .border_b_1()
                    .border_color(p.border)
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child(label.into()),
            )
            .child(
                div().flex_1().min_h_0().child(
                    Editor::new(state)
                        .readonly(readonly)
                        .appearance(false)
                        .bordered(false)
                        .h(relative(1.)),
                ),
            )
            .into_any_element()
    }
    fn unified_diff(&self, index: usize) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let tab = &self.tabs[index];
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
            .id("unified-diff")
            .size_full()
            .overflow_y_scroll()
            .font_family("Cascadia Code")
            .text_size(px(12.))
            .children(elements)
            .into_any_element()
    }
    pub(in crate::ui) fn editors(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let tab = &self.tabs[index];
        let p = Palette::new(self.workspace.dark);
        let tool = tab.draft.tool;
        if tool == Tool::Diff && tab.draft.option("view") == "unified" {
            return self.unified_diff(index);
        }
        let mut left = Self::editor_panel(tool.input_label(), &tab.input, false, p);
        let mut right = match tool {
            Tool::Markdown => div()
                .size_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(32.))
                        .px_3()
                        .py_1p5()
                        .border_b_1()
                        .border_color(p.border)
                        .text_size(px(11.))
                        .text_color(p.muted)
                        .child("实时预览"),
                )
                .child(
                    div()
                        .id("markdown-preview")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p_5()
                        .child(TextView::html(
                            "markdown-document",
                            tab.output.read(cx).value(),
                        )),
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
                                .text_size(px(11.))
                                .text_color(p.muted)
                                .child("图表预览"),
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
                        .child("输入 Mermaid 源码后点击渲染")
                        .into_any_element()
                });
                pane.into_any_element()
            }
            Tool::Json | Tool::Diff | Tool::Sm2 | Tool::Sm3 | Tool::Sm4 => Self::editor_panel(
                tool.secondary_label(),
                &tab.secondary,
                !tool.secondary_editable(),
                p,
            ),
            _ => Self::editor_panel("处理结果", &tab.output, true, p),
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
        let pair = h_resizable(("editors", index))
            .when(matches!(tool, Tool::Markdown | Tool::Mermaid), |pair| {
                pair.with_handle_appearance(Rc::new(move |handle, _, _| {
                    let engaged = handle.state() != ResizeHandleState::Idle;
                    Some(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .w(px(2.))
                            .ml(px(-0.5))
                            .h_full()
                            .bg(if engaged { p.accent } else { p.divider })
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(4.))
                                    .h(px(if engaged { 48. } else { 32. }))
                                    .ml(px(-1.))
                                    .rounded_full()
                                    .bg(if engaged { p.accent } else { p.muted }),
                            )
                            .into_any_element(),
                    )
                }))
            })
            .child(resizable_panel().child(left))
            .child(resizable_panel().child(right));
        if matches!(tool, Tool::Sm3 | Tool::Diff) {
            v_resizable(("result-layout", index))
                .child(resizable_panel().child(pair))
                .child(resizable_panel().size(px(180.)).child(Self::editor_panel(
                    "处理结果 / 差异文本",
                    &tab.output,
                    true,
                    p,
                )))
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
                        .child(div().text_size(px(22.)).child("开始一个本地任务"))
                        .child(
                            div()
                                .text_color(p.muted)
                                .child("从左侧选择工具，或按 Ctrl K 搜索"),
                        ),
                )
                .into_any_element();
        };
        let tab = &self.tabs[index];
        center = center.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(p.border)
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tab.draft.tool.name()),
                )
                .child(div().flex_1())
                .child(Self::badge(
                    if tab.draft.tool.sensitive() {
                        "仅当前会话"
                    } else {
                        "本地草稿"
                    },
                    p,
                )),
        );
        center = center.child(self.toolbar(index, cx));
        if !tab.controls.is_empty() {
            center = center.child(self.fields(index, cx));
        }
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
                    .text_size(px(11.))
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
