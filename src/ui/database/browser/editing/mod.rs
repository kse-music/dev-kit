use super::*;

mod draft;
mod mongo_document;
mod record;
use draft::DraftRow;
pub(super) use draft::TableDraft;
pub(super) use record::row_editable;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ValueMode {
    Value,
    Hex,
    Null,
    Default,
}
pub(super) struct CellEditor {
    row: usize,
    column: usize,
    mode: ValueMode,
    value: Entity<TextareaState>,
    initial: SharedString,
    changed: bool,
    _events: Subscription,
}

impl CellEditor {
    pub(super) fn inline_input(&self) -> (usize, usize, Entity<TextareaState>) {
        (self.row, self.column, self.value.clone())
    }

    pub(super) fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.value.read(cx).focus_handle(cx)
    }
}

fn editor_value(draft: &TableDraft, row: usize, column: usize) -> (ValueMode, String) {
    match &draft.rows[row].values[column] {
        EditValue::Default => (ValueMode::Default, String::new()),
        EditValue::Value(Cell::Null) => (ValueMode::Null, String::new()),
        EditValue::Value(Cell::Binary(bytes)) => (ValueMode::Hex, hex::encode(bytes)),
        EditValue::Value(Cell::Text(value)) => (
            ValueMode::Value,
            if draft.metadata.columns[column].binary {
                value.strip_prefix("\\x").unwrap_or(value).to_string()
            } else {
                value.clone()
            },
        ),
    }
}
impl TablePage {
    fn remove_committed_row(&mut self, row: usize) {
        if let Some(original) = self
            .draft
            .as_mut()
            .and_then(|draft| draft.rows.remove(row).original)
            && let Some((data, _, _)) = &mut self.data
        {
            data.rows.retain(|row| row != &original);
            data.row_count = data.rows.len() as u64;
        }
    }

    pub(super) fn finish_inline_cell(&mut self, cx: &mut Context<Workbench>) -> bool {
        let Some(editor) = &self.editor else {
            return true;
        };
        let Some(draft) = &mut self.draft else {
            return false;
        };
        let text = editor.value.read(cx).value();
        // Navigation can run before the input's Change event is delivered.
        if editor.changed || text != editor.initial {
            let value =
                if editor.mode == ValueMode::Hex || draft.metadata.columns[editor.column].binary {
                    match record::binary_value(text.as_ref()) {
                        Ok(value) => value,
                        Err(error) => {
                            self.error = Some(format!("{error:#}"));
                            cx.notify();
                            return false;
                        }
                    }
                } else {
                    EditValue::Value(Cell::Text(text.to_string()))
                };
            draft.rows[editor.row].values[editor.column] = value;
        }
        self.editor = None;
        self.error = None;
        self.refresh_grid(cx);
        cx.notify();
        true
    }
}

struct RecordCommitError {
    message: String,
    uncertain: bool,
}

enum RecordCommit {
    Save {
        row: Option<usize>,
        answer: oneshot::Sender<Result<FocusHandle, RecordCommitError>>,
    },
    Delete {
        row: usize,
    },
}

impl DatabaseState {
    pub(crate) fn cancel_database_cell(&mut self, cx: &mut App) -> bool {
        let Some(table) = self.active_database_table_mut() else {
            return false;
        };
        if table.editor.take().is_none() {
            return false;
        }
        table.error = None;
        table.refresh_grid(cx);
        true
    }
}

impl DatabaseActions<'_> {
    pub(super) fn stage_sql_cell(
        &mut self,
        token: u64,
        row: usize,
        column: usize,
        value: Cell,
        cx: &mut Context<Workbench>,
    ) {
        let Some(table) = self.database.active_database_table_mut() else {
            return;
        };
        if table.token != token
            || table.mode != TableMode::Data
            || table.busy
            || table.uncertain
            || table.editor.is_some()
        {
            return;
        }
        let Some(draft) = table.draft.as_mut().filter(|d| {
            d.kind.language() == "sql"
                && d.editable(row, column)
                && (!d.metadata.columns[column].binary || matches!(value, Cell::Null))
        }) else {
            return;
        };
        draft.rows[row].values[column] = EditValue::Value(value);
        table.error = None;
        table.refresh_grid(cx);
        cx.notify();
    }
}

impl DatabaseState {
    pub(super) fn active_database_table_mut(&mut self) -> Option<&mut TablePage> {
        let index = self.index()?;
        let connection = self.connections.get_mut(index)?;
        let active = connection.browse.active_table()?;
        connection.browse.tables.get_mut(active)
    }
}

impl DatabaseActions<'_> {
    pub(super) fn finish_inline_cell_on_selection(
        &mut self,
        token: u64,
        selected: Option<(usize, usize)>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(table) = self
            .database
            .active_database_table_mut()
            .filter(|table| table.token == token)
        else {
            return;
        };
        let Some(editor) = &table.editor else { return };
        if selected != Some((editor.row, editor.column)) {
            let focused = editor.focus_handle(cx).is_focused(window);
            if table.finish_inline_cell(cx) && focused {
                table.grid.read(cx).focus_handle(cx).focus(window, cx);
            }
        }
    }

    pub(super) fn move_inline_database_cell(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(table) = self.database.active_database_table_mut() else {
            return;
        };
        let Some(CellEditor { row, column, .. }) = &table.editor else {
            return;
        };
        let (row, column, token) = (*row, *column, table.token);
        if !table.finish_inline_cell(cx) {
            return;
        }

        let grid = table.grid.read(cx);
        let columns = grid.delegate();
        let column_count = columns.columns_count(cx);
        let next = columns.visible_column(column).and_then(|current| {
            let draft = table.draft.as_ref().unwrap();
            let current_index = row * column_count + current;
            let editable = |&index: &usize| {
                let row = index / column_count;
                draft.editable(row, columns.source_column(index % column_count))
            };
            let next_index = if forward {
                (current_index + 1..columns.rows_count(cx) * column_count).find(editable)
            } else {
                (0..current_index).rev().find(editable)
            };
            next_index.map(|index| (index / column_count, index % column_count))
        });
        let Some((next_row, next_column)) = next else {
            grid.focus_handle(cx).focus(window, cx);
            return;
        };
        let source = columns.source_column(next_column);
        table.grid.update(cx, |grid, cx| {
            grid.set_selected_cell(next_row, next_column, cx)
        });
        self.open_inline_database_cell(token, next_row, source, window, cx);
    }

    pub(super) fn open_inline_database_cell(
        &mut self,
        token: u64,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some((_, table)) = self.database.active_data_page(token) else {
            return;
        };
        if table.busy
            || table.uncertain
            || table
                .draft
                .as_ref()
                .is_none_or(|draft| !draft.editable(row, column))
        {
            return;
        }
        let table = self.database.active_database_table_mut().unwrap();
        if let Some(editor) = &table.editor {
            if (editor.row, editor.column) == (row, column) {
                editor.focus_handle(cx).focus(window, cx);
                return;
            }
            if !table.finish_inline_cell(cx) {
                return;
            }
        }
        let draft = table.draft.as_ref().unwrap();
        let (mode, initial) = editor_value(draft, row, column);
        let value = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(1)
                .soft_wrap(false)
                .submit_on_enter(true)
                .default_value(initial)
        });
        let events = cx.subscribe_in(&value, window, move |this, input, event, window, cx| {
            let active = this.workspace.module == crate::ui::Module::Database
                && this.database.active_data_page(token).is_some();
            let Some(table) = this
                .database
                .connections
                .iter_mut()
                .flat_map(|connection| &mut connection.browse.tables)
                .find(|table| table.token == token)
            else {
                return;
            };
            let Some(CellEditor {
                row,
                column,
                value,
                changed,
                ..
            }) = &mut table.editor
            else {
                return;
            };
            if &*value != input {
                return;
            }
            match event {
                InputEvent::Change => *changed = true,
                InputEvent::PressEnter { .. } => {
                    let (row, column) = (*row, *column);
                    if table.finish_inline_cell(cx) && active {
                        table.grid.update(cx, |grid, cx| {
                            if row + 1 < grid.delegate().rows_count(cx)
                                && let Some(visible) = grid.delegate().visible_column(column)
                            {
                                grid.set_selected_cell(row + 1, visible, cx);
                            }
                        });
                        table.grid.read(cx).focus_handle(cx).focus(window, cx);
                    }
                }
                InputEvent::Blur => {
                    table.finish_inline_cell(cx);
                }
                _ => {}
            }
        });
        table.editor = Some(CellEditor {
            row,
            column,
            mode,
            value: value.clone(),
            initial: value.read(cx).value(),
            changed: false,
            _events: events,
        });
        table.error = None;
        table.refresh_grid(cx);
        value.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        cx.notify();
    }
    pub(super) fn apply_database_cell(&mut self, cx: &mut Context<Workbench>) -> bool {
        self.database
            .active_database_table_mut()
            .is_some_and(|table| table.finish_inline_cell(cx))
    }

    fn add_database_row(&mut self, window: &mut Window, cx: &mut Context<Workbench>) {
        if let Some(token) = self
            .database
            .active_database_table_mut()
            .map(|table| table.token)
        {
            self.open_database_record(token, None, None, window, cx);
        }
    }

    fn delete_database_row(&mut self, window: &mut Window, cx: &mut Context<Workbench>) {
        let target = self.database.active_database_table_mut().and_then(|table| {
            let grid = table.grid.read(cx);
            grid.selected_row()
                .or_else(|| grid.selected_cell().map(|(row, _)| row))
                .map(|row| (table.token, row))
        });
        if let Some((token, row)) = target {
            self.confirm_database_row_delete(token, row, window, cx);
        }
    }
}

impl DatabaseState {
    fn deletable_database_row(&self, token: u64, row: usize) -> Option<(&TablePage, &DraftRow)> {
        let (connection, page) = self.active_data_page(token)?;
        let draft = page.draft.as_ref()?;
        if page.busy
            || page.uncertain
            || page.editor.is_some()
            || connection.browse.changing_object(&page.object)
            || !draft.can_delete(row)
            || (draft.kind == DriverKind::Mongodb
                && (self.mongo_document_draft(token).is_none()
                    || draft.mongo_document(row).is_none()))
        {
            return None;
        }
        Some((page, &draft.rows[row]))
    }
}

impl DatabaseActions<'_> {
    pub(super) fn confirm_database_row_delete(
        &mut self,
        token: u64,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some((page, selected)) = self.database.deletable_database_row(token, row) else {
            return;
        };
        if selected.deleted {
            self.stage_database_row_delete(row, cx);
            return;
        }
        let in_transaction = page.transaction.is_some();
        let message = if selected.original.is_none() {
            "确定要移除这条尚未保存的记录吗？"
        } else if in_transaction {
            "确定要删除这条记录吗？删除将在提交事务时生效。"
        } else {
            "确定要删除这条记录吗？删除后无法撤销。"
        };
        let selected = selected.clone();
        let answer = dialogs::confirm(
            tr("确认删除"),
            tr(message),
            Some("取消"),
            "删除",
            window,
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            if answer.await != Ok(true) {
                return;
            }
            let _ = view.update_in(cx, |this, window, cx| {
                let Some((page, current)) = this.database.deletable_database_row(token, row) else {
                    return;
                };
                if current != &selected || page.transaction.is_some() != in_transaction {
                    if let Some(page) = this.database.active_database_table_mut() {
                        page.error = Some(tr("记录已变化，请重新选择后删除。").into());
                    }
                    cx.notify();
                    return;
                }
                let Some(original) = selected.original.filter(|_| !in_transaction) else {
                    this.database_actions().stage_database_row_delete(row, cx);
                    return;
                };
                if let Err(error) = this.database_actions().submit_database_changes(
                    vec![RowChange::Delete { original }],
                    Some(RecordCommit::Delete { row }),
                    window,
                    cx,
                ) {
                    if let Some(page) = this.database.active_database_table_mut() {
                        page.error = Some(format!("{}：{error:#}", tr("删除失败")));
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn stage_database_row_delete(&mut self, row: usize, cx: &mut Context<Workbench>) {
        let Some(table) = self.database.active_database_table_mut() else {
            return;
        };
        if table.busy || table.uncertain || table.editor.is_some() {
            return;
        }
        let Some(draft) = &mut table.draft else {
            return;
        };
        if !draft.can_delete(row) {
            return;
        }
        if draft.rows[row].original.is_none() {
            draft.rows.remove(row);
        } else {
            draft.rows[row].deleted = !draft.rows[row].deleted;
        }
        table.grid.update(cx, |grid, cx| grid.clear_selection(cx));
        table.refresh_grid(cx);
        cx.notify();
    }
    fn revert_database_rows(&mut self, cx: &mut Context<Workbench>) {
        let Some(table) = self.database.active_database_table_mut() else {
            return;
        };
        if table.busy {
            return;
        }
        if let (Some(draft), Some((data, _, _))) = (&mut table.draft, &table.data) {
            *draft = TableDraft::new(draft.kind, data, draft.metadata.clone());
        }
        table.editor = None;
        table.error = None;
        table.notice = Some(
            if table.uncertain {
                "已清除本地暂存；这不会撤销服务器可能已提交的数据，请刷新核对"
            } else {
                "已撤销本地暂存，未向数据库写入"
            }
            .into(),
        );
        table.uncertain = false;
        table.refresh_grid(cx);
        cx.notify();
    }
    fn submit_database_rows(&mut self, window: &mut Window, cx: &mut Context<Workbench>) {
        if let Some(token) = self
            .database
            .active_database_table_mut()
            .filter(|table| table.transaction.is_some())
            .map(|table| table.token)
        {
            self.finish_table_transaction(token, true, window, cx);
            return;
        }
        if !self.apply_database_cell(cx) {
            return;
        }
        let Some(index) = self.database.index() else {
            return;
        };
        let connection = &self.database.connections[index];
        let Some(table) = connection
            .browse
            .active_table()
            .and_then(|index| connection.browse.tables.get(index))
        else {
            return;
        };
        if table.busy || table.uncertain {
            return;
        }
        let Some(draft) = &table.draft else { return };
        let changes = draft.changes();
        if changes.is_empty() {
            return;
        }
        if let Err(error) = self.submit_database_changes(changes, None, window, cx) {
            if let Some(table) = self.database.active_database_table_mut() {
                table.error = Some(format!("尚未发送提交：{error:#}"));
            }
            cx.notify();
        }
    }

    fn submit_database_changes(
        &mut self,
        changes: Vec<RowChange>,
        record: Option<RecordCommit>,
        window: &Window,
        cx: &mut Context<Workbench>,
    ) -> anyhow::Result<()> {
        let index = self.database.index().context("数据库连接已关闭")?;
        let connection = &mut self.database.connections[index];
        let index = connection.browse.active_table().context("数据页已关闭")?;
        let table = &mut connection.browse.tables[index];
        let draft = table.draft.as_ref().context("数据页当前不可编辑")?;
        let refresh_redis_count = draft.kind == DriverKind::Redis
            && changes.iter().any(|change| {
                matches!(change, RowChange::Insert { .. } | RowChange::Delete { .. })
            });
        let session = connection
            .browse
            .session
            .as_ref()
            .context("数据库连接已关闭")?;
        let response = session.load(BrowseRequest::Commit {
            table: table.object.clone(),
            columns: draft
                .metadata
                .columns
                .iter()
                .map(|column| column.name.clone())
                .collect(),
            changes,
        })?;
        table.busy = true;
        table.submitting = true;
        table.error = None;
        table.notice = None;
        let id = connection.profile.id.clone();
        let object = table.object.clone();
        let token = table.token;
        let generation = connection.generation;
        cx.spawn_in(window, async move |view, cx| {
            let outcome = match response.await {
                Ok(Ok(BrowseReply::Commit(outcome))) => outcome,
                Ok(Err(error)) => CommitOutcome::Rejected {
                    message: format!("{error:#}"),
                },
                _ => CommitOutcome::Unknown {
                    message: "提交会话意外退出，无法确认是否写入，请核对数据库，勿重复提交".into(),
                },
            };
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(connection) = this.database.current_connection_mut(&id, generation) else {
                    return;
                };
                let Some(table) = connection
                    .browse
                    .tables
                    .iter_mut()
                    .find(|table| table.token == token)
                else {
                    return;
                };
                table.busy = false;
                table.submitting = false;
                let message = match outcome {
                    CommitOutcome::Committed { rows } => {
                        let page = table.data.as_ref().map(|(_, page, _)| *page).unwrap_or(0);
                        let load = if let Some(record) = record {
                            let (row, notice) = match record {
                                RecordCommit::Save { row, answer } => {
                                    let _ = answer.send(Ok(table.grid.read(cx).focus_handle(cx)));
                                    (row, "记录已保存")
                                }
                                RecordCommit::Delete { row } => {
                                    table.grid.update(cx, |grid, cx| grid.clear_selection(cx));
                                    (Some(row), "记录已删除")
                                }
                            };
                            if let Some(row) = row {
                                table.remove_committed_row(row);
                            }
                            table.notice = Some(tr(notice).into());
                            TableLoad::AfterRecordWrite
                        } else {
                            table.draft = None;
                            table.data = None;
                            table.notice = Some(format!("已提交 {rows} 行改动"));
                            TableLoad::Current
                        };
                        table.refresh_grid(cx);
                        if refresh_redis_count {
                            this.database_actions().refresh_redis_database_key_count(&id, &object.database, window, cx);
                        }
                        this.database_actions().load_database_table_with_find(id, object, TableMode::Data, page, load, window, cx);
                        cx.notify();
                        return;
                    }
                    CommitOutcome::Rejected { message } if matches!(record, Some(RecordCommit::Delete { .. })) => {
                        format!("{}：{message}", tr("删除失败"))
                    }
                    CommitOutcome::Rejected { message } if record.is_some() => {
                        format!("{}：{message}", tr("保存失败"))
                    }
                    CommitOutcome::Rejected { message } => if connection.profile.config.kind().language() == "sql" {
                        format!("未写入（事务已回滚或尚未开始）：{message}。暂存改动已保留")
                    } else {
                        format!("本次未写入：{message}。暂存改动已保留")
                    },
                    CommitOutcome::Partial { rows, message } => {
                        table.uncertain = true;
                        format!("已有 {rows} 项写入成功；{message}。禁止整批重复提交，请核对后清除暂存并刷新")
                    }
                    CommitOutcome::Unknown { message } => {
                        table.uncertain = true;
                        format!("{message}。自动重试已停用；核对后可清除暂存并刷新")
                    }
                };
                table.error = Some(message.clone());
                if let Some(RecordCommit::Save { answer, .. }) = record {
                    let _ = answer.send(Err(RecordCommitError {
                        message,
                        uncertain: table.uncertain,
                    }));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        Ok(())
    }
}

impl DatabaseView<'_> {
    pub(super) fn database_edit_actions(&self, cx: &mut Context<Workbench>) -> impl IntoElement {
        let connection = &self.database.connections[self.database.index().unwrap()];
        let table = &connection.browse.tables[connection.browse.active_table().unwrap()];
        let draft = table.draft.as_ref();
        let kind = connection.profile.config.kind();
        let item = if kind.language() == "sql" {
            "行"
        } else if kind == DriverKind::Redis {
            "键"
        } else {
            "文档"
        };
        let disabled = table.busy
            || table.uncertain
            || draft.is_none_or(|draft| draft.metadata.read_only_reason.is_some());
        let grid = table.grid.read(cx);
        let selected = grid
            .selected_row()
            .or_else(|| grid.selected_cell().map(|(row, _)| row));
        let selected = draft.zip(selected);
        let can_modify = selected.is_some_and(|(draft, row)| draft.can_delete(row));
        let (row_icon, row_action) = if selected.is_some_and(|(draft, row)| draft.is_deleted(row)) {
            (assets::IconName::RotateCcw, "恢复")
        } else {
            (assets::IconName::Minus, "删除")
        };
        let pending = draft
            .map(|draft| draft.rows.iter().filter(|row| row.modified()).count())
            .unwrap_or(0);
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_1()
            .child(
                table_icon_button(
                    "database-row-add",
                    assets::IconName::Plus,
                    format!("新增{item}"),
                    !disabled,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.database_actions().add_database_row(window, cx)
                })),
            )
            .child(
                table_icon_button(
                    "database-row-delete",
                    row_icon,
                    format!("{row_action}{item}"),
                    !disabled && can_modify && table.editor.is_none(),
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.database_actions().delete_database_row(window, cx)
                })),
            )
            .child(
                table_icon_button(
                    "database-table-submit",
                    assets::IconName::Check,
                    if table.submitting {
                        "正在提交…"
                    } else {
                        "提交"
                    },
                    !disabled && (pending != 0 || table.editor.is_some()),
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.database_actions().submit_database_rows(window, cx)
                })),
            )
            .child(
                table_icon_button(
                    "database-table-revert",
                    assets::IconName::Undo2,
                    "撤销暂存",
                    !table.busy && table.data_pending(),
                )
                .tooltip(tr("撤销暂存 · 仅清除本地改动"))
                .on_click(
                    cx.listener(|this, _, _, cx| this.database_actions().revert_database_rows(cx)),
                ),
            )
            .when(pending > 0, |actions| {
                actions.child(
                    div()
                        .px_1()
                        .text_size(ui_px(11.))
                        .child(format!("已暂存 {pending} 行")),
                )
            })
    }

    pub(super) fn database_edit_notice(&self, table: &TablePage) -> Option<impl IntoElement> {
        let draft = table.draft.as_ref()?;
        let hint = draft.metadata.read_only_reason.as_deref().or_else(|| {
            draft
                .metadata
                .primary_key
                .is_empty()
                .then_some("无主键：可新增，修改和删除不可用")
        })?;
        Some(
            div()
                .px_3()
                .py_1()
                .text_size(ui_px(11.))
                .child(tr(hint).to_owned()),
        )
    }
}
