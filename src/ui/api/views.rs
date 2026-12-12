use super::tree::{RequestTree, TreeEntry, TreeRow};
use super::*;
use gpui_kit::base::Popup;
use gpui_kit::component::Selectable;
use gpui_kit::component::button::DropdownButton;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};

mod collections;
mod explorer;
mod history;
mod request;
mod response;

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

fn environment_menu_item(
    env: &api::Environment,
    view: &WeakEntity<Workbench>,
    cx: &Context<PopupMenu>,
) -> PopupMenuItem {
    let id = env.id.clone();
    let name = SharedString::from(env.name.clone());
    let delete_label = tr("删除环境“{name}”").replace("{name}", &name);
    let delete = {
        let view = view.clone();
        let id = id.clone();
        Rc::new(cx.listener(move |_, _, window, cx| {
            cx.stop_propagation();
            cx.emit(DismissEvent);
            let _ = view.update(cx, |this, cx| {
                this.api_confirm_delete_environment(&id, window, cx)
            });
        }))
    };
    let select_id = SharedString::from(format!("api-environment-select-{id}"));
    let delete_id = SharedString::from(format!("api-environment-delete-{id}"));
    let view = view.clone();
    PopupMenuItem::element(move |_, _| {
        let delete = delete.clone();
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_1()
            .child(
                div()
                    .id(select_id.clone())
                    .test_support()
                    .aria_label(name.clone())
                    .flex_1()
                    .min_w_0()
                    .text_ellipsis()
                    .child(name.clone()),
            )
            .child(
                api_button(delete_id.clone())
                    .size(px(24.))
                    .ghost()
                    .icon(display::action_icon(assets::IconName::Trash, true))
                    .accessibility_label(delete_label.clone())
                    .tooltip(tr("删除环境"))
                    .on_click(move |event, window, cx| delete(event, window, cx)),
            )
    })
    .on_click(move |_, _, cx| {
        let _ = view.update(cx, |this, cx| this.api_select_environment(&id, cx));
    })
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
impl Workbench {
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
    fn api_batch_row(plan: &BatchPlan, index: usize, cx: &mut Context<Self>) -> Div {
        let (request, enabled) = &plan.requests[index];
        div()
            .h(ui_px(32.))
            .flex()
            .items_center()
            .gap_2()
            .child(
                div().flex_1().min_w_0().overflow_hidden().flex().child(
                    div().id(("api-batch-choice", index)).test_support().child(
                        Checkbox::new(("api-batch-select", index))
                            .label(request.name.clone())
                            .checked(*enabled)
                            .on_change(cx.listener(move |this, checked, _, cx| {
                                if let Some(plan) = &mut this.api.batch_plan {
                                    plan.requests[index].1 = *checked;
                                    cx.notify();
                                }
                            })),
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
                        (index + 1 < plan.requests.len()).then_some(index + 1),
                    ),
                ]
                .into_iter()
                .map(|(id, label, icon, target)| {
                    api_button((id, index))
                        .icon(Icon::new(icon))
                        .small()
                        .ghost()
                        .accessibility_label(tr(label))
                        .tooltip(tr(label))
                        .disabled(target.is_none())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let (Some(plan), Some(target)) = (&mut this.api.batch_plan, target) {
                                plan.requests.swap(index, target);
                                cx.notify();
                            }
                        }))
                }),
            )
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
                    uniform_list(
                        "api-batch-requests",
                        plan.requests.len(),
                        cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                            let Some(plan) = &this.api.batch_plan else {
                                return Vec::new();
                            };
                            range
                                .map(|index| Self::api_batch_row(plan, index, cx))
                                .collect()
                        }),
                    )
                    .w_full()
                    .h((ui_px(32.) * plan.requests.len() as f32).min(px(290.))),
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
                                        && (self.api.execution.busy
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
                                .disabled(self.saves.saving_request())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.api_finish_navigation(true, window, cx);
                                })),
                        )
                    }),
            )
            .into_any_element()
    }
    fn api_project_bar(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let parent = match self.api.request() {
            Some(request) => request.parent.clone(),
            None => self.api.request_parent(),
        };
        let project = parent
            .as_deref()
            .and_then(|id| self.api.project_for_container(id));
        let bar = div()
            .id("api-project-bar")
            .test_support()
            .h(WORKSPACE_HEADER_HEIGHT)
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
                    menu = menu.item(environment_menu_item(env, &view, cx));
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
    fn api_environments_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(e) = &self.api.environment else {
            return div().into_any_element();
        };
        let p = Palette::new(self.workspace.dark);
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
                        dialogs::button("api-env-save")
                            .label(tr("保存"))
                            .small()
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.api_save_environment(window, cx)
                            })),
                    ),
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
                            let result = (|| -> Result<api::Settings> {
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
                                Ok(settings)
                            })();
                            match result {
                                Ok(settings) => this.save_api_settings(settings, window, cx),
                                Err(error) => this.api_settings_result(Err(error), cx),
                            }
                        })),
                ),
        )
            .into_any_element()
    }
}
