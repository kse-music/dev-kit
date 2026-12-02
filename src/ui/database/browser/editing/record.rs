use super::*;
use anyhow::{Result, ensure};
use gpui_kit::component::{WindowExt, input::Textarea};

mod json_folding;
mod redis;
mod sql;

enum RecordInput {
    Sql(sql::SqlRecord),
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
    error: Option<String>,
}

impl RecordEditor {
    fn stage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let result = self.values(cx).and_then(|values| {
            self.owner
                .update(cx, |owner, cx| owner.stage_record(self, values, cx))
                .context(tr("数据页已关闭"))?
        });
        match result {
            Ok(focus) => {
                window.close_dialog(cx);
                focus.focus(window, cx);
            }
            Err(error) => {
                self.error = Some(format!("{error:#}"));
                cx.notify();
            }
        }
    }

    fn values(&self, cx: &App) -> Result<Vec<EditValue>> {
        let baseline = self.row.as_ref().map(|(_, row)| &row.values);
        match &self.input {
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
        let height = (window.viewport_size().height - px(330.)).clamp(px(140.), px(460.));
        let body = match &self.input {
            RecordInput::Sql(sql) => sql.render(height, cx).into_any_element(),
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
        div()
            .id("database-record-editor")
            .test_support()
            .flex()
            .flex_col()
            .gap_3()
            .child(body)
            .when_some(self.error.as_ref(), |body, error| {
                body.child(
                    div()
                        .id("database-record-error")
                        .test_support()
                        .aria_label(error.clone())
                        .text_size(ui_px(12.))
                        .text_color(cx.global::<Theme>().danger)
                        .child(error.clone()),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .text_size(ui_px(12.))
                            .text_color(cx.global::<Theme>().muted_foreground)
                            .child(tr("暂存后，点击数据页的「提交」写入数据库。")),
                    )
                    .child(
                        Button::new("database-record-stage")
                            .primary()
                            .label(tr("暂存"))
                            .on_click(cx.listener(|this, _, window, cx| this.stage(window, cx))),
                    )
                    .child(
                        Button::new("database-record-cancel")
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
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

impl Workbench {
    pub(in crate::ui::database::browser) fn open_database_record(
        &mut self,
        token: u64,
        row: Option<usize>,
        column: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_, page)) = self.active_data_page(token) else {
            return;
        };
        let Some(draft) = page.draft.as_ref() else {
            return;
        };
        if page.busy || page.uncertain || draft.metadata.read_only_reason.is_some() {
            return;
        }
        if draft.kind == DriverKind::Mongodb {
            self.open_mongo_document_editor(token, row, window, cx);
            return;
        }
        let page = self.active_database_table_mut().unwrap();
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
        let columns = draft
            .metadata
            .columns
            .iter()
            .map(|column| column.name.clone())
            .collect();
        let (input, focus, title) = match kind {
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
        let editor = cx.new(|_| RecordEditor {
            owner,
            token,
            kind,
            row: baseline,
            columns,
            input,
            error: None,
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .centered()
                .width(px(720.))
                .overlay_closable(false)
                .title(tr(title))
                .on_ok(|_, _, _| false)
                .child(editor.clone())
        });
        focus.focus(window, cx);
    }

    fn stage_record(
        &mut self,
        editor: &RecordEditor,
        values: Vec<EditValue>,
        cx: &mut Context<Self>,
    ) -> Result<FocusHandle> {
        let (_, table) = self
            .active_data_page(editor.token)
            .context(tr("数据页已关闭"))?;
        let draft = table
            .draft
            .as_ref()
            .filter(|draft| {
                !table.busy
                    && !table.uncertain
                    && table.editor.is_none()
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
        let table = self.active_database_table_mut().unwrap();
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
        Ok(table.grid.read(cx).focus_handle(cx))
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
