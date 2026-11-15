use super::*;
use gpui_kit::component::Selectable;

fn panel() -> Div {
    div().flex().flex_col().gap_2().p_3().min_w_0()
}
fn labeled(label: &str, control: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .child(div().text_size(px(11.)).child(label.to_string()))
        .child(control)
        .into_any_element()
}
fn method_badge(method: &str, p: Palette, dark: bool) -> Div {
    let color: Hsla = match method {
        "GET" | "HEAD" => rgb(if dark { 0x78d9b0 } else { 0x16835c }).into(),
        "POST" => rgb(if dark { 0xe8c078 } else { 0x986817 }).into(),
        "DELETE" => rgb(if dark { 0xef96a3 } else { 0xc3455b }).into(),
        _ => p.accent,
    };
    div()
        .flex_none()
        .w(px(46.))
        .py(px(3.))
        .rounded_sm()
        .bg(color.opacity(0.1))
        .text_color(color)
        .text_size(px(10.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_center()
        .child(method.to_string())
}
impl Workbench {
    fn api_page_button(
        &self,
        index: usize,
        page: Page,
        label: &str,
        icon: assets::IconName,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let active = self.api.page == page;
        Button::new(("api-page", index))
            .label(label.to_string())
            .icon(Icon::new(icon))
            .xsmall()
            .ghost()
            .selected(active)
            .flex_1()
            .min_w_0()
            .h(px(32.))
            .rounded_md()
            .text_size(px(11.))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(if active { p.accent } else { p.muted })
            .bg(if active { p.tint } else { p.background })
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.api.page = page;
                this.api.resource = None;
                cx.notify();
            }))
            .into_any_element()
    }
    pub(crate) fn api_explorer(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let mut body = div()
            .id(("module-explorer", Module::Http as usize))
            .test_support()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(p.background)
            .border_r_1()
            .border_color(p.border)
            .child(
                div()
                    .px_3()
                    .pt_4()
                    .pb_3()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("API 工作区"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(p.muted)
                                    .child("请求、调试与测试"),
                            ),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("api-new-request")
                            .icon(Icon::new(assets::IconName::Plus))
                            .label("新建")
                            .primary()
                            .small()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.api_new_request(window, cx)),
                            ),
                    ),
            )
            .child(
                div().px_3().pb_3().child(
                    Input::new(&self.api.search)
                        .small()
                        .prefix(Icon::new(assets::IconName::Search).size(px(13.)))
                        .cleanable(true),
                ),
            );
        let mut navigation = div().px_3().pb_3().flex().gap_1().flex_none();
        for (index, page, label, icon) in [
            (0, Page::Requests, "请求", assets::IconName::Folder),
            (1, Page::History, "历史", assets::IconName::RotateCw),
            (2, Page::Environments, "环境", assets::IconName::Globe),
        ] {
            navigation = navigation.child(self.api_page_button(index, page, label, icon, cx));
        }
        body = body
            .child(navigation)
            .child(
                div()
                    .mx_3()
                    .pt_3()
                    .pb_2()
                    .border_t_1()
                    .border_color(p.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(p.muted)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("集合"),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(p.muted)
                            .child(format!("{} 个请求", self.api.saved.requests.len())),
                    ),
            )
            .child(
                div().px_3().pb_2().flex().gap_1().children(
                    [
                        (ContainerKind::Project, "项目"),
                        (ContainerKind::Service, "服务"),
                        (ContainerKind::Scenario, "场景"),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (kind, label))| {
                        Button::new(("api-new-container", i))
                            .label(label)
                            .icon(Icon::new(assets::IconName::Plus))
                            .flex_1()
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.api_resource_form(None, kind, window, cx)
                            }))
                    }),
                ),
            );
        let mut tree = div()
            .id("api-resource-tree")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .pb_2()
            .drag_over::<ApiDrag>(move |style, _, _, _| style.bg(p.tint))
            .on_drop(cx.listener(|this, payload: &ApiDrag, _, cx| {
                let result = this.api.saved.move_resource(&payload.id, None);
                if result.is_ok() {
                    this.api.cancel();
                }
                this.api.result(result);
                this.api.selected_container = None;
                this.persist(cx);
                cx.notify();
            }));
        if self.api.saved.requests.is_empty() && self.api.saved.containers.is_empty() {
            tree = tree.child(
                div()
                    .p_3()
                    .text_color(p.muted)
                    .text_size(px(12.))
                    .child("新建请求，或导入已有集合"),
            );
        }
        tree = tree.children(self.api_tree(None, 0, cx));
        let mut footer = div()
            .p_3()
            .flex_none()
            .border_t_1()
            .border_color(p.border)
            .flex()
            .flex_col()
            .gap_1();
        for entries in [
            [
                (3, Page::Import, "导入集合", assets::IconName::Upload),
                (4, Page::Export, "导出集合", assets::IconName::Download),
            ],
            [
                (5, Page::Settings, "设置", assets::IconName::Settings),
                (6, Page::Cookies, "Cookie", assets::IconName::HardDrive),
            ],
        ] {
            footer =
                footer.child(div().flex().gap_1().children(
                    entries.into_iter().map(|(i, page, label, icon)| {
                        self.api_page_button(i, page, label, icon, cx)
                    }),
                ));
        }
        body.child(tree).child(footer).into_any_element()
    }
    fn api_tree(
        &self,
        parent: Option<&str>,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if depth > self.api.saved.containers.len() {
            return vec![];
        }
        let p = Palette::new(self.workspace.dark);
        let query = self.api.search.read(cx).value().to_lowercase();
        let mut result = vec![];
        let parent_container =
            parent.and_then(|id| self.api.saved.containers.iter().find(|c| c.id == id));
        let mut children: Vec<_> = self
            .api
            .saved
            .containers
            .iter()
            .filter(|c| c.parent.as_deref() == parent)
            .map(|c| (c.id.clone(), c.name.clone(), Some(c.kind)))
            .chain(
                self.api
                    .saved
                    .requests
                    .iter()
                    .filter(|r| r.parent.as_deref() == parent)
                    .map(|r| (r.id.clone(), r.name.clone(), None)),
            )
            .collect();
        if let Some(c) = parent_container.filter(|c| c.kind == ContainerKind::Scenario) {
            children.sort_by_key(|(id, _, _)| {
                c.order.iter().position(|i| i == id).unwrap_or(usize::MAX)
            });
        } else {
            children.sort_by(|a, b| a.1.cmp(&b.1));
        }
        for (id, name, kind) in children {
            if kind.is_none()
                && !query.is_empty()
                && !name.to_lowercase().contains(&query)
                && !self
                    .api
                    .saved
                    .requests
                    .iter()
                    .find(|r| r.id == id)
                    .is_some_and(|r| r.url.to_lowercase().contains(&query))
            {
                continue;
            }
            let active = if kind.is_some() {
                self.api.selected_container.as_ref() == Some(&id)
            } else {
                self.api.saved.active_request.as_ref() == Some(&id)
            };
            let drag = ApiDrag {
                id: id.clone(),
                name: name.clone(),
            };
            let selected = id.clone();
            let is_container = kind.is_some();
            let mut item = div()
                .id(SharedString::from(format!("api-resource-{id}")))
                .test_support()
                .pl(px((depth * 14 + 8) as f32))
                .pr_2()
                .h(px(34.))
                .rounded_md()
                .bg(if active { p.tint } else { p.background })
                .hover(move |style| style.bg(if active { p.tint } else { p.soft }))
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .cursor_pointer()
                .on_drag(drag, |payload, _, _, cx| cx.new(|_| payload.clone()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if is_container {
                        this.api.selected_container = Some(selected.clone());
                        this.api_resource_form(Some(selected.clone()), kind.unwrap(), window, cx);
                    } else {
                        this.api.selected_container = this
                            .api
                            .saved
                            .requests
                            .iter()
                            .find(|r| r.id == selected)
                            .and_then(|r| r.parent.clone());
                        this.api_open_request(&selected, window, cx);
                    }
                }));
            if let Some(kind) = kind {
                let collapse = id.clone();
                let collapsed = self.api.collapsed.contains(&id);
                let destination = id.clone();
                item = item
                    .child(
                        Button::new(SharedString::from(format!("api-collapse-{id}")))
                            .icon(Icon::new(if collapsed {
                                assets::IconName::ChevronRight
                            } else {
                                assets::IconName::ChevronDown
                            }))
                            .tooltip(if collapsed { "展开" } else { "收起" })
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if this.api.collapsed.contains(&collapse) {
                                    this.api.collapsed.retain(|i| i != &collapse);
                                } else {
                                    this.api.collapsed.push(collapse.clone());
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Icon::new(match kind {
                            ContainerKind::Project => assets::IconName::Folder,
                            ContainerKind::Service => assets::IconName::Network,
                            ContainerKind::Scenario => assets::IconName::Workflow,
                        })
                        .size(px(14.))
                        .text_color(p.muted),
                    )
                    .drag_over::<ApiDrag>(move |style, _, _, _| {
                        style.bg(p.tint).border_1().border_color(p.accent)
                    })
                    .on_drop(cx.listener(move |this, payload: &ApiDrag, _, cx| {
                        cx.stop_propagation();
                        let result = this
                            .api
                            .saved
                            .move_resource(&payload.id, Some(destination.clone()));
                        if result.is_ok() {
                            this.api.cancel();
                        }
                        this.api.result(result);
                        this.persist(cx);
                        cx.notify();
                    }));
            } else if let Some(r) = self.api.saved.requests.iter().find(|r| r.id == id) {
                item = item.child(method_badge(&r.method, p, self.workspace.dark));
            }
            result.push(
                item.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.))
                        .text_ellipsis()
                        .child(name),
                )
                .into_any_element(),
            );
            if kind.is_some() && !self.api.collapsed.contains(&id) {
                result.extend(self.api_tree(Some(&id), depth + 1, cx));
            }
        }
        result
    }
    pub(crate) fn api_center(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let mut root = div()
            .id(("module-workspace", Module::Http as usize))
            .test_support()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .text_size(px(12.))
            .bg(p.panel);
        let mut environment = div()
            .id("api-active-environments")
            .h(px(44.))
            .flex_none()
            .overflow_x_scroll()
            .px_4()
            .flex()
            .items_center()
            .gap_2()
            .bg(p.background)
            .border_b_1()
            .border_color(p.border)
            .child(
                Icon::new(assets::IconName::Globe)
                    .size(px(14.))
                    .text_color(p.muted),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child("运行环境"),
            );
        environment = environment.child(
            Button::new("api-env-none")
                .label("无环境")
                .small()
                .ghost()
                .selected(self.api.saved.active_environment.is_none())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.api.saved.active_environment = None;
                    this.api.cancel();
                    this.persist(cx);
                    cx.notify();
                })),
        );
        for (i, env) in self.api.saved.environments.iter().enumerate() {
            let id = env.id.clone();
            environment = environment.child(
                Button::new(("api-env-activate", i))
                    .label(env.name.clone())
                    .small()
                    .ghost()
                    .selected(self.api.saved.active_environment.as_ref() == Some(&env.id))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.api.saved.active_environment = Some(id.clone());
                        this.api.cancel();
                        this.persist(cx);
                        cx.notify();
                    })),
            );
        }
        root = root.child(environment);
        if self.api.page != Page::Requests {
            let (title, description) = match self.api.page {
                Page::History => ("请求历史", "查找执行记录，恢复请求继续调试"),
                Page::Environments => ("环境管理", "管理不同环境的变量，在顶部切换运行环境"),
                Page::Import => ("导入集合", "从文件、文本或 URL 导入已有的 API 定义"),
                Page::Export => ("导出集合", "选择资源并导出为 Talend v6 仓库"),
                Page::Settings => ("工作区设置", "配置请求方法、超时和默认响应视图"),
                Page::Cookies => ("Cookie 管理", "管理当前 API 会话中的 Cookie"),
                Page::Requests => unreachable!(),
            };
            root = root.child(
                div()
                    .px_4()
                    .pt_4()
                    .pb_2()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(p.muted)
                            .child(description),
                    ),
            );
        }
        let content = match self.api.page {
            Page::Requests => {
                if self.api.resource.is_some() {
                    self.api_resource_view(cx)
                } else {
                    self.api_request_view(cx)
                }
            }
            Page::History => self.api_history_view(cx),
            Page::Environments => self.api_environments_view(cx),
            Page::Import => self.api_import_view(cx),
            Page::Export => self.api_export_view(cx),
            Page::Settings => self.api_settings_view(cx),
            Page::Cookies => self.api_cookies_view(cx),
        };
        root = root.child(div().flex_1().min_h_0().min_w_0().child(content));
        if !self.api.message.is_empty() {
            root = root.child(
                div()
                    .px_3()
                    .py_1()
                    .text_size(px(11.))
                    .text_color(if self.api.error {
                        rgb(0xe58b98).into()
                    } else {
                        p.muted
                    })
                    .child(self.api.message.clone()),
            );
        }
        root.into_any_element()
    }
    fn api_request_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let mut root = div().size_full().min_w_0().flex().flex_col();
        let mut tabs = div()
            .id("api-request-tabs")
            .test_support()
            .flex()
            .flex_none()
            .overflow_x_scroll()
            .h(px(40.))
            .px_3()
            .bg(p.background)
            .border_b_1()
            .border_color(p.border);
        for (i, id) in self.api.saved.open_tabs.iter().enumerate() {
            if let Some(r) = self.api.saved.requests.iter().find(|r| &r.id == id) {
                let open = id.clone();
                let close = id.clone();
                let active = self.api.saved.active_request.as_ref() == Some(id);
                tabs = tabs.child(
                    div()
                        .flex()
                        .flex_none()
                        .max_w(px(230.))
                        .px_2()
                        .gap_1()
                        .items_center()
                        .border_b_2()
                        .border_color(if active { p.accent } else { p.background })
                        .bg(if active { p.panel } else { p.background })
                        .child(method_badge(&r.method, p, self.workspace.dark))
                        .child(
                            Button::new(("api-tab", i))
                                .label(r.name.clone())
                                .small()
                                .ghost()
                                .max_w(px(140.))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.api_open_request(&open, window, cx)
                                })),
                        )
                        .child(
                            Button::new(("api-tab-close", i))
                                .icon(Icon::new(assets::IconName::Close))
                                .tooltip("关闭标签")
                                .small()
                                .ghost()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.api_close_tab(&close, window, cx)
                                })),
                        ),
                );
            }
        }
        if !self.api.saved.open_tabs.is_empty() {
            root = root.child(tabs);
        }
        let (Some(e), Some(r)) = (&self.api.editor, self.api.request()) else {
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
                                        .text_size(px(24.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("开始调试你的 API"),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(p.muted)
                                        .text_center()
                                        .child("新建一个请求，或从左侧集合选择已有请求"),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_3()
                                .child(
                                    Button::new("api-empty-new-request")
                                        .icon(Icon::new(assets::IconName::Plus))
                                        .label("新建请求")
                                        .primary()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.api_new_request(window, cx)
                                        })),
                                )
                                .child(
                                    Button::new("api-empty-import")
                                        .icon(Icon::new(assets::IconName::Upload))
                                        .label("导入集合")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.api.page = Page::Import;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .mt_2()
                                .text_size(px(10.))
                                .text_color(p.muted)
                                .text_center()
                                .child("支持 Talend · Postman · OpenAPI · HAR"),
                        ),
                )
                .into_any_element();
        };
        let url_target = e.url.clone();
        let r_id = r.id.clone();
        root = root.child(
            div()
                .px_4()
                .pt_4()
                .pb_3()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(100.))
                        .flex_none()
                        .child(Select::new(&e.method).h(px(36.))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&e.url).h(px(36.))),
                )
                .child(
                    Button::new("api-url-expression")
                        .label("ƒ")
                        .tooltip("插入表达式")
                        .ghost()
                        .small()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.api_expression(ExpressionTarget::Input(url_target.clone()), cx)
                        })),
                )
                .child(
                    Button::new("api-send")
                        .label("发送")
                        .icon(Icon::new(assets::IconName::Send))
                        .primary()
                        .h(px(36.))
                        .tooltip("发送请求 · Ctrl Enter")
                        .disabled(self.api.busy)
                        .on_click(cx.listener(|this, _, window, cx| this.run_api(window, cx))),
                )
                .child(
                    Button::new("api-cancel")
                        .label("取消")
                        .small()
                        .ghost()
                        .disabled(!self.api.busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.api.cancel();
                            this.api.message = "请求已取消".into();
                            cx.notify();
                        })),
                ),
        );
        root = root.child(
            div()
                .px_4()
                .pb_3()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(div().w(px(200.)).child(Input::new(&e.name).small()))
                .child(div().flex_1())
                .child(
                    Button::new("api-save-request")
                        .label("保存 / 移动")
                        .small()
                        .ghost()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.api_resource_form(
                                Some(r_id.clone()),
                                ContainerKind::Project,
                                window,
                                cx,
                            )
                        })),
                )
                .child(
                    Button::new("api-duplicate-request")
                        .label("另存副本")
                        .small()
                        .ghost()
                        .on_click(
                            cx.listener(|this, _, window, cx| this.api_clone_request(window, cx)),
                        ),
                )
                .child(
                    Button::new("api-copy-curl")
                        .label("复制 cURL")
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(r) = this.api.request() {
                                match api::transport::curl(
                                    r,
                                    &Evaluation::new(&this.api.saved, &this.api.responses),
                                ) {
                                    Ok(text) => {
                                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                                        this.api.message =
                                            "已复制当前请求为 cURL（包含当前会话值）".into();
                                        this.api.error = false;
                                    }
                                    Err(error) => this.api.result(Err(error)),
                                }
                            }
                            cx.notify();
                        })),
                ),
        );
        let mut nav = div()
            .id("api-request-sections")
            .px_4()
            .pb_2()
            .flex()
            .flex_none()
            .overflow_x_scroll()
            .gap_1()
            .border_b_1()
            .border_color(p.border);
        for (i, section) in [
            "Params",
            "Headers",
            "Body",
            "Auth",
            "断言",
            "说明 / 设置",
            "表达式",
        ]
        .into_iter()
        .enumerate()
        {
            nav = nav.child(
                Button::new(("api-request-section", i))
                    .label(section)
                    .small()
                    .ghost()
                    .selected(self.api.section == section)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.api.section = section;
                        cx.notify();
                    })),
            );
        }
        root = root.child(nav);
        let content = match self.api.section {
            "Params" => self.api_rows_view("query", &e.query, cx),
            "Headers" => self.api_headers_view(cx),
            "Auth" => self.api_auth_view(cx),
            "断言" => self.api_assertions_view(cx),
            "说明 / 设置" => self.api_request_settings(cx),
            "表达式" => self.api_expression_view(cx),
            _ => self.api_body_view(cx),
        };
        root.child(
            v_resizable("api-request-response-split")
                .child(resizable_panel().size(px(240.)).child(content))
                .child(resizable_panel().child(self.api_response_view(cx))),
        )
        .into_any_element()
    }
    fn api_rows_view(
        &self,
        kind: &'static str,
        rows: &[Row],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut body = div()
            .id(SharedString::from(format!("api-rows-{kind}")))
            .size_full()
            .min_h_0()
            .flex()
            .flex_col();
        body = body.child(
            div()
                .p_2()
                .flex()
                .gap_2()
                .child(
                    Button::new(SharedString::from(format!("api-add-{kind}")))
                        .label("＋ 添加")
                        .small()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.api_add_row(kind, window, cx)
                        })),
                )
                .child(div().text_size(px(11.)).child(if kind == "query" {
                    "编码标记用于已经编码的名称或值"
                } else if kind == "environment" {
                    "标记私密的值仅保留在当前会话"
                } else {
                    "敏感值仅保留在当前会话"
                })),
        );
        let mut list = div()
            .id(SharedString::from(format!("api-row-scroll-{kind}")))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2();
        for (i, r) in rows.iter().enumerate() {
            let target = r.input.clone();
            let field = r.read(cx);
            let mut line = div().flex().flex_col().gap_1().pb_2();
            let mut inputs = div()
                .flex()
                .items_center()
                .gap_1()
                .min_w_0()
                .child(
                    Button::new(SharedString::from(format!("api-{kind}-enabled-{i}")))
                        .label(if field.enabled { "✓" } else { "○" })
                        .small()
                        .ghost()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.api_edit_row(kind, i, "enabled", window, cx)
                        })),
                )
                .child(div().w(px(170.)).child(Input::new(&r.name).small()))
                .child(div().flex_1().min_w_0().child(Input::new(&r.input).small()))
                .child(
                    Button::new(SharedString::from(format!("api-{kind}-expr-{i}")))
                        .label("ƒ")
                        .small()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.api_expression(ExpressionTarget::Input(target.clone()), cx)
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("api-{kind}-secret-{i}")))
                        .label(if field.sensitive() {
                            "私密"
                        } else {
                            "普通"
                        })
                        .small()
                        .selected(field.sensitive())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.api_edit_row(kind, i, "secret", window, cx)
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("api-{kind}-delete-{i}")))
                        .label("×")
                        .small()
                        .ghost()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.api_edit_row(kind, i, "delete", window, cx)
                        })),
                );
            if kind == "query" {
                inputs = inputs
                    .child(
                        Button::new(("api-name-encoded", i))
                            .label("名称已编码")
                            .small()
                            .selected(field.name_encoded)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.api_edit_row(kind, i, "encoded-name", window, cx)
                            })),
                    )
                    .child(
                        Button::new(("api-value-encoded", i))
                            .label("值已编码")
                            .small()
                            .selected(field.value_encoded)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.api_edit_row(kind, i, "encoded-value", window, cx)
                            })),
                    );
            }
            line = line.child(inputs);
            if kind == "form" {
                let mut extra = div().pl(px(30.)).flex().items_center().gap_2().child(
                    Button::new(("api-form-file", i))
                        .label(if field.file { "文件" } else { "文本" })
                        .small()
                        .selected(field.file)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.api_edit_row(kind, i, "file", window, cx)
                        })),
                );
                if field.file {
                    extra = extra
                        .child(
                            Button::new(("api-form-pick", i))
                                .label(
                                    field
                                        .path
                                        .as_ref()
                                        .and_then(|p| p.file_name())
                                        .map(|n| n.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| "选择文件".into()),
                                )
                                .small()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.api_pick_upload(Some(i), window, cx)
                                })),
                        )
                        .child(
                            div()
                                .w(px(160.))
                                .child(labeled("发送文件名", Input::new(&r.filename).small())),
                        )
                        .child(
                            div()
                                .w(px(170.))
                                .child(labeled("媒体类型", Input::new(&r.content_type).small())),
                        );
                }
                line = line.child(extra);
            }
            if kind == "headers" {
                let name = r.name.read(cx).value().to_string();
                let prefix = name.to_ascii_lowercase();
                let mut hints = div().flex().flex_wrap().gap_1();
                for (j, hint) in HEADER_NAMES
                    .iter()
                    .copied()
                    .filter(|hint| {
                        hint.to_ascii_lowercase().starts_with(&prefix)
                            && !hint.eq_ignore_ascii_case(&name)
                    })
                    .take(if name.is_empty() {
                        6
                    } else {
                        HEADER_NAMES.len()
                    })
                    .enumerate()
                {
                    let state = r.name.clone();
                    hints = hints.child(
                        Button::new(SharedString::from(format!("api-header-hint-{i}-{j}")))
                            .label(hint)
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |_, _, window, cx| {
                                state.update(cx, |s, cx| s.replace_all(hint, window, cx))
                            })),
                    );
                }
                line = line.child(hints);
                let mut values = div().flex().flex_wrap().gap_1();
                for (j, hint) in header_values(&name).iter().copied().enumerate() {
                    let state = r.input.clone();
                    values = values.child(
                        Button::new(SharedString::from(format!("api-value-hint-{i}-{j}")))
                            .label(hint)
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |_, _, window, cx| {
                                state.update(cx, |s, cx| s.replace_all(hint, window, cx))
                            })),
                    );
                }
                line = line.child(values);
            }
            list = list.child(line);
        }
        body.child(list).into_any_element()
    }
    fn api_headers_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(e) = &self.api.editor else {
            return div().into_any_element();
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div().p_2().child(
                    Button::new("api-toggle-raw-headers")
                        .label(if e.raw { "切换表格" } else { "切换 Raw" })
                        .small()
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(e) = &mut this.api.editor {
                                if e.raw {
                                    match parse_raw_headers(e.raw_headers.read(cx).value().as_ref())
                                    {
                                        Ok(fields) => {
                                            let change = Change::Request(e.id.clone(), false);
                                            e.headers = fields
                                                .into_iter()
                                                .map(|f| {
                                                    row(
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
                                    let text = e
                                        .headers
                                        .iter()
                                        .map(|f| f.read(cx))
                                        .filter(|f| f.enabled)
                                        .map(|f| format!("{}: {}", f.name, f.value))
                                        .collect::<Vec<_>>()
                                        .join("\n");
                                    e.raw_headers
                                        .update(cx, |s, cx| s.replace_all(text, window, cx));
                                    e.raw = true;
                                }
                            }
                            cx.notify();
                        })),
                ),
            )
            .child(div().flex_1().min_h_0().child(if e.raw {
                Editor::new(&e.raw_headers).size_full().into_any_element()
            } else {
                self.api_rows_view("headers", &e.headers, cx)
            }))
            .into_any_element()
    }
    fn api_body_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let (Some(e), Some(r)) = (&self.api.editor, self.api.request()) else {
            return div().into_any_element();
        };
        let target = e.body.clone();
        let mut body = div().size_full().flex().flex_col().child(
            div()
                .p_2()
                .flex()
                .gap_2()
                .items_center()
                .child(div().w(px(180.)).child(Select::new(&e.body_kind).small()))
                .child(
                    Button::new("api-format-body")
                        .label("格式化")
                        .small()
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(r) = this.api.request() {
                                let response = api::Response {
                                    body: r.body.text.as_bytes().to_vec(),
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
                    Button::new("api-body-expression")
                        .label("表达式")
                        .small()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.api_expression(ExpressionTarget::Editor(target.clone()), cx)
                        })),
                )
                .child(
                    Button::new("api-body-private")
                        .label("正文私密")
                        .small()
                        .selected(r.body.secret)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(id) = this.api.saved.active_request.clone() {
                                if let Some(r) =
                                    this.api.saved.requests.iter_mut().find(|r| r.id == id)
                                {
                                    r.body.secret = !r.body.secret;
                                }
                            }
                            this.persist(cx);
                            cx.notify();
                        })),
                ),
        );
        body = body.child(
            div().flex_1().min_h_0().child(match r.body.kind {
                BodyKind::None => div().p_4().child("此请求没有正文").into_any_element(),
                BodyKind::Urlencoded | BodyKind::Multipart => {
                    self.api_rows_view("form", &e.form, cx)
                }
                BodyKind::Binary => panel()
                    .child(
                        Button::new("api-binary-file")
                            .label(
                                r.body
                                    .path
                                    .as_ref()
                                    .and_then(|p| p.file_name())
                                    .map(|p| p.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| "选择上传文件".into()),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.api_pick_upload(None, window, cx)
                            })),
                    )
                    .child("文件仅在当前会话关联，重启后需重新选择")
                    .into_any_element(),
                _ => Editor::new(&e.body).size_full().into_any_element(),
            }),
        );
        body.into_any_element()
    }
    fn api_auth_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let (Some(e), Some(r)) = (&self.api.editor, self.api.request()) else {
            return div().into_any_element();
        };
        let mut body = panel()
            .child(labeled("认证方式", Select::new(&e.auth_kind).small()))
            .child("密码、Token 与 API Key 的值仅在当前会话保留。显式 Authorization 请求头优先。");
        if r.auth.kind == AuthKind::Basic {
            body = body
                .child(labeled("用户名", Input::new(&e.username)))
                .child(labeled("密码", Input::new(&e.password)));
        }
        if matches!(r.auth.kind, AuthKind::Bearer | AuthKind::ApiKey) {
            body = body.child(labeled("Token / API Key", Input::new(&e.token)));
        }
        if r.auth.kind == AuthKind::ApiKey {
            body = body
                .child(labeled("参数名称", Input::new(&e.key_name)))
                .child(
                    Button::new("api-key-location")
                        .label(if r.auth.in_query {
                            "位置：Query"
                        } else {
                            "位置：Header"
                        })
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(id) = this.api.saved.active_request.clone() {
                                if let Some(r) =
                                    this.api.saved.requests.iter_mut().find(|r| r.id == id)
                                {
                                    r.auth.in_query = !r.auth.in_query;
                                    this.api.cancel();
                                }
                            }
                            this.persist(cx);
                            cx.notify();
                        })),
                );
        }
        body.into_any_element()
    }
    fn api_assertions_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(e) = &self.api.editor else {
            return div().into_any_element();
        };
        let mut body =
            panel()
                .id("api-assertions-scroll")
                .size_full()
                .overflow_y_scroll()
                .child(
                    Button::new("api-add-assertion")
                        .label("＋ 添加断言")
                        .small()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.api_add_row("assertion", window, cx)
                        })),
                );
        for (i, a) in e.assertions.iter().enumerate() {
            let target = a.expected.clone();
            let verdict =
                self.api.verdicts.get(&e.id).and_then(|v| {
                    v.get(e.assertions[..i].iter().filter(|a| a.value.enabled).count())
                });
            let mut row = div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .items_center()
                        .child(
                            Button::new(("api-assert-enabled", i))
                                .label(if a.value.enabled { "✓" } else { "○" })
                                .small()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(e) = &mut this.api.editor {
                                        e.assertions[i].value.enabled =
                                            !e.assertions[i].value.enabled;
                                        let id = e.id.clone();
                                        this.api_changed(Change::Request(id, false), window, cx);
                                    }
                                })),
                        )
                        .child(div().w(px(140.)).child(Select::new(&a.target).small()))
                        .child(div().w(px(150.)).child(Select::new(&a.operator).small()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&a.selector).small()),
                        )
                        .child(
                            Button::new(("api-assert-delete", i))
                                .label("×")
                                .small()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(e) = &mut this.api.editor {
                                        e.assertions.remove(i);
                                        let id = e.id.clone();
                                        this.api_changed(Change::Request(id, false), window, cx);
                                    }
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(div().flex_1().child(labeled(
                            "预期值（Header 名称或 JSONPath / XPath 填在上方）",
                            Input::new(&a.expected).small(),
                        )))
                        .child(
                            Button::new(("api-assert-expression", i))
                                .label("ƒ")
                                .small()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.api_expression(ExpressionTarget::Input(target.clone()), cx)
                                })),
                        ),
                );
            if let Some(v) = verdict.filter(|_| a.value.enabled) {
                let actual = api::expressions::display(&v.actual);
                let actual_copy = actual.clone();
                let expected = a.expected.clone();
                row = row
                    .child(div().text_size(px(11.)).child(format!(
                        "{} · 实际：{} · {}",
                        if v.passed { "通过" } else { "失败" },
                        actual,
                        v.message
                    )))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                Button::new(("api-actual-copy", i))
                                    .label("复制实际值")
                                    .small()
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            actual_copy.clone(),
                                        ))
                                    })),
                            )
                            .child(
                                Button::new(("api-actual-use", i))
                                    .label("用作预期值")
                                    .small()
                                    .on_click(cx.listener(move |_, _, window, cx| {
                                        expected.update(cx, |s, cx| {
                                            s.replace_all(actual.clone(), window, cx)
                                        })
                                    })),
                            ),
                    );
            }
            body = body.child(row);
        }
        body.into_any_element()
    }
    fn api_request_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let (Some(e), Some(r)) = (&self.api.editor, self.api.request()) else {
            return div().into_any_element();
        };
        panel()
            .size_full()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("api-private-request")
                            .label("整请求仅当前会话")
                            .small()
                            .selected(r.private)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(id) = this.api.saved.active_request.clone() {
                                    if let Some(r) =
                                        this.api.saved.requests.iter_mut().find(|r| r.id == id)
                                    {
                                        r.private = !r.private;
                                    }
                                }
                                this.persist(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("api-request-cookies")
                            .label("使用 Cookie")
                            .small()
                            .selected(r.cookies)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(id) = this.api.saved.active_request.clone() {
                                    if let Some(r) =
                                        this.api.saved.requests.iter_mut().find(|r| r.id == id)
                                    {
                                        r.cookies = !r.cookies;
                                        this.api.cancel();
                                    }
                                }
                                this.persist(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("api-request-redirects")
                            .label(match r.follow_redirects {
                                None => "重定向：默认",
                                Some(true) => "重定向：跟随",
                                Some(false) => "重定向：禁止",
                            })
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(id) = this.api.saved.active_request.clone() {
                                    if let Some(r) =
                                        this.api.saved.requests.iter_mut().find(|r| r.id == id)
                                    {
                                        r.follow_redirects = match r.follow_redirects {
                                            None => Some(true),
                                            Some(true) => Some(false),
                                            Some(false) => None,
                                        };
                                    }
                                }
                                this.persist(cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(labeled(
                "超时（毫秒，留空使用全局值）",
                Input::new(&e.timeout).small(),
            ))
            .child(labeled("请求说明", Editor::new(&e.description).h(px(120.))))
            .into_any_element()
    }
    fn api_expression_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let evaluation = Evaluation::new(&self.api.saved, &self.api.responses);
        let source = self.api.expression.read(cx).value();
        let preview = if source.is_empty() {
            "输入 ${…} 表达式，或选择变量和请求数据".into()
        } else {
            evaluation
                .expand(source.as_ref())
                .unwrap_or_else(|e| format!("{e:#}"))
        };
        let mut body = panel()
            .size_full()
            .id("api-expression-scroll")
            .overflow_y_scroll()
            .child(labeled("表达式", Input::new(&self.api.expression)))
            .child(div().text_size(px(12.)).child(format!("预览：{preview}")))
            .child(
                Button::new("api-expression-insert")
                    .label("插入到原字段光标处")
                    .small()
                    .disabled(self.api.expression_target.is_none())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.api_insert_expression(window, cx)),
                    ),
            );
        let mut vars = div().flex().flex_wrap().gap_1();
        for (i, name) in evaluation.variables.keys().enumerate() {
            let value = format!("${{{}}}", serde_json::to_string(name).unwrap());
            vars = vars.child(
                Button::new(("api-expr-variable", i))
                    .label(name.clone())
                    .small()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.api
                            .expression
                            .update(cx, |s, cx| s.set_value(value.clone(), window, cx))
                    })),
            );
        }
        body = body.child("环境变量").child(vars);
        for (i, (path, data)) in evaluation.resources.iter().enumerate() {
            let prefix = path
                .iter()
                .map(|s| serde_json::to_string(s).unwrap())
                .collect::<Vec<_>>()
                .join(".");
            let mut line = div().flex().flex_wrap().gap_1().child(path.join(" / "));
            for (j, (label, suffix)) in [
                ("请求 URL", "\"request\".\"uri\""),
                ("响应状态", "\"response\".\"status\".\"code\""),
                ("响应正文", "\"response\".\"body\""),
            ]
            .into_iter()
            .enumerate()
            {
                let value = format!("${{{prefix}.{suffix}}}");
                line = line.child(
                    Button::new(SharedString::from(format!("api-expr-reference-{i}-{j}")))
                        .label(label)
                        .small()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.api
                                .expression
                                .update(cx, |s, cx| s.set_value(value.clone(), window, cx))
                        })),
                );
            }
            if data.get("response").is_none() {
                line = line.child("尚无响应");
            }
            body = body.child(line);
        }
        let snippets = [
            "${timestamp()}",
            "${uuid()}",
            "${random(50)}",
            "${randomString(10, true, true, true)}",
            "${\"text\".base64()}",
            "${\"Text\".lower()}",
            "${\"Text\".upper()}",
            "${\"text\".length()}",
            "${\"text\".substring(0, 2)}",
            "${\"{}\".jsonPath(\"$\")}",
            "${\"<r/>\".xPath(\"/r\")}",
            "${\"text\".hmac(\"sha256\", \"secret\", \"Hex\")}",
            "${\"text\".sha(\"sha256\", \"Hex\")}",
            "${\"text\".md5()}",
            "${\"text\".string()}",
            "${\"1\".math(\"ADD\", \"2\")}",
            "${timestamp().addTime(\"DAY\", \"1\")}",
            "${timestamp().formatDate(\"TIMESTAMP\", \"ISO_8601\")}",
        ];
        let mut functions = div().flex().flex_wrap().gap_1();
        for (i, (name, snippet)) in api::expressions::FUNCTIONS.iter().zip(snippets).enumerate() {
            functions = functions.child(
                Button::new(("api-expr-function", i))
                    .label(*name)
                    .small()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.api
                            .expression
                            .update(cx, |s, cx| s.set_value(snippet, window, cx))
                    })),
            );
        }
        body.child("函数模板（可直接修改参数或串联函数）")
            .child(functions)
            .into_any_element()
    }
    fn api_response_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let response = self
            .api
            .saved
            .active_request
            .as_ref()
            .and_then(|id| self.api.responses.get(id));
        let mut root = div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(p.border);
        let mut views = div()
            .id("api-response-views")
            .px_4()
            .pb_2()
            .flex()
            .flex_none()
            .overflow_x_scroll()
            .items_center()
            .gap_1()
            .border_b_1()
            .border_color(p.border);
        for (i, (key, label)) in [
            ("pretty", "Pretty"),
            ("raw", "Raw"),
            ("hex", "Hex"),
            ("preview", "Preview"),
            ("headers", "响应头"),
            ("sent", "发送头"),
            ("results", "运行结果"),
            ("links", "链接"),
        ]
        .into_iter()
        .enumerate()
        {
            views = views.child(
                Button::new(("api-response-view", i))
                    .label(label)
                    .small()
                    .ghost()
                    .selected(self.api.response_view == key)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.api.response_view = key.into();
                        this.api_refresh_output(window, cx);
                        cx.notify();
                    })),
            );
        }
        let mut bar = div()
            .px_4()
            .py_2()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("响应"),
            );
        if let Some(r) = response {
            let color = if (200..400).contains(&r.status) {
                rgb(if self.workspace.dark {
                    0x78d9b0
                } else {
                    0x16835c
                })
            } else {
                rgb(if self.workspace.dark {
                    0xef96a3
                } else {
                    0xc3455b
                })
            };
            bar = bar
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(Hsla::from(color).opacity(0.1))
                        .text_color(color)
                        .text_size(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("{} {}", r.status, r.status_text)),
                )
                .child(div().text_size(px(10.)).text_color(p.muted).child(format!(
                    "{} ms · {} B",
                    r.duration_ms,
                    r.body.len()
                )));
        }
        bar = bar.child(div().flex_1());
        bar = bar
            .child(
                Button::new("api-response-copy")
                    .label("复制正文")
                    .small()
                    .ghost()
                    .disabled(response.is_none())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(r) = this
                            .api
                            .saved
                            .active_request
                            .as_ref()
                            .and_then(|id| this.api.responses.get(id))
                        {
                            cx.write_to_clipboard(ClipboardItem::new_string(api::preview::pretty(
                                r,
                            )));
                        }
                    })),
            )
            .child(
                Button::new("api-response-download")
                    .label("下载")
                    .small()
                    .ghost()
                    .disabled(response.is_none())
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(r) = this
                            .api
                            .saved
                            .active_request
                            .as_ref()
                            .and_then(|id| this.api.responses.get(id))
                        {
                            let bytes = r.body.clone();
                            this.api_save_bytes(bytes, "response.bin", window, cx);
                        }
                    })),
            )
            .child(
                Button::new("api-response-to-request")
                    .label("转请求体")
                    .small()
                    .ghost()
                    .disabled(response.is_none())
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(r) = this
                            .api
                            .saved
                            .active_request
                            .as_ref()
                            .and_then(|id| this.api.responses.get(id))
                            .cloned()
                        {
                            if let Some(id) = this.api.saved.active_request.clone() {
                                if let Some(request) =
                                    this.api.saved.requests.iter_mut().find(|r| r.id == id)
                                {
                                    let mime = r.header("content-type");
                                    if mime.starts_with("image/")
                                        || mime.contains("octet-stream")
                                        || mime.contains("pdf")
                                    {
                                        let path = this
                                            .preview_directory
                                            .path()
                                            .join(format!("api-body-{}.bin", api::id()));
                                        if let Err(error) = std::fs::write(&path, &r.body) {
                                            this.api.message = format!("创建请求体失败：{error}");
                                            this.api.error = true;
                                            cx.notify();
                                            return;
                                        }
                                        request.body = api::Body {
                                            kind: BodyKind::Binary,
                                            path: Some(path),
                                            ..api::Body::default()
                                        };
                                    } else {
                                        request.body.text = r.text();
                                        request.body.kind =
                                            if serde_json::from_str::<Value>(&r.text()).is_ok() {
                                                BodyKind::Json
                                            } else if mime.contains("xml") {
                                                BodyKind::Xml
                                            } else if mime.contains("html") {
                                                BodyKind::Html
                                            } else {
                                                BodyKind::Text
                                            };
                                    }
                                    if matches!(request.method.as_str(), "GET" | "HEAD") {
                                        request.method = "POST".into();
                                    }
                                }
                                this.api_open_request(&id, window, cx);
                            }
                        }
                    })),
            );
        root = root.child(bar).child(views);
        if response.is_none() && self.api.response_view != "results" {
            let message = self
                .api
                .steps
                .iter()
                .rev()
                .find(|step| Some(&step.request.id) == self.api.saved.active_request.as_ref())
                .and_then(|step| step.error.as_deref())
                .unwrap_or(if self.api.busy {
                    "正在等待本次响应…"
                } else {
                    "等待发送请求"
                });
            return root
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .p_4()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .text_color(p.muted)
                        .child(Icon::new(assets::IconName::Inbox).size(px(24.)))
                        .child(div().text_size(px(12.)).child(message.to_string()))
                        .when(!self.api.busy && message == "等待发送请求", |el| {
                            el.child(
                                div()
                                    .text_size(px(10.))
                                    .child("点击发送或按 Ctrl Enter，在这里查看响应"),
                            )
                        }),
                )
                .into_any_element();
        }
        if self.api.response_view == "links" {
            let mut links = panel()
                .id("api-response-links")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll();
            if let Some(response) = response {
                for (i, link) in api::preview::links(response).into_iter().enumerate() {
                    let url = link.url.clone();
                    links = links.child(
                        Button::new(("api-link-open", i))
                            .label(format!("{} · {}", link.label, link.url))
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.api_follow_link(&url, window, cx)
                            })),
                    );
                }
            }
            return root.child(links).into_any_element();
        }
        if self.api.response_view == "sent" {
            let mut sent = panel()
                .id("api-sent-headers")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll();
            if let Some(response) = response {
                for (i, (name, value)) in response.sent_headers.iter().enumerate() {
                    let name = name.clone();
                    let value = value.clone();
                    let disabled = matches!(name.as_str(), "host" | "content-length");
                    sent = sent.child(
                        Button::new(("api-sent-reuse", i))
                            .label(format!("{name}: {value}"))
                            .small()
                            .ghost()
                            .disabled(disabled)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(e) = &mut this.api.editor {
                                    e.raw = false;
                                    e.headers.retain(|r| {
                                        !r.name.read(cx).value().eq_ignore_ascii_case(&name)
                                    });
                                    let change = Change::Request(e.id.clone(), false);
                                    e.headers.push(row(
                                        ApiField::new(&name, &value),
                                        change.clone(),
                                        &mut e._subscriptions,
                                        window,
                                        cx,
                                    ));
                                    this.api_changed(change, window, cx);
                                }
                                cx.notify();
                            })),
                    );
                }
            }
            return root.child(sent).into_any_element();
        }
        if self.api.response_view == "results" {
            let mut list = panel()
                .id("api-run-results")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll();
            for (i, step) in self.api.steps.iter().enumerate() {
                let id = step.request.id.clone();
                list = list.child(
                    Button::new(("api-step-open", i))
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
                            this.api_open_request(&id, window, cx)
                        })),
                );
                for verdict in &step.verdicts {
                    list = list.child(div().text_size(px(11.)).child(format!(
                        "{} · 实际 {} · 预期 {} · {}",
                        if verdict.passed { "✓" } else { "×" },
                        api::expressions::display(&verdict.actual),
                        verdict.expected,
                        verdict.message
                    )));
                }
            }
            return root.child(list).into_any_element();
        }
        if self.api.response_view == "preview" {
            if let Some(path) = &self.api.image {
                return root
                    .child(
                        div()
                            .id("api-image-preview")
                            .flex_1()
                            .overflow_y_scroll()
                            .child(img(path.clone()).w_full()),
                    )
                    .into_any_element();
            }
            if let Some(r) = response {
                if r.header("content-type").contains("html") {
                    match api::preview::html(r) {
                        Ok(preview) => {
                            let weak = cx.entity().downgrade();
                            let mut body = panel()
                                .id("api-html-preview")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .child(
                                    TextView::html("api-safe-html", preview.html).on_link_click(
                                        move |url, _, window, cx| {
                                            let url = url.to_string();
                                            let _ = weak.update(cx, |this, cx| {
                                                this.api_follow_link(&url, window, cx)
                                            });
                                        },
                                    ),
                                );
                            for (i, form) in preview.forms.into_iter().enumerate() {
                                let request = form.request;
                                body = body.child(
                                    Button::new(("api-html-form", i))
                                        .label(format!("{} → 编辑请求", form.label))
                                        .small()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let r = request.clone();
                                            let id = r.id.clone();
                                            this.api.saved.requests.push(r);
                                            this.api_open_request(&id, window, cx);
                                        })),
                                )
                            }
                            return root.child(body).into_any_element();
                        }
                        Err(error) => {
                            return root
                                .child(div().p_3().child(format!("HTML 预览失败：{error:#}")))
                                .into_any_element();
                        }
                    }
                }
            }
            return root
                .child(
                    div()
                        .p_3()
                        .child("此媒体类型不支持预览，可使用 Raw / Hex 或下载原始响应。"),
                )
                .into_any_element();
        }
        let mut content = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(Editor::new(&self.api.output).readonly(true).size_full());
        if self.api.response_view == "pretty" {
            if let Some(r) = response {
                let text = r.text();
                let matcher = regex::Regex::new(r#"https?://[^\s\"<>]+"#).unwrap();
                let mut links = div().flex().flex_wrap().gap_1();
                for (i, m) in matcher.find_iter(&text).take(30).enumerate() {
                    let url = m.as_str().trim_end_matches([',', ')']).to_string();
                    let target = url.clone();
                    links = links.child(
                        Button::new(("api-body-link", i))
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
        root.child(content).into_any_element()
    }
    fn api_follow_link(&mut self, link: &str, window: &mut Window, cx: &mut Context<Self>) {
        let result = (|| -> Result<()> {
            let r = self.api.request().context("请先选择请求")?;
            let base = self
                .api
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
            if let Some(r) = self.api.saved.requests.iter_mut().find(|r| r.id == id) {
                r.method = "GET".into();
                r.body.kind = BodyKind::None;
                r.set_url(url.as_str());
            }
            self.api_open_request(&id, window, cx);
            Ok(())
        })();
        self.api.result(result);
        cx.notify();
    }
    fn api_resource_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(form) = &self.api.resource else {
            return div().into_any_element();
        };
        let mut body = panel()
            .id("api-resource-form")
            .size_full()
            .overflow_y_scroll()
            .child(labeled("名称", Input::new(&form.name)))
            .child(labeled("所在目录", Select::new(&form.parent)))
            .child(labeled("说明", Editor::new(&form.description).h(px(100.))));
        let mut actions = div()
            .flex()
            .gap_2()
            .child(
                Button::new("api-resource-save")
                    .label("保存")
                    .small()
                    .on_click(
                        cx.listener(|this, _, window, cx| this.api_save_resource(window, cx)),
                    ),
            )
            .child(
                Button::new("api-resource-dismiss")
                    .label("返回请求")
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| {
                        let id = this.api.saved.active_request.clone();
                        this.api.resource = None;
                        if let Some(id) = id {
                            this.api_open_request(&id, window, cx);
                        }
                        cx.notify();
                    })),
            );
        if let Some(id) = &form.id {
            let delete = id.clone();
            actions = actions.child(
                Button::new("api-resource-delete")
                    .label("删除")
                    .small()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.api_remove_resource(delete.clone(), window, cx)
                    })),
            );
            if self.api.saved.containers.iter().any(|c| &c.id == id) {
                let run = id.clone();
                actions = actions.child(
                    Button::new("api-container-run")
                        .label("执行全部请求")
                        .small()
                        .disabled(self.api.busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.api_run_container(&run, window, cx)
                        })),
                );
                let copy = id.clone();
                actions = actions.child(
                    Button::new("api-container-copy")
                        .label("复制目录")
                        .small()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let result = (|| -> Result<()> {
                                this.api.saved.duplicate_resource(&copy)?;
                                this.persist(cx);
                                Ok(())
                            })();
                            this.api.result(result);
                            cx.notify();
                        })),
                );
            }
        }
        body = body.child(actions);
        if let Some(c) = form
            .id
            .as_ref()
            .and_then(|id| self.api.saved.containers.iter().find(|c| &c.id == id))
        {
            if c.kind == ContainerKind::Scenario {
                body = body.child("场景按下列顺序执行，任一步失败即停止。拖入资源可加入场景。");
                let mut children: Vec<_> = self
                    .api
                    .saved
                    .requests
                    .iter()
                    .filter(|r| r.parent.as_ref() == Some(&c.id))
                    .map(|r| (r.id.clone(), r.name.clone()))
                    .collect();
                children.sort_by_key(|(id, _)| {
                    c.order.iter().position(|i| i == id).unwrap_or(usize::MAX)
                });
                for (i, (id, name)) in children.iter().enumerate() {
                    let up = id.clone();
                    let down = id.clone();
                    let parent_up = c.id.clone();
                    let parent_down = c.id.clone();
                    body = body.child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(format!("{}. {name}", i + 1))
                            .child(
                                Button::new(("api-step-up", i))
                                    .label("↑")
                                    .small()
                                    .disabled(i == 0)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.api_reorder(&parent_up, &up, -1, cx)
                                    })),
                            )
                            .child(
                                Button::new(("api-step-down", i))
                                    .label("↓")
                                    .small()
                                    .disabled(i + 1 == children.len())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.api_reorder(&parent_down, &down, 1, cx)
                                    })),
                            ),
                    );
                }
            } else {
                body = body.child("项目及服务中的请求按名称顺序执行。");
            }
        }
        body.into_any_element()
    }
    fn api_reorder(&mut self, parent: &str, id: &str, delta: isize, cx: &mut Context<Self>) {
        let all: Vec<_> = self
            .api
            .saved
            .requests
            .iter()
            .filter(|r| r.parent.as_deref() == Some(parent))
            .map(|r| r.id.clone())
            .chain(
                self.api
                    .saved
                    .containers
                    .iter()
                    .filter(|c| c.parent.as_deref() == Some(parent))
                    .map(|c| c.id.clone()),
            )
            .collect();
        if let Some(c) = self
            .api
            .saved
            .containers
            .iter_mut()
            .find(|c| c.id == parent)
        {
            for id in all {
                if !c.order.contains(&id) {
                    c.order.push(id);
                }
            }
            if let Some(index) = c.order.iter().position(|i| i == id) {
                let other = index.saturating_add_signed(delta);
                if other < c.order.len() {
                    c.order.swap(index, other);
                }
            }
        }
        self.api.cancel();
        self.persist(cx);
        cx.notify();
    }
    fn api_history_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let query = self.api.search.read(cx).value().to_lowercase();
        let mut body = panel()
            .id("api-history")
            .size_full()
            .overflow_y_scroll()
            .child(
                Button::new("api-history-clear")
                    .label("清空历史")
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.api.saved.history.clear();
                        this.api.history_responses.clear();
                        this.persist(cx);
                        cx.notify();
                    })),
            );
        let mut group = String::new();
        for (i, entry) in self.api.saved.history.iter().enumerate() {
            if !query.is_empty()
                && !entry.request.url.to_lowercase().contains(&query)
                && !entry.request.name.to_lowercase().contains(&query)
            {
                continue;
            }
            let current = format!(
                "{} · {}",
                entry.timestamp.get(..10).unwrap_or(&entry.timestamp),
                entry.request.url
            );
            if current != group {
                body = body.child(div().mt_3().text_size(px(12.)).child(current.clone()));
                group = current;
            }
            let history_id = entry.id.clone();
            let delete = entry.id.clone();
            let request = entry.request.clone();
            body = body.child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new(("api-history-open", i))
                            .label(format!(
                                "{} · {} {} · {} ms · {}",
                                entry.timestamp.get(11..19).unwrap_or_default(),
                                entry.request.method,
                                entry
                                    .status
                                    .map(|s| s.to_string())
                                    .unwrap_or_else(|| "网络失败".into()),
                                entry.duration_ms,
                                entry.outcome
                            ))
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let mut r = request.clone();
                                r.id = api::id();
                                r.parent = None;
                                let id = r.id.clone();
                                this.api.saved.requests.push(r);
                                if let Some(response) =
                                    this.api.history_responses.get(&history_id).cloned()
                                {
                                    this.api.responses.insert(id.clone(), response);
                                }
                                this.api_open_request(&id, window, cx);
                            })),
                    )
                    .child(
                        Button::new(("api-history-delete", i))
                            .label("删除")
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.api.saved.history.retain(|h| h.id != delete);
                                this.api.history_responses.remove(&delete);
                                this.persist(cx);
                                cx.notify();
                            })),
                    ),
            );
        }
        body.child(
            "重启后保留脱敏请求与执行摘要；完整响应只保留在当前会话。再次发送需要补齐敏感值。",
        )
        .into_any_element()
    }
    fn api_environments_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut root = div().size_full().flex().flex_col();
        let mut bar = div().p_2().flex().flex_wrap().gap_2().child(
            Button::new("api-env-new")
                .label("＋ 新建环境")
                .small()
                .on_click(cx.listener(|this, _, window, cx| {
                    let env = api::Environment {
                        id: api::id(),
                        name: "新建环境".into(),
                        variables: vec![],
                    };
                    let id = env.id.clone();
                    this.api.saved.environments.push(env);
                    this.api_open_environment(&id, window, cx);
                    this.persist(cx);
                })),
        );
        for (i, env) in self.api.saved.environments.iter().enumerate() {
            let id = env.id.clone();
            bar = bar.child(
                Button::new(("api-env-edit", i))
                    .label(env.name.clone())
                    .small()
                    .selected(
                        self.api
                            .environment
                            .as_ref()
                            .is_some_and(|e| e.id == env.id),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.api_open_environment(&id, window, cx)
                    })),
            );
        }
        root = root.child(bar);
        if let Some(e) = &self.api.environment {
            let id = e.id.clone();
            let copy = e.id.clone();
            root = root.child(
                div()
                    .px_2()
                    .pb_2()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(labeled("环境名称", Input::new(&e.name))),
                    )
                    .child(
                        Button::new("api-env-copy")
                            .label("复制环境")
                            .small()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(mut env) = this
                                    .api
                                    .saved
                                    .environments
                                    .iter()
                                    .find(|e| e.id == copy)
                                    .cloned()
                                {
                                    env.id = api::id();
                                    env.name.push_str(" 副本");
                                    let id = env.id.clone();
                                    this.api.saved.environments.push(env);
                                    this.api_open_environment(&id, window, cx);
                                    this.persist(cx);
                                }
                            })),
                    )
                    .child(
                        Button::new("api-env-delete")
                            .label("删除环境")
                            .small()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.api.saved.environments.retain(|e| e.id != id);
                                if this.api.saved.active_environment.as_ref() == Some(&id) {
                                    this.api.saved.active_environment = None;
                                }
                                this.api.environment = None;
                                this.api.cancel();
                                this.persist(cx);
                                cx.notify();
                            })),
                    ),
            );
            root = root.child(div().flex_1().min_h_0().child(self.api_rows_view(
                "environment",
                &e.rows,
                cx,
            )));
        } else {
            root = root.child(div().p_4().child("选择或新建一个环境，然后在顶部启用它。"));
        }
        root.into_any_element()
    }
    fn api_import_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut root = panel()
            .size_full()
            .child("导入 Talend / Postman / Swagger / OpenAPI / HAR")
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("api-import-file")
                            .label("选择文件")
                            .small()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.api_file_import(window, cx)),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.api.import_url).small()),
                    )
                    .child(
                        Button::new("api-import-fetch")
                            .label("读取 URL")
                            .small()
                            .disabled(self.api.busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.api_download_import(window, cx)
                            })),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(Editor::new(&self.api.source).size_full()),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("api-import-preview")
                            .label("预览导入")
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.api_import_preview(cx))),
                    )
                    .child(
                        Button::new("api-import-replace")
                            .label(if self.api.replace {
                                "同名项目：覆盖"
                            } else {
                                "同名项目：保留双方"
                            })
                            .small()
                            .selected(self.api.replace)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.api.replace = !this.api.replace;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("api-import-apply")
                            .label("确认导入")
                            .small()
                            .disabled(self.api.import.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.api_import_apply(cx))),
                    ),
            );
        if let Some(report) = &self.api.import {
            let mut preview = div()
                .id("api-import-report")
                .max_h(px(180.))
                .overflow_y_scroll()
                .text_size(px(12.))
                .child(format!(
                    "{}：{} 个请求、{} 个目录、{} 个环境",
                    report.format,
                    report.api.requests.len(),
                    report.api.containers.len(),
                    report.api.environments.len()
                ));
            for r in &report.api.requests {
                preview = preview.child(div().child(format!("{} · {}", r.method, r.name)));
            }
            for warning in &report.warnings {
                preview = preview.child(div().text_color(rgb(0xe4b76a)).child(warning.clone()));
            }
            root = root.child(preview);
        }
        root.into_any_element()
    }
    fn api_export_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut body =
            panel()
                .id("api-export-scroll")
                .size_full()
                .overflow_y_scroll()
                .child("导出为 Talend v6 仓库 JSON，敏感值会被移除。")
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("api-export-all")
                                .label("导出全部")
                                .small()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    match api::exchange::export(&this.api.saved, None) {
                                        Ok(source) => this.api_save_bytes(
                                            source.into_bytes(),
                                            "api-repository.json",
                                            window,
                                            cx,
                                        ),
                                        Err(error) => this.api.result(Err(error)),
                                    }
                                })),
                        )
                        .child(
                            Button::new("api-export-selected")
                                .label(format!("导出选择 ({})", self.api.export_ids.len()))
                                .small()
                                .disabled(self.api.export_ids.is_empty())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    match api::exchange::export_selected(
                                        &this.api.saved,
                                        &this.api.export_ids,
                                    ) {
                                        Ok(source) => this.api_save_bytes(
                                            source.into_bytes(),
                                            "api-selection.json",
                                            window,
                                            cx,
                                        ),
                                        Err(error) => this.api.result(Err(error)),
                                    }
                                })),
                        ),
                );
        for (i, (id, name)) in self
            .api
            .saved
            .containers
            .iter()
            .map(|c| (c.id.clone(), format!("目录 · {}", c.name)))
            .chain(self.api.saved.requests.iter().map(|r| {
                (
                    r.id.clone(),
                    format!("请求 · {}", self.api.saved.path(r).join(" / ")),
                )
            }))
            .chain(
                self.api
                    .saved
                    .environments
                    .iter()
                    .map(|e| (e.id.clone(), format!("环境 · {}", e.name))),
            )
            .enumerate()
        {
            let selected = self.api.export_ids.contains(&id);
            body = body.child(
                Button::new(("api-export-item", i))
                    .label(format!("{} {name}", if selected { "✓" } else { "○" }))
                    .small()
                    .ghost()
                    .selected(selected)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.api.export_ids.contains(&id) {
                            this.api.export_ids.retain(|i| i != &id);
                        } else {
                            this.api.export_ids.push(id.clone());
                        }
                        cx.notify();
                    })),
            );
        }
        body.into_any_element()
    }
    fn api_settings_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut body = panel()
            .child(labeled(
                "HTTP 方法（逗号分隔，可添加自定义方法）",
                Input::new(&self.api.setting_methods),
            ))
            .child(labeled(
                "默认超时（毫秒）",
                Input::new(&self.api.setting_timeout),
            ))
            .child(
                Button::new("api-setting-redirects")
                    .label(if self.api.saved.settings.follow_redirects {
                        "默认跟随重定向"
                    } else {
                        "默认禁止重定向"
                    })
                    .selected(self.api.saved.settings.follow_redirects)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.api.saved.settings.follow_redirects =
                            !this.api.saved.settings.follow_redirects;
                        this.persist(cx);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("api-setting-save")
                    .label("保存设置")
                    .on_click(cx.listener(|this, _, window, cx| {
                        let result = (|| -> Result<()> {
                            let methods: Vec<String> = this
                                .api
                                .setting_methods
                                .read(cx)
                                .value()
                                .split(',')
                                .map(|m| m.trim().to_uppercase())
                                .filter(|m| !m.is_empty())
                                .collect();
                            ensure!(!methods.is_empty(), "至少保留一个 HTTP 方法");
                            for method in &methods {
                                reqwest::Method::from_bytes(method.as_bytes())
                                    .context("HTTP 方法名称无效")?;
                            }
                            let timeout = this
                                .api
                                .setting_timeout
                                .read(cx)
                                .value()
                                .parse::<u64>()
                                .context("超时应为毫秒数")?;
                            ensure!(timeout > 0, "超时必须大于零");
                            this.api.saved.settings.methods = methods;
                            this.api.saved.settings.timeout_ms = timeout;
                            if let Some(id) = this.api.saved.active_request.clone() {
                                this.api_open_request(&id, window, cx);
                            }
                            this.persist(cx);
                            this.api.message = "API 设置已保存".into();
                            this.api.error = false;
                            Ok(())
                        })();
                        this.api.result(result);
                        cx.notify();
                    })),
            );
        body = body.child("默认响应视图");
        let mut views = div().flex().gap_2();
        for (i, view) in ["pretty", "raw", "hex", "preview"].into_iter().enumerate() {
            views = views.child(
                Button::new(("api-setting-view", i))
                    .label(view)
                    .selected(self.api.saved.settings.response_view == view)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.api.saved.settings.response_view = view.into();
                        this.persist(cx);
                        cx.notify();
                    })),
            );
        }
        body.child(views).child("TLS 证书验证始终开启。请求不会自动重试。Cookie、密码、Token 和完整响应只在当前会话保留。").into_any_element()
    }
    fn api_cookies_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut body = panel()
            .id("api-cookie-scroll")
            .size_full()
            .overflow_y_scroll()
            .child("独立 Cookie 会话，不读取 Chrome 登录态，关闭程序即清空。")
            .child(labeled("站点地址", Input::new(&self.api.cookie_url)))
            .child(labeled(
                "Cookie（Set-Cookie 格式，例如 session=…; Path=/）",
                Input::new(&self.api.cookie_value),
            ))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("api-cookie-add")
                            .label("添加 Cookie")
                            .small()
                            .on_click(cx.listener(|this, _, window, cx| {
                                let result = this.api.session.add_cookie(
                                    this.api.cookie_url.read(cx).value().as_ref(),
                                    this.api.cookie_value.read(cx).value().as_ref(),
                                );
                                if result.is_ok() {
                                    this.api
                                        .cookie_value
                                        .update(cx, |s, cx| s.set_value("", window, cx));
                                    this.api.message = "Cookie 已添加".into();
                                    this.api.error = false;
                                }
                                this.api.result(result);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("api-cookie-clear")
                            .label("清空全部 Cookie")
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.api.session.clear_cookies();
                                this.api.message = "Cookie 会话已清空".into();
                                cx.notify();
                            })),
                    ),
            );
        for (origin, value) in self.api.session.cookie_entries() {
            let name = value.split('=').next().unwrap_or_default();
            body = body.child(
                div()
                    .text_size(px(12.))
                    .child(format!("{origin} · {name}=••••••")),
            );
        }
        body.into_any_element()
    }
}
