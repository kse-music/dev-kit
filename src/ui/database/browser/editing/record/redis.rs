use super::*;

pub(super) const KINDS: [(&str, &str); 6] = [
    ("string", ""),
    ("list", r#"[""]"#),
    ("hash", r#"[["field",""]]"#),
    ("set", r#"[""]"#),
    ("zset", r#"[["member",0]]"#),
    ("stream", r#"[{"id":"*","fields":[["field",""]]}]"#),
];

pub(super) struct RedisKey {
    key: Entity<InputState>,
    kind: usize,
    value: Entity<EditorState>,
    ttl: Entity<InputState>,
    existing: bool,
    key_hex: bool,
    value_hex: bool,
    initial_value: SharedString,
}

impl RedisKey {
    pub(super) fn new(
        values: Option<&Vec<EditValue>>,
        existing: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Self {
        let kind = values
            .and_then(|values| {
                KINDS
                    .iter()
                    .position(|(kind, _)| *kind == value_text(&values[1]))
            })
            .unwrap_or(0);
        let key = values
            .map(|values| value_text(&values[0]))
            .unwrap_or_default();
        let text = values
            .map(|values| value_text(&values[2]))
            .unwrap_or_default();
        let ttl = values
            .map(|values| value_text(&values[3]))
            .unwrap_or_else(|| "-1".into());
        let value = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(if kind == 0 { "plaintext" } else { "json" })
                .default_value(text)
        });
        Self {
            key: cx.new(|cx| InputState::new(window, cx).default_value(key)),
            kind,
            initial_value: value.read(cx).value(),
            value,
            ttl: cx.new(|cx| InputState::new(window, cx).default_value(ttl)),
            existing,
            key_hex: values
                .is_some_and(|values| matches!(values[0], EditValue::Value(Cell::Binary(_)))),
            value_hex: values
                .is_some_and(|values| matches!(values[2], EditValue::Value(Cell::Binary(_)))),
        }
    }

    pub(super) fn focus(&self, adding: bool, column: Option<usize>, cx: &App) -> FocusHandle {
        if adding {
            self.key.read(cx).focus_handle(cx)
        } else if column == Some(3) {
            self.ttl.read(cx).focus_handle(cx)
        } else {
            self.value.read(cx).focus_handle(cx)
        }
    }

    pub(super) fn values(
        &self,
        baseline: Option<&Vec<EditValue>>,
        column_count: usize,
        cx: &App,
    ) -> Result<Vec<EditValue>> {
        let mut values = baseline
            .cloned()
            .unwrap_or_else(|| vec![EditValue::Default; column_count]);
        if !self.existing {
            values[0] = parse_bytes(self.key.read(cx).value().as_ref(), self.key_hex)?;
            values[1] = EditValue::Value(Cell::Text(KINDS[self.kind].0.into()));
        }
        let body = self.value.read(cx).value();
        let original_binary = matches!(values[2], EditValue::Value(Cell::Binary(_)));
        let same_kind =
            baseline.is_some_and(|baseline| value_text(&baseline[1]) == KINDS[self.kind].0);
        if !same_kind || body != self.initial_value || self.value_hex != original_binary {
            values[2] = parse_bytes(body.as_ref(), self.value_hex)?;
        }
        values[3] = EditValue::Value(Cell::Text(self.ttl.read(cx).value().trim().to_owned()));
        Ok(values)
    }

    fn set_kind(&mut self, kind: usize, window: &mut Window, cx: &mut Context<RecordEditor>) {
        if self.kind == kind {
            return;
        }
        let text = self.value.read(cx).value();
        let text = if text.is_empty() || text.as_ref() == KINDS[self.kind].1 {
            KINDS[kind].1.to_owned()
        } else {
            text.to_string()
        };
        self.kind = kind;
        self.value_hex = false;
        self.value = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(if kind == 0 { "plaintext" } else { "json" })
                .default_value(text)
        });
    }

    fn set_hex(&mut self, key: bool, hex: bool, window: &mut Window, cx: &mut App) -> Result<()> {
        let (current, text) = if key {
            (&mut self.key_hex, self.key.read(cx).value())
        } else {
            (&mut self.value_hex, self.value.read(cx).value())
        };
        if *current == hex {
            return Ok(());
        }
        let text = if hex {
            hex::encode(text.as_bytes())
        } else {
            let EditValue::Value(Cell::Binary(bytes)) = binary_value(text.as_ref())? else {
                unreachable!()
            };
            String::from_utf8(bytes).context(tr("字节不是有效的 UTF-8，请继续使用 Hex"))?
        };
        *current = hex;
        if key {
            self.key
                .update(cx, |state, cx| state.set_value(text, window, cx));
        } else {
            self.value
                .update(cx, |state, cx| state.set_value(text, window, cx));
        }
        Ok(())
    }

    fn formats(&self, key: bool, cx: &mut Context<RecordEditor>) -> impl IntoElement {
        let current = if key { self.key_hex } else { self.value_hex };
        let id = if key {
            "database-redis-key-format"
        } else {
            "database-redis-value-format"
        };
        div()
            .flex()
            .gap_1()
            .children(
                [(false, "文本"), (true, "Hex")]
                    .into_iter()
                    .map(|(hex, label)| {
                        Button::new((id, usize::from(hex)))
                            .small()
                            .ghost()
                            .label(tr(label))
                            .selected(current == hex)
                            .toggled(current == hex)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let RecordInput::Redis(redis) = &mut this.input {
                                    this.error = redis
                                        .set_hex(key, hex, window, cx)
                                        .err()
                                        .map(|error| format!("{error:#}"));
                                    cx.notify();
                                }
                            }))
                    }),
            )
    }

    pub(super) fn render(
        &self,
        height: Pixels,
        cx: &mut Context<RecordEditor>,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(48.)).child(tr("键名")))
                    .child(
                        div()
                            .id("database-redis-key")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .child(
                                Input::new(&self.key)
                                    .aria_label(tr("键名"))
                                    .readonly(self.existing),
                            ),
                    )
                    .when(!self.existing, |row| row.child(self.formats(true, cx))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(48.)).child(tr("类型")))
                    .when(self.existing, |row| row.child(KINDS[self.kind].0))
                    .when(!self.existing, |row| {
                        row.children(KINDS.iter().enumerate().map(|(index, (kind, _))| {
                            Button::new(("database-redis-type", index))
                                .small()
                                .ghost()
                                .label(*kind)
                                .selected(index == self.kind)
                                .toggled(index == self.kind)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let RecordInput::Redis(redis) = &mut this.input {
                                        redis.set_kind(index, window, cx);
                                        this.error = None;
                                        cx.notify();
                                    }
                                }))
                        }))
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(48.)).child("TTL"))
                    .child(
                        div()
                            .id("database-redis-ttl")
                            .test_support()
                            .w(px(120.))
                            .child(Input::new(&self.ttl).aria_label("TTL")),
                    )
                    .child(
                        div()
                            .text_size(ui_px(12.))
                            .child(tr("-1 为永久，正整数为秒，未改动时保留原到期时间。")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(tr("值"))
                    .when(self.kind == 0, |row| row.child(self.formats(false, cx)))
                    .when(self.kind != 0, |row| row.child(KINDS[self.kind].1)),
            )
            .child(
                div().id("database-redis-value").test_support().child(
                    Editor::new(&self.value)
                        .h((height - px(110.)).max(px(100.)))
                        .aria_label(tr("键值")),
                ),
            )
    }
}

fn parse_bytes(text: &str, hex: bool) -> Result<EditValue> {
    if hex {
        binary_value(text)
    } else {
        Ok(EditValue::Value(Cell::Text(text.to_owned())))
    }
}
