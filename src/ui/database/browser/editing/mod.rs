use super::*;

mod mongo_document;
mod record;
pub(super) use record::row_editable;
#[cfg(test)]
mod tests;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct DraftRow {
    original: Option<Vec<Cell>>,
    values: Vec<EditValue>,
    deleted: bool,
}
impl DraftRow {
    fn modified(&self) -> bool {
        self.deleted
            || self.original.as_ref().is_none_or(|original| {
                self.values.iter().zip(original).any(
                    |(value, original)| !matches!(value,EditValue::Value(cell) if cell == original),
                )
            })
    }

    fn change(&self) -> Option<RowChange> {
        match &self.original {
            Some(original) if self.deleted => Some(RowChange::Delete {
                original: original.clone(),
            }),
            Some(original) if self.modified() => Some(RowChange::Update {
                original: original.clone(),
                values: self.values.clone(),
            }),
            None => Some(RowChange::Insert {
                values: self.values.clone(),
            }),
            _ => None,
        }
    }
}
pub(super) struct TableDraft {
    pub(super) metadata: EditMetadata,
    rows: Vec<DraftRow>,
    pub(super) kind: DriverKind,
}
impl TableDraft {
    pub(super) fn new(data: &ResultSet, metadata: EditMetadata) -> Self {
        Self {
            metadata,
            kind: DriverKind::Mysql,
            rows: data
                .rows
                .iter()
                .map(|row| DraftRow {
                    original: Some(row.clone()),
                    values: row.iter().cloned().map(EditValue::Value).collect(),
                    deleted: false,
                })
                .collect(),
        }
    }
    pub(super) fn with_kind(mut self, kind: DriverKind) -> Self {
        self.kind = kind;
        self
    }
    pub(super) fn changes(&self) -> Vec<RowChange> {
        self.rows.iter().filter_map(DraftRow::change).collect()
    }

    pub(super) fn restore_pending(&mut self, previous: &Self) -> anyhow::Result<()> {
        if !previous.pending() {
            return Ok(());
        }
        let keys = &self.metadata.primary_key;
        anyhow::ensure!(
            keys == &previous.metadata.primary_key
                && self
                    .metadata
                    .columns
                    .iter()
                    .map(|col| &col.name)
                    .eq(previous.metadata.columns.iter().map(|col| &col.name)),
            "数据结构已变化，暂存改动仍保留在当前页"
        );
        #[derive(serde::Deserialize)]
        struct MongoId {
            #[serde(rename = "_id")]
            id: Value,
        }
        let mongo_id = |row: &[Cell]| {
            let Cell::Text(document) = row.first()? else {
                return None;
            };
            Some(
                serde_json::from_str::<MongoId>(document)
                    .ok()?
                    .id
                    .to_string(),
            )
        };
        let mongo_indices: std::collections::HashMap<_, _> = if self.kind == DriverKind::Mongodb {
            self.rows
                .iter()
                .enumerate()
                .filter_map(|(index, row)| Some((mongo_id(row.original.as_deref()?)?, index)))
                .collect()
        } else {
            Default::default()
        };
        for draft in previous.rows.iter().filter(|row| row.modified()) {
            let existing = draft.original.as_ref().and_then(|original| {
                if self.kind == DriverKind::Mongodb {
                    mongo_indices.get(&mongo_id(original)?).copied()
                } else {
                    self.rows.iter().position(|row| {
                        row.original.as_ref().is_some_and(|loaded| {
                            keys.iter().all(|&key| loaded[key] == original[key])
                        })
                    })
                }
            });
            if let Some(index) = existing {
                self.rows[index] = draft.clone();
            } else {
                self.rows.push(draft.clone());
            }
        }
        Ok(())
    }
    pub(super) fn pending(&self) -> bool {
        self.rows.iter().any(DraftRow::modified)
    }
    pub(super) fn marks(&self) -> Vec<u8> {
        self.rows
            .iter()
            .map(|row| {
                if row.deleted {
                    3
                } else if row.original.is_none() {
                    1
                } else if row.modified() {
                    2
                } else {
                    0
                }
            })
            .collect()
    }
    pub(super) fn display(&self) -> ResultSet {
        let visible = self
            .metadata
            .columns
            .len()
            .saturating_sub(self.metadata.hidden_columns);
        ResultSet {
            columns: self
                .metadata
                .columns
                .iter()
                .take(visible)
                .map(|column| column.name.clone())
                .collect(),
            rows: self
                .rows
                .iter()
                .map(|row| {
                    row.values
                        .iter()
                        .take(visible)
                        .map(|value| match value {
                            EditValue::Default => Cell::Text(
                                if self.kind.language() == "sql" {
                                    "DEFAULT"
                                } else {
                                    "自动"
                                }
                                .into(),
                            ),
                            EditValue::Value(value) => value.clone(),
                        })
                        .collect()
                })
                .collect(),
            row_count: self.rows.len() as u64,
            ..Default::default()
        }
    }
    pub(super) fn default_cells(&self) -> BTreeSet<(usize, usize)> {
        self.rows
            .iter()
            .enumerate()
            .flat_map(|(row, draft)| {
                draft
                    .values
                    .iter()
                    .enumerate()
                    .filter_map(move |(column, value)| {
                        matches!(value, EditValue::Default).then_some((row, column))
                    })
            })
            .collect()
    }
    pub(super) fn mongo_document(&self, row: usize) -> Option<&str> {
        if self.kind == DriverKind::Mongodb
            && let EditValue::Value(Cell::Text(document)) = self.rows.get(row)?.values.first()?
        {
            Some(document)
        } else {
            None
        }
    }
    pub(super) fn editable(&self, row: usize, column: usize) -> bool {
        self.metadata.read_only_reason.is_none()
            && self.rows.get(row).is_some_and(|row| {
                !row.deleted
                    && (row.original.is_none()
                        || (!self.metadata.primary_key.is_empty()
                            && !self.metadata.immutable_columns.contains(&column)))
            })
            && self
                .metadata
                .columns
                .get(column)
                .is_some_and(|column| !column.generated)
    }

    pub(super) fn can_delete(&self, row: usize) -> bool {
        self.metadata.read_only_reason.is_none()
            && self
                .rows
                .get(row)
                .is_some_and(|row| row.original.is_none() || !self.metadata.primary_key.is_empty())
    }

    pub(super) fn copy_values(&self, row: usize) -> Option<(&[EditValue], Option<&[Cell]>)> {
        let row = self.rows.get(row)?;
        Some((&row.values, row.original.as_deref()))
    }

    pub(super) fn paste_sql_rows(
        &mut self,
        start: Option<usize>,
        columns: &[usize],
        rows: Vec<Vec<EditValue>>,
    ) -> anyhow::Result<usize> {
        use anyhow::ensure;
        ensure!(
            self.kind.language() == "sql" && self.metadata.read_only_reason.is_none(),
            "表只读"
        );
        let count = rows.len();
        let mut staged = Vec::with_capacity(count);
        for (offset, row) in rows.into_iter().enumerate() {
            let target = if let Some(start) = start {
                let index = start + offset;
                let target = self
                    .rows
                    .get(index)
                    .context("剪贴板记录超出当前页，请翻页或选择粘贴为新记录")?;
                ensure!(
                    self.can_delete(index) && !target.deleted,
                    "第 {} 行不可修改",
                    index + 1
                );
                Some(target)
            } else {
                None
            };
            let mut values = target.map_or_else(
                || vec![EditValue::Default; self.metadata.columns.len()],
                |row| row.values.clone(),
            );
            let mut applied = false;
            for (&column, value) in columns.iter().zip(row) {
                if !self.metadata.columns[column].generated
                    && (target.is_none()
                        || (!self.metadata.primary_key.contains(&column)
                            && !self.metadata.immutable_columns.contains(&column)))
                {
                    values[column] = value;
                    applied = true;
                }
            }
            ensure!(applied, "剪贴板没有可粘贴的列");
            staged.push(values);
        }
        if let Some(start) = start {
            for (row, values) in self.rows[start..].iter_mut().zip(staged) {
                row.values = values;
            }
        } else {
            self.rows.extend(staged.into_iter().map(|values| DraftRow {
                original: None,
                values,
                deleted: false,
            }));
        }
        Ok(count)
    }
}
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

impl Workbench {
    pub(crate) fn cancel_database_cell(&mut self, cx: &mut Context<Self>) -> bool {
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
    pub(in crate::ui) fn database_writes_pending(&self) -> bool {
        self.database.connections.iter().any(|connection| {
            connection.browse.changing_table.is_some()
                || connection
                    .browse
                    .catalog_editors
                    .values()
                    .any(|editor| editor.busy)
                || connection
                    .browse
                    .tables
                    .iter()
                    .any(|table| table.submitting)
        })
    }
    pub(in crate::ui) fn database_close_edits(&self, cx: &App) -> (bool, bool) {
        let table_edits = self
            .database
            .connections
            .iter()
            .any(|connection| connection.browse.pending(cx));
        let query_edits = self.database.connections.iter().any(|connection| {
            connection
                .query_tabs
                .keys()
                .any(|&query| connection.query_is_dirty(query, cx))
        });
        (table_edits, query_edits)
    }
    pub(crate) fn guard_database_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.database_writes_pending() {
            self.status = "数据库对象操作正在提交，请等待结果后退出".into();
            cx.notify();
            return false;
        }
        let (table_edits, query_edits) = self.database_close_edits(cx);
        if !table_edits && !query_edits {
            return true;
        }
        if self.database_close_prompt {
            return false;
        }
        self.database_close_prompt = true;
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
            let discard = answer.await.unwrap_or(false);
            let _ = view.update_in(cx, |this, window, cx| {
                this.database_close_prompt = false;
                if discard && this.flush_before_close(window, cx) {
                    window.remove_window();
                }
                cx.notify();
            });
        })
        .detach();
        false
    }
    pub(super) fn stage_sql_cell(
        &mut self,
        token: u64,
        row: usize,
        column: usize,
        value: Cell,
        cx: &mut Context<Self>,
    ) {
        let Some(table) = self.active_database_table_mut() else {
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

    pub(super) fn active_database_table_mut(&mut self) -> Option<&mut TablePage> {
        let index = self.database.index()?;
        let connection = self.database.connections.get_mut(index)?;
        let active = connection.browse.active_table()?;
        connection.browse.tables.get_mut(active)
    }

    pub(super) fn finish_inline_cell_on_selection(
        &mut self,
        token: u64,
        selected: Option<(usize, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(table) = self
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
        cx: &mut Context<Self>,
    ) {
        let Some(table) = self.active_database_table_mut() else {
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
                columns
                    .source_column(index % column_count)
                    .is_some_and(|source| draft.editable(row, source))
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
        let Some(source) = columns.source_column(next_column) else {
            return;
        };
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
        cx: &mut Context<Self>,
    ) {
        let Some((_, table)) = self.active_data_page(token) else {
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
        let table = self.active_database_table_mut().unwrap();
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
                && this.active_data_page(token).is_some();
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
    pub(super) fn apply_database_cell(&mut self, cx: &mut Context<Self>) -> bool {
        self.active_database_table_mut()
            .is_some_and(|table| table.finish_inline_cell(cx))
    }

    fn add_database_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(token) = self.active_database_table_mut().map(|table| table.token) {
            self.open_database_record(token, None, None, window, cx);
        }
    }

    fn delete_database_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.active_database_table_mut().and_then(|table| {
            let grid = table.grid.read(cx);
            grid.selected_row()
                .or_else(|| grid.selected_cell().map(|(row, _)| row))
                .map(|row| (table.token, row))
        });
        if let Some((token, row)) = target {
            self.confirm_database_row_delete(token, row, window, cx);
        }
    }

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

    pub(super) fn confirm_database_row_delete(
        &mut self,
        token: u64,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((page, selected)) = self.deletable_database_row(token, row) else {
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
                let Some((page, current)) = this.deletable_database_row(token, row) else {
                    return;
                };
                if current != &selected || page.transaction.is_some() != in_transaction {
                    if let Some(page) = this.active_database_table_mut() {
                        page.error = Some(tr("记录已变化，请重新选择后删除。").into());
                    }
                    cx.notify();
                    return;
                }
                let Some(original) = selected.original.filter(|_| !in_transaction) else {
                    this.stage_database_row_delete(row, cx);
                    return;
                };
                if let Err(error) = this.submit_database_changes(
                    vec![RowChange::Delete { original }],
                    Some(RecordCommit::Delete { row }),
                    window,
                    cx,
                ) {
                    if let Some(page) = this.active_database_table_mut() {
                        page.error = Some(format!("{}：{error:#}", tr("删除失败")));
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn stage_database_row_delete(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(table) = self.active_database_table_mut() else {
            return;
        };
        if table.busy || table.uncertain || table.editor.is_some() {
            return;
        }
        let Some(draft) = &mut table.draft else {
            return;
        };
        if draft.metadata.read_only_reason.is_some() || row >= draft.rows.len() {
            return;
        }
        if draft.rows[row].original.is_none() {
            draft.rows.remove(row);
        } else if !draft.metadata.primary_key.is_empty() {
            draft.rows[row].deleted = !draft.rows[row].deleted;
        }
        table.grid.update(cx, |grid, cx| grid.clear_selection(cx));
        table.refresh_grid(cx);
        cx.notify();
    }
    fn revert_database_rows(&mut self, cx: &mut Context<Self>) {
        let Some(table) = self.active_database_table_mut() else {
            return;
        };
        if table.busy {
            return;
        }
        if let (Some(draft), Some((data, _, _))) = (&mut table.draft, &table.data) {
            *draft = TableDraft::new(data, draft.metadata.clone()).with_kind(draft.kind);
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
    fn submit_database_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(token) = self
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
            if let Some(table) = self.active_database_table_mut() {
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
        cx: &mut Context<Self>,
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
                let Some(connection) = this.database.connections.iter_mut().find(|connection| {
                    connection.profile.id == id && connection.generation == generation
                }) else {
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
                            this.refresh_redis_database_key_count(&id, &object.database, window, cx);
                        }
                        this.load_database_table_with_find(id, object, TableMode::Data, page, load, window, cx);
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
    pub(super) fn database_edit_actions(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
        let selected = selected.and_then(|row| draft?.rows.get(row));
        let can_modify = selected.is_some_and(|row| {
            row.original.is_none()
                || draft.is_some_and(|draft| !draft.metadata.primary_key.is_empty())
        });
        let (row_icon, row_action) = if selected.is_some_and(|row| row.deleted) {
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
                .on_click(cx.listener(|this, _, window, cx| this.add_database_row(window, cx))),
            )
            .child(
                table_icon_button(
                    "database-row-delete",
                    row_icon,
                    format!("{row_action}{item}"),
                    !disabled && can_modify && table.editor.is_none(),
                )
                .on_click(cx.listener(|this, _, window, cx| this.delete_database_row(window, cx))),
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
                .on_click(cx.listener(|this, _, window, cx| this.submit_database_rows(window, cx))),
            )
            .child(
                table_icon_button(
                    "database-table-revert",
                    assets::IconName::Undo2,
                    "撤销暂存",
                    !table.busy && table.data_pending(),
                )
                .tooltip(tr("撤销暂存 · 仅清除本地改动"))
                .on_click(cx.listener(|this, _, _, cx| this.revert_database_rows(cx))),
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
