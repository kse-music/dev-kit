use super::*;

// Keep the original schema document and edit only the fields represented by the grid.
fn schema(text: &str) -> Option<Map<String, Value>> {
    let mut rule: Map<String, Value> = serde_json::from_str(text).ok()?;
    let schema = match rule.len() {
        0 => json!({"bsonType": "object"}),
        1 => rule.remove("$jsonSchema")?,
        _ => return None,
    };
    let schema = schema.as_object()?;
    if schema.get("properties").is_some_and(|p| {
        p.as_object()
            .is_none_or(|p| p.values().any(|p| !p.is_object()))
    }) || schema.get("required").is_some_and(|r| {
        r.as_array()
            .is_none_or(|r| r.iter().any(|r| !r.is_string()))
    }) {
        return None;
    }
    Some(schema.clone())
}

fn properties(schema: &Map<String, Value>) -> Option<&Map<String, Value>> {
    schema.get("properties").and_then(Value::as_object)
}

fn required(schema: &Map<String, Value>, name: &str) -> bool {
    schema
        .get("required")
        .and_then(Value::as_array)
        .is_some_and(|values| values.iter().any(|value| value.as_str() == Some(name)))
}

fn update_schema(
    design: &mut CollectionDesigner,
    schema: Map<String, Value>,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) {
    let rule = pretty(&json!({"$jsonSchema": schema}));
    design.rule_dirty = rule != design.original.rule;
    design
        .rule
        .update(cx, |editor, cx| editor.set_value(rule, window, cx));
    cx.notify();
}

impl DatabaseView<'_> {
    pub(super) fn mongo_schema_actions(
        &self,
        token: u64,
        design: &CollectionDesigner,
        editable: bool,
        cx: &mut Context<Workbench>,
    ) -> Div {
        let rule = design.rule.read(cx).value();
        let schema = schema(&rule);
        let visible = !design.schema_text && schema.is_some();
        let selected = design.schema_selection.is_some();
        let mut bar = div().flex();
        if !visible {
            return bar;
        }
        for (id, title, icon, needs_selection) in [
            (
                "mongo-schema-add",
                "添加属性",
                assets::IconName::CirclePlus,
                false,
            ),
            (
                "mongo-schema-insert",
                "插入属性",
                assets::IconName::CirclePlus,
                true,
            ),
            (
                "mongo-schema-edit",
                "编辑属性",
                assets::IconName::SquarePen,
                true,
            ),
            (
                "mongo-schema-delete",
                "删除属性",
                assets::IconName::CircleMinus,
                true,
            ),
        ] {
            let enabled = editable && (!needs_selection || selected);
            bar = bar.child(
                Button::new(id)
                    .small()
                    .ghost()
                    .icon(action_icon(icon, enabled))
                    .label(title)
                    .disabled(!enabled)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        match id {
                            "mongo-schema-delete" => this
                                .database_actions()
                                .remove_mongo_schema_property(token, window, cx),
                            _ => this
                                .database_actions()
                                .prompt_mongo_schema_property(token, id, window, cx),
                        }
                    })),
            );
        }
        if let Some(fields) = schema.as_ref().and_then(properties)
            && let Some(position) = fields
                .keys()
                .position(|name| design.schema_selection.as_ref() == Some(name))
        {
            for (id, label, icon, offset, available) in [
                (
                    "mongo-schema-up",
                    "上移",
                    assets::IconName::ArrowUp,
                    -1,
                    position > 0,
                ),
                (
                    "mongo-schema-down",
                    "下移",
                    assets::IconName::ArrowDown,
                    1,
                    position + 1 < fields.len(),
                ),
            ] {
                bar = bar.child(
                    Button::new(id)
                        .small()
                        .ghost()
                        .icon(action_icon(icon, editable && available))
                        .label(label)
                        .disabled(!editable || !available)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.database_actions()
                                .move_mongo_schema_property(token, offset, window, cx);
                        })),
                );
            }
        }
        bar
    }

    pub(super) fn mongo_schema_editor(
        &self,
        token: u64,
        design: &CollectionDesigner,
        editable: bool,
        palette: &Palette,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let rule = design.rule.read(cx).value();
        let schema = schema(&rule);
        let raw = design.schema_text || schema.is_none();
        let headings = [
            ("名称", 180.),
            ("BSON 类型", 103.),
            ("必需", 55.),
            ("标题", 160.),
            ("描述", 225.),
        ];
        let modes = div().flex().gap_1().children(
            [
                ("mongo-validation-properties", "属性", false),
                ("mongo-validation-text", "规则文本", true),
            ]
            .into_iter()
            .map(|(id, label, text)| {
                Button::new(id)
                    .small()
                    .ghost()
                    .label(label)
                    .selected(raw == text)
                    .disabled(!text && schema.is_none())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(design) = this.database.active_collection_design(token) {
                            design.schema_text = text;
                            design.schema_selection = None;
                            cx.notify();
                        }
                    }))
            }),
        );
        let content = if raw {
            div()
                .id("mongo-validation-rule")
                .test_support()
                .child(
                    Editor::new(&design.rule)
                        .h(px(235.))
                        .disabled(!editable)
                        .aria_label(tr("集合验证器")),
                )
                .into_any_element()
        } else {
            let schema = schema.as_ref().unwrap();
            let header = div().flex().bg(palette.background).children(
                headings
                    .into_iter()
                    .enumerate()
                    .map(|(i, (name, width))| designer_header(*palette, i, name, width, false)),
            );
            div()
                .id("mongo-validation-grid")
                .test_support()
                .overflow_x_scroll()
                .child(div().w(px(723.)).flex().flex_col().child(header).children(
                    properties(schema).into_iter().flatten().enumerate().map(
                        |(position, (name, field))| {
                            let selected = design.schema_selection.as_ref() == Some(name);
                            let label = name.clone();
                            let values = [
                                name.clone(),
                                field
                                    .get("bsonType")
                                    .map(design_field_text)
                                    .unwrap_or_default(),
                                if required(schema, name) {
                                    "✓".into()
                                } else {
                                    String::new()
                                },
                                field["title"].as_str().unwrap_or_default().into(),
                                field["description"].as_str().unwrap_or_default().into(),
                            ];
                            div()
                                .id(("mongo-schema-property", position))
                                .test_support()
                                .flex()
                                .border_b_1()
                                .border_color(palette.border)
                                .cursor_pointer()
                                .when(selected, |row| row.bg(palette.tint))
                                .children(headings.into_iter().zip(values).map(
                                    |((_, width), value)| {
                                        div()
                                            .flex_none()
                                            .w(px(width))
                                            .px_2()
                                            .py_1()
                                            .border_r_1()
                                            .border_color(palette.border)
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .child(value)
                                    },
                                ))
                                .on_click(cx.listener(
                                    move |this, event: &ClickEvent, window, cx| {
                                        if let Some(design) =
                                            this.database.active_collection_design(token)
                                        {
                                            design.schema_selection = Some(label.clone());
                                            cx.notify();
                                        }
                                        if editable && event.click_count() == 2 {
                                            this.database_actions().prompt_mongo_schema_property(
                                                token,
                                                "mongo-schema-edit",
                                                window,
                                                cx,
                                            );
                                        }
                                    },
                                ))
                        },
                    ),
                ))
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(property(
                "验证器类型",
                div().child(if schema.is_some() && !(raw && rule.trim() == "{}") {
                    "JSON Schema"
                } else {
                    "查询表达式"
                }),
                palette,
            ))
            .child(modes)
            .child(content)
            .into_any_element()
    }
}

impl DatabaseActions<'_> {
    fn prompt_mongo_schema_property(
        &mut self,
        token: u64,
        action: &'static str,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(design) = self.database.active_collection_design(token) else {
            return;
        };
        let Some(schema) = schema(&design.rule.read(cx).value()) else {
            return;
        };
        let selected = design.schema_selection.clone();
        let editing = if action == "mongo-schema-edit" {
            selected.clone()
        } else {
            None
        };
        let field = editing
            .as_deref()
            .and_then(|name| properties(&schema)?.get(name));
        let value = |key: &str| {
            field
                .and_then(|field| field.get(key))
                .map(design_field_text)
                .unwrap_or_default()
        };
        object_form(
            if editing.is_some() {
                "编辑属性"
            } else {
                "添加属性"
            },
            Some("JSON Schema"),
            vec![
                (
                    "mongo-schema-name",
                    "名称",
                    editing.clone().unwrap_or_default(),
                ),
                ("mongo-schema-type", "BSON 类型", value("bsonType")),
                ("mongo-schema-title", "标题", value("title")),
                ("mongo-schema-description", "描述", value("description")),
                (
                    "mongo-schema-required",
                    "必需（true 或 false）",
                    editing
                        .as_deref()
                        .is_some_and(|n| required(&schema, n))
                        .to_string(),
                ),
            ],
            false,
            move |this, values, _, window, cx| {
                let [name, kind, title, description, mandatory]: [String; 5] =
                    values.try_into().unwrap();
                let name = name.trim();
                anyhow::ensure!(!name.is_empty(), "请输入属性名称");
                let mandatory = mandatory
                    .trim()
                    .parse::<bool>()
                    .context("必需须填写 true 或 false")?;
                let design = this
                    .database
                    .active_collection_design(token)
                    .context("集合设计已切换")?;
                let mut schema =
                    self::schema(&design.rule.read(cx).value()).context("验证规则已切换")?;
                let mut fields = schema
                    .remove("properties")
                    .and_then(|v| v.as_object().cloned())
                    .unwrap_or_default();
                anyhow::ensure!(
                    editing.as_deref() == Some(name) || !fields.contains_key(name),
                    "属性名称已存在"
                );
                let anchor = if action == "mongo-schema-insert" {
                    selected.as_ref()
                } else {
                    editing.as_ref()
                };
                let index = anchor
                    .and_then(|anchor| fields.keys().position(|key| key == anchor))
                    .unwrap_or(fields.len());
                let mut field = editing
                    .as_ref()
                    .and_then(|name| fields.shift_remove(name))
                    .and_then(|v| v.as_object().cloned())
                    .unwrap_or_default();
                let kind = kind.trim();
                if kind.is_empty() {
                    field.remove("bsonType");
                } else if kind.starts_with('[') {
                    let types: Vec<String> =
                        serde_json::from_str(kind).context("BSON 类型数组无效")?;
                    field.insert("bsonType".into(), json!(types));
                } else {
                    field.insert("bsonType".into(), json!(kind));
                }
                for (key, text) in [("title", title), ("description", description)] {
                    if text.is_empty() {
                        field.remove(key);
                    } else {
                        field.insert(key.into(), json!(text));
                    }
                }
                let mut rows: Vec<_> = fields.into_iter().collect();
                rows.insert(index, (name.into(), Value::Object(field)));
                schema.insert(
                    "properties".into(),
                    Value::Object(rows.into_iter().collect()),
                );
                let mut required = schema
                    .remove("required")
                    .and_then(|v| v.as_array().cloned())
                    .unwrap_or_default();
                required.retain(|v| editing.as_deref() != v.as_str() && v.as_str() != Some(name));
                if mandatory {
                    required.push(json!(name));
                }
                if !required.is_empty() {
                    schema.insert("required".into(), Value::Array(required));
                }
                design.schema_selection = Some(name.into());
                update_schema(design, schema, window, cx);
                Ok(())
            },
            window,
            cx,
        );
    }

    fn remove_mongo_schema_property(
        &mut self,
        token: u64,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(design) = self.database.active_collection_design(token) else {
            return;
        };
        let Some(mut schema) = schema(&design.rule.read(cx).value()) else {
            return;
        };
        let Some(name) = design.schema_selection.take() else {
            return;
        };
        if let Some(Value::Object(fields)) = schema.get_mut("properties") {
            fields.shift_remove(&name);
        }
        if let Some(Value::Array(required)) = schema.get_mut("required") {
            required.retain(|value| value.as_str() != Some(name.as_str()));
            if required.is_empty() {
                schema.remove("required");
            }
        }
        update_schema(design, schema, window, cx);
    }

    fn move_mongo_schema_property(
        &mut self,
        token: u64,
        offset: isize,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(design) = self.database.active_collection_design(token) else {
            return;
        };
        let Some(mut schema) = schema(&design.rule.read(cx).value()) else {
            return;
        };
        let Some(Value::Object(fields)) = schema.get_mut("properties") else {
            return;
        };
        let Some(index) = fields
            .keys()
            .position(|name| design.schema_selection.as_ref() == Some(name))
        else {
            return;
        };
        let Some(next) = index
            .checked_add_signed(offset)
            .filter(|&i| i < fields.len())
        else {
            return;
        };
        let mut rows: Vec<_> = std::mem::take(fields).into_iter().collect();
        rows.swap(index, next);
        fields.extend(rows);
        update_schema(design, schema, window, cx);
    }
}
