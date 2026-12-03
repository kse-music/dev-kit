use super::*;
use futures::future::LocalBoxFuture;
use gpui_kit::component::{
    WindowExt,
    dialog::{Dialog, DialogClose},
};
use std::cell::RefCell;

pub(super) const COMPACT: f32 = 420.;
pub(super) const EDITOR: f32 = 720.;

pub(super) fn open(
    window: &mut Window,
    cx: &mut App,
    width: f32,
    title: impl Into<SharedString>,
    build: impl Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static,
) {
    let title = title.into();
    window.open_dialog(cx, move |dialog, window, cx| {
        let theme = cx.global::<Theme>();
        let dialog = dialog
            .centered()
            .width(px(width))
            .close_button(false)
            .p_0()
            .gap_0()
            .rounded(px(12.))
            .bg(theme.background)
            .text_size(ui_px(13.))
            .text_color(theme.foreground)
            .border_color(theme.border)
            .overflow_hidden()
            .title(
                header(title.clone(), cx).child(
                    div()
                        .size(px(28.))
                        .flex_none()
                        .child(DialogClose::new().trigger(style_close)),
                ),
            );
        build(dialog, window, cx)
    });
}

pub(super) fn overlay(cx: &App) -> Div {
    div()
        .absolute()
        .inset_0()
        .occlude()
        .bg(cx.global::<Theme>().overlay)
        .flex()
        .items_center()
        .justify_center()
        .p_6()
}

pub(super) fn surface(cx: &App) -> Div {
    let theme = cx.global::<Theme>();
    div()
        .max_w_full()
        .max_h_full()
        .min_w_0()
        .overflow_hidden()
        .rounded(px(12.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .text_color(theme.foreground)
        .text_size(ui_px(13.))
        .shadow_lg()
        .flex()
        .flex_col()
}

pub(super) fn header(title: impl Into<SharedString>, cx: &App) -> impl IntoElement + ParentElement {
    let title = title.into();
    header_row(cx).child(
        div()
            .id("workbench-dialog-title")
            .test_support()
            .aria_label(title.clone())
            .flex_1()
            .min_w_0()
            .text_size(ui_px(16.))
            .font_weight(FontWeight::SEMIBOLD)
            .line_height(relative(1.3))
            .child(title),
    )
}

pub(super) fn header_row(cx: &App) -> impl IntoElement + ParentElement {
    div()
        .id("workbench-dialog-header")
        .test_support()
        .flex_none()
        .flex()
        .items_center()
        .gap_3()
        .px(px(20.))
        .py(px(12.))
        .min_h(px(52.))
        .border_b_1()
        .border_color(cx.global::<Theme>().border)
}

pub(super) fn style_close(button: Button) -> Button {
    button
        .small()
        .ghost()
        .size(px(28.))
        .icon(Icon::new(assets::IconName::Close))
        .accessibility_label(tr("关闭弹窗"))
}

pub(super) fn button(id: &'static str) -> Button {
    Button::new(id).h(px(32.)).min_w(px(68.))
}

pub(super) fn body() -> Div {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_3()
        .px(px(20.))
        .py(px(12.))
}

pub(super) fn editor_height(window: &Window) -> Pixels {
    (window.viewport_size().height - px(310.)).clamp(px(140.), px(460.))
}

pub(super) fn description(cx: &App) -> Div {
    div()
        .text_size(ui_px(13.))
        .line_height(relative(1.5))
        .text_color(cx.global::<Theme>().muted_foreground)
}

pub(super) fn footer(cx: &App) -> Div {
    let theme = cx.global::<Theme>();
    div()
        .flex_none()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap_2()
        .px(px(20.))
        .py(px(12.))
        .border_t_1()
        .border_color(theme.border)
        .bg(theme.muted.opacity(0.38))
}

pub(super) fn confirm(
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    cancel: Option<&'static str>,
    action: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> oneshot::Receiver<bool> {
    let (sender, answer) = oneshot::channel();
    let sender = Rc::new(RefCell::new(Some(sender)));
    let detail = detail.into();
    open(window, cx, COMPACT, title, move |dialog, _, cx| {
        let accept = sender.clone();
        let dismiss = sender.clone();
        let cancel_button = cancel.map(|label| {
            let sender = sender.clone();
            button("confirm-cancel")
                .label(tr(label))
                .ghost()
                .on_click(move |_, window, cx| {
                    if let Some(sender) = sender.borrow_mut().take() {
                        let _ = sender.send(false);
                    }
                    window.close_dialog(cx);
                })
        });
        dialog
            .overlay_closable(false)
            // A bare Enter must never authorize a destructive action.
            .on_ok(|_, _, _| false)
            .when(!detail.is_empty(), |dialog| {
                dialog.child(
                    body().child(
                        description(cx)
                            .id("confirm-detail")
                            .aria_label(detail.clone())
                            .test_support()
                            .child(detail.clone()),
                    ),
                )
            })
            .on_close(move |_, _, _| {
                if let Some(sender) = dismiss.borrow_mut().take() {
                    let _ = sender.send(false);
                }
            })
            .footer(
                footer(cx).children(cancel_button).child(
                    button("confirm-action")
                        .label(tr(action))
                        .when(cancel.is_some(), |button| button.danger())
                        .when(cancel.is_none(), |button| button.primary())
                        .on_click(move |_, window, cx| {
                            if let Some(sender) = accept.borrow_mut().take() {
                                let _ = sender.send(true);
                            }
                            window.close_dialog(cx);
                        }),
                ),
            )
    });
    answer
}

#[derive(Clone, Copy)]
pub(super) enum SaveChanges {
    Save,
    Discard,
    Cancel,
}

pub(super) fn save_changes(
    message: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> oneshot::Receiver<SaveChanges> {
    version_choice("保存修改？", message, "保存", "不保存", window, cx)
}

pub(super) fn version_choice(
    title: &'static str,
    message: &'static str,
    save: &'static str,
    discard: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> oneshot::Receiver<SaveChanges> {
    let (sender, answer) = oneshot::channel();
    let sender = Rc::new(RefCell::new(Some(sender)));
    open(window, cx, COMPACT, tr(title), move |dialog, _, cx| {
        let dismiss = sender.clone();
        dialog
            .overlay_closable(false)
            .on_ok(|_, _, _| false)
            .child(
                body().child(
                    description(cx)
                        .id("confirm-detail")
                        .aria_label(message)
                        .test_support()
                        .child(message),
                ),
            )
            .on_close(move |_, _, _| {
                if let Some(sender) = dismiss.borrow_mut().take() {
                    let _ = sender.send(SaveChanges::Cancel);
                }
            })
            .footer(
                footer(cx).children(
                    [
                        ("save-changes-cancel", "取消", SaveChanges::Cancel),
                        ("save-changes-discard", discard, SaveChanges::Discard),
                        ("save-changes-save", save, SaveChanges::Save),
                    ]
                    .into_iter()
                    .map(|(id, label, choice)| {
                        let sender = sender.clone();
                        button(id)
                            .label(tr(label))
                            .when(matches!(choice, SaveChanges::Cancel), |button| {
                                button.ghost()
                            })
                            .when(matches!(choice, SaveChanges::Save), |button| {
                                button.primary()
                            })
                            .on_click(move |_, window, cx| {
                                if let Some(sender) = sender.borrow_mut().take() {
                                    let _ = sender.send(choice);
                                }
                                window.close_dialog(cx);
                            })
                    }),
                ),
            )
    });
    answer
}

pub(super) fn open_file(
    label: &'static str,
    cx: &App,
) -> LocalBoxFuture<'static, anyhow::Result<Option<PathBuf>>> {
    open_path(label, false, cx)
}

pub(super) fn open_directory(
    label: &'static str,
    cx: &App,
) -> LocalBoxFuture<'static, anyhow::Result<Option<PathBuf>>> {
    open_path(label, true, cx)
}

fn open_path(
    label: &'static str,
    directory: bool,
    cx: &App,
) -> LocalBoxFuture<'static, anyhow::Result<Option<PathBuf>>> {
    let response = cx.prompt_for_paths(PathPromptOptions {
        files: !directory,
        directories: directory,
        multiple: false,
        prompt: Some(label.into()),
    });
    Box::pin(async move { Ok(response.await??.and_then(|paths| paths.into_iter().next())) })
}

pub(super) fn save_file(
    filename: &str,
    cx: &App,
) -> LocalBoxFuture<'static, anyhow::Result<Option<PathBuf>>> {
    let directory = directories::UserDirs::new()
        .map(|dirs| dirs.document_dir().unwrap_or(dirs.home_dir()).to_owned())
        .unwrap_or_else(|| PathBuf::from("."));
    let response = cx.prompt_for_new_path(&directory, Some(filename));
    Box::pin(async move { response.await? })
}

#[cfg(test)]
mod tests {
    use super::{Tool, confirm, tr};
    use crate::ui::test_support::Harness;
    use gpui_kit::{AppContext, TestAppContext, test::TestWindowExt};

    #[gpui_kit::test]
    fn confirmation_header_close_cancels_without_triggering_the_primary_action(
        cx: &mut TestAppContext,
    ) {
        let h = Harness::new(cx, Tool::Base64, "");
        let mut answer = h.update(cx, |_, window, cx| {
            confirm(
                "删除记录？",
                "删除后无法恢复。",
                Some("取消"),
                "删除",
                window,
                cx,
            )
        });
        h.settle(cx);
        cx.update_window(h.window.into(), |_, window, cx| window.press("enter", cx))
            .unwrap();
        assert_eq!(answer.try_recv().unwrap(), None);
        cx.update_window(h.window.into(), |_, window, cx| {
            let mut header = window.within("workbench-dialog-header");
            let close = header.find_by_label(tr("关闭弹窗"));
            header.click(close.path().last().unwrap().clone(), cx);
        })
        .unwrap();
        h.settle(cx);
        assert_eq!(answer.try_recv().unwrap(), Some(false));
        assert!(h.confirmation(cx).is_none());
    }
}
