use super::*;

fn history_row_state(enabled: bool, p: Palette) -> Div {
    div()
        .w(px(28.))
        .flex()
        .justify_center()
        .text_color(if enabled { p.accent } else { p.muted })
        .child(
            Icon::new(if enabled {
                assets::IconName::SquareCheck
            } else {
                assets::IconName::Square
            })
            .size(px(14.)),
        )
}
fn history_field_value(value: &str, encoded: bool, p: Palette) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(Label::new(value.to_owned()).flex_1().min_w_0())
        .when(encoded, |field| {
            field.child(hint("%", p).px_1().rounded_sm().bg(p.tint))
        })
}
fn history_field_rows(kind: &str, fields: &[ApiField], p: Palette) -> AnyElement {
    let list = request_section_list(format!("api-row-scroll-{kind}"));
    history_field_list(list, kind, fields, p)
}
fn history_field_list(
    list: impl ParentElement + IntoElement,
    kind: &str,
    fields: &[ApiField],
    p: Palette,
) -> AnyElement {
    if fields.is_empty() {
        let empty = match kind {
            "query" => "暂无查询参数",
            "headers" => "暂无请求头",
            _ => "暂无表单字段",
        };
        return list.child(hint(empty, p).px_2().py_3()).into_any_element();
    }
    list.child(request_field_heading(false, p))
        .children(fields.iter().enumerate().map(|(i, field)| {
            div()
                .id((SharedString::from(format!("api-history-field-{kind}")), i))
                .test_support()
                .flex_none()
                .py_2()
                .border_b_1()
                .border_color(p.border)
                .when(!field.enabled, |row| row.text_color(p.muted))
                .child(request_field_columns(
                    false,
                    history_row_state(field.enabled, p),
                    history_field_value(&field.name, kind == "query" && field.name_encoded, p),
                    history_field_value(&field.value, kind == "query" && field.value_encoded, p),
                    div(),
                ))
                .when(field.file, |row| {
                    row.child(
                        div()
                            .pl(px(44.))
                            .py_1()
                            .flex()
                            .flex_wrap()
                            .gap_3()
                            .children(
                                [
                                    (
                                        "上传文件",
                                        field.path.as_ref().map(|path| path.display().to_string()),
                                    ),
                                    ("发送文件名", Some(field.filename.clone())),
                                    ("媒体类型", Some(field.content_type.clone())),
                                ]
                                .into_iter()
                                .filter_map(|(label, value)| {
                                    let value = value.filter(|value| !value.is_empty())?;
                                    Some(hint(&format!("{} · {value}", tr(label)), p))
                                }),
                            ),
                    )
                })
        }))
        .into_any_element()
}
fn history_assertions(entry: &api::History, p: Palette) -> AnyElement {
    let list = request_section_list("api-assertions-scroll");
    if entry.request.assertions.is_empty() {
        return list
            .child(hint("暂无断言", p).px_2().py_3())
            .into_any_element();
    }
    let mut verdicts = entry.output.verdicts.iter();
    list.child(assertion_heading(p))
        .children(
            entry
                .request
                .assertions
                .iter()
                .enumerate()
                .map(|(i, assertion)| {
                    div()
                        .id(("api-history-assertion", i))
                        .test_support()
                        .flex_none()
                        .py_2()
                        .border_b_1()
                        .border_color(p.border)
                        .when(!assertion.enabled, |row| row.text_color(p.muted))
                        .child(assertion_columns(
                            history_row_state(assertion.enabled, p),
                            [
                                tr(assertion.target.label()),
                                tr(assertion.operator.label()),
                                &assertion.selector,
                                &assertion.expected,
                            ]
                            .map(|value| Label::new(value.to_owned()).into_any_element()),
                            div(),
                        ))
                        .when_some(
                            assertion.enabled.then(|| verdicts.next()).flatten(),
                            |row, verdict| row.child(assertion_result(verdict, p).py_1()),
                        )
                }),
        )
        .into_any_element()
}
impl Workbench {
    pub(super) fn api_history_detail_view(
        &self,
        detail: &HistoryDetail,
        entry: &api::History,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let save_id = entry.id.clone();
        let save_as = api_action_button("api-history-save-as", "另存为", assets::IconName::Save)
            .w(px(112.))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.api_resource_form(
                    ResourceOperation::SaveHistoryAs(save_id.clone()),
                    window,
                    cx,
                );
            }));
        let badge = div()
            .id("api-history-badge")
            .test_support()
            .text_center()
            .w(px(112.))
            .flex_none()
            .child(
                div()
                    .rounded_md()
                    .bg(p.tint)
                    .py_1()
                    .text_color(p.accent)
                    .child(tr("历史请求")),
            );
        let content = self.api_history_request_pane(detail, entry, p, cx);
        div()
            .id("api-history-detail")
            .test_support()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(request_name_row(
                api_input(&detail.name)
                    .id("api-history-request-name")
                    .aria_label(tr("请求名称"))
                    .readonly(true)
                    .h_8(),
                save_as,
            ))
            .child(request_address_row(
                api_input(&detail.method)
                    .aria_label(tr("方法"))
                    .readonly(true)
                    .h_8(),
                api_input(&detail.address)
                    .id("api-history-address")
                    .aria_label(tr("请求地址"))
                    .readonly(true)
                    .h_8(),
                badge,
            ))
            .child(self.api_request_sections(detail.section, cx))
            .child(self.api_request_panels(content, Some(entry), cx))
            .into_any_element()
    }
    fn api_history_request_pane(
        &self,
        detail: &HistoryDetail,
        entry: &api::History,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let request = &entry.request;
        let (title, action, content) = match detail.section {
            "Params" => {
                let path_rows: Vec<_> = request
                    .path_params
                    .iter()
                    .filter(|field| request.uses_path_parameter(&field.name))
                    .map(|field| {
                        path_parameter_row(
                            &field.name,
                            Label::new(field.value.clone()).masked(field.sensitive()),
                            p,
                        )
                    })
                    .collect();
                let count = path_rows.len();
                let mut list = request_section_list("api-row-scroll-query");
                if count > 0 {
                    list = list.child(path_parameter_section(path_rows, p));
                }
                (
                    format!(
                        "{} · {}",
                        tr(if count == 0 { "查询参数" } else { "参数" }),
                        count + request.query.len()
                    ),
                    div().into_any_element(),
                    history_field_list(list, "query", &request.query, p),
                )
            }
            "Headers" => {
                let raw = detail.show_raw_headers;
                let action = api_button("api-toggle-raw-headers")
                    .min_w(px(84.))
                    .label(tr(if raw { "切换表格" } else { "切换 Raw" }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(detail) = &mut this.api.history_detail {
                            detail.show_raw_headers = !detail.show_raw_headers;
                            cx.notify();
                        }
                    }));
                let (title, content) = if raw {
                    (
                        tr("请求头 · Raw").into(),
                        request_text_editor(
                            "api-raw-headers-editor",
                            Editor::new(&detail.raw_headers).readonly(true),
                            p,
                        )
                        .into_any_element(),
                    )
                } else {
                    (
                        format!("{} · {}", tr("请求头"), request.headers.len()),
                        history_field_rows("headers", &request.headers, p),
                    )
                };
                (title, action.into_any_element(), content)
            }
            "Body" => {
                let body = &request.body;
                let content = match body.kind {
                    BodyKind::None => request_section_list("api-empty-body")
                        .child(hint("此请求没有正文", p).px_2().py_3())
                        .into_any_element(),
                    BodyKind::Urlencoded | BodyKind::Multipart => {
                        history_field_rows("form", &body.fields, p)
                    }
                    BodyKind::Binary if body.binary.is_none() => {
                        request_section_list("api-binary-body")
                            .child(div().px_2().py_3().child(match &body.path {
                                Some(path) => path.display().to_string(),
                                None => tr("未选择文件").into(),
                            }))
                            .into_any_element()
                    }
                    _ => request_text_editor(
                        "api-body-editor",
                        Editor::new(&detail.body).readonly(true),
                        p,
                    )
                    .into_any_element(),
                };
                (
                    format!("{} · {}", tr("正文类型"), tr(body.kind.label())),
                    div().into_any_element(),
                    content,
                )
            }
            _ => (
                format!("{} · {}", tr("断言规则"), request.assertions.len()),
                div().into_any_element(),
                history_assertions(entry, p),
            ),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(request_section_toolbar(section_title(&title, p), action, p))
            .child(content)
            .into_any_element()
    }
    pub(super) fn api_history_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let history = &self.api.history_list;
        let view = cx.entity().downgrade();
        let mut body = div()
            .id("api-history")
            .test_support()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .px_3()
                    .pb_2()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(ui_px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("请求历史")),
                    )
                    .child(
                        api_button("api-history-dates")
                            .label(tr("日期"))
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.api_open_history_dates(window, cx)
                            })),
                    )
                    .child(
                        api_button("api-history-more")
                            .icon(Icon::new(assets::IconName::EllipsisVertical))
                            .accessibility_label(tr("历史操作"))
                            .tooltip(tr("历史操作"))
                            .small()
                            .ghost()
                            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                                menu.item(icon_menu_item(
                                    &view,
                                    "清空历史",
                                    assets::IconName::Trash,
                                    |this, window, cx| {
                                        this.api_resource_action(
                                            ResourceAction::ClearHistory,
                                            String::new(),
                                            window,
                                            cx,
                                        );
                                    },
                                ))
                            }),
                    ),
            )
            .when_some(history.dates.as_ref(), |body, dates| {
                body.child(
                    div()
                        .px_3()
                        .pb_2()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(hint("开始日期", p))
                        .child(
                            div()
                                .id("api-history-start-date")
                                .test_support()
                                .child(Input::new(&dates.start)),
                        )
                        .child(hint("结束日期", p))
                        .child(
                            div()
                                .id("api-history-end-date")
                                .test_support()
                                .child(Input::new(&dates.end)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_1()
                                .child(
                                    api_button("api-history-apply-dates")
                                        .small()
                                        .label(tr("应用日期"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.api_apply_history_dates(true, window, cx)
                                        })),
                                )
                                .child(
                                    api_button("api-history-reset-dates")
                                        .small()
                                        .ghost()
                                        .label(tr("清除筛选"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.api_apply_history_dates(false, window, cx)
                                        })),
                                ),
                        )
                        .when_some(dates.error.as_ref(), |panel, error| {
                            panel.child(hint(error, p))
                        })
                        .when(dates.applied.is_some(), |panel| {
                            panel.child(
                                api_button("api-history-delete-range")
                                    .small()
                                    .ghost()
                                    .label(tr("删除所选日期历史"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.api_resource_action(
                                            ResourceAction::ClearHistoryRange,
                                            String::new(),
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                        }),
                )
            });
        let mut list = div()
            .id("api-history-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&history.scroll)
            .px_2();
        let mut group = String::new();
        for (i, entry) in history.data.entries.iter().enumerate() {
            let address = &entry.address;
            let (origin, path) = url::Url::parse(address)
                .map(|url| {
                    let mut path = url.path().to_string();
                    if let Some(query) = url.query() {
                        path.push('?');
                        path.push_str(query);
                    }
                    (url.origin().ascii_serialization(), path)
                })
                .unwrap_or_else(|_| ("其他请求".into(), address.to_string()));
            if origin != group {
                list = list.child(
                    div()
                        .mt_3()
                        .mb_1()
                        .px_2()
                        .pb_2()
                        .border_b_1()
                        .border_color(p.border)
                        .text_size(ui_px(10.))
                        .text_color(p.muted)
                        .text_ellipsis()
                        .child(origin.clone()),
                );
                group = origin;
            }
            let open = entry.id.clone();
            let original = entry.request_id.clone();
            let history_id = entry.id.clone();
            let view = cx.entity().downgrade();
            let color: Hsla = match entry.status {
                Some(200..=399) => rgb(if self.workspace.dark {
                    0x78d9b0
                } else {
                    0x16835c
                })
                .into(),
                Some(_) => rgb(if self.workspace.dark {
                    0xef96a3
                } else {
                    0xc3455b
                })
                .into(),
                None => rgb(if self.workspace.dark {
                    0xe8c078
                } else {
                    0x986817
                })
                .into(),
            };
            let status = entry
                .status
                .map(|code| {
                    format!(
                        "{} {}",
                        code,
                        reqwest::StatusCode::from_u16(code)
                            .ok()
                            .and_then(|s| s.canonical_reason())
                            .unwrap_or_default()
                    )
                })
                .unwrap_or_else(|| "未收到响应".into());
            let duration = if entry.duration_ms >= 1000 {
                format!("{:.2} s", entry.duration_ms as f64 / 1000.)
            } else {
                format!("{} ms", entry.duration_ms)
            };
            list = list.child(
                div()
                    .id(("api-history-row", i))
                    .test_support()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .rounded_md()
                    .bg(if self.api.selected_history.as_ref() == Some(&entry.id) {
                        p.tint
                    } else {
                        p.background
                    })
                    .hover(move |s| s.bg(p.soft))
                    .child(
                        div()
                            .id(("api-history-open", i))
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .py_3()
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap_2()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.api_load_history_entry(&open, false, window, cx)
                            }))
                            .child(method_badge(&entry.method, p, self.workspace.dark))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(ui_px(12.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_ellipsis()
                                            .child(path),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .text_size(ui_px(10.))
                                                    .text_color(color)
                                                    .child(status),
                                            )
                                            .child(
                                                div()
                                                    .text_size(ui_px(10.))
                                                    .text_color(p.muted)
                                                    .child(duration),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(ui_px(9.))
                                            .text_color(p.muted)
                                            .child(history_timestamp(&entry.timestamp)),
                                    ),
                            ),
                    )
                    .child(
                        api_button(("api-history-more", i))
                            .icon(Icon::new(assets::IconName::EllipsisVertical))
                            .accessibility_label(format!("{}的历史操作", entry.name))
                            .small()
                            .ghost()
                            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                                let open = history_id.clone();
                                let original = original.clone();
                                let restore = history_id.clone();
                                let remove = history_id.clone();
                                menu.item(icon_menu_item(
                                    &view,
                                    "打开原请求",
                                    assets::IconName::ArrowUpRight,
                                    move |this, window, cx| {
                                        this.api_open_request(&original, Some(&open), window, cx);
                                    },
                                ))
                                .item(icon_menu_item(
                                    &view,
                                    "恢复为新请求",
                                    assets::IconName::RotateCcw,
                                    move |this, window, cx| {
                                        this.api_load_history_entry(&restore, true, window, cx);
                                    },
                                ))
                                .item(icon_menu_item(
                                    &view,
                                    "删除记录",
                                    assets::IconName::Trash,
                                    move |this, window, cx| {
                                        this.api_resource_action(
                                            ResourceAction::DeleteHistory,
                                            remove.clone(),
                                            window,
                                            cx,
                                        );
                                    },
                                ))
                            }),
                    ),
            );
        }
        if history.data.entries.is_empty() {
            let message = if history.loading() {
                tr("正在读取执行历史…").to_owned()
            } else if let Some(error) = &history.error {
                error.clone()
            } else if self.api.search.read(cx).value().is_empty() {
                tr("暂无请求历史").to_owned()
            } else {
                tr("没有匹配的历史记录").to_owned()
            };
            list = list.child(
                div()
                    .p_4()
                    .text_size(ui_px(12.))
                    .text_color(p.muted)
                    .child(message),
            );
        }
        body = body.child(list);
        if history.page > 0 || history.data.has_next {
            let page = history.page;
            body = body.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .px_2()
                    .py_1()
                    .border_t_1()
                    .border_color(p.border)
                    .child(
                        api_button("api-history-prev")
                            .label(tr("上一页"))
                            .xsmall()
                            .ghost()
                            .disabled(page == 0 || history.loading())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.api_history_page(page.saturating_sub(1), window, cx)
                            })),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(p.muted)
                            .child((page + 1).to_string()),
                    )
                    .child(
                        api_button("api-history-next")
                            .label(tr("下一页"))
                            .xsmall()
                            .ghost()
                            .disabled(!history.data.has_next || history.loading())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.api_history_page(page + 1, window, cx)
                            })),
                    ),
            );
        }
        body.into_any_element()
    }
}
