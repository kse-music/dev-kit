use super::*;

impl ApiView<'_> {
    fn api_page_button(
        &self,
        index: usize,
        history: bool,
        label: &str,
        icon: assets::IconName,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let p = Palette::new(self.dark);
        let active = self.api.history.open == history;
        api_button(("api-page", index))
            .label(label.to_string())
            .icon(Icon::new(icon))
            .xsmall()
            .ghost()
            .selected(active)
            .flex_1()
            .min_w_0()
            .rounded_md()
            .text_size(ui_px(11.))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(if active { p.accent } else { p.muted })
            .bg(if active { p.tint } else { p.background })
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.api_actions().set_history_open(history, window, cx);
            }))
            .into_any_element()
    }
    fn api_repository_menu(&self, cx: &mut Context<Workbench>) -> AnyElement {
        let view = cx.entity().downgrade();
        api_button("api-repository-more")
            .accessibility_label(tr("请求库操作"))
            .icon(Icon::new(assets::IconName::EllipsisVertical))
            .tooltip(tr("请求库操作"))
            .small()
            .ghost()
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                menu.item(icon_menu_item(
                    &view,
                    "新建项目",
                    assets::IconName::FolderPlus,
                    |this, window, cx| {
                        this.api_actions().resource_form(
                            ResourceOperation::Create(ContainerKind::Project),
                            window,
                            cx,
                        );
                    },
                ))
                .separator()
                .item(icon_menu_item(
                    &view,
                    "导入集合",
                    assets::IconName::Upload,
                    |this, window, cx| {
                        this.api_actions().open_page(Page::Import, window, cx);
                    },
                ))
                .item(icon_menu_item(
                    &view,
                    "导出集合",
                    assets::IconName::Download,
                    |this, window, cx| {
                        this.api_actions().open_page(Page::Export, window, cx);
                    },
                ))
            })
            .into_any_element()
    }
    fn api_resource_menu(&self, entry: &TreeEntry, cx: &mut Context<Workbench>) -> AnyElement {
        let name = self
            .api
            .edited
            .as_ref()
            .filter(|request| entry.kind.is_none() && request.id == entry.id)
            .map_or(entry.name.as_str(), |request| request.name.as_str());
        api_button(SharedString::from(format!(
            "api-resource-more-{}",
            entry.id
        )))
        .accessibility_label(format!("{name}的更多操作"))
        .icon(Icon::new(assets::IconName::EllipsisVertical))
        .tooltip(tr("更多操作"))
        .ghost()
        .dropdown_menu_with_anchor(Anchor::TopRight, self.api_resource_popup(entry, cx))
        .into_any_element()
    }
    fn api_resource_popup(
        &self,
        entry: &TreeEntry,
        cx: &mut Context<Workbench>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static + use<>
    {
        let view = cx.entity().downgrade();
        let id = entry.id.clone();
        let kind = entry.kind;
        let busy = self.api.execution.busy;
        move |menu, _, _| {
            let delete = id.clone();
            let remove = icon_menu_item(
                &view,
                "删除",
                assets::IconName::Trash,
                move |this, window, cx| {
                    this.api_actions().resource_action(
                        ResourceAction::Delete,
                        delete.clone(),
                        window,
                        cx,
                    );
                },
            );
            let copy = id.clone();
            let duplicate = icon_menu_item(
                &view,
                "复制",
                assets::IconName::Copy,
                move |this, window, cx| {
                    this.api_actions().resource_form(
                        ResourceOperation::Copy(copy.clone()),
                        window,
                        cx,
                    );
                },
            );
            let Some(kind) = kind else {
                let source = id.clone();
                let rename = id.clone();
                return menu
                    .item(duplicate)
                    .item(icon_menu_item(
                        &view,
                        "移动",
                        assets::IconName::Shuffle,
                        move |this, window, cx| {
                            this.api_actions().resource_form(
                                ResourceOperation::Move(source.clone()),
                                window,
                                cx,
                            );
                        },
                    ))
                    .item(icon_menu_item(
                        &view,
                        "重命名",
                        assets::IconName::SquarePen,
                        move |this, window, cx| {
                            this.api_actions().resource_form(
                                ResourceOperation::Rename(rename.clone()),
                                window,
                                cx,
                            );
                        },
                    ))
                    .item(remove);
            };
            let parent = id.clone();
            let mut menu = menu.item(icon_menu_item(
                &view,
                "新建请求",
                assets::IconName::FilePlus,
                move |this, window, cx| {
                    this.api_new_request(Some(parent.clone()), window, cx);
                },
            ));
            if kind == ContainerKind::Project {
                let parent = id.clone();
                menu = menu.item(icon_menu_item(
                    &view,
                    "新建服务",
                    assets::IconName::FolderPlus,
                    move |this, window, cx| {
                        this.api.browser.selected_container = Some(parent.clone());
                        this.api_actions().resource_form(
                            ResourceOperation::Create(ContainerKind::Service),
                            window,
                            cx,
                        );
                    },
                ));
            }
            let edit = id.clone();
            let export = id.clone();
            let run = id.clone();
            let mut menu = menu
                .separator()
                .item(icon_menu_item(
                    &view,
                    if kind == ContainerKind::Project {
                        "重命名 / 说明"
                    } else {
                        "重命名 / 移动"
                    },
                    assets::IconName::SquarePen,
                    move |this, window, cx| {
                        this.api_actions().resource_form(
                            ResourceOperation::Edit(edit.clone()),
                            window,
                            cx,
                        );
                    },
                ))
                .item(duplicate);
            if kind == ContainerKind::Project {
                menu = menu.item(icon_menu_item(
                    &view,
                    "导出",
                    assets::IconName::Download,
                    move |this, window, cx| {
                        this.api_actions().open_page(Page::Export, window, cx);
                        this.api
                            .export
                            .as_mut()
                            .unwrap()
                            .projects
                            .push(export.clone());
                    },
                ));
            }
            menu.item(
                menu_item(&view, "执行全部请求", move |this, window, cx| {
                    this.api_actions().resource_action(
                        ResourceAction::Run,
                        run.clone(),
                        window,
                        cx,
                    );
                })
                .icon(display::action_icon(assets::IconName::Play, !busy))
                .disabled(busy),
            )
            .separator()
            .item(remove)
        }
    }
    pub(crate) fn api_explorer(&self, cx: &mut Context<Workbench>) -> AnyElement {
        let p = Palette::new(self.dark);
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
                    .id("api-sidebar-header")
                    .test_support()
                    .h(WORKSPACE_HEADER_HEIGHT)
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .px_3()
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
                    api_input(&self.api.browser.search)
                        .small()
                        .prefix(Icon::new(assets::IconName::Search).size(px(13.)))
                        .cleanable(true),
                ),
            );
        if self.api.history.open {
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
                        .text_size(ui_px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr("我的请求库")),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .child(
                            api_button("api-collapse-all")
                                .ghost()
                                .icon(Icon::new(assets::IconName::ChevronsDownUp))
                                .tooltip(tr("收起全部"))
                                .accessibility_label(tr("收起全部"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.api.collapse_tree(cx);
                                    cx.notify();
                                })),
                        )
                        .child(self.api_repository_menu(cx)),
                ),
        );
        let tree = div()
            .id("api-resource-tree")
            .test_support()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .px_2()
            .pb_3();
        if self.api.saved.containers.is_empty() {
            return body
                .child(
                    tree.child(
                        div()
                            .p_3()
                            .text_size(ui_px(11.))
                            .text_color(p.muted)
                            .child(tr("暂无项目，通过右侧菜单或工作区新建项目")),
                    ),
                )
                .into_any_element();
        }
        let query = self.api.browser.search.read(cx).value().to_lowercase();
        let searching = !query.is_empty();
        let collapsed = if searching {
            &self.api.browser.search_collapsed
        } else {
            &self.api.browser.collapsed
        };
        let rows = self
            .api
            .browser
            .request_tree
            .borrow_mut()
            .get_or_insert_with(|| RequestTree::new(&self.api.saved))
            .rows(&query, collapsed);
        if self.api.browser.reveal_request.take()
            && let Some(index) = rows
                .iter()
                .position(|row| Some(&row.entry.id) == self.api.saved.active_request.as_ref())
        {
            self.api
                .browser
                .tree_scroll
                .scroll_to_item(index, ScrollStrategy::Nearest);
        }
        let list = uniform_list(
            "api-resource-list",
            rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let view = this.api_view();
                rows[range]
                    .iter()
                    .map(|row| view.api_tree_row(row, searching, cx))
                    .collect()
            }),
        )
        .w_full()
        .flex_1()
        .min_h_0()
        .track_scroll(&self.api.browser.tree_scroll);
        body.child(tree.child(list)).into_any_element()
    }
}

impl ApiState {
    fn collapse_tree(&mut self, cx: &App) {
        self.browser.collapsed = self
            .saved
            .containers
            .iter()
            .map(|container| container.id.clone())
            .collect();
        if !self.browser.search.read(cx).value().is_empty() {
            self.browser
                .search_collapsed
                .clone_from(&self.browser.collapsed);
        }
    }
}

impl ApiView<'_> {
    fn api_tree_row(
        &self,
        row: &TreeRow,
        searching: bool,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let p = Palette::new(self.dark);
        let entry = &row.entry;
        let id = &entry.id;
        let name = &entry.name;
        let kind = entry.kind;
        let collapsed = row.collapsed;
        let active = if kind.is_some() {
            self.api.browser.selected_container.as_ref() == Some(id)
        } else {
            self.api.saved.active_request.as_ref() == Some(id) && self.api.resource.is_none()
        };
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
                    this.api.browser.toggle_container(&open, searching);
                    this.api.resource = None;
                    this.api.page = Page::Requests;
                    cx.notify();
                } else {
                    this.api_open_request(&open, None, window, cx);
                }
            }));
        if let Some(kind) = kind {
            let container_icon = match kind {
                ContainerKind::Project if collapsed => assets::IconName::FolderClosed,
                ContainerKind::Project => assets::IconName::FolderOpen,
                ContainerKind::Service => assets::IconName::Server,
            };
            content = content
                .child(
                    Icon::new(if collapsed {
                        assets::IconName::ChevronRight
                    } else {
                        assets::IconName::ChevronDown
                    })
                    .size(px(12.)),
                )
                .child(display::action_icon(container_icon, true).size(px(16.)));
        } else if let Some(method) = entry.method.as_deref() {
            content = content.child(method_badge(method, p, self.dark));
        }
        content = content.child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(ui_px(12.))
                .text_ellipsis()
                .child(name.to_owned()),
        );
        let mut item = div()
            .id(SharedString::from(format!("api-resource-{id}")))
            .test_support()
            .w_full()
            .pl(px((8 + row.depth * 18) as f32))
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
                    name: name.to_owned(),
                },
                |payload, _, _, cx| cx.new(|_| payload.clone()),
            );
        if kind.is_some() {
            let destination = id.clone();
            item = item
                .drag_over::<ApiDrag>(move |style, _, _, _| style.bg(p.tint))
                .on_drop(cx.listener(move |this, payload: &ApiDrag, _, cx| {
                    cx.stop_propagation();
                    let result = this
                        .api
                        .move_tree_resource(&payload.id, destination.clone());
                    this.api.result(result);
                    this.persist(cx);
                    cx.notify();
                }));
        }
        item.child(content)
            .child(self.api_resource_menu(entry, cx))
            .into_any_element()
    }
}
