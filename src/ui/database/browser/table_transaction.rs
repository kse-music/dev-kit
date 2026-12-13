use super::*;
use crate::ui::dialogs;

impl DatabaseView<'_> {
    pub(super) fn database_table_transaction_buttons(
        &self,
        connection: &DatabaseConnection,
        table: &TablePage,
        cx: &mut Context<Workbench>,
    ) -> impl IntoElement {
        let token = table.token;
        let mut actions = div().flex().items_center().gap_1();
        if !connection.profile.config.kind().is_sql() {
            return actions;
        }
        if table.edits.transaction().is_some() {
            actions = actions
                .child(
                    Button::new("database-table-transaction-commit")
                        .small()
                        .ghost()
                        .label(tr("提交事务"))
                        .icon(
                            action_icon(assets::IconName::Check, !table.edit_locked())
                                .size(px(14.)),
                        )
                        .disabled(table.edit_locked())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.database_actions()
                                .finish_table_transaction(token, true, window, cx);
                        })),
                )
                .child(
                    Button::new("database-table-transaction-rollback")
                        .small()
                        .ghost()
                        .label(tr("回滚事务"))
                        .icon(action_icon(assets::IconName::Undo2, !table.busy()).size(px(14.)))
                        .disabled(table.busy())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.database_actions()
                                .request_table_rollback(token, window, cx);
                        })),
                );
        } else {
            let enabled = DatabaseState::table_transaction_available(connection, table);
            actions = actions.child(
                Button::new("database-table-transaction-start")
                    .small()
                    .ghost()
                    .label(tr("开始事务"))
                    .icon(action_icon(assets::IconName::Play, enabled).size(px(14.)))
                    .disabled(!enabled)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.database_actions()
                            .begin_table_transaction(token, window, cx);
                    })),
            );
        }
        actions
    }
}

impl DatabaseState {
    fn table_transaction_available(connection: &DatabaseConnection, table: &TablePage) -> bool {
        connection.main.connected
            && connection.profile.config.kind().is_sql()
            && !connection.browse.operations.changing_object(&table.object)
            && table.mode == TableMode::Data
            && !table.busy()
            && table.editor.is_none()
            && !table.design_dirty()
            && table.edits.can_start_transaction()
    }
}

impl DatabaseActions<'_> {
    fn begin_table_transaction(
        &mut self,
        token: u64,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.database.index() else {
            return;
        };
        let connection = &mut self.database.connections[index];
        let Some(index) = connection.browse.tabs.active_table_index() else {
            return;
        };
        if connection.browse.tabs.tables[index].token != token
            || !DatabaseState::table_transaction_available(
                connection,
                &connection.browse.tabs.tables[index],
            )
        {
            return;
        }
        let table = &mut connection.browse.tabs.tables[index];
        let ready = match table.edits.start_transaction(
            connection.profile.config.clone(),
            connection.password.clone(),
            table.object.clone(),
        ) {
            Ok(ready) => ready,
            Err(error) => {
                table.error = Some(format!("无法开始事务：{error:#}"));
                cx.notify();
                return;
            }
        };
        table.error = None;
        let id = connection.profile.id.clone();
        let generation = connection.generation;
        cx.spawn_in(window, async move |view, cx| {
            let result = ready
                .await
                .context("事务会话意外退出")
                .and_then(|reply| reply);
            let _ = view.update_in(cx, |this, _, cx| {
                let Some(table) = this.database.table_for_write(&id, generation, token) else {
                    return;
                };
                table.edits.transaction_started(result.is_ok());
                match result {
                    Ok(()) => {
                        table.notice = Some("事务已开始 · 提交事务后写入暂存改动".into());
                    }
                    Err(error) => table.error = Some(format!("无法开始事务：{error:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn request_table_rollback(
        &mut self,
        token: u64,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(table) = self.database.active_database_table_mut().filter(|table| {
            table.token == token && !table.busy() && table.edits.transaction().is_some()
        }) else {
            return;
        };
        if !table.data_pending() {
            self.finish_table_transaction(token, false, window, cx);
            return;
        }
        let answer = dialogs::confirm(
            "回滚表事务",
            "此表的暂存改动将被丢弃。",
            Some("取消"),
            "回滚事务",
            window,
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            if answer.await.unwrap_or(false) {
                let _ = view.update_in(cx, |this, window, cx| {
                    this.database_actions()
                        .finish_table_transaction(token, false, window, cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn finish_table_transaction(
        &mut self,
        token: u64,
        commit: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if self
            .database
            .active_database_table_mut()
            .is_none_or(|table| {
                table.token != token || table.edits.transaction().is_none() || table.busy()
            })
            || (commit && !self.apply_database_cell(cx))
        {
            return;
        }
        let index = self.database.index().unwrap();
        let connection = &mut self.database.connections[index];
        let table = connection.browse.tabs.active_table_mut().unwrap();
        let response = match table.edits.finish_transaction(commit) {
            Ok(response) => response,
            Err(error) => {
                table.error = Some(format!("事务会话已关闭：{error:#}。暂存改动已保留"));
                cx.notify();
                return;
            }
        };
        table.error = None;
        let id = connection.profile.id.clone();
        let generation = connection.generation;
        cx.spawn_in(window, async move |view, cx| {
            let result = response.await.unwrap_or_else(|_| CommitOutcome::Unknown {
                message: "事务会话意外退出，请刷新核对结果".into(),
            });
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(table) = this.database.table_for_write(&id, generation, token) else {
                    return;
                };
                if !table.edits.finish_write(&result) {
                    return;
                }
                match result {
                    CommitOutcome::Committed { rows } => {
                        let page = table.edits.data().map_or(0, |(_, page, _)| *page);
                        let object = table.object.clone();
                        table.editor = None;
                        table.notice = Some(if commit {
                            format!("事务已提交，写入 {rows} 行改动")
                        } else {
                            "事务已回滚".into()
                        });
                        table.refresh_grid(cx);
                        this.database_actions().load_database_table(
                            id,
                            object,
                            TableMode::Data,
                            page,
                            window,
                            cx,
                        );
                    }
                    CommitOutcome::Rejected { message } => {
                        table.notice = None;
                        table.error = Some(format!("事务已回滚，暂存改动已保留：{message}"));
                    }
                    CommitOutcome::Unknown { message } | CommitOutcome::Partial { message, .. } => {
                        table.notice = None;
                        table.error = Some(format!("{message}。请核对数据库后刷新，勿重复提交"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
