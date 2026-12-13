use super::*;
use gpui_kit::component::WindowExt;

impl Workbench {
    pub(super) fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx)
            || self.saves.busy()
            || !self.guard_api_close(window, cx)
            || !self.guard_database_close(window, cx)
        {
            return;
        }
        self.flush_before_close(window, cx);
    }

    fn guard_database_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.database.submitting() {
            self.status.message = tr("数据库操作正在提交或执行，请等待结果后退出").into();
            self.status.error = false;
            cx.notify();
            return false;
        }
        let (table_edits, query_edits) = self.database.unsaved_edits(cx);
        if !table_edits && !query_edits {
            return true;
        }
        let answer = dialogs::confirm(
            match (table_edits, query_edits) {
                (true, true) => "仍有未保存的查询、对象设计或数据改动",
                (true, false) => "仍有未保存的对象设计或数据改动",
                _ => "仍有未保存的查询",
            },
            if table_edits {
                "退出会丢弃未保存的修改。若之前提示提交结果未知，请先核对数据库。"
            } else {
                "可继续编辑并手动保存，或丢弃未保存的修改后退出。"
            },
            Some("继续编辑"),
            "丢弃并退出",
            window,
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            if answer.await == Ok(true) {
                let _ = view.update_in(cx, |this, window, cx| this.flush_before_close(window, cx));
            }
        })
        .detach();
        false
    }

    fn flush_before_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.api.history_writes().active {
            self.status.message = tr("执行历史正在保存，请稍后退出。").into();
            self.status.error = false;
            cx.notify();
            return;
        }
        if self.api.history_writes().pending() {
            let answer = dialogs::confirm(
                tr("执行历史尚未保存"),
                tr("可以继续工作并重试，或放弃尚未写入的历史改动并退出。"),
                Some("继续编辑"),
                "放弃历史改动并退出",
                window,
                cx,
            );
            cx.spawn_in(window, async move |view, cx| {
                if answer.await == Ok(true) {
                    let _ = view.update_in(cx, |this, window, cx| {
                        this.save_and_close(window, cx);
                    });
                }
            })
            .detach();
            return;
        }
        self.save_and_close(window, cx);
    }

    fn save_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saves.busy() {
            return;
        }
        if self.store.unavailable() {
            window.remove_window();
            return;
        }
        let discard_history = self.api.history_writes().pending();
        self.save_before_exit(window, cx, move |this, result, window, cx| {
            let Err(error) = result else {
                if this.saves.queued_draft()
                    || this.api.history_writes().active
                    || (!discard_history && this.api.history_writes().pending())
                    || this.database.submitting()
                {
                    this.request_close(window, cx);
                } else if this.saves.recovery.is_some() {
                    // A write with no changes does not check the disk revision.
                    this.offer_workspace_recovery(window, cx);
                } else {
                    window.remove_window();
                }
                return;
            };
            this.status.message = format!("关闭前保存工作区失败：{error:#}");
            this.status.error = true;
            if error.is::<SaveConflict>() {
                this.offer_workspace_recovery(window, cx);
                return;
            }
            let answer = dialogs::confirm(
                "工作区保存失败",
                this.status.message.clone(),
                Some("继续编辑"),
                "放弃本次更改并退出",
                window,
                cx,
            );
            cx.spawn_in(window, async move |view, cx| {
                if answer.await == Ok(true) {
                    let _ = view.update_in(cx, |_, window, _| window.remove_window());
                }
            })
            .detach();
        });
    }
}
