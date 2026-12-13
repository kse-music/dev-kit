use super::*;
use crate::ui::dialogs;
use devkit::database::catalog::transaction::TableTransaction;

impl DatabaseView<'_> {
    pub(super) fn database_table_transaction_buttons(
        &self,
        connection: &DatabaseConnection,
        table: &TablePage,
        cx: &mut Context<Workbench>,
    ) -> impl IntoElement {
        let token = table.token;
        let mut actions = div().flex().items_center().gap_1();
        if connection.profile.config.kind().language() != "sql" {
            return actions;
        }
        if table.transaction.is_some() {
            actions = actions
                .child(
                    Button::new("database-table-transaction-commit")
                        .small()
                        .ghost()
                        .label(tr("提交事务"))
                        .icon(
                            action_icon(assets::IconName::Check, !table.busy && !table.uncertain)
                                .size(px(14.)),
                        )
                        .disabled(table.busy || table.uncertain)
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
                        .icon(action_icon(assets::IconName::Undo2, !table.busy).size(px(14.)))
                        .disabled(table.busy)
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
            && connection.profile.config.kind().language() == "sql"
            && !connection.browse.changing_object(&table.object)
            && table.mode == TableMode::Data
            && !table.busy
            && !table.pending()
            && table
                .draft
                .as_ref()
                .is_some_and(|draft| draft.metadata.read_only_reason.is_none())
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
        let Some(index) = connection.browse.active_table() else {
            return;
        };
        if connection.browse.tables[index].token != token
            || !DatabaseState::table_transaction_available(
                connection,
                &connection.browse.tables[index],
            )
        {
            return;
        }
        let table = &mut connection.browse.tables[index];
        let (transaction, ready) = match TableTransaction::start(
            connection.profile.config.clone(),
            connection.password.clone(),
            table.object.clone(),
        ) {
            Ok(pair) => pair,
            Err(error) => {
                table.error = Some(format!("无法开始事务：{error:#}"));
                cx.notify();
                return;
            }
        };
        table.busy = true;
        table.submitting = true;
        table.error = None;
        let id = connection.profile.id.clone();
        let generation = connection.generation;
        cx.spawn_in(window, async move |view, cx| {
            let result = ready
                .await
                .context("事务会话意外退出")
                .and_then(|reply| reply);
            let _ = view.update_in(cx, |this, _, cx| {
                let Some(table) = this.database.table_for_transaction(&id, generation, token)
                else {
                    return;
                };
                table.busy = false;
                table.submitting = false;
                match result {
                    Ok(()) => {
                        table.transaction = Some(transaction);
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
        let Some(table) = self
            .database
            .active_database_table_mut()
            .filter(|table| table.token == token && !table.busy && table.transaction.is_some())
        else {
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
                table.token != token
                    || table.transaction.is_none()
                    || table.busy
                    || (commit && table.uncertain)
            })
            || (commit && !self.apply_database_cell(cx))
        {
            return;
        }
        let index = self.database.index().unwrap();
        let connection = &mut self.database.connections[index];
        let index = connection.browse.active_table().unwrap();
        let table = &mut connection.browse.tables[index];
        let batch = commit.then(|| {
            table
                .draft
                .as_ref()
                .map(|draft| {
                    (
                        draft
                            .metadata
                            .columns
                            .iter()
                            .map(|col| col.name.clone())
                            .collect(),
                        draft.changes(),
                    )
                })
                .unwrap_or_default()
        });
        let response = match table.transaction.take().unwrap().finish(batch) {
            Ok(response) => response,
            Err(error) => {
                table.error = Some(format!("事务会话已关闭：{error:#}。暂存改动已保留"));
                cx.notify();
                return;
            }
        };
        table.busy = true;
        table.submitting = true;
        table.error = None;
        let id = connection.profile.id.clone();
        let generation = connection.generation;
        cx.spawn_in(window, async move |view, cx| {
            let result = response.await.unwrap_or_else(|_| CommitOutcome::Unknown {
                message: "事务会话意外退出，请刷新核对结果".into(),
            });
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(table) = this.database.table_for_transaction(&id, generation, token)
                else {
                    return;
                };
                table.busy = false;
                table.submitting = false;
                match result {
                    CommitOutcome::Committed { rows } => {
                        let page = table.data.as_ref().map_or(0, |(_, page, _)| *page);
                        let object = table.object.clone();
                        table.draft = None;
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
                        table.uncertain = true;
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

impl DatabaseState {
    fn table_for_transaction(
        &mut self,
        id: &str,
        generation: u64,
        token: u64,
    ) -> Option<&mut TablePage> {
        self.current_connection_mut(id, generation)?
            .browse
            .tables
            .iter_mut()
            .find(|table| table.token == token)
    }
}
