use super::*;

#[cfg(test)]
#[path = "database_editing_tests.rs"]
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
}
impl TableDraft {
    pub(super) fn new(data: &ResultSet, metadata: EditMetadata) -> Self {
        Self {
            metadata,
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
        ResultSet {
            columns: self
                .metadata
                .columns
                .iter()
                .map(|column| column.name.clone())
                .collect(),
            rows: self
                .rows
                .iter()
                .map(|row| {
                    row.values
                        .iter()
                        .map(|value| match value {
                            EditValue::Default => Cell::Text("DEFAULT".into()),
                            EditValue::Value(value) => value.clone(),
                        })
                        .collect()
                })
                .collect(),
            row_count: self.rows.len() as u64,
            ..Default::default()
        }
    }
    fn editable(&self, row: usize, column: usize) -> bool {
        self.metadata.read_only_reason.is_none()
            && self.rows.get(row).is_some_and(|row| {
                !row.deleted && (row.original.is_none() || !self.metadata.primary_key.is_empty())
            })
            && self
                .metadata
                .columns
                .get(column)
                .is_some_and(|column| !column.generated)
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ValueMode {
    Value,
    Null,
    Default,
}
pub(super) struct CellEditor {
    row: usize,
    column: usize,
    mode: ValueMode,
    pub(super) value: Entity<EditorState>,
}
impl Workbench {
    pub(crate) fn cancel_database_cell(&mut self) -> bool {
        self.active_database_table_mut()
            .is_some_and(|table| table.editor.take().is_some())
    }
    pub(crate) fn guard_database_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.database.connections.iter().any(|connection| {
            connection
                .browse
                .tables
                .iter()
                .any(|table| table.submitting)
        }) {
            self.status = "表数据正在提交，请等待结果后退出".into();
            cx.notify();
            return false;
        }
        if !self
            .database
            .connections
            .iter()
            .any(|connection| connection.browse.pending())
        {
            return true;
        }
        if self.database_close_prompt {
            return false;
        }
        self.database_close_prompt = true;
        let answer = window.prompt(
            PromptLevel::Warning,
            "仍有未提交的表数据改动",
            Some("退出会丢弃本地暂存，不会自动提交。若之前提示提交结果未知，请先核对数据库。"),
            &["继续编辑", "丢弃并退出"],
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            let discard = answer.await.ok() == Some(1);
            let _ = view.update_in(cx, |this, window, cx| {
                this.database_close_prompt = false;
                if discard {
                    window.remove_window();
                }
                cx.notify();
            });
        })
        .detach();
        false
    }
    fn active_database_table_mut(&mut self) -> Option<&mut TablePage> {
        let index = self.database.index()?;
        let connection = self.database.connections.get_mut(index)?;
        connection
            .browse
            .tables
            .get_mut(connection.browse.active_table?)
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
        if !draft.editable(row, column) {
            return;
        }
        // A second cell must not silently replace unfinished input.
        if table.editor.is_some() {
            table.notice = Some("先暂存或取消当前单元格编辑".into());
            cx.notify();
            return;
        }
        let (mode, value) = match &draft.rows[row].values[column] {
            EditValue::Default => (ValueMode::Default, String::new()),
            EditValue::Value(Cell::Null) => (ValueMode::Null, String::new()),
            EditValue::Value(Cell::Binary(bytes)) => (ValueMode::Value, hex::encode(bytes)),
            EditValue::Value(Cell::Text(value)) => (
                ValueMode::Value,
                if draft.metadata.columns[column].binary {
                    value.strip_prefix("\\x").unwrap_or(value).to_string()
                } else {
                    value.clone()
                },
            ),
        };
        let value = cx.new(|cx| EditorState::new(window, cx).default_value(value));
        value.read(cx).focus_handle(cx).focus(window, cx);
        table.editor = Some(CellEditor {
            row,
            column,
            mode,
            value,
        });
        table.error = None;
        cx.notify();
    }
    fn apply_database_cell(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(table) = self.active_database_table_mut() else {
            return false;
        };
        let Some(editor) = &table.editor else {
            return true;
        };
        let Some(draft) = &mut table.draft else {
            return false;
        };
        let value = match editor.mode {
            ValueMode::Default => EditValue::Default,
            ValueMode::Null => EditValue::Value(Cell::Null),
            ValueMode::Value => {
                let value = editor.value.read(cx).value().to_string();
                if draft.metadata.columns[editor.column].binary {
                    match hex::decode(value.strip_prefix("0x").unwrap_or(&value).trim()) {
                        Ok(value) => EditValue::Value(Cell::Binary(value)),
                        Err(_) => {
                            table.error = Some(
                                "二进制值请输入完整十六进制字节（如 00ff），或选择 NULL / DEFAULT"
                                    .into(),
                            );
                            cx.notify();
                            return false;
                        }
                    }
                } else {
                    EditValue::Value(Cell::Text(value))
                }
            }
        };
        draft.rows[editor.row].values[editor.column] = value;
        table.editor = None;
        table.error = None;
        table.refresh_grid(cx);
        cx.notify();
        true
    }
    fn add_database_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        draft.rows.push(DraftRow {
            original: None,
            values: vec![EditValue::Default; draft.metadata.columns.len()],
            deleted: false,
        });
        let column = draft
            .metadata
            .columns
            .iter()
            .position(|column| !column.generated);
        table.refresh_grid(cx);
        table.grid.update(cx, |grid, cx| {
            grid.scroll_to_row(row, cx);
            grid.set_selected_cell(row, 0, cx)
        });
        let object = table.object.clone();
        let id = self.database.active.clone().unwrap();
        if let Some(column) = column {
            self.open_database_cell(&id, &object, row, column, window, cx);
        }
        cx.notify();
    }
    fn delete_database_row(&mut self, cx: &mut Context<Self>) {
        let Some(table) = self.active_database_table_mut() else {
            return;
        };
        if table.busy || table.uncertain || table.editor.is_some() {
            return;
        }
        let Some((row, _)) = table.grid.read(cx).selected_cell() else {
            return;
        };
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
            *draft = TableDraft::new(data, draft.metadata.clone());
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
        if !self.apply_database_cell(cx) {
            return;
        }
        let Some(index) = self.database.index() else {
            return;
        };
        let connection = &mut self.database.connections[index];
        let Some(table) = connection
            .browse
            .active_table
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
                        this.load_database_table(id, object, TableMode::Data, page, window, cx);
                    }
                    CommitOutcome::Rejected { message } => {
                        table.error = Some(format!(
                            "未写入（事务已回滚或尚未开始）：{message}。暂存改动已保留"
                        ));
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
    pub(super) fn database_edit_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let connection = &self.database.connections[self.database.index().unwrap()];
        let table = &connection.browse.tables[connection.browse.active_table.unwrap()];
        let draft = table.draft.as_ref();
        let disabled = table.busy
            || table.uncertain
            || draft.is_none_or(|draft| draft.metadata.read_only_reason.is_some());
        let selection = table.grid.read(cx).selected_cell();
        let selected = selection.and_then(|(row, _)| draft?.rows.get(row));
        let can_modify = selected.is_some_and(|row| {
            row.original.is_none()
                || draft.is_some_and(|draft| !draft.metadata.primary_key.is_empty())
        });
        let pending = draft
            .map(|draft| draft.rows.iter().filter(|row| row.modified()).count())
            .unwrap_or(0);
        let mut toolbar = div()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(Palette::new(self.workspace.dark).border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .child(
                        Button::new("database-row-add")
                            .small()
                            .label("新增行")
                            .disabled(disabled)
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.add_database_row(window, cx)
                                }),
                            ),
                    )
                    .child(
                        Button::new("database-cell-edit")
                            .small()
                            .label("编辑单元格")
                            .disabled(
                                disabled
                                    || !can_modify
                                    || table.editor.is_some()
                                    || selected.is_some_and(|row| row.deleted)
                                    || selection.is_none_or(|(_, column)| {
                                        draft.is_none_or(|draft| {
                                            draft.metadata.columns[column].generated
                                        })
                                    }),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let Some(index) = this.database.index() {
                                    let connection = &this.database.connections[index];
                                    if let Some(table) = connection
                                        .browse
                                        .active_table
                                        .and_then(|index| connection.browse.tables.get(index))
                                    {
                                        if let Some((row, column)) =
                                            table.grid.read(cx).selected_cell()
                                        {
                                            this.open_database_cell(
                                                &connection.profile.id.clone(),
                                                &table.object.clone(),
                                                row,
                                                column,
                                                window,
                                                cx,
                                            );
                                        }
                                    }
                                }
                            })),
                    )
                    .child(
                        Button::new("database-row-delete")
                            .small()
                            .label(if selected.is_some_and(|row| row.deleted) {
                                "恢复行"
                            } else {
                                "删除行"
                            })
                            .disabled(disabled || !can_modify || table.editor.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.delete_database_row(cx))),
                    )
                    .child(
                        Button::new("database-table-submit")
                            .small()
                            .primary()
                            .label(if table.submitting {
                                "正在提交…"
                            } else {
                                "提交"
                            })
                            .disabled(disabled || (pending == 0 && table.editor.is_none()))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_database_rows(window, cx)
                            })),
                    )
                    .child(
                        Button::new("database-table-revert")
                            .small()
                            .label("撤销暂存")
                            .tooltip("仅清除本地改动，不回滚已提交的数据")
                            .disabled(table.busy || !table.pending())
                            .on_click(cx.listener(|this, _, _, cx| this.revert_database_rows(cx))),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .child(format!("暂存 {pending} 行 · 提交后才写入")),
                    ),
            );
        if let Some(draft) = draft {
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
                        .pb_2()
                        .text_size(px(11.))
                        .child(hint.to_string()),
                );
            }
        }
        if let Some(editor) = &table.editor {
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
                                ]
                                .into_iter()
                                .enumerate()
                                .map(|(index, (mode, label))| {
                                    Button::new(("database-cell-mode", index))
                                        .small()
                                        .label(label)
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
                                    .label("暂存单元格")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.apply_database_cell(cx);
                                    })),
                            )
                            .child(
                                Button::new("database-cell-cancel")
                                    .small()
                                    .label("取消编辑")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(table) = this.active_database_table_mut() {
                                            table.editor = None;
                                        }
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        Editor::new(&editor.value)
                            .h(px(82.))
                            .disabled(editor.mode != ValueMode::Value)
                            .aria_label("单元格值"),
                    ),
            );
        }
        toolbar.into_any_element()
    }
}
