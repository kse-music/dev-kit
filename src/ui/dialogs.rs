use super::*;
use futures::future::LocalBoxFuture;
use gpui_kit::component::WindowExt;
use std::cell::RefCell;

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
    let title = title.into();
    let detail = detail.into();
    window.open_dialog(cx, move |dialog, _, _| {
        let accept = sender.clone();
        let dismiss = sender.clone();
        let cancel_button = cancel.map(|label| {
            let sender = sender.clone();
            Button::new("confirm-cancel")
                .label(label)
                .on_click(move |_, window, cx| {
                    if let Some(sender) = sender.borrow_mut().take() {
                        let _ = sender.send(false);
                    }
                    window.close_dialog(cx);
                })
        });
        dialog
            .centered()
            .overlay_closable(false)
            .title(
                div()
                    .id("confirm-title")
                    .aria_label(title.clone())
                    .test_support()
                    .child(title.clone()),
            )
            .when(!detail.is_empty(), |dialog| {
                dialog.child(
                    div()
                        .id("confirm-detail")
                        .aria_label(detail.clone())
                        .test_support()
                        .child(detail.clone()),
                )
            })
            // A bare Enter must never authorize a destructive action.
            .on_ok(|_, _, _| false)
            .on_close(move |_, _, _| {
                if let Some(sender) = dismiss.borrow_mut().take() {
                    let _ = sender.send(false);
                }
            })
            .footer(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .children(cancel_button)
                    .child(
                        Button::new("confirm-action")
                            .label(action)
                            .when(cancel.is_some(), |button| button.danger())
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
    let (sender, answer) = oneshot::channel();
    let sender = Rc::new(RefCell::new(Some(sender)));
    window.open_dialog(cx, move |dialog, _, _| {
        let dismiss = sender.clone();
        dialog
            .centered()
            .overlay_closable(false)
            .title(
                div()
                    .id("confirm-title")
                    .aria_label(tr("确认"))
                    .test_support()
                    .child(tr("确认")),
            )
            .child(
                div()
                    .id("confirm-detail")
                    .aria_label(message)
                    .test_support()
                    .child(message),
            )
            .on_ok(|_, _, _| false)
            .on_close(move |_, _, _| {
                if let Some(sender) = dismiss.borrow_mut().take() {
                    let _ = sender.send(SaveChanges::Cancel);
                }
            })
            .footer(
                div().flex().justify_end().gap_2().children(
                    [
                        ("save-changes-save", "保存", SaveChanges::Save),
                        ("save-changes-discard", "不保存", SaveChanges::Discard),
                        ("save-changes-cancel", "取消", SaveChanges::Cancel),
                    ]
                    .into_iter()
                    .map(|(id, label, choice)| {
                        let sender = sender.clone();
                        Button::new(id)
                            .label(label)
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
