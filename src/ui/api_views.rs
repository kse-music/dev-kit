use super::*;
use gpui_kit::component::Selectable;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};

fn menu_item(
    view: &WeakEntity<Workbench>,
    label: &str,
    action: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::new(label.to_string()).on_click(move |_, window, cx| {
        let _ = view.update(cx, |this, cx| action(this, window, cx));
    })
}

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
        history: bool,
        label: &str,
        icon: assets::IconName,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let active = self.api.history_open == history;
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
                this.api.history_open = history;
                cx.notify();
            }))
            .into_any_element()
    }
    fn api_repository_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        Button::new("api-repository-more")
            .accessibility_label("请求库操作")
            .icon(Icon::new(assets::IconName::EllipsisVertical))
            .tooltip("请求库操作")
            .small()
            .ghost()
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let mut menu = menu
                    .item(menu_item(&view, "新建项目", |this, window, cx| {
                        this.api_resource_form(None, ContainerKind::Project, window, cx);
                    }))
                    .separator();
                for (page, label) in [
                    (Page::Environments, "环境管理"),
                    (Page::Import, "导入集合"),
                    (Page::Export, "导出集合"),
                    (Page::Settings, "工作区设置"),
                    (Page::Cookies, "Cookie 管理"),
                ] {
                    menu = menu.item(menu_item(&view, label, move |this, window, cx| {
                        this.api_open_page(page, window, cx);
                    }));
                }
                menu
            })
            .into_any_element()
    }
    fn api_resource_menu(
        &self,
        id: &str,
        trigger: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        let id = id.to_string();
        let kind = self
            .api
            .saved
            .containers
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.kind);
        let busy = self.api.busy;
        let draft = self.api.drafts.contains_key(&id);
        let name = self
            .api
            .saved
            .containers
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.name.clone())
            .or_else(|| {
                self.api
                    .saved
                    .requests
                    .iter()
                    .find(|r| r.id == id)
                    .map(|r| r.name.clone())
            })
            .unwrap_or_else(|| "资源".into());
        Button::new(trigger)
            .accessibility_label(format!("{name}的更多操作"))
            .icon(Icon::new(assets::IconName::EllipsisVertical))
            .tooltip("更多操作")
            .small()
            .ghost()
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                if draft {
                    let curl = id.clone();
                    let close = id.clone();
                    return menu
                        .item(menu_item(&view, "复制 cURL", move |this, window, cx| {
                            this.api_resource_action(
                                ResourceAction::Curl,
                                curl.clone(),
                                window,
                                cx,
                            );
                        }))
                        .item(menu_item(&view, "关闭草稿", move |this, window, cx| {
                            this.api_close_tab(&close, window, cx);
                        }));
                }
                let mut menu = menu;
                if kind.is_some() {
                    let parent = id.clone();
                    menu = menu.item(menu_item(&view, "新建请求", move |this, window, cx| {
                        this.api.selected_container = Some(parent.clone());
                        this.api_new_request(window, cx);
                    }));
                    if kind == Some(ContainerKind::Project) {
                        let parent = id.clone();
                        menu =
                            menu.item(menu_item(&view, "新建服务", move |this, window, cx| {
                                this.api.selected_container = Some(parent.clone());
                                this.api_resource_form(None, ContainerKind::Service, window, cx);
                            }));
                    }
                    menu = menu.separator();
                }
                let edit = id.clone();
                menu = menu.item(menu_item(
                    &view,
                    if kind == Some(ContainerKind::Project) {
                        "重命名 / 说明"
                    } else {
                        "重命名 / 移动"
                    },
                    move |this, window, cx| {
                        this.api_resource_form(
                            Some(edit.clone()),
                            kind.unwrap_or(ContainerKind::Project),
                            window,
                            cx,
                        );
                    },
                ));
                let copy = id.clone();
                menu = menu.item(menu_item(&view, "复制", move |this, window, cx| {
                    this.api_copy_resource_form(copy.clone(), window, cx);
                }));
                let export = id.clone();
                menu = menu.item(menu_item(&view, "导出", move |this, window, cx| {
                    this.api.export_ids = vec![export.clone()];
                    this.api_open_page(Page::Export, window, cx);
                }));
                if kind.is_some() {
                    let run = id.clone();
                    menu = menu.item(
                        menu_item(&view, "执行全部请求", move |this, window, cx| {
                            this.api_resource_action(ResourceAction::Run, run.clone(), window, cx);
                        })
                        .disabled(busy),
                    );
                } else {
                    let copy = id.clone();
                    menu = menu.item(menu_item(&view, "复制 cURL", move |this, window, cx| {
                        this.api_resource_action(ResourceAction::Curl, copy.clone(), window, cx);
                    }));
                }
                let delete = id.clone();
                menu.separator()
                    .item(menu_item(&view, "删除", move |this, window, cx| {
                        this.api_resource_action(
                            ResourceAction::Delete,
                            delete.clone(),
                            window,
                            cx,
                        );
                    }))
            })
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
                    .flex()
                    .flex_none()
                    .gap_1()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(p.border)
                    .child(self.api_page_button(1, true, "历史", assets::IconName::RotateCw, cx))
                    .child(self.api_page_button(
                        0,
                        false,
                        "请求库",
                        assets::IconName::Database,
                        cx,
                    )),
            )
            .child(
                div().p_3().child(
                    Input::new(&self.api.search)
                        .small()
                        .prefix(Icon::new(assets::IconName::Search).size(px(13.)))
                        .cleanable(true),
                ),
            );
        if self.api.history_open {
            return body.child(self.api_history_view(cx)).into_any_element();
        }
        body = body.child(
            div()
                .px_3()
                .pb_2()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .child(
                    Icon::new(assets::IconName::HardDrive)
                        .size(px(16.))
                        .text_color(p.muted),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("我的请求库"),
                )
                .child(self.api_repository_menu(cx)),
        );
        let mut tree = div()
            .id("api-resource-tree")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .pb_3();
        if self.api.saved.containers.is_empty() {
            tree = tree.child(
                div()
                    .p_3()
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child("暂无项目，通过右侧菜单或工作区新建项目"),
            );
        }
        tree = tree.children(self.api_tree(None, 0, cx));
        body = body.child(tree);
        body.into_any_element()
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
                    .filter(|r| {
                        query.is_empty()
                            || r.name.to_lowercase().contains(&query)
                            || r.url.to_lowercase().contains(&query)
                    })
                    .map(|r| (r.id.clone(), r.name.clone(), None)),
            )
            .collect();
        children.sort_by(|a, b| b.2.is_some().cmp(&a.2.is_some()).then(a.1.cmp(&b.1)));
        let mut rows = Vec::new();
        for (id, name, kind) in children {
            let active = if kind.is_some() {
                self.api.selected_container.as_ref() == Some(&id)
            } else {
                self.api.saved.active_request.as_ref() == Some(&id) && self.api.resource.is_none()
            };
            let collapsed = self.api.collapsed.contains(&id) && query.is_empty();
            let open = id.clone();
            let mut content = div()
                .id(SharedString::from(format!("api-resource-open-{id}")))
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    if kind.is_some() {
                        this.api.selected_container = Some(open.clone());
                        if this.api.collapsed.contains(&open) {
                            this.api.collapsed.retain(|id| id != &open);
                        } else {
                            this.api.collapsed.push(open.clone());
                        }
                        this.api.resource = None;
                        this.api.page = Page::Requests;
                        cx.notify();
                    } else {
                        this.api_open_request(&open, window, cx);
                    }
                }));
            if let Some(kind) = kind {
                content = content
                    .child(
                        Icon::new(if collapsed {
                            assets::IconName::ChevronRight
                        } else {
                            assets::IconName::ChevronDown
                        })
                        .size(px(12.)),
                    )
                    .child(
                        Icon::new(if kind == ContainerKind::Project {
                            assets::IconName::FolderClosed
                        } else {
                            assets::IconName::Folder
                        })
                        .size(px(16.))
                        .text_color(p.muted),
                    );
            } else if let Some(request) = self.api.saved.requests.iter().find(|r| r.id == id) {
                content = content.child(method_badge(&request.method, p, self.workspace.dark));
            }
            content = content.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.))
                    .text_ellipsis()
                    .child(name.clone()),
            );
            let mut item = div()
                .id(SharedString::from(format!("api-resource-{id}")))
                .test_support()
                .pl(px((8 + depth * 18) as f32))
                .pr_1()
                .h(px(36.))
                .rounded_md()
                .bg(if active { p.tint } else { p.background })
                .hover(move |style| style.bg(if active { p.tint } else { p.soft }))
                .flex()
                .items_center()
                .gap_1()
                .min_w_0()
                .on_drag(
                    ApiDrag {
                        id: id.clone(),
                        name,
                    },
                    |payload, _, _, cx| cx.new(|_| payload.clone()),
                );
            if kind.is_some() {
                let destination = id.clone();
                item = item
                    .drag_over::<ApiDrag>(move |style, _, _, _| style.bg(p.tint))
                    .on_drop(cx.listener(move |this, payload: &ApiDrag, window, cx| {
                        cx.stop_propagation();
                        let previous = this.api.saved.clone();
                        let result = this
                            .api
                            .saved
                            .move_resource(&payload.id, Some(destination.clone()));
                        if result.is_ok() {
                            this.api.cancel();
                            this.api.rewrite_draft_references(&previous);
                            if let Some(request) = this.api.request() {
                                this.api.editor = Some(RequestEditor::new(
                                    request,
                                    &this.api.saved.settings.methods,
                                    window,
                                    cx,
                                ));
                            }
                        }
                        this.api.result(result);
                        this.persist(cx);
                        cx.notify();
                    }));
            }
            rows.push(
                item.child(content)
                    .child(self.api_resource_menu(
                        &id,
                        format!("api-resource-more-{id}").into(),
                        cx,
                    ))
                    .into_any_element(),
            );
            if kind.is_some() && !collapsed {
                rows.extend(self.api_tree(Some(&id), depth + 1, cx));
            }
        }
        rows
    }
    pub(crate) fn api_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let (title, height, wide) = if let Some(form) = &self.api.resource {
            (
                if form.copy_from.is_some() {
                    "复制资源"
                } else if form.id.is_some() {
                    "资源设置"
                } else if form.kind == ContainerKind::Project {
                    "新建项目"
                } else {
                    "新建服务"
                },
                390.,
                false,
            )
        } else if let Some((action, _)) = &self.api.action {
            (
                match action {
                    ResourceAction::Delete => "删除 API 资源",
                    ResourceAction::Run => "执行全部请求",
                    ResourceAction::Curl => "复制 cURL",
                    ResourceAction::DeleteHistory => "删除历史记录",
                    ResourceAction::ClearHistory => "清空请求历史",
                    ResourceAction::CopyResponse => "复制响应正文",
                    ResourceAction::DownloadResponse => "下载响应",
                    ResourceAction::ResponseToBody => "转为请求体",
                    ResourceAction::CloseDraft => "请求尚未保存",
                    ResourceAction::CloseWorkspace => "仍有未保存的新请求",
                },
                if matches!(action, ResourceAction::Curl | ResourceAction::CopyResponse) {
                    430.
                } else {
                    240.
                },
                false,
            )
        } else {
            (
                match self.api.page {
                    Page::Environments => "环境管理",
                    Page::Import => "导入集合",
                    Page::Export => "导出集合",
                    Page::Settings => "工作区设置",
                    Page::Cookies => "Cookie 管理",
                    Page::Requests => unreachable!(),
                },
                560.,
                true,
            )
        };
        let content = if self.api.resource.is_some() {
            self.api_resource_view(cx)
        } else if self.api.action.is_some() {
            self.api_action_view(cx)
        } else {
            match self.api.page {
                Page::Environments => self.api_environments_view(cx),
                Page::Import => self.api_import_view(cx),
                Page::Export => self.api_export_view(cx),
                Page::Settings => self.api_settings_view(cx),
                Page::Cookies => self.api_cookies_view(cx),
                Page::Requests => unreachable!(),
            }
        };
        div()
            .id("api-modal-backdrop")
            .test_support()
            .absolute()
            .inset_0()
            .occlude()
            .bg(hsla(0., 0., 0., 0.45))
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("api-modal")
                    .test_support()
                    .track_focus(&self.api.dialog_focus)
                    .w(px(if wide { 760. } else { 560. }))
                    .h(px(height))
                    .max_w_full()
                    .max_h_full()
                    .rounded_lg()
                    .bg(p.panel)
                    .border_1()
                    .border_color(p.border)
                    .shadow_lg()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px_5()
                            .py_4()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap_3()
                            .border_b_1()
                            .border_color(p.border)
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(19.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                Button::new("api-modal-close")
                                    .icon(Icon::new(assets::IconName::Close))
                                    .accessibility_label("关闭弹窗")
                                    .tooltip("关闭（Esc）")
                                    .small()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.api_close_overlay(cx);
                                        this.api.focus(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("api-modal-content")
                            .test_support()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .child(content),
                    )
                    .when(!self.api.message.is_empty(), |dialog| {
                        dialog.child(
                            div()
                                .id("api-modal-message")
                                .px_4()
                                .py_2()
                                .flex_none()
                                .max_h(px(60.))
                                .overflow_y_scroll()
                                .text_size(px(11.))
                                .text_color(if self.api.error {
                                    rgb(0xe58b98).into()
                                } else {
                                    p.muted
                                })
                                .child(self.api.message.clone()),
                        )
                    }),
            )
            .into_any_element()
    }
    fn api_action_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let (action, id) = self.api.action.as_ref().unwrap();
        let name = self
            .api
            .request_by_id(id)
            .map(|r| r.name.as_str())
            .or_else(|| {
                self.api
                    .saved
                    .containers
                    .iter()
                    .find(|c| &c.id == id)
                    .map(|c| c.name.as_str())
            })
            .or_else(|| {
                self.api
                    .saved
                    .history
                    .iter()
                    .find(|h| &h.id == id)
                    .map(|h| h.request.name.as_str())
            })
            .unwrap_or("请求历史");
        let description = match action {
            ResourceAction::Delete => format!("确认删除“{name}”？项目或服务下的请求也会一并删除。"),
            ResourceAction::Run => format!(
                "按名称顺序执行“{name}”中的 {} 个请求？",
                self.api.saved.run_order(id).map(|r| r.len()).unwrap_or(0)
            ),
            ResourceAction::CloseDraft => {
                format!("“{name}”尚未保存。保存后加入请求库，或放弃这份草稿。")
            }
            ResourceAction::CloseWorkspace => format!(
                "还有 {} 份新请求草稿未保存，退出将丢失这些草稿。请继续编辑并手动保存，或放弃草稿后退出。",
                self.api.drafts.len()
            ),
            ResourceAction::Curl => "预览并复制当前会话的 cURL，内容可能包含认证信息。".into(),
            ResourceAction::DeleteHistory => {
                format!("确认删除“{name}”的这条执行记录？已保存的请求会保留。")
            }
            ResourceAction::ClearHistory => "确认清空全部执行记录？已保存的请求会保留。".into(),
            ResourceAction::CopyResponse => "预览并复制当前响应正文。".into(),
            ResourceAction::DownloadResponse => {
                "保存当前响应的原始字节，点击后选择文件保存位置。".into()
            }
            ResourceAction::ResponseToBody => {
                "使用当前响应替换请求正文？GET / HEAD 方法会改为 POST。".into()
            }
        };
        let mut body = div()
            .size_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_4()
            .child(div().text_size(px(13.)).child(description));
        if matches!(action, ResourceAction::Curl | ResourceAction::CopyResponse) {
            body = body.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(Editor::new(&self.api.action_output).size_full()),
            );
        } else {
            body = body.child(div().flex_1());
        }
        body.child(
            div()
                .flex_none()
                .flex()
                .justify_end()
                .gap_2()
                .when(matches!(action, ResourceAction::CloseDraft), |row| {
                    let id = id.clone();
                    row.child(
                        Button::new("api-close-save")
                            .label("保存并关闭")
                            .primary()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.api_save_request(&id, window, cx) {
                                    this.api_close_overlay(cx);
                                    this.api_finish_close_tab(&id, window, cx);
                                }
                            })),
                    )
                })
                .child(
                    Button::new("api-action-cancel")
                        .label("取消")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.api_close_overlay(cx);
                            this.api.focus(window, cx);
                        })),
                )
                .child(
                    Button::new("api-action-confirm")
                        .label(match action {
                            ResourceAction::Delete | ResourceAction::DeleteHistory => "删除",
                            ResourceAction::ClearHistory => "清空",
                            ResourceAction::Run => "执行",
                            ResourceAction::Curl | ResourceAction::CopyResponse => "复制",
                            ResourceAction::DownloadResponse => "选择保存位置",
                            ResourceAction::ResponseToBody => "替换请求体",
                            ResourceAction::CloseDraft => "不保存",
                            ResourceAction::CloseWorkspace => "放弃并退出",
                        })
                        .primary()
                        .when(
                            matches!(
                                action,
                                ResourceAction::Delete
                                    | ResourceAction::DeleteHistory
                                    | ResourceAction::ClearHistory
                            ),
                            |button| button.danger(),
                        )
                        .disabled(
                            self.api.error
                                || matches!(action, ResourceAction::Run) && self.api.busy,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.api_confirm_resource_action(window, cx)
                        })),
                ),
        )
        .into_any_element()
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
        let content = self.api_request_view(cx);
        root = root.child(div().flex_1().min_h_0().min_w_0().child(content));
        if !self.api_modal_open() && !self.api.message.is_empty() {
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
            if let Some(r) = self.api.request_by_id(id) {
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
                                .label(format!(
                                    "{}{}",
                                    r.name,
                                    if self.api.drafts.contains_key(id) {
                                        " *"
                                    } else {
                                        ""
                                    }
                                ))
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
                                        .child(if self.api.saved.containers.is_empty() {
                                            "先创建你的 API 项目"
                                        } else {
                                            "选择请求开始调试"
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(p.muted)
                                        .text_center()
                                        .child(
                                            "项目下可创建请求和服务文件夹，通过各行右侧菜单管理",
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_3()
                                .child(
                                    Button::new("api-empty-new-project")
                                        .icon(Icon::new(assets::IconName::Plus))
                                        .label("新建项目")
                                        .primary()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.api_resource_form(
                                                None,
                                                ContainerKind::Project,
                                                window,
                                                cx,
                                            )
                                        })),
                                )
                                .child(
                                    Button::new("api-empty-import")
                                        .icon(Icon::new(assets::IconName::Upload))
                                        .label("导入集合")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.api_open_page(Page::Import, window, cx);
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
        root = root.child(
            div()
                .px_4()
                .pt_4()
                .pb_2()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&e.name).h(px(36.))),
                )
                .when(self.api.drafts.contains_key(&r.id), |row| {
                    let id = r.id.clone();
                    row.child(
                        Button::new("api-save-request")
                            .label("保存")
                            .w(px(100.))
                            .h(px(36.))
                            .icon(Icon::new(assets::IconName::Save))
                            .primary()
                            .tooltip("保存新请求到请求库")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.api_save_request(&id, window, cx);
                            })),
                    )
                })
                .child(self.api_resource_menu(&r.id, "api-request-more".into(), cx)),
        );
        root = root.child(
            div()
                .px_4()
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
                                if let Some(r) = this.api.request_mut(&id) {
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
                                if let Some(r) = this.api.request_mut(&id) {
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
                                    if let Some(r) = this.api.request_mut(&id) {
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
                                    if let Some(r) = this.api.request_mut(&id) {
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
                                    if let Some(r) = this.api.request_mut(&id) {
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
        let runtime = self.api.runtime();
        let evaluation = Evaluation::new(&runtime, &self.api.responses);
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
        let view = cx.entity().downgrade();
        bar = bar.child(
            Button::new("api-response-more")
                .accessibility_label("响应操作")
                .icon(Icon::new(assets::IconName::EllipsisVertical))
                .tooltip("响应操作")
                .small()
                .ghost()
                .disabled(response.is_none())
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                    let mut menu = menu;
                    for (label, action) in [
                        ("复制正文", ResourceAction::CopyResponse),
                        ("下载", ResourceAction::DownloadResponse),
                        ("转请求体", ResourceAction::ResponseToBody),
                    ] {
                        menu = menu.item(menu_item(&view, label, move |this, window, cx| {
                            if let Some(id) = this.api.saved.active_request.clone() {
                                this.api_resource_action(action, id, window, cx);
                            }
                        }));
                    }
                    menu
                }),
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
                                            let mut r = request.clone();
                                            r.parent = this.api.request_parent();
                                            if r.parent.is_none() {
                                                this.api_resource_form(
                                                    None,
                                                    ContainerKind::Project,
                                                    window,
                                                    cx,
                                                );
                                                return;
                                            }
                                            let id = r.id.clone();
                                            this.api.drafts.insert(id.clone(), r);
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
    pub(super) fn api_response_to_body(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(r) = self.api.responses.get(id).cloned() {
            if let Some(request) = self.api.request_mut(&id) {
                let mime = r.header("content-type");
                if mime.starts_with("image/")
                    || mime.contains("octet-stream")
                    || mime.contains("pdf")
                {
                    let path = self
                        .preview_directory
                        .path()
                        .join(format!("api-body-{}.bin", api::id()));
                    if let Err(error) = std::fs::write(&path, &r.body) {
                        self.api.message = format!("创建请求体失败：{error}");
                        self.api.error = true;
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
                    request.body.kind = if serde_json::from_str::<Value>(&r.text()).is_ok() {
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
            self.api_open_request(id, window, cx);
        }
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
            if let Some(r) = self.api.request_mut(&id) {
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
        let body = panel()
            .id("api-resource-form")
            .size_full()
            .overflow_y_scroll()
            .child(labeled("名称", Input::new(&form.name)))
            .when(
                form.parents.len() > 1 || form.parents.first().is_some_and(Option::is_some),
                |body| body.child(labeled("所在目录", Select::new(&form.parent))),
            )
            .child(labeled("说明", Editor::new(&form.description).h(px(100.))));
        let actions = div()
            .flex_none()
            .flex()
            .justify_end()
            .gap_2()
            .child(
                Button::new("api-resource-dismiss")
                    .label("取消")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.api_close_overlay(cx);
                        this.api.focus(window, cx);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("api-resource-save")
                    .label("保存")
                    .primary()
                    .on_click(
                        cx.listener(|this, _, window, cx| this.api_save_resource(window, cx)),
                    ),
            );
        body.child(actions).into_any_element()
    }
    fn api_history_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let query = self.api.search.read(cx).value().to_lowercase();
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
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("请求历史"),
                    )
                    .child(
                        Button::new("api-history-more")
                            .icon(Icon::new(assets::IconName::EllipsisVertical))
                            .accessibility_label("历史操作")
                            .tooltip("历史操作")
                            .small()
                            .ghost()
                            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                                menu.item(menu_item(&view, "清空历史", |this, window, cx| {
                                    this.api_resource_action(
                                        ResourceAction::ClearHistory,
                                        String::new(),
                                        window,
                                        cx,
                                    );
                                }))
                            }),
                    ),
            );
        let mut list = div()
            .id("api-history-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2();
        let mut group = String::new();
        let mut count = 0;
        for (i, entry) in self.api.saved.history.iter().enumerate() {
            let address = self
                .api
                .history_responses
                .get(&entry.id)
                .map(|r| r.url.as_str())
                .unwrap_or(&entry.request.url);
            if !query.is_empty()
                && !address.to_lowercase().contains(&query)
                && !entry.request.url.to_lowercase().contains(&query)
                && !entry.request.name.to_lowercase().contains(&query)
            {
                continue;
            }
            count += 1;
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
                        .text_size(px(10.))
                        .text_color(p.muted)
                        .text_ellipsis()
                        .child(origin.clone()),
                );
                group = origin;
            }
            let open = entry.id.clone();
            let remove = entry.id.clone();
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
                                this.api_restore_history(&open, window, cx)
                            }))
                            .child(method_badge(&entry.request.method, p, self.workspace.dark))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(px(12.))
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
                                                    .text_size(px(10.))
                                                    .text_color(color)
                                                    .child(status),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.))
                                                    .text_color(p.muted)
                                                    .child(duration),
                                            ),
                                    )
                                    .child(
                                        div().text_size(px(9.)).text_color(p.muted).child(
                                            entry
                                                .timestamp
                                                .get(..19)
                                                .unwrap_or(&entry.timestamp)
                                                .replace('T', " "),
                                        ),
                                    ),
                            ),
                    )
                    .child(
                        Button::new(("api-history-more", i))
                            .icon(Icon::new(assets::IconName::EllipsisVertical))
                            .accessibility_label(format!("{}的历史操作", entry.request.name))
                            .small()
                            .ghost()
                            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                                let remove = remove.clone();
                                menu.item(menu_item(
                                    &view,
                                    "删除记录",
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
        if count == 0 {
            list = list.child(div().p_4().text_size(px(12.)).text_color(p.muted).child(
                if query.is_empty() {
                    "暂无请求历史"
                } else {
                    "没有匹配的历史记录"
                },
            ));
        }
        body = body.child(list);
        body.into_any_element()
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
