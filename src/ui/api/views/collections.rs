use super::*;

fn collection_label(label: &str) -> Div {
    div()
        .text_size(ui_px(13.))
        .line_height(relative(1.3))
        .font_weight(FontWeight::SEMIBOLD)
        .child(tr(label).to_string())
}

fn collection_format_icon(format: CollectionFormat) -> assets::IconName {
    match format {
        CollectionFormat::Talend => assets::IconName::Layers,
        CollectionFormat::Postman => assets::IconName::Send,
        CollectionFormat::OpenApi => assets::IconName::FileCode,
        CollectionFormat::Har => assets::IconName::Globe,
    }
}

fn collection_format_picker(
    id: &'static str,
    selected: Option<CollectionFormat>,
    label: fn(CollectionFormat) -> &'static str,
    busy: bool,
    cx: &Context<Workbench>,
    select: fn(&mut Workbench, CollectionFormat, &mut Context<Workbench>),
) -> impl IntoElement + use<> {
    let view = cx.weak_entity();
    let width = ui_px(192.);
    let icon = selected.map_or(assets::IconName::List, collection_format_icon);
    api_button(id)
        .w(width)
        .h(ui_px(34.))
        .label(selected.map_or_else(|| tr("请选择导入类型"), label))
        .icon(display::action_icon(icon, !busy))
        .dropdown_caret(true)
        .outline()
        .disabled(busy)
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            CollectionFormat::ALL.into_iter().fold(
                menu.min_w(width)
                    .max_w(width)
                    .check_side(gpui_kit::component::Side::Right),
                |menu, format| {
                    menu.item(
                        icon_menu_item(
                            &view,
                            label(format),
                            collection_format_icon(format),
                            move |this, _, cx| {
                                select(this, format, cx);
                            },
                        )
                        .checked(selected == Some(format)),
                    )
                },
            )
        })
}

fn collection_format_panel(title: &str, picker: impl IntoElement, p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .px_3()
        .py_2()
        .rounded_md()
        .bg(p.background)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(collection_label(title))
                .child(picker),
        )
}

fn collection_choice(
    id: impl Into<ElementId>,
    label: &'static str,
    icon: assets::IconName,
    selected: bool,
    enabled: bool,
    p: Palette,
) -> Button {
    Button::new(id)
        .outline()
        .rounded_md()
        .flex_1()
        .min_w_0()
        .h(ui_px(36.))
        .px_3()
        .accessibility_label(label)
        .selected(selected)
        .disabled(!enabled)
        .when(selected, |button| {
            button
                .bg(p.tint)
                .border_color(p.accent)
                .text_color(p.accent)
        })
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap_2()
                .text_size(ui_px(13.))
                .child(
                    display::action_icon(icon, enabled)
                        .size(ui_px(16.))
                        .flex_none(),
                )
                .child(div().flex_1().min_w_0().text_ellipsis().child(label))
                .when(selected, |row| {
                    row.child(
                        display::action_icon(assets::IconName::Check, enabled)
                            .size(ui_px(14.))
                            .flex_none(),
                    )
                }),
        )
}

fn collection_submit(
    id: &'static str,
    label: &'static str,
    icon: assets::IconName,
    enabled: bool,
    cx: &App,
) -> Button {
    let icon = if enabled {
        let theme = Theme::global(cx);
        let color = display::action_icon_color(icon, theme.primary.l < 0.5)
            .mix_oklab(theme.primary_foreground, 0.75);
        Icon::new(icon).text_color(color)
    } else {
        display::action_icon(icon, false)
    };
    dialogs::button(id)
        .label(tr(label))
        .icon(icon)
        .primary()
        .disabled(!enabled)
}

impl ApiView<'_> {
    pub(super) fn api_import_view(&self, cx: &mut Context<Workbench>) -> AnyElement {
        let form = self.api.import.as_ref().unwrap();
        let p = Palette::new(self.dark);
        let busy = form.busy();
        let ready = form.format.is_some()
            && match form.source {
                Some(ImportSource::File) => form.file.is_some(),
                Some(ImportSource::Url) => !self.api.import_url.read(cx).value().trim().is_empty(),
                None => false,
            };
        let format_picker = collection_format_picker(
            "api-import-type",
            form.format,
            CollectionFormat::label,
            busy,
            cx,
            |this, format, cx| {
                if let Some(form) = &mut this.api.import {
                    form.format = Some(format);
                    this.api.transfer_error = None;
                    cx.notify();
                }
            },
        );
        let sources = div().flex().gap_2().children(
            [
                (
                    "api-import-local",
                    "本地文件",
                    assets::IconName::FolderOpen,
                    ImportSource::File,
                ),
                (
                    "api-import-online",
                    "在线地址",
                    assets::IconName::Link2,
                    ImportSource::Url,
                ),
            ]
            .into_iter()
            .map(|(id, label, icon, source)| {
                collection_choice(
                    id,
                    tr(label),
                    icon,
                    form.source == Some(source),
                    !busy && form.format.is_some(),
                    p,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = &mut this.api.import {
                        form.source = Some(source);
                        this.api.transfer_error = None;
                        cx.notify();
                    }
                }))
            }),
        );
        let mut source = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(collection_label("导入来源"))
            .child(sources);
        match form.source {
            Some(ImportSource::File) => {
                let file = form
                    .file
                    .as_deref()
                    .and_then(Path::file_name)
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| tr("未选择文件").into());
                source = source.child(
                    div()
                        .min_h(ui_px(44.))
                        .flex()
                        .items_center()
                        .gap_3()
                        .rounded_md()
                        .bg(p.background)
                        .border_1()
                        .border_color(p.border)
                        .px_3()
                        .child(
                            display::action_icon(assets::IconName::FileText, !busy)
                                .size(ui_px(16.)),
                        )
                        .child(
                            div()
                                .id("api-import-filename")
                                .test_support()
                                .aria_label(file.clone())
                                .flex_1()
                                .min_w_0()
                                .text_ellipsis()
                                .text_color(if form.file.is_some() { p.text } else { p.muted })
                                .child(file),
                        )
                        .child(
                            dialogs::button("api-import-file")
                                .label(tr("选择文件"))
                                .outline()
                                .flex_none()
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.api_actions().file_import(window, cx)
                                })),
                        ),
                );
            }
            Some(ImportSource::Url) => {
                source = source.child(
                    Input::new(&self.api.import_url)
                        .id("api-import-url")
                        .aria_label(tr("文档地址"))
                        .prefix(
                            display::action_icon(assets::IconName::Link2, !busy).size(ui_px(16.)),
                        )
                        .h(ui_px(40.))
                        .text_size(ui_px(13.))
                        .disabled(busy),
                );
            }
            None => {}
        }
        let body = dialogs::body()
            .child(collection_format_panel("导入类型", format_picker, p))
            .child(source)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .pt_2()
                    .border_t_1()
                    .border_color(p.border)
                    .child(
                        Checkbox::new("api-import-replace")
                            .label(tr("覆盖同名项目"))
                            .checked(form.replace)
                            .disabled(busy)
                            .on_change(cx.listener(|this, checked, _, cx| {
                                if let Some(form) = &mut this.api.import {
                                    form.replace = *checked;
                                    this.api.transfer_error = None;
                                    cx.notify();
                                }
                            })),
                    )
                    .when(form.replace, |options| {
                        options.child(
                            dialogs::description(cx)
                                .child(tr("覆盖将替换同名项目及其服务和请求。")),
                        )
                    }),
            );
        let submit = collection_submit(
            "api-import-apply",
            if form.worker.is_some() {
                "正在导入…"
            } else {
                "导入"
            },
            assets::IconName::Upload,
            ready && !busy,
            cx,
        )
        .on_click(cx.listener(|this, _, window, cx| this.api_actions().import_apply(window, cx)));
        self.api_collection_dialog(body, submit, cx)
    }

    pub(super) fn api_export_view(&self, cx: &mut Context<Workbench>) -> AnyElement {
        let form = self.api.export.as_ref().unwrap();
        let p = Palette::new(self.dark);
        let busy = form.save.is_some();
        let format = form.format;
        let format_picker = collection_format_picker(
            "api-export-format",
            Some(format),
            CollectionFormat::export_label,
            busy,
            cx,
            |this, format, cx| {
                if let Some(form) = &mut this.api.export {
                    form.format = format;
                    this.api.transfer_error = None;
                    cx.notify();
                }
            },
        );
        let mut projects: Vec<_> = self
            .api
            .saved
            .containers
            .iter()
            .filter(|container| container.kind == ContainerKind::Project)
            .collect();
        projects.sort_by(|left, right| left.name.cmp(&right.name));
        let selected = projects
            .iter()
            .filter(|project| form.projects.contains(&project.id))
            .count();
        let all_selected = selected > 0 && selected == projects.len();
        let count = format!("{} {selected} / {}", tr("已选项目"), projects.len());
        let ids: Vec<_> = projects.iter().map(|project| project.id.clone()).collect();
        let projects = div()
            .border_1()
            .border_color(p.border)
            .rounded_md()
            .overflow_hidden()
            .flex()
            .flex_col()
            .when(projects.is_empty(), |panel| {
                panel.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_2()
                        .p_5()
                        .text_color(p.muted)
                        .child(display::action_icon(assets::IconName::Inbox, true).size(ui_px(22.)))
                        .child(tr("没有可导出的项目")),
                )
            })
            .when(!projects.is_empty(), |panel| {
                panel
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px_3()
                            .py_2()
                            .bg(p.background)
                            .border_b_1()
                            .border_color(p.border)
                            .child(
                                Checkbox::new("api-export-toggle-all")
                                    .label(tr("全选"))
                                    .checked(all_selected)
                                    .disabled(busy)
                                    .on_change(cx.listener(move |this, checked, _, cx| {
                                        if let Some(form) = &mut this.api.export {
                                            form.projects =
                                                if *checked { ids.clone() } else { vec![] };
                                            this.api.transfer_error = None;
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                div()
                                    .id("api-export-count")
                                    .test_support()
                                    .aria_label(count.clone())
                                    .text_color(p.muted)
                                    .child(count),
                            ),
                    )
                    .child(
                        div()
                            .id("api-export-projects")
                            .test_support()
                            .max_h(ui_px(180.))
                            .overflow_y_scroll()
                            .p_1()
                            .children(projects.iter().map(|project| {
                                let id = project.id.clone();
                                let checked = form.projects.contains(&id);
                                Checkbox::new(format!("api-export-project-{id}"))
                                    .accessibility_label(project.name.clone())
                                    .checked(checked)
                                    .disabled(busy)
                                    .w_full()
                                    .px_2()
                                    .py_2()
                                    .when(checked, |row| row.bg(p.tint))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                display::action_icon(
                                                    assets::IconName::FolderClosed,
                                                    !busy,
                                                )
                                                .size(ui_px(16.)),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .text_ellipsis()
                                                    .child(project.name.clone()),
                                            ),
                                    )
                                    .on_change(cx.listener(move |this, checked, _, cx| {
                                        if let Some(form) = &mut this.api.export {
                                            if *checked {
                                                form.projects.push(id.clone());
                                            } else {
                                                form.projects.retain(|project| project != &id);
                                            }
                                            this.api.transfer_error = None;
                                            cx.notify();
                                        }
                                    }))
                            })),
                    )
            });
        let body = dialogs::body()
            .gap_4()
            .child(
                collection_format_panel("导出格式", format_picker, p)
                    .child(dialogs::description(cx).child(tr("敏感值会从导出文件中移除。")))
                    .when(format == CollectionFormat::OpenApi, |row| {
                        row.child(
                            dialogs::description(cx)
                                .child(tr("重复操作和自定义方法可通过 DevKit 扩展还原。")),
                        )
                    })
                    .when(format == CollectionFormat::Har, |row| {
                        row.child(
                            dialogs::description(cx)
                                .child(tr("HAR 导出保存的请求定义，不包含响应和耗时。")),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(collection_label("要导出的项目"))
                    .child(projects),
            );
        let submit = collection_submit(
            "api-export-selected",
            "导出",
            assets::IconName::Download,
            !busy && !form.projects.is_empty(),
            cx,
        )
        .on_click(cx.listener(|this, _, window, cx| this.api_actions().export_apply(window, cx)));
        self.api_collection_dialog(body, submit, cx)
    }

    fn api_collection_dialog(
        &self,
        body: Div,
        submit: Button,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let danger = cx.global::<Theme>().danger;
        let body = body.when_some(self.api.transfer_error.as_ref(), |body, error| {
            body.child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .rounded_md()
                    .border_1()
                    .border_color(danger.opacity(0.28))
                    .bg(danger.opacity(0.07))
                    .p_2()
                    .text_color(danger)
                    .child(
                        display::action_icon(assets::IconName::CircleAlert, true)
                            .size(ui_px(16.))
                            .flex_none(),
                    )
                    .child(
                        div()
                            .id("api-modal-message")
                            .test_support()
                            .aria_label(error.clone())
                            .flex_1()
                            .min_w_0()
                            .max_h(px(80.))
                            .overflow_y_scroll()
                            .child(error.clone()),
                    ),
            )
        });
        div()
            .flex_auto()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("api-collection-body")
                    .test_support()
                    .flex_auto()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
            .child(
                dialogs::footer(cx)
                    .id("api-collection-footer")
                    .test_support()
                    .child(
                        dialogs::button("api-collection-cancel")
                            .label(tr("取消"))
                            .ghost()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.api_actions().close_overlay();
                                this.api.focus(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(submit),
            )
            .into_any_element()
    }
}
