use super::*;
use anyhow::{Result, ensure};
use devkit::database::validate_mongo_document_edit;
use gpui_kit::component::{WindowExt, input::Position};

struct MongoDocumentEditor {
    owner: WeakEntity<Workbench>,
    token: u64,
    row: Option<(usize, String)>,
    input: Entity<EditorState>,
    validation: Option<Result<(), String>>,
}

impl MongoDocumentEditor {
    fn validate(&mut self, stage: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value();
        let row = self
            .row
            .as_ref()
            .map(|(row, document)| (*row, document.as_str()));
        let result = self.owner.update(cx, |owner, cx| {
            owner.validate_mongo_document(self.token, row, text.as_ref(), stage, cx)
        });
        self.validation = Some(
            result
                .context("集合数据页已关闭")
                .and_then(|result| result)
                .map_err(|error| format!("{error:#}")),
        );
        if stage && matches!(self.validation, Some(Ok(()))) {
            window.close_dialog(cx);
        }
        cx.notify();
    }
}

impl Render for MongoDocumentEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let height = (window.viewport_size().height - px(250.)).clamp(px(130.), px(440.));
        div()
            .id("mongo-document-editor")
            .test_support()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div().h(height).child(
                    Editor::new(&self.input)
                        .aria_label(tr("文档内容"))
                        .size_full(),
                ),
            )
            .child(
                div()
                    .text_size(ui_px(12.))
                    .text_color(cx.global::<Theme>().muted_foreground)
                    .child(tr(
                        "使用 Extended JSON。添加或更新后暂存，点击工具栏的「提交」写入数据库。",
                    )),
            )
            .when_some(self.validation.as_ref(), |body, validation| {
                let (message, color) = match validation {
                    Ok(()) => (tr("文档验证通过"), cx.global::<Theme>().foreground),
                    Err(error) => (error.as_str(), cx.global::<Theme>().danger),
                };
                body.child(
                    div()
                        .id("mongo-document-validation")
                        .aria_label(message.to_owned())
                        .test_support()
                        .text_size(ui_px(12.))
                        .text_color(color)
                        .child(message.to_owned()),
                )
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("mongo-document-validate")
                            .label(tr("验证文档"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.validate(false, window, cx);
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("mongo-document-apply")
                            .primary()
                            .label(tr(if self.row.is_some() {
                                "更新"
                            } else {
                                "添加"
                            }))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.validate(true, window, cx);
                            })),
                    )
                    .child(
                        Button::new("mongo-document-cancel")
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}

impl Workbench {
    fn mongo_document_draft(&self, token: u64) -> Option<&TableDraft> {
        let (_, page) = self.active_data_page(token)?;
        let draft = page.draft.as_ref()?;
        (draft.kind == DriverKind::Mongodb
            && draft.metadata.read_only_reason.is_none()
            && !page.mongo_view
            && !page.object.name.starts_with("system.")
            && !page.busy
            && !page.uncertain
            && page.editor.is_none())
        .then_some(draft)
    }

    pub(in crate::ui::database::browser) fn open_mongo_document_editor(
        &mut self,
        token: u64,
        row: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.mongo_document_draft(token) else {
            return;
        };
        let row = match row {
            Some(row) => {
                let Some(text) = draft.mongo_document(row).filter(|_| draft.editable(row, 0))
                else {
                    return;
                };
                Some((row, text.to_owned()))
            }
            None => None,
        };
        let adding = row.is_none();
        let title = tr(if !adding {
            "编辑文档"
        } else {
            "添加文档"
        });
        let input = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .line_number(true)
                .default_value(row.as_ref().map_or("{\n  \n}", |(_, text)| text.as_str()))
        });
        let input_to_focus = input.clone();
        let owner = cx.entity().downgrade();
        let editor = cx.new(|cx| {
            cx.subscribe(
                &input,
                |editor: &mut MongoDocumentEditor, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) && editor.validation.take().is_some() {
                        cx.notify();
                    }
                },
            )
            .detach();
            MongoDocumentEditor {
                owner,
                token,
                row,
                input,
                validation: None,
            }
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .centered()
                .width(px(720.))
                .overlay_closable(false)
                .title(title)
                .on_ok(|_, _, _| false)
                .child(editor.clone())
        });
        input_to_focus.update(cx, |input, cx| {
            if adding {
                input.set_cursor_position(Position::new(1, 2), window, cx);
            } else {
                input.focus(window, cx);
            }
        });
    }

    fn validate_mongo_document(
        &mut self,
        token: u64,
        row: Option<(usize, &str)>,
        text: &str,
        stage: bool,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let draft = self
            .mongo_document_draft(token)
            .context("集合数据页当前不可编辑")?;
        let original = if let Some((row, baseline)) = row {
            ensure!(
                draft.editable(row, 0) && draft.mongo_document(row) == Some(baseline),
                "文档已变化，请重新打开编辑器"
            );
            draft.rows[row]
                .original
                .as_ref()
                .map(|original| match original.first() {
                    Some(Cell::Text(document)) => Ok(document.as_str()),
                    _ => anyhow::bail!("原始文档不可用，请刷新后重试"),
                })
                .transpose()?
        } else {
            None
        };
        validate_mongo_document_edit(text, original)?;
        if stage {
            let table = self.active_database_table_mut().unwrap();
            let draft = table.draft.as_mut().unwrap();
            let value = EditValue::Value(Cell::Text(text.to_owned()));
            if let Some((row, _)) = row {
                draft.rows[row].values[0] = value;
            } else {
                draft.rows.push(DraftRow {
                    original: None,
                    values: vec![value],
                    deleted: false,
                });
            }
            table.error = None;
            table.refresh_grid(cx);
            cx.notify();
        }
        Ok(())
    }

    pub(in crate::ui::database::browser) fn confirm_mongo_document_delete(
        &mut self,
        token: u64,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self
            .mongo_document_draft(token)
            .filter(|draft| draft.can_delete(row))
        else {
            return;
        };
        if draft.rows[row].deleted {
            self.toggle_database_row_delete(row, cx);
            return;
        }
        let Some(document) = draft.mongo_document(row).map(str::to_owned) else {
            return;
        };
        let answer = dialogs::confirm(
            tr("删除文档"),
            tr("确认后将暂存删除，点击工具栏的「提交」后写入数据库。"),
            Some(tr("取消")),
            tr("删除"),
            window,
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            if answer.await == Ok(true) {
                let _ = view.update_in(cx, |this, _, cx| {
                    if this.mongo_document_draft(token).is_some_and(|draft| {
                        draft.editable(row, 0)
                            && draft.mongo_document(row) == Some(document.as_str())
                    }) {
                        this.toggle_database_row_delete(row, cx);
                    }
                });
            }
        })
        .detach();
    }
}
