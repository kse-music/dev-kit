use super::*;

impl ApiView<'_> {
    pub(super) fn api_request_view(&self, cx: &mut Context<Workbench>) -> AnyElement {
        let p = Palette::new(self.dark);
        let root = div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col();
        let (Some(_), Some(_)) = (&self.api.editor, self.api.request()) else {
            return root
                .child(
                    div()
                        .id("api-empty-state")
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .p_6()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_4()
                        .child(
                            div()
                                .size(px(64.))
                                .rounded_xl()
                                .bg(p.tint)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::new(assets::IconName::Send)
                                        .size(px(28.))
                                        .text_color(p.accent),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(ui_px(24.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(if self.api.saved.containers.is_empty() {
                                            "先创建你的 API 项目"
                                        } else {
                                            "选择请求开始调试"
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(12.))
                                        .text_color(p.muted)
                                        .text_center()
                                        .child(tr(
                                            "项目下可创建请求和服务文件夹，通过各行右侧菜单管理",
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_3()
                                .child(
                                    api_button("api-empty-new-project")
                                        .icon(Icon::new(assets::IconName::Plus))
                                        .label(tr("新建项目"))
                                        .primary()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.api_actions().resource_form(
                                                ResourceOperation::Create(ContainerKind::Project),
                                                window,
                                                cx,
                                            )
                                        })),
                                )
                                .child(
                                    api_button("api-empty-import")
                                        .icon(Icon::new(assets::IconName::Upload))
                                        .label(tr("导入集合"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.api_actions().open_page(Page::Import, window, cx);
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .mt_2()
                                .text_size(ui_px(10.))
                                .text_color(p.muted)
                                .text_center()
                                .child(tr("支持 Talend · Postman · OpenAPI · HAR")),
                        ),
                )
                .into_any_element();
        };
        let content = self.api_request_pane(cx);
        root.child(self.api_request_toolbar(cx))
            .child(self.api_request_sections(self.api.section, cx))
            .child(self.api_request_panels(content, None, cx))
            .into_any_element()
    }
    pub(super) fn api_request_sections(
        &self,
        selected: &str,
        cx: &Context<Workbench>,
    ) -> AnyElement {
        let p = Palette::new(self.dark);
        let mut nav = div()
            .id("api-request-sections")
            .test_support()
            .px_4()
            .flex()
            .flex_none()
            .overflow_x_scroll()
            .gap_2()
            .border_b_1()
            .border_color(p.border);
        for (i, section) in ["Params", "Headers", "Body", "断言"]
            .into_iter()
            .enumerate()
        {
            nav = nav.child(
                api_button(("api-request-section", i))
                    .label(tr(section))
                    .small()
                    .ghost()
                    .rounded_none()
                    .h(px(32.))
                    .border_b_2()
                    .border_color(if selected == section {
                        p.accent
                    } else {
                        p.panel
                    })
                    .text_color(if selected == section {
                        p.accent
                    } else {
                        p.muted
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(detail) = &mut this.api.history.detail {
                            detail.section = section;
                        } else {
                            this.api.section = section;
                        }
                        cx.notify();
                    })),
            );
        }
        nav.into_any_element()
    }
    fn api_request_toolbar(&self, cx: &mut Context<Workbench>) -> AnyElement {
        let (Some(e), Some(r)) = (&self.api.editor, self.api.request()) else {
            return div().into_any_element();
        };
        let p = Palette::new(self.dark);
        let menu_request = r.id.clone();
        let button_width = px(112.);
        let view = cx.entity().downgrade();
        let save = DropdownButton::new("api-request-more")
            .w(button_width)
            .h(px(32.))
            .flex_none()
            .with_size(px(32.))
            .menu_accessibility_label(tr("保存操作"))
            .button(
                api_action_button("api-save-request", tr("保存"), assets::IconName::Save)
                    .tooltip(tr("保存当前请求和响应到请求库"))
                    .disabled(self.saving_request)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.api_save_request(window, cx);
                    })),
            )
            .dropdown_menu(move |menu, _, _| {
                let save_as = menu_request.clone();
                let curl = menu_request.clone();
                menu.min_w(button_width)
                    .item(menu_item(&view, "另存为", move |this, window, cx| {
                        this.api_actions().resource_form(
                            ResourceOperation::SaveAs(save_as.clone()),
                            window,
                            cx,
                        );
                    }))
                    .item(menu_item(
                        &view,
                        "复制为 cURL",
                        move |this, window, cx| {
                            this.api_actions().resource_action(
                                ResourceAction::Curl,
                                curl.clone(),
                                window,
                                cx,
                            );
                        },
                    ))
            });
        let view = cx.entity().downgrade();
        let follow_redirects = self.api.saved.settings.follow_redirects;
        let send_action = if self.api.execution.busy {
            api_action_button("api-cancel", "取消", assets::IconName::Square)
                .tooltip(tr("取消请求"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.api.execution.cancel();
                    this.api.message = tr("请求已取消").into();
                    this.api.error = false;
                    cx.notify();
                }))
        } else {
            api_action_button("api-send", "发送", assets::IconName::Send)
                .tooltip(format!(
                    "{} · {}",
                    tr("发送请求"),
                    shortcuts::label(self.shortcuts, Shortcut::Run)
                ))
                .on_click(cx.listener(|this, _, window, cx| this.run_api(window, cx)))
        };
        let send = DropdownButton::new("api-send-more")
            .w(button_width)
            .h(px(32.))
            .flex_none()
            .with_size(px(32.))
            .ghost()
            .outline()
            .rounded_md()
            .bg(p.tint)
            .menu_accessibility_label(tr("发送操作"))
            .button(send_action.text_color(p.accent))
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu.min_w(button_width);
                for (label, follow) in [("跟随重定向", true), ("不跟随重定向", false)] {
                    menu = menu.item(
                        menu_item(&view, label, move |this, window, cx| {
                            this.api_set_follow_redirects(follow, window, cx);
                        })
                        .checked(follow_redirects == follow),
                    );
                }
                menu
            });
        div()
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .child(request_name_row(
                api_input(&e.name)
                    .id("api-request-name")
                    .aria_label(tr("请求名称"))
                    .h_8(),
                save,
            ))
            .child(request_address_row(
                Select::new(&e.method).small().h(px(32.)),
                api_input(&e.url)
                    .id("api-request-url")
                    .aria_label(tr("请求地址"))
                    .h_8(),
                send,
            ))
            .into_any_element()
    }
    fn api_request_pane(&self, cx: &mut Context<Workbench>) -> AnyElement {
        let Some(e) = &self.api.editor else {
            return div().into_any_element();
        };
        match self.api.section {
            "Params" => self.api_rows_view("query", &e.query, cx),
            "Headers" => self.api_headers_view(cx),
            "断言" => self.api_assertions_view(cx),
            _ => self.api_body_view(cx),
        }
    }
    pub(super) fn api_request_panels(
        &self,
        content: AnyElement,
        history: Option<&api::History>,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        div()
            .id("api-request-response")
            .test_support()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .child(
                v_resizable("api-request-response-split")
                    .on_resize(remember_api_split(|api| &mut api.request_pane_height, cx))
                    .child(
                        resizable_panel()
                            .flex_grow_0()
                            .flex_basis(px(self.api.saved.request_pane_height.unwrap_or(240.)))
                            .size_range(px(120.)..Pixels::MAX)
                            .overflow_hidden()
                            .child(content),
                    )
                    .child(
                        resizable_panel()
                            .flex_1()
                            .size_range(px(160.)..Pixels::MAX)
                            .overflow_hidden()
                            .child(self.api_response_view(history, cx)),
                    ),
            )
            .into_any_element()
    }
    fn api_add_field_button(&self, kind: &'static str, cx: &Context<Workbench>) -> Button {
        let label = match kind {
            "query" => "添加查询参数",
            "headers" => "添加请求头",
            "form" => "添加字段",
            "assertion" => "添加断言",
            _ => "添加",
        };
        api_button(format!("api-add-{kind}"))
            .label(label)
            .icon(Icon::new(assets::IconName::Plus).size(px(14.)))
            .on_click(
                cx.listener(move |this, _, window, cx| {
                    this.api_actions().add_row(kind, window, cx)
                }),
            )
    }
    pub(super) fn api_rows_view(
        &self,
        kind: &'static str,
        rows: &[Row],
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let p = Palette::new(self.dark);
        let mut list = request_section_list(format!("api-row-scroll-{kind}"));
        let mut path_count = 0;
        if kind == "query"
            && let Some((editor, request)) = self.api.editor.as_ref().zip(self.api.request())
        {
            let path_rows: Vec<_> = request
                .path_params
                .iter()
                .zip(&editor.path_values)
                .enumerate()
                .filter(|(_, (field, _))| request.uses_path_parameter(&field.name))
                .map(|(i, (field, input))| {
                    path_parameter_row(
                        &field.name,
                        api_input(input)
                            .id(("api-path-value", i))
                            .aria_label(format!("{} {}", tr("路径参数"), field.name)),
                        p,
                    )
                })
                .collect();
            path_count = path_rows.len();
            if path_count > 0 {
                list = list.child(path_parameter_section(path_rows, p));
            }
        }
        let title = match kind {
            "query" if path_count > 0 => "参数",
            "query" => "查询参数",
            "headers" => "请求头",
            "environment" => "环境变量",
            _ => "表单字段",
        };
        if rows.is_empty() {
            list = list.child(
                hint(
                    &format!(
                        "暂无{}",
                        if kind == "query" {
                            "查询参数"
                        } else {
                            title
                        }
                    ),
                    p,
                )
                .id(format!("api-rows-empty-{kind}"))
                .test_support()
                .px_2()
                .py_3(),
            );
        } else {
            list = list.child(request_field_heading(kind == "environment", p));
        }
        for (i, r) in rows.iter().enumerate() {
            list = list.child(self.api_row_view(kind, i, r, cx));
        }
        div()
            .id(format!("api-rows-{kind}"))
            .test_support()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .when(kind != "form", |body| {
                body.child(request_section_toolbar(
                    section_title(&format!("{title} · {}", rows.len() + path_count), p),
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(self.api_add_field_button(kind, cx))
                        .when(kind == "headers", |actions| {
                            actions.child(self.api_headers_toggle(cx))
                        }),
                    p,
                ))
            })
            .child(list)
            .into_any_element()
    }
    fn api_row_view(
        &self,
        kind: &'static str,
        i: usize,
        r: &Row,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let p = Palette::new(self.dark);
        let field = r.read(cx);
        let name_id = SharedString::from(format!("api-row-name-{kind}-{i}"));
        let value_id = SharedString::from(format!("api-row-value-{kind}-{i}"));
        let (name, value) = if kind == "headers" {
            (
                self.api_header_input(name_id, &r.name, HEADER_NAMES, cx),
                self.api_header_input(value_id, &r.input, header_values(&field.name), cx),
            )
        } else {
            (
                api_input(&r.name).id(name_id).into_any_element(),
                api_input(&r.input).id(value_id).into_any_element(),
            )
        };
        let encoding = |id, label, action, selected| {
            api_button((id, i))
                .w(px(28.))
                .ghost()
                .label("%")
                .tooltip(label)
                .accessibility_label(label)
                .selected(selected)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.api_actions().edit_row(kind, i, action, window, cx)
                }))
        };
        let name = div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().flex_1().min_w_0().child(name))
            .when(kind == "query", |cell| {
                cell.child(encoding(
                    "api-name-encoded",
                    "名称已编码",
                    "encoded-name",
                    field.name_encoded,
                ))
            });
        let value = div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().flex_1().min_w_0().child(value))
            .when(kind == "query", |cell| {
                cell.child(encoding(
                    "api-value-encoded",
                    "值已编码",
                    "encoded-value",
                    field.value_encoded,
                ))
            })
            .when(kind == "form", |cell| {
                cell.child(
                    api_button(("api-form-file", i))
                        .label(if field.file { "文件" } else { "文本" })
                        .ghost()
                        .selected(field.file)
                        .tooltip(tr("切换字段类型"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.api_actions().edit_row(kind, i, "file", window, cx)
                        })),
                )
            });
        let actions = div()
            .flex()
            .items_center()
            .justify_end()
            .gap_1()
            .when(kind == "environment", |inputs| {
                inputs.child(
                    api_button(SharedString::from(format!("api-environment-secret-{i}")))
                        .label(if field.sensitive() {
                            "私密"
                        } else {
                            "普通"
                        })
                        .small()
                        .ghost()
                        .selected(field.sensitive())
                        .tooltip(tr("私密值仅在当前会话保留"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.api_actions().edit_row(kind, i, "secret", window, cx)
                        })),
                )
            })
            .child(
                request_row_delete(format!("api-{kind}-delete-{i}")).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.api_actions().edit_row(kind, i, "delete", window, cx)
                    },
                )),
            );
        div()
            .id(format!("api-row-{kind}-{i}"))
            .flex_none()
            .flex()
            .flex_col()
            .py_1()
            .border_b_1()
            .border_color(p.border)
            .child(request_field_columns(
                kind == "environment",
                request_row_toggle(format!("api-{kind}-enabled-{i}"), field.enabled).on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.api_actions().edit_row(kind, i, "enabled", window, cx)
                    }),
                ),
                name,
                value,
                actions,
            ))
            .when(kind == "form" && field.file, |line| {
                line.child(self.api_form_field_options(i, r, &field, cx))
            })
            .into_any_element()
    }
    fn api_form_field_options(
        &self,
        i: usize,
        r: &Row,
        field: &ApiField,
        cx: &mut Context<Workbench>,
    ) -> impl IntoElement {
        let filename = field
            .path
            .as_deref()
            .and_then(std::path::Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "选择文件".into());
        div()
            .pl(px(44.))
            .pr(px(44.))
            .pt_2()
            .pb_1()
            .flex()
            .items_end()
            .gap_2()
            .child(
                div().flex_1().min_w_0().child(labeled(
                    tr("上传文件"),
                    api_list_button(("api-form-pick", i), filename)
                        .w_full()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.api_actions().pick_upload(Some(i), window, cx)
                        })),
                )),
            )
            .child(div().flex_1().min_w_0().child(labeled(
                tr("发送文件名"),
                api_input(&r.filename).id(("api-form-filename", i)),
            )))
            .child(div().flex_1().min_w_0().child(labeled(
                tr("媒体类型"),
                api_input(&r.content_type).id(("api-form-content-type", i)),
            )))
    }
    fn api_header_input(
        &self,
        id: SharedString,
        input: &Entity<InputState>,
        suggestions: &'static [&'static str],
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let control = api_input(input).id(id);
        if suggestions.is_empty() {
            return control.into_any_element();
        }
        let input_id = input.entity_id();
        let popup = Popup::new(("api-header-input", input_id), control)
            .w_full()
            .offset(px(3.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.api.show_header_suggestions(input_id);
                    cx.notify();
                }),
            );
        let Some(menu) = self
            .api
            .header_suggestions
            .as_ref()
            .filter(|menu| menu.input == input_id)
        else {
            return popup.into_any_element();
        };
        let value = input.read(cx).value();
        let matches: Vec<_> = suggestions
            .iter()
            .copied()
            .filter(|hint| {
                !hint.eq_ignore_ascii_case(&value)
                    && hint
                        .get(..value.len())
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(&value))
            })
            .collect();
        if matches.is_empty() {
            return popup.into_any_element();
        }

        let p = Palette::new(self.dark);
        let count = matches.len();
        let keyboard_input = input.clone();
        let mut list = div()
            .id("api-header-suggestions")
            .test_support()
            .flex()
            .flex_col()
            .w(px(244.))
            .max_h(px(196.))
            .overflow_y_scroll()
            .track_scroll(&menu.scroll)
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(p.border)
            .bg(p.panel)
            .shadow_md()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.api.header_suggestions = None;
                cx.notify();
            }));
        for (index, hint) in matches.iter().copied().enumerate() {
            let input = input.clone();
            list = list.child(
                api_list_button(("api-header-suggestion", index), hint)
                    .w_full()
                    .tab_stop(false)
                    .ghost()
                    .selected(menu.selected == Some(index))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.api_actions()
                            .choose_header_suggestion(&input, hint, window, cx);
                    })),
            );
        }
        popup
            .key_context("ApiHeaderHints")
            .on_action(cx.listener(move |this, _: &SelectDown, _, cx| {
                if let Some(menu) = &mut this.api.header_suggestions {
                    menu.move_selection(count, true);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(move |this, _: &SelectUp, _, cx| {
                if let Some(menu) = &mut this.api.header_suggestions {
                    menu.move_selection(count, false);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(move |this, _: &Confirm, window, cx| {
                if let Some(menu) = &this.api.header_suggestions {
                    let candidate = matches[menu.selected.unwrap_or_default().min(count - 1)];
                    this.api_actions().choose_header_suggestion(
                        &keyboard_input,
                        candidate,
                        window,
                        cx,
                    );
                }
            }))
            .on_action(cx.listener(|this, _: &Cancel, _, cx| {
                this.api.header_suggestions = None;
                cx.notify();
            }))
            .content(list)
            .into_any_element()
    }
    fn api_headers_view(&self, cx: &mut Context<Workbench>) -> AnyElement {
        let Some(e) = &self.api.editor else {
            return div().into_any_element();
        };
        if !e.raw {
            return self.api_rows_view("headers", &e.headers, cx);
        }
        let p = Palette::new(self.dark);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(request_section_toolbar(
                section_title(tr("请求头 · Raw"), p),
                self.api_headers_toggle(cx),
                p,
            ))
            .child(request_text_editor(
                "api-raw-headers-editor",
                Editor::new(&e.raw_headers),
                p,
            ))
            .into_any_element()
    }
    fn api_headers_toggle(&self, cx: &mut Context<Workbench>) -> Button {
        api_button("api-toggle-raw-headers")
            .min_w(px(84.))
            .label(tr(if self.api.editor.as_ref().is_some_and(|e| e.raw) {
                "切换表格"
            } else {
                "切换 Raw"
            }))
            .small()
            .on_click(cx.listener(|this, _, window, cx| {
                let previous = this
                    .api
                    .request()
                    .map(|r| r.headers.clone())
                    .unwrap_or_default();
                if let Some(e) = &mut this.api.editor {
                    if e.raw {
                        match updated_raw_headers(
                            e.raw_headers.read(cx).value().as_ref(),
                            &previous,
                        ) {
                            Ok(fields) => {
                                let change = Change::Request(e.id.clone(), false);
                                e.headers = fields
                                    .into_iter()
                                    .map(|f| {
                                        row(
                                            "headers",
                                            f,
                                            change.clone(),
                                            &mut e._subscriptions,
                                            window,
                                            cx,
                                        )
                                    })
                                    .collect();
                                e.raw = false;
                            }
                            Err(error) => {
                                this.api.result(Err(error));
                                cx.notify();
                                return;
                            }
                        }
                    } else {
                        let text = raw_header_text(&previous);
                        e.raw_headers
                            .update(cx, |s, cx| s.replace_all(text, window, cx));
                        e.raw = true;
                    }
                    let id = e.id.clone();
                    this.api_actions()
                        .changed(Change::Request(id, false), window, cx);
                }
                cx.notify();
            }))
    }
    fn api_body_view(&self, cx: &mut Context<Workbench>) -> AnyElement {
        let (Some(e), Some(r)) = (&self.api.editor, self.api.request()) else {
            return div().into_any_element();
        };
        let p = Palette::new(self.dark);
        let form = matches!(r.body.kind, BodyKind::Urlencoded | BodyKind::Multipart);
        let text = matches!(
            r.body.kind,
            BodyKind::Text | BodyKind::Json | BodyKind::Xml | BodyKind::Html
        );
        let actions = div()
            .flex()
            .items_center()
            .gap_2()
            .when(text, |actions| {
                let body = e.body.clone();
                actions
                    .child(
                        api_button("api-format-body")
                            .label(tr("格式化"))
                            .ghost()
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let Some(r) = this.api.request() {
                                    let response = api::Response {
                                        body: Arc::from(r.body.text.as_bytes()),
                                        headers: vec![(
                                            "content-type".into(),
                                            r.body.kind.content_type().unwrap_or_default().into(),
                                        )],
                                        ..api::Response::default()
                                    };
                                    let text = api::preview::pretty(&response);
                                    if let Some(e) = &this.api.editor {
                                        e.body.update(cx, |s, cx| s.replace_all(text, window, cx));
                                    }
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        api_button("api-body-copy")
                            .label(tr("复制正文"))
                            .ghost()
                            .disabled(r.body.text.is_empty())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    body.read(cx).value().to_string(),
                                ));
                                this.api.message = tr("已复制请求正文").into();
                                this.api.error = false;
                                cx.notify();
                            })),
                    )
            })
            .when(form, |actions| {
                actions.child(self.api_add_field_button("form", cx))
            });
        let content = match r.body.kind {
            BodyKind::None => request_section_list("api-empty-body")
                .child(hint(tr("此请求没有正文"), p).px_2().py_3())
                .into_any_element(),
            BodyKind::Urlencoded | BodyKind::Multipart => div()
                .flex_1()
                .min_h_0()
                .child(self.api_rows_view("form", &e.form, cx))
                .into_any_element(),
            BodyKind::Binary => {
                let filename = r
                    .body
                    .path
                    .as_deref()
                    .and_then(std::path::Path::file_name)
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| {
                        if r.body.binary.is_some() {
                            "已使用响应字节".into()
                        } else {
                            "选择上传文件".into()
                        }
                    });
                request_section_list("api-binary-body")
                    .child(
                        div()
                            .px_2()
                            .pt_1()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                api_list_button("api-binary-file", filename)
                                    .w_full()
                                    .max_w(px(300.))
                                    .self_start()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.api_actions().pick_upload(None, window, cx)
                                    })),
                            )
                            .child(hint(tr("保存时保留所选文件的路径"), p)),
                    )
                    .into_any_element()
            }
            _ => request_text_editor("api-body-editor", Editor::new(&e.body), p).into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(request_section_toolbar(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(section_title(tr("正文类型"), p).flex_none())
                    .child(
                        div().w(px(156.)).min_w_0().child(
                            Select::new(&e.body_kind)
                                .id("api-body-kind")
                                .accessibility_label(tr("正文类型"))
                                .small()
                                .h_7(),
                        ),
                    ),
                actions,
                p,
            ))
            .child(content)
            .into_any_element()
    }
    fn api_assertions_view(&self, cx: &mut Context<Workbench>) -> AnyElement {
        let Some(e) = &self.api.editor else {
            return div().into_any_element();
        };
        let p = Palette::new(self.dark);
        let mut list = request_section_list("api-assertions-scroll");
        if e.assertions.is_empty() {
            list = list.child(hint(tr("暂无断言"), p).px_2().py_3());
        } else {
            list = list.child(assertion_heading(p));
        }
        for (i, a) in e.assertions.iter().enumerate() {
            let verdict = self
                .api
                .outputs
                .verdicts
                .get(&e.id)
                .filter(|_| !self.api.outputs.assertion_checks.contains_key(&e.id))
                .and_then(|v| v.get(e.assertions[..i].iter().filter(|a| a.value.enabled).count()));
            let mut row = div()
                .flex_none()
                .flex()
                .flex_col()
                .py_1()
                .border_b_1()
                .border_color(p.border)
                .child(assertion_columns(
                    request_row_toggle(("api-assert-enabled", i), a.value.enabled).on_click(
                        cx.listener(move |this, _, window, cx| {
                            if let Some(e) = &mut this.api.editor {
                                e.assertions[i].value.enabled = !e.assertions[i].value.enabled;
                                let id = e.id.clone();
                                this.api_actions()
                                    .changed(Change::Request(id, false), window, cx);
                            }
                        }),
                    ),
                    [
                        Select::new(&a.target)
                            .id(("api-assert-target", i))
                            .accessibility_label(tr("目标"))
                            .small()
                            .h_7()
                            .into_any_element(),
                        Select::new(&a.operator)
                            .id(("api-assert-operator", i))
                            .accessibility_label(tr("运算符"))
                            .small()
                            .h_7()
                            .into_any_element(),
                        api_input(&a.selector)
                            .id(("api-assert-selector", i))
                            .aria_label(tr("选择器（Header 名称、JSONPath 或 XPath）"))
                            .into_any_element(),
                        api_input(&a.expected)
                            .id(("api-assert-expected", i))
                            .aria_label(tr("预期值"))
                            .into_any_element(),
                    ],
                    request_row_delete(("api-assert-delete", i)).on_click(cx.listener(
                        move |this, _, window, cx| {
                            if let Some(e) = &mut this.api.editor {
                                e.assertions.remove(i);
                                let id = e.id.clone();
                                this.api_actions()
                                    .changed(Change::Request(id, false), window, cx);
                            }
                        },
                    )),
                ));
            if let Some(v) = verdict.filter(|_| a.value.enabled) {
                let actual = api::assertions::display(&v.actual);
                let actual_copy = actual.clone();
                let expected = a.expected.clone();
                row = row.child(
                    assertion_result(v, p)
                        .child(
                            api_button(("api-actual-copy", i))
                                .label(tr("复制实际值"))
                                .ghost()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        actual_copy.clone(),
                                    ))
                                })),
                        )
                        .child(
                            api_button(("api-actual-use", i))
                                .label(tr("用作预期值"))
                                .ghost()
                                .on_click(cx.listener(move |_, _, window, cx| {
                                    expected.update(cx, |s, cx| {
                                        s.replace_all(actual.clone(), window, cx)
                                    })
                                })),
                        ),
                );
            }
            list = list.child(row);
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(request_section_toolbar(
                section_title(&format!("断言规则 · {}", e.assertions.len()), p),
                self.api_add_field_button("assertion", cx),
                p,
            ))
            .child(list)
            .into_any_element()
    }
}
