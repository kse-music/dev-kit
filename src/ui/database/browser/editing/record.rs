use super::*;
use anyhow::{Result, ensure};
use gpui_kit::component::{
    WindowExt,
    input::{Position, Textarea},
};

mod json_folding;
mod redis;
mod sql;

enum RecordInput {
    Sql(sql::SqlRecord),
    Mongo(Entity<EditorState>),
    Elasticsearch {
        id: Entity<InputState>,
        source: Entity<EditorState>,
        new: bool,
    },
    Redis(redis::RedisKey),
}

struct RecordEditor {
    owner: WeakEntity<Workbench>,
    token: u64,
    kind: DriverKind,
    row: Option<(usize, DraftRow)>,
    columns: Vec<String>,
    input: RecordInput,
    direct_save: bool,
    saving: bool,
    save_uncertain: bool,
    validated: bool,
    error: Option<String>,
}

enum RecordApply {
    Finished(FocusHandle),
    Saving(oneshot::Receiver<Result<FocusHandle, RecordCommitError>>),
}

impl RecordEditor {
    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving || self.save_uncertain {
            return;
        }
        let result = self.values(cx).and_then(|values| {
            self.owner
                .update(cx, |owner, cx| {
                    owner
                        .database_actions()
                        .apply_record(self, values, window, cx)
                })
                .context(tr("数据页已关闭"))?
        });
        match result {
            Ok(RecordApply::Finished(focus)) => {
                window.close_dialog(cx);
                focus.focus(window, cx);
            }
            Ok(RecordApply::Saving(reply)) => {
                self.saving = true;
                self.error = None;
                self.validated = false;
                let previous_focus = window.focused(cx);
                window.blur(cx);
                window.refresh();
                cx.notify();
                cx.spawn_in(window, async move |view, cx| {
                    let result = reply.await.unwrap_or_else(|_| {
                        Err(RecordCommitError {
                            message: tr("无法确认记录是否保存，请刷新核对。").into(),
                            uncertain: true,
                        })
                    });
                    let _ = view.update_in(cx, |this, window, cx| {
                        this.saving = false;
                        match result {
                            Ok(focus) => {
                                window.close_dialog(cx);
                                focus.focus(window, cx);
                            }
                            Err(error) => {
                                this.error = Some(error.message);
                                this.save_uncertain = error.uncertain;
                                if let Some(focus) = previous_focus {
                                    focus.focus(window, cx);
                                }
                                window.refresh();
                                cx.notify();
                            }
                        }
                    });
                })
                .detach();
            }
            Err(error) => {
                self.validated = false;
                self.error = Some(format!("{error:#}"));
                cx.notify();
            }
        }
    }

    fn values(&self, cx: &App) -> Result<Vec<EditValue>> {
        let baseline = self.row.as_ref().map(|(_, row)| &row.values);
        match &self.input {
            RecordInput::Mongo(input) => {
                let text = input.read(cx).value();
                let original = self
                    .row
                    .as_ref()
                    .and_then(|(_, row)| row.original.as_ref())
                    .map(|row| match row.first() {
                        Some(Cell::Text(document)) => Ok(document.as_str()),
                        _ => anyhow::bail!("原始文档不可用，请刷新后重试"),
                    })
                    .transpose()?;
                devkit::database::validate_mongo_document_edit(text.as_ref(), original)?;
                Ok(vec![EditValue::Value(Cell::Text(text.to_string()))])
            }
            RecordInput::Sql(sql) => {
                let mut values = sql.values(cx)?;
                if let Some(baseline) = baseline {
                    values.extend_from_slice(&baseline[values.len()..]);
                } else {
                    values.resize(self.columns.len(), EditValue::Default);
                }
                Ok(values)
            }
            RecordInput::Elasticsearch { id, source, new } => {
                let text = source.read(cx).value();
                let json: serde_json::Value =
                    serde_json::from_str(text.as_ref()).context(tr("JSON 格式错误"))?;
                ensure!(json.is_object(), "{}", tr("文档必须是 JSON 对象"));
                let mut values = baseline
                    .cloned()
                    .unwrap_or_else(|| vec![EditValue::Default; self.columns.len()]);
                if *new {
                    let id = id.read(cx).value();
                    values[0] = if id.is_empty() {
                        EditValue::Default
                    } else {
                        EditValue::Value(Cell::Text(id.to_string()))
                    };
                }
                if let Some(EditValue::Value(Cell::Text(previous))) =
                    baseline.and_then(|v| v.get(1))
                    && serde_json::from_str::<serde_json::Value>(previous)
                        .ok()
                        .as_ref()
                        == Some(&json)
                {
                    return Ok(values);
                }
                values[1] = EditValue::Value(Cell::Text(text.to_string()));
                Ok(values)
            }
            RecordInput::Redis(redis) => {
                let original = self
                    .row
                    .as_ref()
                    .and_then(|(_, row)| row.original.as_deref());
                let values = redis.values(baseline, self.columns.len(), cx)?;
                devkit::database::validate_redis_key_edit(&self.columns, original, &values)?;
                Ok(values)
            }
        }
    }
}

impl Render for RecordEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let height = dialogs::editor_height(window);
        let mongo = matches!(self.input, RecordInput::Mongo(_));
        let body = match &self.input {
            RecordInput::Sql(sql) => sql.render(height, cx).into_any_element(),
            RecordInput::Mongo(input) => Editor::new(input)
                .h(height)
                .aria_label(tr("文档内容"))
                .readonly(self.saving)
                .into_any_element(),
            RecordInput::Elasticsearch { id, source, new } => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div().flex().items_center().gap_2().child("_id").child(
                        div()
                            .id("database-document-id")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(id).readonly(!new).aria_label("_id")),
                    ),
                )
                .child(
                    div()
                        .id("database-document-source")
                        .test_support()
                        .child(Editor::new(source).h(height).aria_label(tr("文档内容"))),
                )
                .into_any_element(),
            RecordInput::Redis(redis) => redis.render(height, cx).into_any_element(),
        };
        let body = dialogs::body()
            .relative()
            .child(body)
            .when(mongo, |body| {
                body.child(dialogs::description(cx).child(tr("使用 Extended JSON。")))
            })
            .when(self.saving, |body| {
                body.child(div().absolute().inset_0().occlude())
            });
        let message = self
            .error
            .as_deref()
            .or(self.validated.then_some(tr("文档验证通过")));
        div()
            .id(if mongo {
                "mongo-document-editor"
            } else {
                "database-record-editor"
            })
            .test_support()
            .flex()
            .flex_col()
            .child(body.when_some(message, |body, message| {
                body.child(
                    div()
                        .id(if mongo {
                            "mongo-document-validation"
                        } else {
                            "database-record-error"
                        })
                        .test_support()
                        .aria_label(message.to_owned())
                        .text_size(ui_px(12.))
                        .text_color(if self.error.is_some() {
                            cx.global::<Theme>().danger
                        } else {
                            cx.global::<Theme>().foreground
                        })
                        .child(message.to_owned()),
                )
            }))
            .child(
                dialogs::footer(cx)
                    .when(mongo, |footer| {
                        footer.child(
                            dialogs::button("mongo-document-validate")
                                .label(tr("验证文档"))
                                .disabled(self.saving || self.save_uncertain)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let result = this.values(cx);
                                    this.validated = result.is_ok();
                                    this.error = result.err().map(|error| format!("{error:#}"));
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        dialogs::description(cx)
                            .flex_1()
                            .text_size(ui_px(12.))
                            .child(tr(if self.direct_save {
                                "保存仅写入当前记录。"
                            } else {
                                "事务中的暂存改动由「提交事务」写入。"
                            })),
                    )
                    .child(
                        dialogs::button(if mongo {
                            "mongo-document-cancel"
                        } else {
                            "database-record-cancel"
                        })
                        .ghost()
                        .label(tr("取消"))
                        .disabled(self.saving)
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        dialogs::button(if mongo {
                            "mongo-document-apply"
                        } else if self.direct_save {
                            "database-record-save"
                        } else {
                            "database-record-stage"
                        })
                        .primary()
                        .label(tr(if self.saving {
                            "保存中…"
                        } else if self.direct_save {
                            "保存"
                        } else {
                            "暂存"
                        }))
                        .disabled(self.saving || self.save_uncertain)
                        .on_click(cx.listener(|this, _, window, cx| this.apply(window, cx))),
                    ),
            )
    }
}

pub(in crate::ui::database::browser) fn row_editable(draft: &TableDraft, row: usize) -> bool {
    match draft.kind {
        DriverKind::Mongodb => draft.editable(row, 0),
        DriverKind::Elasticsearch => {
            draft.editable(row, 1)
                && matches!(draft.rows[row].values.get(1), Some(EditValue::Value(Cell::Text(_))))
        }
        DriverKind::Redis => {
            draft.editable(row, 2)
                && redis::KINDS.iter().any(|(kind, _)| {
                    matches!(draft.rows[row].values.get(1), Some(EditValue::Value(Cell::Text(value))) if value == kind)
                })
        }
        _ => (0..draft.metadata.columns.len() - draft.metadata.hidden_columns)
            .any(|column| draft.editable(row, column)),
    }
}

impl DatabaseActions<'_> {
    pub(in crate::ui::database::browser) fn open_database_record(
        &mut self,
        token: u64,
        row: Option<usize>,
        column: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some((_, page)) = self.database.active_data_page(token) else {
            return;
        };
        let Some(draft) = page.draft.as_ref() else {
            return;
        };
        if page.busy || page.uncertain || draft.metadata.read_only_reason.is_some() {
            return;
        }
        if draft.kind == DriverKind::Mongodb && self.database.mongo_document_draft(token).is_none()
        {
            return;
        }
        let page = self.database.active_database_table_mut().unwrap();
        if !page.finish_inline_cell(cx) {
            return;
        }
        let draft = page.draft.as_ref().unwrap();
        let baseline = match row {
            Some(row) if row_editable(draft, row) => Some((row, draft.rows[row].clone())),
            Some(_) => return,
            None => None,
        };
        let existing = baseline
            .as_ref()
            .and_then(|(_, row)| row.original.as_ref())
            .is_some();
        let values = baseline.as_ref().map(|(_, row)| &row.values);
        let kind = draft.kind;
        let adding = row.is_none();
        let direct_save = page.transaction.is_none();
        let columns = draft
            .metadata
            .columns
            .iter()
            .map(|column| column.name.clone())
            .collect();
        let (input, focus, title) = match kind {
            DriverKind::Mongodb => {
                let document = row
                    .and_then(|row| draft.mongo_document(row))
                    .unwrap_or("{\n  \n}");
                let input = cx.new(|cx| {
                    EditorState::new(window, cx)
                        .language("json")
                        .line_number(true)
                        .default_value(document)
                });
                let focus = input.read(cx).focus_handle(cx);
                (
                    RecordInput::Mongo(input),
                    focus,
                    if adding {
                        "添加文档"
                    } else {
                        "编辑文档"
                    },
                )
            }
            DriverKind::Elasticsearch => {
                let id = values
                    .and_then(|values| values.first())
                    .map(value_text)
                    .unwrap_or_default();
                let source = values
                    .and_then(|values| values.get(1))
                    .map(value_text)
                    .unwrap_or_else(|| "{\n  \n}".into());
                let source = cx.new(|cx| json_folding::document_editor(source, window, cx));
                let focus = source.read(cx).focus_handle(cx);
                let input = RecordInput::Elasticsearch {
                    id: cx.new(|cx| {
                        InputState::new(window, cx)
                            .placeholder(tr("留空自动生成"))
                            .default_value(id)
                    }),
                    source,
                    new: !existing,
                };
                (
                    input,
                    focus,
                    if adding {
                        "添加文档"
                    } else {
                        "编辑文档"
                    },
                )
            }
            DriverKind::Redis => {
                let redis = redis::RedisKey::new(values, existing, window, cx);
                let focus = redis.focus(adding, column, cx);
                (
                    RecordInput::Redis(redis),
                    focus,
                    if adding { "新增键" } else { "编辑键" },
                )
            }
            _ => {
                let sql = sql::SqlRecord::new(draft, row, column, window, cx);
                let focus = sql.focus(cx);
                (
                    RecordInput::Sql(sql),
                    focus,
                    if adding {
                        "新增记录"
                    } else {
                        "编辑记录"
                    },
                )
            }
        };
        let owner = cx.entity().downgrade();
        let mongo_input = match &input {
            RecordInput::Mongo(input) => Some(input.clone()),
            _ => None,
        };
        let editor = cx.new(|cx| {
            if let Some(input) = &mongo_input {
                cx.subscribe(
                    input,
                    |editor: &mut RecordEditor, _, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change) && !editor.save_uncertain {
                            editor.error = None;
                            editor.validated = false;
                            cx.notify();
                        }
                    },
                )
                .detach();
            }
            RecordEditor {
                owner,
                token,
                kind,
                row: baseline,
                columns,
                input,
                direct_save,
                saving: false,
                save_uncertain: false,
                validated: false,
                error: None,
            }
        });
        dialogs::open(
            window,
            cx,
            dialogs::EDITOR,
            tr(title),
            move |dialog, _, cx| {
                let saving = editor.read(cx).saving;
                dialog
                    .overlay_closable(false)
                    .keyboard(!saving)
                    .when(saving, |dialog| {
                        dialog.title(dialogs::header(tr(title), cx))
                    })
                    .on_ok(|_, _, _| false)
                    .child(editor.clone())
            },
        );
        if let Some(input) = mongo_input.filter(|_| adding) {
            input.update(cx, |input, cx| {
                input.set_cursor_position(Position::new(1, 2), window, cx)
            });
        } else {
            focus.focus(window, cx);
        }
    }

    fn apply_record(
        &mut self,
        editor: &RecordEditor,
        mut values: Vec<EditValue>,
        window: &Window,
        cx: &mut Context<Workbench>,
    ) -> Result<RecordApply> {
        let (connection, table) = self
            .database
            .active_data_page(editor.token)
            .context(tr("数据页已关闭"))?;
        let draft = table
            .draft
            .as_ref()
            .filter(|draft| {
                !table.busy
                    && !table.uncertain
                    && table.editor.is_none()
                    && !connection.browse.changing_object(&table.object)
                    && (!editor.direct_save || table.transaction.is_none())
                    && draft.kind == editor.kind
                    && draft.metadata.columns.len() == values.len()
                    && draft.metadata.read_only_reason.is_none()
                    && draft
                        .metadata
                        .columns
                        .iter()
                        .map(|column| &column.name)
                        .eq(&editor.columns)
            })
            .context(tr("数据页当前不可编辑"))?;
        if let Some((row, baseline)) = &editor.row {
            ensure!(
                draft.rows.get(*row) == Some(baseline) && row_editable(draft, *row),
                "{}",
                tr("记录已变化，请重新打开编辑器")
            );
            ensure!(
                baseline
                    .values
                    .iter()
                    .zip(&values)
                    .enumerate()
                    .all(
                        |(column, (before, after))| before == after || draft.editable(*row, column)
                    ),
                "{}",
                tr("只读字段不能修改")
            );
        } else {
            ensure!(
                draft
                    .metadata
                    .columns
                    .iter()
                    .zip(&values)
                    .all(|(column, value)| !column.generated || *value == EditValue::Default),
                "{}",
                tr("只读字段不能修改")
            );
        }
        if editor.direct_save {
            let edited = DraftRow {
                original: editor
                    .row
                    .as_ref()
                    .and_then(|(_, row)| row.original.clone()),
                values,
                deleted: false,
            };
            if let Some(change) = edited.change() {
                let (answer, reply) = oneshot::channel();
                self.submit_database_changes(
                    vec![change],
                    Some(RecordCommit::Save {
                        row: editor.row.as_ref().map(|(row, _)| *row),
                        answer,
                    }),
                    window,
                    cx,
                )?;
                return Ok(RecordApply::Saving(reply));
            }
            values = edited.values;
        }
        let table = self.database.active_database_table_mut().unwrap();
        let draft = table.draft.as_mut().unwrap();
        let row = if let Some((row, _)) = &editor.row {
            draft.rows[*row].values = values;
            *row
        } else {
            let row = draft.rows.len();
            draft.rows.push(DraftRow {
                original: None,
                values,
                deleted: false,
            });
            row
        };
        table.error = None;
        table.refresh_grid(cx);
        table.grid.update(cx, |grid, cx| {
            let column = grid
                .selected_cell()
                .map(|(_, column)| column)
                .or_else(|| grid.selected_col())
                .unwrap_or(0);
            grid.set_selected_cell(row, column, cx);
        });
        cx.notify();
        Ok(RecordApply::Finished(table.grid.read(cx).focus_handle(cx)))
    }
}

fn value_text(value: &EditValue) -> String {
    match value {
        EditValue::Default | EditValue::Value(Cell::Null) => String::new(),
        EditValue::Value(Cell::Text(text)) => text.clone(),
        EditValue::Value(Cell::Binary(bytes)) => hex::encode(bytes),
    }
}

pub(super) fn binary_value(text: &str) -> Result<EditValue> {
    let text = text.trim();
    let text = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("\\x"))
        .unwrap_or(text);
    Ok(EditValue::Value(Cell::Binary(
        hex::decode(text).context(tr("请输入完整的十六进制字节"))?,
    )))
}
