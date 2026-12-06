use super::*;
use gpui_kit::base::Popup;
use gpui_kit::component::Selectable;
use gpui_kit::component::button::DropdownButton;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use std::collections::HashMap;

struct ApiTreeItem<'a> {
    id: &'a str,
    name: &'a str,
    kind: Option<ContainerKind>,
    request: Option<&'a api::Request>,
}

type ApiTreeChildren<'a> = HashMap<Option<&'a str>, Vec<ApiTreeItem<'a>>>;

fn menu_item(
    view: &WeakEntity<Workbench>,
    label: &str,
    action: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::new(tr(label).to_string()).on_click(move |_, window, cx| {
        let _ = view.update(cx, |this, cx| action(this, window, cx));
    })
}

fn icon_menu_item(
    view: &WeakEntity<Workbench>,
    label: &str,
    icon: assets::IconName,
    action: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> PopupMenuItem {
    menu_item(view, label, action).icon(display::action_icon(icon, true))
}

fn panel() -> Div {
    div().flex().flex_col().gap_3().p_4().min_w_0()
}
fn remember_api_split(
    preference: fn(&mut SavedApi) -> &mut Option<f32>,
    cx: &Context<Workbench>,
) -> impl Fn(&Entity<ResizableState>, &mut Window, &mut App) + 'static {
    cx.listener(move |this, layout: &Entity<ResizableState>, _, cx| {
        let Some(size) = layout.read(cx).sizes().first().map(|size| size.as_f32()) else {
            return;
        };
        let saved = preference(&mut this.api.saved);
        if *saved != Some(size) {
            *saved = Some(size);
            this.persist(cx);
        }
    })
}
fn api_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .small()
        .h(px(28.))
        .text_size(ui_px(12.))
        .flex_none()
}
fn api_action_button(id: &'static str, label: &'static str, icon: assets::IconName) -> Button {
    let label = tr(label);
    api_button(id)
        .w(px(80.))
        .h(px(32.))
        .accessibility_label(label)
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .text_size(ui_px(12.))
                .child(Icon::new(icon).size(px(13.)))
                .child(label),
        )
}
fn api_input(state: &Entity<InputState>) -> Input {
    Input::new(state).small().h_7().text_size(ui_px(12.))
}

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

fn api_list_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    let label = label.into();
    api_button(id).accessibility_label(label.clone()).child(
        div()
            .flex_1()
            .min_w_0()
            .text_left()
            .text_size(ui_px(12.))
            .text_ellipsis()
            .child(label),
    )
}
fn section_title(label: &str, p: Palette) -> Div {
    div()
        .text_size(ui_px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.muted)
        .child(tr(label).to_string())
}
fn hint(label: &str, p: Palette) -> Div {
    div()
        .text_size(ui_px(11.))
        .text_color(p.muted)
        .child(tr(label).to_string())
}
fn labeled(label: &str, control: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .child(div().text_size(ui_px(11.)).child(tr(label).to_string()))
        .child(control)
        .into_any_element()
}
fn request_name_row(name: impl IntoElement, action: impl IntoElement) -> impl IntoElement {
    div()
        .id("api-request-name-row")
        .test_support()
        .px_4()
        .py_2()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .child(div().flex_1().min_w_0().child(name))
        .child(action)
}
fn request_address_row(
    method: impl IntoElement,
    address: impl IntoElement,
    action: impl IntoElement,
) -> impl IntoElement {
    div()
        .px_4()
        .pb_2()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .child(
            div()
                .id("api-request-address")
                .test_support()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id("api-request-method")
                        .test_support()
                        .w(px(120.))
                        .flex_none()
                        .child(method),
                )
                .child(div().flex_1().min_w_0().child(address)),
        )
        .child(action)
}
fn request_section_toolbar(
    leading: impl IntoElement,
    actions: impl IntoElement,
    p: Palette,
) -> impl IntoElement {
    div()
        .id("api-request-section-toolbar")
        .test_support()
        .h(px(44.))
        .px_4()
        .flex_none()
        .flex()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(p.border)
        .child(div().flex_1().min_w_0().child(leading))
        .child(actions)
}
fn request_section_list(id: impl Into<ElementId>) -> impl ParentElement + IntoElement {
    div()
        .id(id)
        .test_support()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .overflow_y_scroll()
        .px_4()
        .py_2()
}
fn request_text_editor(id: &'static str, editor: Editor, p: Palette) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .flex_1()
        .min_h_0()
        .mx_4()
        .my_2()
        .overflow_hidden()
        .rounded_md()
        .border_1()
        .border_color(p.border)
        .child(editor.size_full())
}
fn request_field_columns(
    environment: bool,
    enabled: impl IntoElement,
    name: impl IntoElement,
    value: impl IntoElement,
    actions: impl IntoElement,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .child(div().w(px(28.)).flex_none().child(enabled))
        .child(div().w(relative(0.3)).flex_none().min_w_0().child(name))
        .child(div().flex_1().min_w_0().child(value))
        .child(
            div()
                .w(px(if environment { 80. } else { 28. }))
                .flex_none()
                .child(actions),
        )
}
fn request_field_heading(environment: bool, p: Palette) -> Div {
    request_field_columns(
        environment,
        div(),
        section_title("名称", p)
            .id(("api-field-column", 0usize))
            .test_support(),
        section_title("值", p)
            .id(("api-field-column", 1usize))
            .test_support(),
        div(),
    )
    .h(px(28.))
    .flex_none()
    .rounded_sm()
    .bg(p.background)
}
fn path_parameter_row(name: &str, value: impl IntoElement, p: Palette) -> Div {
    request_field_columns(false, div(), Label::new(name.to_owned()), value, div())
        .flex_none()
        .py_1()
        .border_b_1()
        .border_color(p.border)
}
fn path_parameter_section(rows: Vec<Div>, p: Palette) -> impl IntoElement {
    div()
        .id("api-path-parameters")
        .test_support()
        .flex()
        .flex_col()
        .flex_none()
        .child(section_title("路径参数", p).px_2().pb_1())
        .children(rows)
        .child(section_title("查询参数", p).px_2().pt_3().pb_1())
}
fn assertion_columns(
    enabled: impl IntoElement,
    fields: [AnyElement; 4],
    delete: impl IntoElement,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .child(div().w(px(28.)).flex_none().child(enabled))
        .children(fields.map(|field| div().flex_1().min_w_0().child(field)))
        .child(div().w(px(28.)).flex_none().child(delete))
}
fn assertion_heading(p: Palette) -> Div {
    assertion_columns(
        div(),
        ["目标", "运算符", "选择器", "预期值"].map(|label| {
            section_title(label, p)
                .id((ElementId::from("api-assertion-column"), label))
                .test_support()
                .into_any_element()
        }),
        div(),
    )
    .h(px(28.))
    .flex_none()
    .rounded_sm()
    .bg(p.background)
}
fn assertion_result(v: &Verdict, p: Palette) -> Div {
    div()
        .ml(px(44.))
        .mr(px(44.))
        .mt_1()
        .px_2()
        .rounded_sm()
        .bg(p.background)
        .flex()
        .items_center()
        .gap_2()
        .child(
            hint(
                &format!(
                    "{} · {}：{} · {}",
                    tr(if v.passed { "通过" } else { "失败" }),
                    tr("实际"),
                    api::assertions::display(&v.actual),
                    v.message
                ),
                p,
            )
            .flex_1()
            .min_w_0(),
        )
}
fn request_row_toggle(id: impl Into<ElementId>, enabled: bool) -> Button {
    let (label, icon) = if enabled {
        ("停用", assets::IconName::SquareCheck)
    } else {
        ("启用", assets::IconName::Square)
    };
    api_button(id)
        .w(px(28.))
        .ghost()
        .selected(enabled)
        .icon(Icon::new(icon).size(px(14.)))
        .accessibility_label(label)
        .tooltip(label)
}
fn request_row_delete(id: impl Into<ElementId>) -> Button {
    api_button(id)
        .w(px(28.))
        .ghost()
        .icon(Icon::new(assets::IconName::Trash).size(px(14.)))
        .accessibility_label(tr("删除"))
        .tooltip(tr("删除"))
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
        .text_size(ui_px(10.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_center()
        .child(method.to_string())
}
fn response_header_rows<'a>(
    id: &'static str,
    headers: impl Iterator<Item = (&'a str, &'a str)>,
    p: Palette,
) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .flex_1()
        .min_h_0()
        .px_3()
        .py_2()
        .overflow_y_scroll()
        .font_family("Consolas")
        .text_size(ui_px(12.))
        .children(headers.map(|(name, value)| {
            div()
                .flex()
                .items_start()
                .gap_2()
                .py_1()
                .border_b_1()
                .border_color(p.border)
                .child(Label::new(name.to_owned()).w(relative(0.38)).flex_none())
                .child(Label::new(value.to_owned()).flex_1().min_w_0())
        }))
}
fn history_timestamp(timestamp: &str) -> String {
    timestamp.get(..19).unwrap_or(timestamp).replace('T', " ")
}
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
        api_button(("api-page", index))
            .label(label.to_string())
            .icon(Icon::new(icon))
            .xsmall()
            .ghost()
            .selected(active)
            .flex_1()
            .min_w_0()
            .h(px(32.))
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
                this.api_set_history_open(history, window, cx);
            }))
            .into_any_element()
    }
    fn api_repository_menu(&self, cx: &mut Context<Self>) -> AnyElement {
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
                        this.api_resource_form(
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
                        this.api_open_page(Page::Import, window, cx);
                    },
                ))
                .item(icon_menu_item(
                    &view,
                    "导出集合",
                    assets::IconName::Download,
                    |this, window, cx| {
                        this.api_open_page(Page::Export, window, cx);
                    },
                ))
            })
            .into_any_element()
    }
    fn api_resource_menu(
        &self,
        id: &str,
        trigger: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = self
            .api
            .saved
            .containers
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.name.clone())
            .or_else(|| self.api.request_by_id(id).map(|r| r.name.clone()))
            .unwrap_or_else(|| "资源".into());
        api_button(trigger)
            .accessibility_label(format!("{name}的更多操作"))
            .icon(Icon::new(assets::IconName::EllipsisVertical))
            .tooltip(tr("更多操作"))
            .ghost()
            .dropdown_menu_with_anchor(Anchor::TopRight, self.api_resource_popup(id, cx))
            .into_any_element()
    }
    fn api_resource_popup(
        &self,
        id: &str,
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static + use<>
    {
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
        let unreadable = self.api.saved.request_is_unreadable(&id);
        move |menu, _, _| {
            let delete = id.clone();
            let remove = icon_menu_item(
                &view,
                "删除",
                assets::IconName::Trash,
                move |this, window, cx| {
                    this.api_resource_action(ResourceAction::Delete, delete.clone(), window, cx);
                },
            );
            if unreadable {
                return menu.item(remove);
            }
            let copy = id.clone();
            let duplicate = icon_menu_item(
                &view,
                "复制",
                assets::IconName::Copy,
                move |this, window, cx| {
                    this.api_resource_form(ResourceOperation::Copy(copy.clone()), window, cx);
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
                            this.api_resource_form(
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
                            this.api_resource_form(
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
                        this.api.selected_container = Some(parent.clone());
                        this.api_resource_form(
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
                        this.api_resource_form(ResourceOperation::Edit(edit.clone()), window, cx);
                    },
                ))
                .item(duplicate);
            if kind == ContainerKind::Project {
                menu = menu.item(icon_menu_item(
                    &view,
                    "导出",
                    assets::IconName::Download,
                    move |this, window, cx| {
                        this.api_open_page(Page::Export, window, cx);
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
                    this.api_resource_action(ResourceAction::Run, run.clone(), window, cx);
                })
                .icon(display::action_icon(assets::IconName::Play, !busy))
                .disabled(busy),
            )
            .separator()
            .item(remove)
        }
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
                    api_input(&self.api.search)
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
                                .on_click(cx.listener(|this, _, _, cx| this.api_collapse_tree(cx))),
                        )
                        .child(self.api_repository_menu(cx)),
                ),
        );
        let mut tree = div()
            .id("api-resource-tree")
            .test_support()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.api.tree_scroll)
            .px_2()
            .pb_3();
        if self.api.saved.containers.is_empty() {
            tree = tree.child(
                div()
                    .p_3()
                    .text_size(ui_px(11.))
                    .text_color(p.muted)
                    .child(tr("暂无项目，通过右侧菜单或工作区新建项目")),
            );
        }
        let query = self.api.search.read(cx).value().to_lowercase();
        let mut children = ApiTreeChildren::new();
        for container in &self.api.saved.containers {
            children
                .entry(container.parent.as_deref())
                .or_default()
                .push(ApiTreeItem {
                    id: &container.id,
                    name: &container.name,
                    kind: Some(container.kind),
                    request: None,
                });
        }
        for request in &self.api.saved.requests {
            children
                .entry(request.parent.as_deref())
                .or_default()
                .push(ApiTreeItem {
                    id: &request.id,
                    name: &request.name,
                    kind: None,
                    request: Some(request),
                });
        }
        let rows = self.api_tree(&mut children, None, 0, &query, cx);
        if self.api.reveal_request.take()
            && let Some(index) = rows
                .iter()
                .position(|(id, _)| Some(id) == self.api.saved.active_request.as_ref())
        {
            self.api.tree_scroll.scroll_to_item(index);
        }
        body.child(tree.children(rows.into_iter().map(|(_, row)| row)))
            .into_any_element()
    }
    fn api_collapse_tree(&mut self, cx: &mut Context<Self>) {
        self.api.collapsed = self
            .api
            .saved
            .containers
            .iter()
            .map(|container| container.id.clone())
            .collect();
        if !self.api.search.read(cx).value().is_empty() {
            self.api.search_collapsed.clone_from(&self.api.collapsed);
        }
        cx.notify();
    }
    fn api_tree<'a>(
        &self,
        children_by_parent: &mut ApiTreeChildren<'a>,
        parent: Option<&'a str>,
        depth: usize,
        query: &str,
        cx: &mut Context<Self>,
    ) -> Vec<(String, AnyElement)> {
        if depth > self.api.saved.containers.len() {
            return vec![];
        }
        let p = Palette::new(self.workspace.dark);
        let searching = !query.is_empty();
        let collapsed_containers = if searching {
            &self.api.search_collapsed
        } else {
            &self.api.collapsed
        };
        let mut children = children_by_parent.remove(&parent).unwrap_or_default();
        if searching {
            children.retain(|item| {
                item.request.is_none_or(|request| {
                    request.name.to_lowercase().contains(query)
                        || request.url.to_lowercase().contains(query)
                })
            });
        }
        children.sort_by(|a, b| {
            b.kind
                .is_some()
                .cmp(&a.kind.is_some())
                .then(a.name.cmp(b.name))
        });
        let mut rows = Vec::new();
        for ApiTreeItem {
            id: key,
            name,
            kind,
            request,
        } in children
        {
            let id = key.to_owned();
            let method = request.map(|request| request.method.as_str());
            let unreadable = self.api.saved.request_is_unreadable(&id);
            let active = if kind.is_some() {
                self.api.selected_container.as_ref() == Some(&id)
            } else {
                self.api.saved.active_request.as_ref() == Some(&id) && self.api.resource.is_none()
            };
            let collapsed = kind.is_some() && collapsed_containers.contains(&id);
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
                        let collapsed = if searching {
                            &mut this.api.search_collapsed
                        } else {
                            &mut this.api.collapsed
                        };
                        if collapsed.contains(&open) {
                            collapsed.retain(|id| id != &open);
                        } else {
                            collapsed.push(open.clone());
                        }
                        this.api.resource = None;
                        this.api.page = Page::Requests;
                        cx.notify();
                    } else {
                        this.api_open_request(&open, None, window, cx);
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
            } else if let Some(method) = method {
                content = content.child(method_badge(method, p, self.workspace.dark));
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
                .when(!unreadable, |item| {
                    item.on_drag(
                        ApiDrag {
                            id: id.clone(),
                            name: name.to_owned(),
                        },
                        |payload, _, _, cx| cx.new(|_| payload.clone()),
                    )
                });
            if kind.is_some() {
                let destination = id.clone();
                item = item
                    .drag_over::<ApiDrag>(move |style, _, _, _| style.bg(p.tint))
                    .on_drop(cx.listener(move |this, payload: &ApiDrag, _, cx| {
                        cx.stop_propagation();
                        let result = this
                            .api
                            .saved
                            .move_resource(&payload.id, Some(destination.clone()));
                        if result.is_ok() {
                            this.api.cancel();
                            if let Some(edited) =
                                this.api.edited.as_mut().filter(|r| r.id == payload.id)
                            {
                                edited.parent = Some(destination.clone());
                            }
                        }
                        this.api.result(result);
                        this.persist(cx);
                        cx.notify();
                    }));
            }
            rows.push((
                id.clone(),
                item.child(content)
                    .when(unreadable, |item| {
                        item.child(
                            div()
                                .pr_2()
                                .text_size(ui_px(11.))
                                .text_color(p.muted)
                                .child(tr("无法解密")),
                        )
                    })
                    .child(self.api_resource_menu(
                        &id,
                        format!("api-resource-more-{id}").into(),
                        cx,
                    ))
                    .into_any_element(),
            ));
            if kind.is_some() && !collapsed {
                rows.extend(self.api_tree(children_by_parent, Some(key), depth + 1, query, cx));
            }
        }
        rows
    }
    pub(crate) fn api_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let collection = matches!(self.api.page, Page::Import | Page::Export)
            && self.api.resource.is_none()
            && self.api.action.is_none();
        let (title, height, width) = if let Some(form) = &self.api.resource {
            (
                match form.operation {
                    ResourceOperation::SaveAs(_) | ResourceOperation::SaveHistoryAs(_) => {
                        tr("另存为")
                    }
                    ResourceOperation::Copy(_) => "复制资源",
                    ResourceOperation::Edit(_) => "资源设置",
                    ResourceOperation::Move(_) => tr("移动请求"),
                    ResourceOperation::Rename(_) => tr("重命名请求"),
                    ResourceOperation::Create(ContainerKind::Project) => "新建项目",
                    ResourceOperation::Create(ContainerKind::Service) => "新建服务",
                },
                None,
                460.,
            )
        } else if let Some((action, _)) = &self.api.action {
            (
                match action {
                    ResourceAction::Delete => "删除 API 资源",
                    ResourceAction::Run => "执行全部请求",
                    ResourceAction::Curl => tr("复制为 cURL"),
                    ResourceAction::DeleteHistory => "删除历史记录",
                    ResourceAction::ClearHistory => "清空请求历史",
                    ResourceAction::ClearHistoryRange => "删除日期范围内的历史",
                    ResourceAction::DownloadResponse { .. } => "下载响应",
                    ResourceAction::ResponseToBody => "转为请求体",
                    ResourceAction::LeaveRequest => "有未保存的更改",
                },
                if matches!(action, ResourceAction::Curl) {
                    Some(380.)
                } else {
                    None
                },
                480.,
            )
        } else {
            (
                match self.api.page {
                    Page::Environments => tr("环境管理"),
                    Page::Import => tr("导入集合"),
                    Page::Export => tr("导出集合"),
                    Page::Requests => unreachable!(),
                },
                match self.api.page {
                    Page::Environments => Some(
                        (280.
                            + self.api.environment.as_ref().map_or(0, |e| e.rows.len()) as f32
                                * 44.)
                            .clamp(300., 440.),
                    ),
                    Page::Import | Page::Export => None,
                    Page::Requests => unreachable!(),
                },
                match self.api.page {
                    Page::Environments => 800.,
                    Page::Import => 600.,
                    Page::Export => 540.,
                    Page::Requests => unreachable!(),
                },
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
                Page::Requests => unreachable!(),
            }
        };
        dialogs::overlay(cx)
            .id("api-modal-backdrop")
            .test_support()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                dialogs::surface(cx)
                    .id("api-modal")
                    .test_support()
                    .track_focus(&self.api.dialog_focus)
                    .w(px(width))
                    .when_some(height, |dialog, height| dialog.h(px(height)))
                    .child(
                        dialogs::header(title, cx).child(
                            dialogs::style_close(api_button("api-modal-close"))
                                .tooltip(format!(
                                    "{} · {}",
                                    tr("关闭"),
                                    self.shortcut_label(Shortcut::Close)
                                ))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.api_close_overlay();
                                    this.api.focus(window, cx);
                                    cx.notify();
                                })),
                        ),
                    )
                    .child(
                        div()
                            .id("api-modal-content")
                            .test_support()
                            .when(height.is_some(), |body| body.flex_1())
                            .min_h_0()
                            .min_w_0()
                            .when(collection, |body| body.flex().flex_col().overflow_hidden())
                            .when(!collection, |body| body.overflow_y_scroll())
                            .child(content),
                    )
                    .when(
                        !self.api.message.is_empty()
                            && self.api.import.is_none()
                            && self.api.export.is_none(),
                        |dialog| {
                            dialog.child(
                                div()
                                    .id("api-modal-message")
                                    .px_4()
                                    .py_2()
                                    .flex_none()
                                    .max_h(px(60.))
                                    .overflow_y_scroll()
                                    .text_size(ui_px(11.))
                                    .text_color(if self.api.error {
                                        rgb(0xe58b98).into()
                                    } else {
                                        p.muted
                                    })
                                    .child(self.api.message.clone()),
                            )
                        },
                    ),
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
                    .history_list
                    .data
                    .entries
                    .iter()
                    .find(|h| &h.id == id)
                    .map(|h| h.name.as_str())
            })
            .unwrap_or("请求历史");
        let description = match action {
            ResourceAction::Delete => format!("确认删除“{name}”？项目或服务下的请求也会一并删除。"),
            ResourceAction::Run => name.to_owned(),
            ResourceAction::LeaveRequest => format!("是否保存对“{name}”的更改？"),
            ResourceAction::Curl => tr("预览并复制当前会话的 cURL，内容可能包含认证信息。").into(),
            ResourceAction::DeleteHistory => {
                format!("确认删除“{name}”的这条执行记录？已保存的请求会保留。")
            }
            ResourceAction::ClearHistory => "确认清空全部执行记录？已保存的请求会保留。".into(),
            ResourceAction::ClearHistoryRange => self
                .api
                .history_list
                .dates
                .as_ref()
                .and_then(|dates| dates.applied)
                .map(|(start, end)| {
                    tr("删除从 {start} 到 {end} 的全部执行记录（含首尾两天）。")
                        .replace("{start}", &start.to_string())
                        .replace("{end}", &end.to_string())
                })
                .unwrap_or_default(),
            ResourceAction::DownloadResponse { .. } => "点击后选择响应正文的保存位置。".into(),
            ResourceAction::ResponseToBody => {
                "使用当前响应替换请求正文？GET / HEAD 方法会改为 POST。".into()
            }
        };
        let leaving = matches!(action, ResourceAction::LeaveRequest);
        let curl = matches!(action, ResourceAction::Curl);
        let body = dialogs::body()
            .when(curl, |body| body.flex_1().min_h_0())
            .child(dialogs::description(cx).child(description))
            .when_some(self.api.batch_plan.as_ref(), |body, plan| {
                body.child(
                    div()
                        .id("api-batch-requests")
                        .max_h(px(290.))
                        .overflow_y_scroll()
                        .children(plan.requests.iter().enumerate().map(
                            |(index, (request, enabled))| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div().flex_1().min_w_0().overflow_hidden().flex().child(
                                            div()
                                                .id(("api-batch-choice", index))
                                                .test_support()
                                                .child(
                                                    Checkbox::new(("api-batch-select", index))
                                                        .label(request.name.clone())
                                                        .checked(*enabled)
                                                        .on_change(cx.listener(
                                                            move |this, checked, _, cx| {
                                                                if let Some(plan) =
                                                                    &mut this.api.batch_plan
                                                                {
                                                                    plan.requests[index].1 =
                                                                        *checked;
                                                                    cx.notify();
                                                                }
                                                            },
                                                        )),
                                                ),
                                        ),
                                    )
                                    .children(
                                        [
                                            (
                                                "api-batch-up",
                                                "上移",
                                                assets::IconName::ChevronUp,
                                                index.checked_sub(1),
                                            ),
                                            (
                                                "api-batch-down",
                                                "下移",
                                                assets::IconName::ChevronDown,
                                                (index + 1 < plan.requests.len())
                                                    .then_some(index + 1),
                                            ),
                                        ]
                                        .into_iter()
                                        .map(
                                            |(id, label, icon, target)| {
                                                api_button((id, index))
                                                    .icon(Icon::new(icon))
                                                    .small()
                                                    .ghost()
                                                    .accessibility_label(tr(label))
                                                    .tooltip(tr(label))
                                                    .disabled(target.is_none())
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if let (Some(plan), Some(target)) =
                                                            (&mut this.api.batch_plan, target)
                                                        {
                                                            plan.requests.swap(index, target);
                                                            cx.notify();
                                                        }
                                                    }))
                                            },
                                        ),
                                    )
                            },
                        )),
                )
                .child(
                    div()
                        .id("api-batch-stop-choice")
                        .self_start()
                        .test_support()
                        .child(
                            Checkbox::new("api-batch-stop")
                                .label(tr("遇到失败停止"))
                                .checked(plan.stop_on_failure)
                                .on_change(cx.listener(|this, checked, _, cx| {
                                    if let Some(plan) = &mut this.api.batch_plan {
                                        plan.stop_on_failure = *checked;
                                        cx.notify();
                                    }
                                })),
                        ),
                )
            })
            .when(curl, |body| {
                body.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(Editor::new(&self.api.action_output).size_full()),
                )
            });
        div()
            .flex()
            .flex_col()
            .when(curl, |panel| panel.size_full())
            .child(body)
            .child(
                dialogs::footer(cx)
                    .child(
                        dialogs::button("api-action-cancel")
                            .ghost()
                            .label(tr("取消"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.api_close_overlay();
                                this.api.focus(window, cx);
                            })),
                    )
                    .child(
                        dialogs::button("api-action-confirm")
                            .label(match action {
                                ResourceAction::Delete | ResourceAction::DeleteHistory => "删除",
                                ResourceAction::ClearHistory => "清空",
                                ResourceAction::ClearHistoryRange => tr("删除"),
                                ResourceAction::Run => "执行",
                                ResourceAction::Curl => tr("复制"),
                                ResourceAction::DownloadResponse { .. } => "选择保存位置",
                                ResourceAction::ResponseToBody => "替换请求体",
                                ResourceAction::LeaveRequest => "放弃更改",
                            })
                            .when(!leaving, |button| button.primary())
                            .when(
                                matches!(
                                    action,
                                    ResourceAction::Delete
                                        | ResourceAction::DeleteHistory
                                        | ResourceAction::ClearHistory
                                        | ResourceAction::ClearHistoryRange
                                ),
                                |button| button.danger(),
                            )
                            .disabled(
                                self.api.error && !leaving
                                    || matches!(action, ResourceAction::Run)
                                        && (self.api.busy
                                            || self.api.batch_plan.as_ref().is_none_or(|plan| {
                                                !plan.requests.iter().any(|(_, enabled)| *enabled)
                                            })),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.api_confirm_resource_action(window, cx)
                            })),
                    )
                    .when(leaving, |row| {
                        row.child(
                            dialogs::button("api-close-save")
                                .label(tr("保存并继续"))
                                .primary()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.api_finish_navigation(true, window, cx);
                                })),
                        )
                    }),
            )
            .into_any_element()
    }
    fn api_project_bar(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let parent = match self.api.request() {
            Some(request) => request.parent.clone(),
            None => self.api.request_parent(),
        };
        let project = parent
            .as_deref()
            .and_then(|id| self.api.project_for_container(id));
        let bar = div()
            .h(px(36.))
            .flex_none()
            .px_4()
            .flex()
            .items_center()
            .gap_2()
            .bg(p.background)
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .id("api-project-name")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .when_some(project, |title, project| {
                        title.child(
                            Label::new(project.name.clone())
                                .truncate()
                                .text_color(p.muted),
                        )
                    }),
            );
        let Some(active) = self.api.saved.current_environment() else {
            return bar.child(
                api_button("api-environment-add")
                    .w(px(196.))
                    .rounded_full()
                    .icon(Icon::new(assets::IconName::Plus))
                    .label(tr("添加环境"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.api_new_environment(window, cx);
                    })),
            );
        };
        let view = cx.weak_entity();
        let selector = api_list_button("api-environment-switch", active.name.clone())
            .icon(Icon::new(assets::IconName::Eye))
            .w(px(196.))
            .rounded_full()
            .dropdown_caret(true)
            .tooltip(tr("运行环境"))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                let Some(owner) = view.upgrade() else {
                    return menu;
                };
                let mut menu = menu.min_w(px(196.)).scrollable(true);
                for env in &owner.read(cx).api.saved.environments {
                    let view = view.clone();
                    let id = env.id.clone();
                    menu = menu.item(PopupMenuItem::new(env.name.clone()).on_click(
                        move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| {
                                if this
                                    .api
                                    .saved
                                    .current_environment()
                                    .is_some_and(|env| env.id != id)
                                {
                                    this.api.saved.active_environment = Some(id.clone());
                                    this.api.cancel();
                                    this.persist(cx);
                                    cx.notify();
                                }
                            });
                        },
                    ));
                }
                menu.separator().item(
                    menu_item(&view, "添加环境", Workbench::api_new_environment)
                        .icon(Icon::new(assets::IconName::Plus)),
                )
            });
        bar.child(selector).child(
            api_button("api-environment-manage")
                .icon(Icon::new(assets::IconName::SquarePen))
                .accessibility_label(tr("环境管理"))
                .tooltip(tr("环境管理"))
                .ghost()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.api_open_page(Page::Environments, window, cx);
                })),
        )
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
            .text_size(ui_px(12.))
            .bg(p.panel);
        let selected = self.api.history_entry();
        let content = if let Some((detail, entry)) = self.api.history_detail.as_ref().zip(selected)
        {
            self.api_history_detail_view(detail, entry, p, cx)
        } else {
            root = root.child(self.api_project_bar(p, cx));
            self.api_request_view(cx)
        };
        root = root.child(div().flex_1().min_h_0().min_w_0().child(content));
        if self.api.history_load.is_some() {
            root = root.child(
                div()
                    .px_3()
                    .py_1()
                    .text_color(p.muted)
                    .child(tr("正在读取执行历史…")),
            );
        }
        if !self.api_modal_open() && !self.api.message.is_empty() {
            root = root.child(
                div()
                    .id("api-workspace-message")
                    .test_support()
                    .flex_none()
                    .px_3()
                    .py_1()
                    .max_h(px(84.))
                    .overflow_y_scroll()
                    .text_size(ui_px(11.))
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
        let root = div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col();
        if let Some(request) = self
            .api
            .request()
            .filter(|r| self.api.saved.request_is_unreadable(&r.id))
        {
            return root
                .child(
                    div()
                        .id("api-unreadable-request")
                        .test_support()
                        .p_6()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(div().text_size(ui_px(20.)).child(request.name.clone()))
                        .child(Label::new(format!("{} {}", request.method, request.url)).truncate())
                        .child(div().text_color(p.muted).child(tr(api::UNREADABLE_REQUEST))),
                )
                .into_any_element();
        }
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
                                            this.api_resource_form(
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
                                            this.api_open_page(Page::Import, window, cx);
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
    fn api_request_sections(&self, selected: &str, cx: &Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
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
                        if let Some(detail) = &mut this.api.history_detail {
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
    fn api_request_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let (Some(e), Some(r)) = (&self.api.editor, self.api.request()) else {
            return div().into_any_element();
        };
        let p = Palette::new(self.workspace.dark);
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
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.api_save_request(window, cx);
                    })),
            )
            .dropdown_menu(move |menu, _, _| {
                let save_as = menu_request.clone();
                let curl = menu_request.clone();
                menu.min_w(button_width)
                    .item(menu_item(&view, "另存为", move |this, window, cx| {
                        this.api_resource_form(
                            ResourceOperation::SaveAs(save_as.clone()),
                            window,
                            cx,
                        );
                    }))
                    .item(menu_item(
                        &view,
                        "复制为 cURL",
                        move |this, window, cx| {
                            this.api_resource_action(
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
        let send_action = if self.api.busy {
            api_action_button("api-cancel", "取消", assets::IconName::Square)
                .tooltip(tr("取消请求"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.api.cancel();
                    this.api.message = tr("请求已取消").into();
                    this.api.error = false;
                    cx.notify();
                }))
        } else {
            api_action_button("api-send", "发送", assets::IconName::Send)
                .tooltip(format!(
                    "{} · {}",
                    tr("发送请求"),
                    self.shortcut_label(Shortcut::Run)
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
    fn api_request_pane(&self, cx: &mut Context<Self>) -> AnyElement {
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
    fn api_request_panels(
        &self,
        content: AnyElement,
        history: Option<&api::History>,
        cx: &mut Context<Self>,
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
    fn api_add_field_button(&self, kind: &'static str, cx: &Context<Self>) -> Button {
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
            .on_click(cx.listener(move |this, _, window, cx| this.api_add_row(kind, window, cx)))
    }
    fn api_rows_view(
        &self,
        kind: &'static str,
        rows: &[Row],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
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
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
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
                    this.api_edit_row(kind, i, action, window, cx)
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
                            this.api_edit_row(kind, i, "file", window, cx)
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
                            this.api_edit_row(kind, i, "secret", window, cx)
                        })),
                )
            })
            .child(
                request_row_delete(format!("api-{kind}-delete-{i}")).on_click(cx.listener(
                    move |this, _, window, cx| this.api_edit_row(kind, i, "delete", window, cx),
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
                        this.api_edit_row(kind, i, "enabled", window, cx)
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
        cx: &mut Context<Self>,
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
                            this.api_pick_upload(Some(i), window, cx)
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
        cx: &mut Context<Self>,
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
                    this.api_show_header_suggestions(input_id);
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

        let p = Palette::new(self.workspace.dark);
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
                        this.api_choose_header_suggestion(&input, hint, window, cx);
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
                    this.api_choose_header_suggestion(&keyboard_input, candidate, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Cancel, _, cx| {
                this.api.header_suggestions = None;
                cx.notify();
            }))
            .content(list)
            .into_any_element()
    }
    fn api_headers_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(e) = &self.api.editor else {
            return div().into_any_element();
        };
        if !e.raw {
            return self.api_rows_view("headers", &e.headers, cx);
        }
        let p = Palette::new(self.workspace.dark);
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
    fn api_headers_toggle(&self, cx: &mut Context<Self>) -> Button {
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
                    this.api_changed(Change::Request(id, false), window, cx);
                }
                cx.notify();
            }))
    }
    fn api_body_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let (Some(e), Some(r)) = (&self.api.editor, self.api.request()) else {
            return div().into_any_element();
        };
        let p = Palette::new(self.workspace.dark);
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
                                        this.api_pick_upload(None, window, cx)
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
    fn api_assertions_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(e) = &self.api.editor else {
            return div().into_any_element();
        };
        let p = Palette::new(self.workspace.dark);
        let mut list = request_section_list("api-assertions-scroll");
        if e.assertions.is_empty() {
            list = list.child(hint(tr("暂无断言"), p).px_2().py_3());
        } else {
            list = list.child(assertion_heading(p));
        }
        for (i, a) in e.assertions.iter().enumerate() {
            let verdict =
                self.api.verdicts.get(&e.id).and_then(|v| {
                    v.get(e.assertions[..i].iter().filter(|a| a.value.enabled).count())
                });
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
                                this.api_changed(Change::Request(id, false), window, cx);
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
                                this.api_changed(Change::Request(id, false), window, cx);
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
    fn api_response_view(
        &self,
        history: Option<&api::History>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let response = match history {
            Some(entry) => entry.output.response.as_ref(),
            None => self
                .api
                .saved
                .active_request
                .as_ref()
                .and_then(|id| self.api.responses.get(id)),
        };
        let batch = history.is_none() && self.api.batch_run;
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
                        this.api_select_response_view(key, window, cx);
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
                    .on_click(cx.listener(|this, _, _, cx| this.api_copy_response_body(cx))),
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
                        let history = this.api.history_detail.is_some();
                        let id = if history {
                            &this.api.selected_history
                        } else {
                            &this.api.saved.active_request
                        };
                        if let Some(id) = id.clone() {
                            this.api_resource_action(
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
                                this.api_resource_action(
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
                                    this.api_select_response_view("hex", window, cx);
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
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        if response.is_none() && response_view != "results" {
            let message = if let Some(entry) = history {
                entry.output.error.as_deref().unwrap_or(tr("未收到响应"))
            } else {
                self.api
                    .saved
                    .active_request
                    .as_ref()
                    .and_then(|id| self.api.request_errors.get(id))
                    .map(String::as_str)
                    .unwrap_or(if self.api.busy || self.api.batch_response_load.is_some() {
                        "正在等待本次响应…"
                    } else {
                        "等待发送请求"
                    })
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
                    history.is_none() && !self.api.busy && message == "等待发送请求",
                    |el| {
                        el.child(
                            div().text_size(ui_px(10.)).child(
                                tr("点击发送或按 {key}，在这里查看响应")
                                    .replace("{key}", &self.shortcut_label(Shortcut::Run)),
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
            for (i, step) in self.api.steps.iter().enumerate() {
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
            for name in self.api.batch_names.iter().skip(self.api.steps.len()) {
                let status = match self.api.batch_end {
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
                                                if this.api.history_detail.is_none() {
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
                                                this.api_resource_form(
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
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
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
                                    this.api_changed(change, window, cx);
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

    pub(super) fn api_response_to_body(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(r) = self.api.responses.get(id).cloned() {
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
    fn api_resource_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(form) = &self.api.resource else {
            return div().into_any_element();
        };
        let new_project = matches!(
            form.operation,
            ResourceOperation::Create(ContainerKind::Project)
        );
        let body =
            dialogs::body()
                .id("api-resource-form")
                .overflow_y_scroll()
                .when_some(form.name.as_ref(), |body, name| {
                    body.child(labeled(
                        "名称",
                        api_input(name).id("api-resource-name").small(),
                    ))
                })
                .when_some(
                    form.parent.as_ref().filter(|_| {
                        form.parents.len() > 1 || form.parents.first().is_some_and(Option::is_some)
                    }),
                    |body, parent| {
                        body.child(
                            div()
                                .id("api-resource-parent")
                                .test_support()
                                .child(labeled("所在目录", Select::new(parent))),
                        )
                    },
                )
                .when_some(
                    form.description.as_ref().filter(|_| !new_project),
                    |body, description| {
                        body.child(div().id("api-resource-description").test_support().child(
                            labeled(tr("说明"), Editor::new(description).small().h(px(80.))),
                        ))
                    },
                );
        let actions = dialogs::footer(cx)
            .child(
                dialogs::button("api-resource-dismiss")
                    .ghost()
                    .label(tr("取消"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.api_close_overlay();
                        this.api.focus(window, cx);
                        cx.notify();
                    })),
            )
            .child(
                dialogs::button("api-resource-save")
                    .label(tr("保存"))
                    .primary()
                    .on_click(
                        cx.listener(|this, _, window, cx| this.api_save_resource(window, cx)),
                    ),
            );
        div()
            .flex()
            .flex_col()
            .child(body)
            .child(actions)
            .into_any_element()
    }
    fn api_history_detail_view(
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
    fn api_history_view(&self, cx: &mut Context<Self>) -> AnyElement {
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
            let (origin, mut path) = url::Url::parse(address)
                .map(|url| {
                    let mut path = url.path().to_string();
                    if let Some(query) = url.query() {
                        path.push('?');
                        path.push_str(query);
                    }
                    (url.origin().ascii_serialization(), path)
                })
                .unwrap_or_else(|_| ("其他请求".into(), address.to_string()));
            let name = if entry.unreadable {
                path = tr("无法解密的历史记录").into();
                path.as_str()
            } else {
                &entry.name
            };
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
                            .when(!entry.unreadable, |row| {
                                row.child(method_badge(&entry.method, p, self.workspace.dark))
                            })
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
                                            .child(path.clone()),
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
                            .accessibility_label(format!("{name}的历史操作"))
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
    fn api_environments_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(e) = &self.api.environment else {
            return div().into_any_element();
        };
        let p = Palette::new(self.workspace.dark);
        let id = e.id.clone();
        div()
            .id("api-environment-detail")
            .test_support()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .p_3()
                    .flex_none()
                    .border_b_1()
                    .border_color(p.border)
                    .child(labeled(
                        tr("环境名称"),
                        api_input(&e.name).id("api-env-name").small(),
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(self.api_rows_view("environment", &e.rows, cx)),
            )
            .child(
                dialogs::footer(cx)
                    .id("api-environment-footer")
                    .test_support()
                    .child(
                        dialogs::button("api-env-delete")
                            .label(tr("删除"))
                            .small()
                            .danger()
                            .disabled(!self.api.saved.environments.iter().any(|e| e.id == id))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.api.saved.environments.retain(|e| e.id != id);
                                this.api.saved.active_environment = this
                                    .api
                                    .saved
                                    .current_environment()
                                    .map(|env| env.id.clone());
                                this.api_close_overlay();
                                this.api.cancel();
                                this.persist(cx);
                                this.api.focus(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        dialogs::button("api-env-save")
                            .label(tr("保存"))
                            .small()
                            .primary()
                            .on_click(cx.listener(|this, _, _, cx| this.api_save_environment(cx))),
                    ),
            )
            .into_any_element()
    }
    fn api_import_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let form = self.api.import.as_ref().unwrap();
        let p = Palette::new(self.workspace.dark);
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
                                    this.api_file_import(window, cx)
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
        .on_click(cx.listener(|this, _, window, cx| this.api_import_apply(window, cx)));
        self.api_collection_dialog(body, submit, cx)
    }

    fn api_export_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let form = self.api.export.as_ref().unwrap();
        let p = Palette::new(self.workspace.dark);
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
        .on_click(cx.listener(|this, _, window, cx| this.api_export_apply(window, cx)));
        self.api_collection_dialog(body, submit, cx)
    }

    fn api_collection_dialog(
        &self,
        body: Div,
        submit: Button,
        cx: &mut Context<Self>,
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
                                this.api_close_overlay();
                                this.api.focus(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(submit),
            )
            .into_any_element()
    }
    pub(in crate::ui) fn api_settings_view(
        &self,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view_label = tr("默认响应视图");
        settings_card(p)
            .id("api-settings-form")
            .test_support()
            .child(settings_card_title(tr("API 请求默认值")))
            .child(labeled(
                tr("HTTP 方法（逗号分隔，可添加自定义方法）"),
                api_input(&self.api.setting_methods).id("api-setting-methods"),
            ))
            .child(div().w(px(220.)).child(labeled(
                tr("默认超时（毫秒）"),
                api_input(&self.api.setting_timeout).id("api-setting-timeout"),
            )))
            .child(labeled(
                view_label,
                Select::new(&self.api.setting_response_view)
                    .id("api-setting-view")
                    .accessibility_label(view_label)
                    .w_full()
                    .max_w(ui_px(260.))
                    .h(ui_px(34.)),
            ))
            .child(
            div()
                .p_3()
                .rounded_md()
                .bg(p.background)
                .child(hint(tr("TLS 证书验证始终开启，请求不会自动重试。"), p))
                .child(hint(
                    tr("请求保存时会保护敏感值及响应。Cookie 会话和私密环境变量仅在当前会话保留。"),
                    p,
                )),
        ).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .children(self.settings_feedback.as_ref().map(|(message, error)| {
                            div()
                                .id("api-settings-feedback")
                                .aria_label(message.clone())
                                .test_support()
                                .text_size(ui_px(12.))
                                .text_color(if *error { p.text } else { p.accent })
                                .child(message.clone())
                        })),
                )
                .child(
                    api_button("api-setting-save")
                        .label(tr("保存"))
                        .primary()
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
                                let mut settings = this.api.saved.settings.clone();
                                settings.methods = methods;
                                settings.timeout_ms = timeout;
                                this.save_api_settings(settings, window, cx)
                            })();
                            this.api_settings_result(result, cx);
                        })),
                ),
        )
            .into_any_element()
    }
}
