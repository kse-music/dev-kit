use super::*;
use devkit::database::catalog::edit::EditColumn;
use serde_json::{Map, Value, json};

#[derive(Clone, Copy, PartialEq, Eq)]
enum FieldMode {
    Value,
    Null,
    Default,
}

struct SqlField {
    column: EditColumn,
    editable: bool,
    baseline: EditValue,
    initial_text: SharedString,
    mode: FieldMode,
    input: Entity<TextareaState>,
    value_button: FocusHandle,
}

impl SqlField {
    fn mode(value: &EditValue) -> FieldMode {
        match value {
            EditValue::Default => FieldMode::Default,
            EditValue::Value(Cell::Null) => FieldMode::Null,
            EditValue::Value(_) => FieldMode::Value,
        }
    }

    fn hex(&self) -> bool {
        self.column.binary || matches!(&self.baseline, EditValue::Value(Cell::Binary(_)))
    }

    fn value(&self, cx: &App) -> Result<EditValue> {
        let text = self.input.read(cx).value();
        if !self.editable || (self.mode == Self::mode(&self.baseline) && text == self.initial_text)
        {
            return Ok(self.baseline.clone());
        }
        Ok(match self.mode {
            FieldMode::Default => EditValue::Default,
            FieldMode::Null => EditValue::Value(Cell::Null),
            FieldMode::Value if self.hex() => binary_value(text.as_ref())?,
            FieldMode::Value => {
                if self.column.json_type.is_some() {
                    serde_json::from_str::<Value>(text.as_ref()).context(tr("JSON 格式错误"))?;
                }
                EditValue::Value(Cell::Text(text.to_string()))
            }
        })
    }
}

pub(super) struct SqlRecord {
    fields: Vec<SqlField>,
    json_input: Entity<EditorState>,
    json_baseline: Option<Vec<EditValue>>,
    new: bool,
    first_field: Option<usize>,
    scroll: ScrollHandle,
}

impl SqlRecord {
    pub(super) fn new(
        draft: &TableDraft,
        row: Option<usize>,
        column: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Self {
        let columns =
            &draft.metadata.columns[..draft.metadata.columns.len() - draft.metadata.hidden_columns];
        let fields = columns
            .iter()
            .enumerate()
            .map(|(index, column)| {
                let baseline = row.map_or(EditValue::Default, |row| {
                    draft.rows[row].values[index].clone()
                });
                let text = value_text(&baseline);
                let input = cx.new(|cx| TextareaState::new(window, cx).rows(2).default_value(text));
                SqlField {
                    column: column.clone(),
                    editable: row.map_or(!column.generated, |row| draft.editable(row, index)),
                    mode: SqlField::mode(&baseline),
                    baseline,
                    initial_text: input.read(cx).value(),
                    input,
                    value_button: cx.focus_handle(),
                }
            })
            .collect::<Vec<_>>();
        let first_field = column
            .filter(|&index| fields.get(index).is_some_and(|field| field.editable))
            .or_else(|| fields.iter().position(|field| field.editable));
        let scroll = ScrollHandle::new();
        if let Some(index) = first_field {
            scroll.scroll_to_item(index);
        }
        Self {
            fields,
            json_input: cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("json")
                    .line_number(true)
            }),
            json_baseline: None,
            new: row.is_none_or(|row| draft.rows[row].original.is_none()),
            first_field,
            scroll,
        }
    }

    pub(super) fn focus(&self, cx: &App) -> FocusHandle {
        self.first_field
            .map(|index| {
                let field = &self.fields[index];
                if field.mode == FieldMode::Value {
                    field.input.read(cx).focus_handle(cx)
                } else {
                    field.value_button.clone()
                }
            })
            .unwrap_or_else(|| self.json_input.read(cx).focus_handle(cx))
    }

    pub(super) fn values(&self, cx: &App) -> Result<Vec<EditValue>> {
        if let Some(baseline) = &self.json_baseline {
            return self.read_json(baseline, self.json_input.read(cx).value().as_ref());
        }
        self.fields
            .iter()
            .map(|field| field.value(cx).with_context(|| field.column.name.clone()))
            .collect()
    }

    fn read_json(&self, baseline: &[EditValue], text: &str) -> Result<Vec<EditValue>> {
        let rows: SqlJson = serde_json::from_str(text).context(tr("记录必须是有效的 JSON 对象"))?;
        let mut values = baseline.to_vec();
        if self.new {
            for (value, field) in values.iter_mut().zip(&self.fields) {
                if field.editable {
                    *value = EditValue::Default;
                }
            }
        }
        for (name, json) in rows.0 {
            let index = self
                .fields
                .iter()
                .position(|field| field.column.name == name)
                .with_context(|| format!("{} {name}", tr("未知字段")))?;
            let field = &self.fields[index];
            let value = if json == to_json(&baseline[index]) {
                baseline[index].clone()
            } else {
                from_json(field, &json).with_context(|| name.clone())?
            };
            ensure!(
                field.editable || value == baseline[index],
                "{} {name}",
                tr("只读字段不能修改")
            );
            values[index] = value;
        }
        Ok(values)
    }

    fn switch(
        &mut self,
        json: bool,
        window: &mut Window,
        cx: &mut Context<RecordEditor>,
    ) -> Result<()> {
        if json == self.json_baseline.is_some() {
            return Ok(());
        }
        let values = self.values(cx)?;
        if json {
            let fields = self
                .fields
                .iter()
                .zip(&values)
                .filter(|(_, value)| !(self.new && **value == EditValue::Default))
                .map(|(field, value)| (field.column.name.clone(), to_json(value)))
                .collect::<Map<_, _>>();
            let text = serde_json::to_string_pretty(&fields)?;
            self.json_input.update(cx, |input, cx| {
                input.set_value(text, window, cx);
                input.focus(window, cx);
            });
            self.json_baseline = Some(values);
        } else {
            for (field, value) in self.fields.iter_mut().zip(values) {
                field.input.update(cx, |input, cx| {
                    input.set_value(value_text(&value), window, cx)
                });
                field.initial_text = field.input.read(cx).value();
                field.mode = SqlField::mode(&value);
                field.baseline = value;
            }
            self.json_baseline = None;
            self.focus(cx).focus(window, cx);
        }
        Ok(())
    }

    pub(super) fn render(
        &self,
        height: Pixels,
        cx: &mut Context<RecordEditor>,
    ) -> impl IntoElement {
        let json = self.json_baseline.is_some();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div().flex().gap_1().children(
                    [
                        (false, "database-record-form-mode", "表单"),
                        (true, "database-record-json-mode", "JSON"),
                    ]
                    .into_iter()
                    .map(|(mode, id, label)| {
                        Button::new(id)
                            .small()
                            .ghost()
                            .selected(mode == json)
                            .toggled(mode == json)
                            .label(tr(label))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let RecordInput::Sql(sql) = &mut this.input {
                                    this.error = sql
                                        .switch(mode, window, cx)
                                        .err()
                                        .map(|error| format!("{error:#}"));
                                    cx.notify();
                                }
                            }))
                    }),
                ),
            )
            .when(json, |body| {
                body.child(
                    div().id("database-record-json").test_support().child(
                        Editor::new(&self.json_input)
                            .h(height)
                            .aria_label(tr("记录 JSON")),
                    ),
                )
                .child(
                    div()
                        .text_size(ui_px(12.))
                        .text_color(cx.global::<Theme>().muted_foreground)
                        .child(tr(if self.new {
                            "省略字段使用默认值，null 表示 SQL NULL。十六进制字节使用 $binary。"
                        } else {
                            "省略字段保留当前值，null 表示 SQL NULL。显式默认值使用 $default。"
                        })),
                )
            })
            .when(!json, |body| {
                body.child(
                    div()
                        .id("database-record-form")
                        .h(height)
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .flex()
                        .flex_col()
                        .gap_3()
                        .pr_2()
                        .children(self.fields.iter().enumerate().map(|(index, field)| {
                            let name = field.column.name.clone();
                            div()
                                .id(("database-record-field", index))
                                .test_support()
                                .flex()
                                .flex_col()
                                .flex_none()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_ellipsis()
                                                .child(name.clone()),
                                        )
                                        .when(field.hex(), |row| row.child("Hex"))
                                        .when(!field.editable, |row| row.child(tr("只读")))
                                        .children(
                                            [
                                                (FieldMode::Value, "值"),
                                                (FieldMode::Null, "NULL"),
                                                (FieldMode::Default, "DEFAULT"),
                                            ]
                                            .into_iter()
                                            .filter(|_| field.editable)
                                            .map(
                                                |(mode, label)| {
                                                    Button::new(label)
                                                        .small()
                                                        .ghost()
                                                        .label(tr(label))
                                                        .when(mode == FieldMode::Value, |button| {
                                                            button.track_focus(&field.value_button)
                                                        })
                                                        .selected(field.mode == mode)
                                                        .toggled(field.mode == mode)
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                if let RecordInput::Sql(sql) =
                                                                    &mut this.input
                                                                {
                                                                    let field =
                                                                        &mut sql.fields[index];
                                                                    field.mode = mode;
                                                                    if mode == FieldMode::Value {
                                                                        field
                                                                            .input
                                                                            .read(cx)
                                                                            .focus_handle(cx)
                                                                            .focus(window, cx);
                                                                    }
                                                                    this.error = None;
                                                                    cx.notify();
                                                                }
                                                            },
                                                        ))
                                                },
                                            ),
                                        ),
                                )
                                .child(
                                    Textarea::new(&field.input).aria_label(name).disabled(
                                        !field.editable || field.mode != FieldMode::Value,
                                    ),
                                )
                        })),
                )
            })
    }
}

fn to_json(value: &EditValue) -> Value {
    match value {
        EditValue::Default => json!({ "$default": true }),
        EditValue::Value(Cell::Null) => Value::Null,
        EditValue::Value(Cell::Text(text)) => Value::String(text.clone()),
        EditValue::Value(Cell::Binary(bytes)) => json!({ "$binary": hex::encode(bytes) }),
    }
}

fn from_json(field: &SqlField, value: &Value) -> Result<EditValue> {
    if value.is_null() {
        return Ok(EditValue::Value(Cell::Null));
    }
    if let Some(object) = value.as_object().filter(|object| object.len() == 1) {
        if object.get("$default") == Some(&Value::Bool(true)) {
            return Ok(EditValue::Default);
        }
        if let Some(binary) = object.get("$binary") {
            return binary_value(binary.as_str().context(tr("请输入完整的十六进制字节"))?);
        }
    }
    if field.hex() {
        return binary_value(value.as_str().context(tr("请输入完整的十六进制字节"))?);
    }
    let text = match value {
        Value::String(text) => text.clone(),
        Value::Number(_) | Value::Bool(_) => value.to_string(),
        _ if field.column.json_type.is_some() => value.to_string(),
        _ => anyhow::bail!("{}", tr("字段值必须是字符串、数字、布尔值或 null")),
    };
    if field.column.json_type.is_some() {
        serde_json::from_str::<Value>(&text).context(tr("JSON 格式错误"))?;
    }
    Ok(EditValue::Value(Cell::Text(text)))
}

struct SqlJson(Map<String, Value>);

impl<'de> serde::Deserialize<'de> for SqlJson {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        use serde::de::{Error, MapAccess, Visitor};
        struct Columns;
        impl<'de> Visitor<'de> for Columns {
            type Value = SqlJson;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a JSON object with unique column names")
            }

            fn visit_map<A: MapAccess<'de>>(
                self,
                mut entries: A,
            ) -> std::result::Result<SqlJson, A::Error> {
                let mut fields = Map::new();
                while let Some((name, value)) = entries.next_entry::<String, Value>()? {
                    if fields.contains_key(&name) {
                        return Err(A::Error::custom(format!("{} {name}", tr("重复字段"))));
                    }
                    fields.insert(name, value);
                }
                Ok(SqlJson(fields))
            }
        }
        deserializer.deserialize_map(Columns)
    }
}
