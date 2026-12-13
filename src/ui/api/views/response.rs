use super::*;

impl ApiView<'_> {
    pub(super) fn api_response_view(
        &self,
        history: Option<&api::History>,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let p = Palette::new(self.dark);
        let response = match history {
            Some(entry) => entry.output.response.as_ref(),
            None => self
                .api
                .saved
                .active_request
                .as_ref()
                .and_then(|id| self.api.outputs.responses.get(id)),
        };
        let batch = history.is_none() && self.api.execution.batch_run;
        let response_view = self.api.displayed_response().visible_view(response, batch);
        let preview = response.and_then(PreviewKind::detect);
        let root = div()
            .id("api-response-panel")
            .test_support()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(p.border);
        let mut views = div()
            .id("api-response-views")
            .test_support()
            .flex()
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .items_center()
            .gap_1();
        for (key, label, visible) in [
            ("pretty", "Pretty", true),
            ("raw", "Raw", true),
            ("preview", "Preview", preview.is_some()),
            ("results", "运行结果", batch),
        ] {
            if !visible {
                continue;
            }
            views = views.child(
                api_button(SharedString::from(format!("api-response-view-{key}")))
                    .label(label)
                    .small()
                    .ghost()
                    .rounded_none()
                    .h(px(30.))
                    .border_b_2()
                    .border_color(if response_view == key {
                        p.accent
                    } else {
                        p.panel
                    })
                    .text_color(if response_view == key {
                        p.accent
                    } else {
                        p.muted
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.api_actions().select_response_view(key, window, cx);
                    })),
            );
        }
        let mut bar = div()
            .id("api-response-summary")
            .test_support()
            .px_4()
            .py_1()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .text_size(ui_px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("响应")),
            );
        if let Some(status) = response
            .map(|r| r.status)
            .or(history.and_then(|entry| entry.status))
        {
            let status_text = response.map(|r| r.status_text.as_str()).unwrap_or_default();
            let color = if (200..400).contains(&status) {
                rgb(if self.dark { 0x78d9b0 } else { 0x16835c })
            } else {
                rgb(if self.dark { 0xef96a3 } else { 0xc3455b })
            };
            bar = bar.child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(Hsla::from(color).opacity(0.1))
                    .text_color(color)
                    .text_size(ui_px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .flex_none()
                    .child(format!("{status} {status_text}").trim_end().to_owned()),
            );
        } else if history.is_some() {
            bar = bar.child(hint("未收到响应", p).flex_none());
        }
        if let Some(r) = response {
            bar = bar
                .child(hint(&format!("{} ms · {} B", r.duration_ms, r.body.len()), p).flex_none());
        } else if let Some(entry) = history {
            bar = bar.child(hint(&format!("{} ms", entry.duration_ms), p).flex_none());
        }
        if let Some(entry) = history {
            bar = bar
                .child(hint(&entry.outcome, p).flex_none())
                .child(hint(&history_timestamp(&entry.timestamp), p).flex_none());
            if let Some(r) =
                response.filter(|r| !r.url.is_empty() && r.url != request_address(&entry.request))
            {
                bar = bar.child(hint(&r.url, p).min_w_0().text_ellipsis());
            }
        }
        let view = cx.entity().downgrade();
        let disabled = response.is_none();
        let actions = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .child(
                api_button("api-response-copy")
                    .icon(Icon::new(assets::IconName::Copy))
                    .w(px(28.))
                    .accessibility_label(tr("复制正文"))
                    .tooltip(tr("复制正文"))
                    .ghost()
                    .disabled(disabled)
                    .on_click(
                        cx.listener(|this, _, _, cx| this.api_actions().copy_response_body(cx)),
                    ),
            )
            .child(
                api_button("api-response-download")
                    .icon(Icon::new(assets::IconName::Download))
                    .w(px(28.))
                    .accessibility_label(tr("下载"))
                    .tooltip(tr("下载"))
                    .ghost()
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let history = this.api.history.detail.is_some();
                        let id = if history {
                            &this.api.history.selected
                        } else {
                            &this.api.saved.active_request
                        };
                        if let Some(id) = id.clone() {
                            this.api_actions().resource_action(
                                ResourceAction::DownloadResponse { history },
                                id,
                                window,
                                cx,
                            );
                        }
                    })),
            )
            .when(history.is_none(), |actions| {
                actions.child(
                    api_button("api-response-to-body")
                        .icon(Icon::new(assets::IconName::FileInput))
                        .w(px(28.))
                        .accessibility_label(tr("转请求体"))
                        .tooltip(tr("转请求体"))
                        .ghost()
                        .disabled(disabled)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(id) = this.api.saved.active_request.clone() {
                                this.api_actions().resource_action(
                                    ResourceAction::ResponseToBody,
                                    id,
                                    window,
                                    cx,
                                );
                            }
                        })),
                )
            })
            .child(
                api_button("api-response-more")
                    .accessibility_label(tr("响应操作"))
                    .icon(Icon::new(assets::IconName::EllipsisVertical))
                    .tooltip(tr("响应操作"))
                    .ghost()
                    .disabled(disabled)
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                        menu.check_side(gpui_kit::component::Side::Right).item(
                            icon_menu_item(
                                &view,
                                "查看 Hex",
                                assets::IconName::Binary,
                                |this, window, cx| {
                                    this.api_actions().select_response_view("hex", window, cx);
                                },
                            )
                            .checked(response_view == "hex"),
                        )
                    }),
            );
        let body = div()
            .id("api-response-body-panel")
            .test_support()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .px_2()
                    .h(px(32.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_b_1()
                    .border_color(p.border)
                    .child(div().flex_none().child(section_title(tr("正文"), p)))
                    .child(views)
                    .child(actions),
            )
            .child(self.api_response_body_content(response, response_view, preview, history, cx));
        root.child(bar)
            .child(
                div().flex_1().min_h_0().min_w_0().child(
                    h_resizable("api-response-split")
                        .on_resize(remember_api_split(
                            |api| &mut api.response_headers_width,
                            cx,
                        ))
                        .child(
                            resizable_panel()
                                .flex_grow_0()
                                .flex_basis(px(self
                                    .api
                                    .saved
                                    .response_headers_width
                                    .unwrap_or(496.)))
                                .size_range(px(200.)..Pixels::MAX)
                                .overflow_hidden()
                                .child(self.api_response_headers_view(
                                    response,
                                    history.is_some(),
                                    cx,
                                )),
                        )
                        .child(
                            resizable_panel()
                                .flex_1()
                                .size_range(px(250.)..Pixels::MAX)
                                .overflow_hidden()
                                .child(body),
                        ),
                ),
            )
            .into_any_element()
    }

    fn api_response_body_content(
        &self,
        response: Option<&api::Response>,
        response_view: &str,
        preview: Option<PreviewKind>,
        history: Option<&api::History>,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let p = Palette::new(self.dark);
        if response.is_none() && response_view != "results" {
            let message = if let Some(entry) = history {
                entry.output.error.as_deref().unwrap_or(tr("未收到响应"))
            } else {
                self.api
                    .saved
                    .active_request
                    .as_ref()
                    .and_then(|id| self.api.outputs.request_errors.get(id))
                    .map(String::as_str)
                    .unwrap_or(
                        if self.api.execution.busy
                            || self.api.outputs.batch_response_load.is_some()
                            || self.api.outputs.saved_output_load.is_some()
                        {
                            "正在等待本次响应…"
                        } else {
                            "等待发送请求"
                        },
                    )
            };
            return div()
                .id("api-response-empty")
                .test_support()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_4()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .text_color(p.muted)
                .child(Icon::new(assets::IconName::Inbox).size(px(24.)))
                .child(
                    Label::new(message.to_owned())
                        .text_size(ui_px(12.))
                        .text_color(p.muted),
                )
                .when(
                    history.is_none() && !self.api.execution.busy && message == "等待发送请求",
                    |el| {
                        el.child(
                            div().text_size(ui_px(10.)).child(
                                tr("点击发送或按 {key}，在这里查看响应").replace(
                                    "{key}",
                                    &shortcuts::label(self.shortcuts, Shortcut::Run),
                                ),
                            ),
                        )
                    },
                )
                .into_any_element();
        }
        if response_view == "results" {
            let mut list = panel()
                .id("api-run-results")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll();
            for (i, step) in self.api.execution.steps.iter().enumerate() {
                let id = step.request.id.clone();
                list = list.child(
                    api_button(("api-step-open", i))
                        .label(format!(
                            "{} · {} · {}",
                            if step.passed() { "通过" } else { "失败" },
                            step.request.name,
                            step.error.clone().unwrap_or_else(|| format!(
                                "HTTP {}",
                                step.response.as_ref().map(|r| r.status).unwrap_or(0)
                            ))
                        ))
                        .small()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.api_open_request(&id, None, window, cx)
                        })),
                );
                for verdict in &step.verdicts {
                    list = list.child(div().text_size(ui_px(11.)).child(format!(
                        "{} · 实际 {} · 预期 {} · {}",
                        if verdict.passed { "✓" } else { "×" },
                        api::assertions::display(&verdict.actual),
                        verdict.expected,
                        verdict.message
                    )));
                }
            }
            for name in self
                .api
                .execution
                .batch_names
                .iter()
                .skip(self.api.execution.steps.len())
            {
                let status = match self.api.execution.batch_end {
                    BatchEnd::Running => "等待结果",
                    BatchEnd::Stopped => "遇到失败，未运行",
                    BatchEnd::Cancelled => "已取消，未收到结果",
                    BatchEnd::Failed => "执行中断，未收到结果",
                    BatchEnd::Completed => continue,
                };
                list = list.child(
                    div()
                        .text_size(ui_px(11.))
                        .child(format!("{} · {name}", tr(status))),
                );
            }
            return list.into_any_element();
        }
        if response_view == "preview" {
            if self.api.displayed_response().limited {
                return div()
                    .p_3()
                    .child(tr("响应过大，请下载完整正文。"))
                    .into_any_element();
            }
            if let Some(path) = &self.api.displayed_response().image {
                return div()
                    .id("api-image-preview")
                    .test_support()
                    .flex_1()
                    .overflow_y_scroll()
                    .child(img(path.clone()).w_full())
                    .into_any_element();
            }
            if let Some(r) = response {
                if preview == Some(PreviewKind::Html) {
                    match api::preview::html(r) {
                        Ok(preview) => {
                            let weak = cx.entity().downgrade();
                            let mut body = panel()
                                .id("api-html-preview")
                                .test_support()
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .child(
                                    TextView::html("api-safe-html", preview.html).on_link_click(
                                        move |url, _, window, cx| {
                                            let _ = weak.update(cx, |this, cx| {
                                                if this.api.history.detail.is_none() {
                                                    this.api_follow_link(url.as_ref(), window, cx);
                                                }
                                            });
                                        },
                                    ),
                                );
                            for (i, form) in preview
                                .forms
                                .into_iter()
                                .enumerate()
                                .filter(|_| history.is_none())
                            {
                                let request = form.request;
                                body = body.child(
                                    api_button(("api-html-form", i))
                                        .justify_start()
                                        .label(format!("{} → 编辑请求", form.label))
                                        .small()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let mut r = request.clone();
                                            r.parent = this.api.request_parent();
                                            if r.parent.is_none() {
                                                this.api_actions().resource_form(
                                                    ResourceOperation::Create(
                                                        ContainerKind::Project,
                                                    ),
                                                    window,
                                                    cx,
                                                );
                                                return;
                                            }
                                            this.api_create_request(r, None, window, cx);
                                        })),
                                )
                            }
                            return body.into_any_element();
                        }
                        Err(error) => {
                            return div()
                                .p_3()
                                .child(format!("HTML 预览失败：{error:#}"))
                                .into_any_element();
                        }
                    }
                }
            }
            return div()
                .p_3()
                .child(tr("图片预览不可用，可用正文栏的下载按钮保存原始响应。"))
                .into_any_element();
        }
        let mut content = div()
            .id("api-response-content")
            .test_support()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .when(self.api.displayed_response().limited, |content| {
                content.child(hint("仅预览正文开头，可下载完整响应。", p).px_2().py_1())
            })
            .child(
                Editor::new(&self.api.displayed_response().body)
                    .readonly(true)
                    .size_full(),
            );
        if history.is_none() && response_view == "pretty" {
            if let Some(r) = response.filter(|_| !self.api.displayed_response().limited) {
                let text = r.text_prefix(HEX_PREVIEW_BYTES);
                let matcher = regex::Regex::new(r#"https?://[^\s\"<>]+"#).unwrap();
                let mut links = div().flex().flex_wrap().gap_1();
                for (i, m) in matcher.find_iter(&text).take(30).enumerate() {
                    let url = m.as_str().trim_end_matches([',', ')']).to_string();
                    let target = url.clone();
                    links = links.child(
                        api_button(("api-body-link", i))
                            .label(url)
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.api_follow_link(&target, window, cx)
                            })),
                    );
                }
                content = content.child(links);
            }
        }
        content.into_any_element()
    }
    fn api_response_headers_view(
        &self,
        response: Option<&api::Response>,
        history: bool,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let p = Palette::new(self.dark);
        let display = self.api.displayed_response();
        let mut bar = div()
            .px_2()
            .h(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .border_b_1()
            .border_color(p.border);
        for (id, label, sent) in [
            ("api-response-view-headers", "响应头", false),
            ("api-response-view-sent", "发送头", true),
        ] {
            bar = bar.child(
                api_button(id)
                    .label(label)
                    .ghost()
                    .selected(display.show_sent_headers == sent)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.api.displayed_response_mut().show_sent_headers = sent;
                        cx.notify();
                    })),
            );
        }
        let raw = display.headers_raw;
        if !display.show_sent_headers {
            let view = cx.weak_entity();
            bar = bar.child(div().flex_1()).child(
                api_button("api-response-headers-format")
                    .label(if raw { "Raw" } else { "Pretty" })
                    .min_w(px(72.))
                    .dropdown_caret(true)
                    .ghost()
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                        [("Pretty", false), ("Raw", true)].into_iter().fold(
                            menu,
                            |menu, (label, mode)| {
                                menu.item(
                                    menu_item(&view, label, move |this, _, cx| {
                                        this.api.displayed_response_mut().headers_raw = mode;
                                        cx.notify();
                                    })
                                    .checked(raw == mode),
                                )
                            },
                        )
                    }),
            );
        }
        let root = div()
            .id("api-response-headers-panel")
            .test_support()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(bar);
        let content = if display.show_sent_headers && history {
            response_header_rows(
                "api-history-sent-headers",
                response.into_iter().flat_map(|response| {
                    response
                        .sent_headers
                        .iter()
                        .filter(|field| field.enabled)
                        .map(|field| (field.name.as_str(), field.value.as_str()))
                }),
                p,
            )
            .into_any_element()
        } else if display.show_sent_headers {
            let mut sent = panel()
                .id("api-sent-headers")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll();
            if let Some(response) = response {
                for (i, field) in response.sent_headers.iter().cloned().enumerate() {
                    let disabled = matches!(field.name.as_str(), "host" | "content-length");
                    sent = sent.child(
                        api_list_button(
                            ("api-sent-reuse", i),
                            format!("{}: {}", field.name, field.value),
                        )
                        .small()
                        .ghost()
                        .disabled(disabled)
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if let Some(e) = &mut this.api.editor {
                                    e.raw = false;
                                    e.headers.retain(|r| {
                                        !r.name.read(cx).value().eq_ignore_ascii_case(&field.name)
                                    });
                                    let change = Change::Request(e.id.clone(), false);
                                    e.headers.push(row(
                                        "headers",
                                        field.clone(),
                                        change.clone(),
                                        &mut e._subscriptions,
                                        window,
                                        cx,
                                    ));
                                    this.api_actions().changed(change, window, cx);
                                }
                                cx.notify();
                            },
                        )),
                    );
                }
            }
            sent.into_any_element()
        } else if raw {
            div()
                .id("api-received-headers-raw")
                .test_support()
                .flex_1()
                .min_h_0()
                .child(Editor::new(&display.headers).readonly(true).size_full())
                .into_any_element()
        } else {
            response_header_rows(
                "api-received-headers-pretty",
                response.into_iter().flat_map(|response| {
                    response
                        .headers
                        .iter()
                        .map(|(name, value)| (name.as_str(), value.as_str()))
                }),
                p,
            )
            .into_any_element()
        };
        root.child(content).into_any_element()
    }
}

impl Workbench {
    pub(in crate::ui::api) fn api_response_to_body(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(r) = self.api.outputs.responses.get(id).cloned() {
            let pretty = self.api.pretty_response_text(id, &r, cx);
            if let Some(request) = self.api.request_mut(&id) {
                let mime = r.header("content-type");
                if response_has_binary_body(&r) {
                    request.body = api::Body {
                        kind: BodyKind::Binary,
                        binary: Some(r.body.to_vec()),
                        ..api::Body::default()
                    };
                } else {
                    let text = pretty.unwrap_or_else(|| r.text());
                    request.body.kind = if serde_json::from_str::<Value>(&text).is_ok() {
                        BodyKind::Json
                    } else if mime.contains("xml") {
                        BodyKind::Xml
                    } else if mime.contains("html") {
                        BodyKind::Html
                    } else {
                        BodyKind::Text
                    };
                    request.body.text = text;
                }
                if matches!(request.method.as_str(), "GET" | "HEAD") {
                    request.method = "POST".into();
                }
            }
            self.api_open_request(id, None, window, cx);
        }
    }
    fn api_follow_link(&mut self, link: &str, window: &mut Window, cx: &mut Context<Self>) {
        let result = (|| -> Result<()> {
            let r = self.api.request().context("请先选择请求")?;
            let base = self
                .api
                .outputs
                .responses
                .get(&r.id)
                .map(|r| r.url.as_str())
                .unwrap_or(&r.url);
            let url = url::Url::parse(base)?.join(link)?;
            ensure!(
                matches!(url.scheme(), "http" | "https"),
                "仅支持 HTTP/HTTPS 链接"
            );
            let id = r.id.clone();
            if let Some(r) = self.api.request_mut(&id) {
                r.method = "GET".into();
                r.body.kind = BodyKind::None;
                r.set_url(url.as_str());
            }
            self.api_open_request(&id, None, window, cx);
            Ok(())
        })();
        self.api.result(result);
        cx.notify();
    }
}
