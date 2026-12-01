use super::*;

mod mongo_document;
#[cfg(test)]
mod tests;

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
        self.rows
            .iter()
            .filter_map(|row| match &row.original {
                Some(original) if row.deleted => Some(RowChange::Delete {
                    original: original.clone(),
                }),
                Some(original) if row.modified() => Some(RowChange::Update {
                    original: original.clone(),
                    values: row.values.clone(),
                }),
                None => Some(RowChange::Insert {
                    values: row.values.clone(),
                }),
                _ => None,
            })
            .collect()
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
    input: CellInput,
}

enum CellInput {
    Panel(Entity<EditorState>),
    Inline {
        value: Entity<TextareaState>,
        initial: SharedString,
        changed: bool,
        _events: Subscription,
    },
}

impl CellEditor {
    fn panel_input(&self) -> Option<&Entity<EditorState>> {
        match &self.input {
            CellInput::Panel(value) => Some(value),
            CellInput::Inline { .. } => None,
        }
    }

    pub(super) fn inline_input(&self) -> Option<(usize, usize, Entity<TextareaState>)> {
        match &self.input {
            CellInput::Inline { value, .. } => Some((self.row, self.column, value.clone())),
            CellInput::Panel(_) => None,
        }
    }

    pub(super) fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.input {
            CellInput::Panel(value) => value.read(cx).focus_handle(cx),
            CellInput::Inline { value, .. } => value.read(cx).focus_handle(cx),
        }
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
    pub(super) fn finish_inline_cell(&mut self, cx: &mut Context<Workbench>) -> bool {
        !self
            .editor
            .as_ref()
            .is_some_and(|editor| matches!(editor.input, CellInput::Inline { .. }))
            || self.stage_cell(cx)
    }

    fn stage_cell(&mut self, cx: &mut Context<Workbench>) -> bool {
        let Some(editor) = &self.editor else {
            return true;
        };
        let Some(draft) = &mut self.draft else {
            return false;
        };
        let (mode, text) = match &editor.input {
            CellInput::Panel(value) => (editor.mode, value.read(cx).value()),
            CellInput::Inline {
                value,
                initial,
                changed,
                ..
            } => {
                let text = value.read(cx).value();
                // A navigation action can run before the input's Change event is delivered.
                if !changed && &text == initial {
                    self.editor = None;
                    self.error = None;
                    self.refresh_grid(cx);
                    cx.notify();
                    return true;
                }
                let mode = if editor.mode == ValueMode::Hex {
                    ValueMode::Hex
                } else {
                    ValueMode::Value
                };
                (mode, text)
            }
        };
        let value = match mode {
            ValueMode::Default => EditValue::Default,
            ValueMode::Null => EditValue::Value(Cell::Null),
            ValueMode::Value | ValueMode::Hex => {
                if mode == ValueMode::Hex || draft.metadata.columns[editor.column].binary {
                    match hex::decode(text.strip_prefix("0x").unwrap_or(&text).trim()) {
                        Ok(value) => EditValue::Value(Cell::Binary(value)),
                        Err(_) => {
                            self.error = Some(
                                "二进制值请输入完整十六进制字节（如 00ff），或选择 NULL / DEFAULT"
                                    .into(),
                            );
                            cx.notify();
                            return false;
                        }
                    }
                } else {
                    EditValue::Value(Cell::Text(text.to_string()))
                }
            }
        };
        if draft.kind == DriverKind::Redis
            && editor.column == 1
            && draft.rows[editor.row].values[1] != value
        {
            let sample = match &value {
                EditValue::Value(Cell::Text(kind)) => match kind.as_str() {
                    "string" => Some(""),
                    "list" | "set" => Some(r#"[""]"#),
                    "hash" => Some(r#"[["field",""]]"#),
                    "zset" => Some(r#"[["member",0]]"#),
                    "stream" => Some(r#"[{"id":"*","fields":[["field",""]]}]"#),
                    _ => None,
                },
                _ => None,
            };
            let Some(sample) = sample else {
                self.error = Some("请选择 string、list、hash、set、zset 或 stream 类型".into());
                cx.notify();
                return false;
            };
            draft.rows[editor.row].values[2] = EditValue::Value(Cell::Text(sample.into()));
        }
        draft.rows[editor.row].values[editor.column] = value;
        self.editor = None;
        self.error = None;
        self.refresh_grid(cx);
        cx.notify();
        true
    }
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
    pub(crate) fn guard_database_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.database.connections.iter().any(|connection| {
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
        }) {
            self.status = "数据库对象操作正在提交，请等待结果后退出".into();
            cx.notify();
            return false;
        }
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
        if matches!(editor.input, CellInput::Inline { .. })
            && selected != Some((editor.row, editor.column))
        {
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
        let Some(CellEditor {
            row,
            column,
            input: CellInput::Inline { .. },
            ..
        }) = &table.editor
        else {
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
                let source = columns.source_column(index % column_count);
                draft.editable(row, source)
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
            if editor.panel_input().is_some() {
                table.notice = Some("先暂存或取消当前单元格编辑".into());
                cx.notify();
                return;
            }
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
                input: CellInput::Inline { value, changed, .. },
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
            input: CellInput::Inline {
                value: value.clone(),
                initial: value.read(cx).value(),
                changed: false,
                _events: events,
            },
        });
        table.error = None;
        table.refresh_grid(cx);
        value.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        cx.notify();
    }
    pub(super) fn open_database_cell(
        &mut self,
        id: &str,
        object: &TableRef,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(table) = self
            .database
            .connections
            .iter_mut()
            .find(|connection| connection.profile.id == id)
            .and_then(|connection| {
                connection
                    .browse
                    .tables
                    .iter_mut()
                    .find(|table| &table.object == object)
            })
        else {
            return;
        };
        if table.mode != TableMode::Data || table.busy || table.uncertain {
            return;
        }
        let Some(draft) = &table.draft else { return };
        let column = if draft.kind == DriverKind::Mongodb {
            0
        } else {
            column
        };
        if !draft.editable(row, column) {
            return;
        }
        // A second cell must not silently replace unfinished input.
        if table
            .editor
            .as_ref()
            .is_some_and(|editor| editor.panel_input().is_some())
        {
            table.notice = Some("先暂存或取消当前单元格编辑".into());
            cx.notify();
            return;
        }
        if !table.finish_inline_cell(cx) {
            return;
        }
        let draft = table.draft.as_ref().unwrap();
        let (mut mode, value) = editor_value(draft, row, column);
        if mode == ValueMode::Hex && !matches!(draft.kind, DriverKind::Redis | DriverKind::Sqlite) {
            mode = ValueMode::Value;
        }
        let json = draft.metadata.columns[column].json_type.is_some()
            || (draft.kind == DriverKind::Redis
                && column == 2
                && draft.rows[row].values.get(1)
                    != Some(&EditValue::Value(Cell::Text("string".into()))));
        let value = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(if json { "json" } else { "plaintext" })
                .default_value(value)
        });
        value.read(cx).focus_handle(cx).focus(window, cx);
        table.editor = Some(CellEditor {
            row,
            column,
            mode,
            input: CellInput::Panel(value),
        });
        table.error = None;
        cx.notify();
    }
    pub(super) fn apply_database_cell(&mut self, cx: &mut Context<Self>) -> bool {
        self.active_database_table_mut()
            .is_some_and(|table| table.stage_cell(cx))
    }
    pub(super) fn add_database_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.apply_database_cell(cx) {
            return;
        }
        let Some(table) = self.active_database_table_mut() else {
            return;
        };
        if table.busy || table.uncertain {
            return;
        }
        let Some(draft) = &mut table.draft else {
            return;
        };
        if draft.metadata.read_only_reason.is_some() {
            return;
        }
        let row = draft.rows.len();
        let mut values = vec![EditValue::Default; draft.metadata.columns.len()];
        match draft.kind {
            DriverKind::Mongodb => values[0] = EditValue::Value(Cell::Text("{}".into())),
            DriverKind::Elasticsearch => values[1] = EditValue::Value(Cell::Text("{}".into())),
            DriverKind::Redis => {
                for (index, value) in ["", "string", "", "-1"].into_iter().enumerate() {
                    values[index] = EditValue::Value(Cell::Text(value.into()));
                }
            }
            _ => {}
        }
        draft.rows.push(DraftRow {
            original: None,
            values,
            deleted: false,
        });
        let sql = draft.kind.language() == "sql";
        let editor_column = if sql {
            None
        } else if draft.kind == DriverKind::Elasticsearch {
            Some(1)
        } else {
            draft
                .metadata
                .columns
                .iter()
                .position(|column| !column.generated)
        };
        table.refresh_grid(cx);
        table.grid.update(cx, |grid, cx| {
            let column = if sql {
                grid.selected_cell()
                    .map(|(_, column)| column)
                    .or_else(|| grid.selected_col())
                    .unwrap_or(0)
            } else {
                0
            };
            grid.set_selected_cell(row, column, cx);
            if sql {
                grid.focus_handle(cx).focus(window, cx);
            }
        });
        if let Some(column) = editor_column {
            let object = table.object.clone();
            let id = self.database.active.clone().unwrap();
            self.open_database_cell(&id, &object, row, column, window, cx);
        }
        cx.notify();
    }
    fn delete_database_row(&mut self, cx: &mut Context<Self>) {
        let row = self.active_database_table_mut().and_then(|table| {
            let grid = table.grid.read(cx);
            grid.selected_row()
                .or_else(|| grid.selected_cell().map(|(row, _)| row))
        });
        if let Some(row) = row {
            self.toggle_database_row_delete(row, cx);
        }
    }

    pub(super) fn toggle_database_row_delete(&mut self, row: usize, cx: &mut Context<Self>) {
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
        let connection = &mut self.database.connections[index];
        let Some(table) = connection
            .browse
            .active_table()
            .and_then(|index| connection.browse.tables.get_mut(index))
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
        let refresh_redis_count = draft.kind == DriverKind::Redis
            && changes.iter().any(|change| {
                matches!(change, RowChange::Insert { .. } | RowChange::Delete { .. })
            });
        let Some(session) = &connection.browse.session else {
            return;
        };
        let response = match session.load(BrowseRequest::Commit {
            table: table.object.clone(),
            columns: draft
                .metadata
                .columns
                .iter()
                .map(|column| column.name.clone())
                .collect(),
            changes,
        }) {
            Ok(response) => response,
            Err(error) => {
                table.error = Some(format!("尚未发送提交：{error:#}"));
                cx.notify();
                return;
            }
        };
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
                match outcome {
                    CommitOutcome::Committed { rows } => {
                        let page = table.data.as_ref().map(|(_, page, _)| *page).unwrap_or(0);
                        table.draft = None;
                        table.data = None;
                        table.notice = Some(format!("已提交 {rows} 行改动"));
                        table.refresh_grid(cx);
                        if refresh_redis_count {
                            this.refresh_redis_database_key_count(&id, &object.database, window, cx);
                        }
                        this.load_database_table(id, object, TableMode::Data, page, window, cx);
                    }
                    CommitOutcome::Rejected { message } => {
                        table.error = Some(if connection.profile.config.kind().language() == "sql" { format!("未写入（事务已回滚或尚未开始）：{message}。暂存改动已保留") } else { format!("本次未写入：{message}。暂存改动已保留") });
                    }
                    CommitOutcome::Partial { rows, message } => {
                        table.uncertain = true;
                        table.error = Some(format!("已有 {rows} 项写入成功；{message}。禁止整批重复提交，请核对后清除暂存并刷新"));
                    }
                    CommitOutcome::Unknown { message } => {
                        table.uncertain = true;
                        table.error =
                            Some(format!("{message}。自动重试已停用；核对后可清除暂存并刷新"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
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
                )
                .disabled(disabled)
                .on_click(cx.listener(|this, _, window, cx| this.add_database_row(window, cx))),
            )
            .child(
                table_icon_button(
                    "database-row-delete",
                    row_icon,
                    format!("{row_action}{item}"),
                )
                .disabled(disabled || !can_modify || table.editor.is_some())
                .on_click(cx.listener(|this, _, _, cx| this.delete_database_row(cx))),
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
                )
                .disabled(disabled || (pending == 0 && table.editor.is_none()))
                .on_click(cx.listener(|this, _, window, cx| this.submit_database_rows(window, cx))),
            )
            .child(
                table_icon_button("database-table-revert", assets::IconName::Undo2, "撤销暂存")
                    .tooltip(tr("撤销暂存 · 仅清除本地改动"))
                    .disabled(table.busy || !table.data_pending())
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

    pub(super) fn database_cell_editor_button(
        &self,
        connection: &DatabaseConnection,
        table: &TablePage,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selection = ResultGrid::selected_cell(table.grid.read(cx)).map(|(row, column)| {
            let column = match connection.profile.config.kind() {
                DriverKind::Mongodb => 0,
                DriverKind::Redis => 2,
                DriverKind::Elasticsearch => 1,
                _ => column,
            };
            (row, column)
        });
        let id = connection.profile.id.clone();
        let object = table.object.clone();
        Button::new("database-cell-edit")
            .small()
            .ghost()
            .icon(Icon::new(assets::IconName::SquarePen).size(px(14.)))
            .label(tr("单元格编辑器"))
            .disabled(
                table.busy
                    || table.uncertain
                    || table
                        .editor
                        .as_ref()
                        .is_some_and(|editor| editor.panel_input().is_some())
                    || selection.is_none_or(|(row, column)| {
                        table
                            .draft
                            .as_ref()
                            .is_none_or(|draft| !draft.editable(row, column))
                    }),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some((row, column)) = selection {
                    this.open_database_cell(&id, &object, row, column, window, cx);
                }
            }))
    }

    pub(super) fn database_cell_editor(&self, cx: &mut Context<Self>) -> AnyElement {
        let connection = &self.database.connections[self.database.index().unwrap()];
        let table = &connection.browse.tables[connection.browse.active_table().unwrap()];
        let draft = table.draft.as_ref();
        let kind = connection.profile.config.kind();
        let mut toolbar = div().flex().flex_col();
        if let Some(draft) = draft {
            let hint = match kind {
                DriverKind::Mongodb => Some(
                    "完整 Extended JSON 文档；已有 _id 不可修改。每个文档独立提交，整批不保证回滚。",
                ),
                DriverKind::Elasticsearch => Some(
                    "_source 为 JSON 对象；已有 ID 不可修改，新增 ID 可自动生成。每个文档独立提交。",
                ),
                DriverKind::Redis => Some(
                    "键名和类型创建后不可修改；TTL 为 -1 或正整数秒，未编辑则保留原到期时间。集合值用 JSON 数组；每个键独立提交。",
                ),
                _ => None,
            };
            if let Some(hint) = hint.filter(|_| table.editor.is_some()) {
                toolbar = toolbar.child(div().px_3().py_1().text_size(ui_px(11.)).child(hint));
            }
            let hint = draft.metadata.read_only_reason.as_deref().or_else(|| {
                draft
                    .metadata
                    .primary_key
                    .is_empty()
                    .then_some("无主键：可新增，修改和删除不可用")
            });
            if let Some(hint) = hint {
                toolbar = toolbar.child(
                    div()
                        .px_3()
                        .py_1()
                        .text_size(ui_px(11.))
                        .child(hint.to_string()),
                );
            }
        }
        if let Some(editor) = &table.editor
            && let Some(value) = editor.panel_input()
        {
            let redis_type = draft
                .and_then(|draft| draft.rows[editor.row].values.get(1))
                .and_then(|value| match value {
                    EditValue::Value(Cell::Text(value)) => Some(value.as_str()),
                    _ => None,
                })
                .unwrap_or("string");
            let format_hint = if kind == DriverKind::Redis && editor.column == 2 {
                Some(match redis_type {
                    "list" | "set" => {
                        "数组示例：[\"a\",\"b\"]；二进制成员用 {\"$binary\":\"00ff\"}"
                    }
                    "hash" => "字段和值示例：[[\"field\",\"value\"]]",
                    "zset" => "成员和分数示例：[[\"member\",1.5]]",
                    "stream" => {
                        "消息示例：[{\"id\":\"*\",\"fields\":[[\"field\",\"value\"]]}]；修改已有消息会删除旧 ID 并以新 ID 追加，保留消费者组。"
                    }
                    _ => "普通字符串使用值模式；二进制选择 Hex 并输入完整十六进制字节。",
                })
            } else if kind == DriverKind::Redis && editor.column == 3 {
                Some("TTL：-1 表示永久，正整数表示从提交时开始的秒数；不编辑则保留原到期时间。")
            } else {
                None
            };
            let name = draft
                .map(|draft| draft.metadata.columns[editor.column].name.clone())
                .unwrap_or_default();
            toolbar = toolbar.child(
                div()
                    .px_3()
                    .pb_2()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(format!(
                                "第 {} 行 · {name}{}",
                                editor.row + 1,
                                if draft.is_some_and(
                                    |draft| draft.metadata.columns[editor.column].binary
                                ) {
                                    "（十六进制）"
                                } else {
                                    ""
                                }
                            ))
                            .children(
                                [
                                    (ValueMode::Value, "值"),
                                    (ValueMode::Null, "NULL"),
                                    (ValueMode::Default, "DEFAULT"),
                                    (ValueMode::Hex, "Hex"),
                                ]
                                .into_iter()
                                .enumerate()
                                .filter(|(_, (mode, _))| {
                                    if kind.language() == "sql" {
                                        *mode != ValueMode::Hex || kind == DriverKind::Sqlite
                                    } else {
                                        *mode == ValueMode::Value
                                            || (kind == DriverKind::Redis
                                                && (editor.column == 0
                                                    || (editor.column == 2
                                                        && draft.is_some_and(|draft| {
                                                            draft.rows[editor.row].values[1]
                                                                == EditValue::Value(Cell::Text(
                                                                    "string".into(),
                                                                ))
                                                        })))
                                                && *mode == ValueMode::Hex)
                                            || (kind == DriverKind::Elasticsearch
                                                && editor.column == 0
                                                && *mode == ValueMode::Default)
                                    }
                                })
                                .map(|(index, (mode, label))| {
                                    Button::new(("database-cell-mode", index))
                                        .small()
                                        .label(
                                            if kind.language() != "sql"
                                                && mode == ValueMode::Default
                                            {
                                                "自动生成"
                                            } else {
                                                label
                                            },
                                        )
                                        .when(editor.mode == mode, |button| button.primary())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(table) = this.active_database_table_mut() {
                                                if let Some(editor) = &mut table.editor {
                                                    editor.mode = mode;
                                                }
                                            }
                                            cx.notify();
                                        }))
                                }),
                            )
                            .child(
                                Button::new("database-cell-apply")
                                    .small()
                                    .label(tr("暂存单元格"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.apply_database_cell(cx);
                                    })),
                            )
                            .child(
                                Button::new("database-cell-cancel")
                                    .small()
                                    .label(tr("取消编辑"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_database_cell(cx);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .when(kind == DriverKind::Redis && editor.column == 1, |body| {
                        body.child(
                            div().flex().gap_2().children(
                                ["string", "list", "hash", "set", "zset", "stream"]
                                    .into_iter()
                                    .enumerate()
                                    .map(|(index, kind)| {
                                        Button::new(("database-redis-type", index))
                                            .small()
                                            .label(kind)
                                            .tooltip(tr("选择类型；暂存后为新键填入可编辑示例值"))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                if let Some(page) = this.active_database_table_mut()
                                                {
                                                    if let Some(editor) = &mut page.editor
                                                        && let CellInput::Panel(value) =
                                                            &editor.input
                                                    {
                                                        editor.mode = ValueMode::Value;
                                                        value.update(cx, |state, cx| {
                                                            state.set_value(kind, window, cx)
                                                        });
                                                    }
                                                }
                                                cx.notify();
                                            }))
                                    }),
                            ),
                        )
                    })
                    .when_some(format_hint, |body, hint| {
                        body.child(div().text_size(ui_px(11.)).child(hint))
                    })
                    .child(
                        Editor::new(value)
                            .h(px(if kind.language() == "sql" { 82. } else { 150. }))
                            .disabled(!matches!(editor.mode, ValueMode::Value | ValueMode::Hex))
                            .aria_label(tr("单元格值")),
                    ),
            );
        }
        toolbar.into_any_element()
    }
}
