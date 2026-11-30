use super::*;
use std::{io::Write, path::Path};

enum FileAction {
    Save(String),
    Export(String),
}

impl Workbench {
    fn set_option(
        &mut self,
        index: usize,
        key: &str,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tabs[index]
            .draft
            .options
            .insert(key.into(), value.clone());
        if let Some(control) = self.tabs[index]
            .controls
            .iter()
            .find(|c| c.field().key == key)
        {
            match control {
                Control::Text(_, s) => s.update(cx, |s, cx| s.set_value(value, window, cx)),
                Control::Choice(field, s) => {
                    let label = field
                        .choices
                        .iter()
                        .find(|(v, _)| *v == value)
                        .map(|(_, label)| SharedString::from(*label));
                    if let Some(label) = label {
                        s.update(cx, |s, cx| s.set_selected_value(&label, window, cx));
                    }
                }
            }
        }
    }

    pub(super) fn clear_tool_input(
        &mut self,
        secondary: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.index() else { return };
        let tab = &mut self.tabs[index];
        tab.sync_draft(cx);
        tab.set_source(secondary, String::new(), window, cx);
        tab.clear_result(window, cx);
        tab.draft.comparison_cleared = tab.draft.tool == Tool::Diff && tab.has_input();
        tab.message.clear();
        tab.error = false;
        self.tool_input_changed(index, cx);
        self.autosave = None;
        self.persist(cx);
    }

    pub(in crate::ui) fn run_action(
        &mut self,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.index() else { return };
        self.tabs[index].sync_draft(cx);
        let tool = self.tabs[index].draft.tool;
        if tool == Tool::Mermaid && matches!(action, "format-source" | "reset-template") {
            let source = if action == "reset-template" {
                self.tabs[index].zoom = 1.;
                mermaid_template(self.tabs[index].draft.option("template"))
            } else {
                documents::format_mermaid_source(&self.tabs[index].draft.input)
            };
            self.tabs[index].set_source(false, source, window, cx);
            self.tool_input_changed(index, cx);
            self.schedule_save(window, cx);
            self.run_action("preview", window, cx);
            return;
        }
        if action == "fullscreen" {
            self.preview_expanded = !self.preview_expanded;
            if self.preview_expanded != window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            if self.preview_expanded {
                self.focus.focus(window, cx);
            } else {
                self.focus_current(window, cx);
            }
            cx.notify();
            return;
        }
        if action == "cancel" {
            self.tabs[index].live = None;
            self.tabs[index].cancel.store(true, Ordering::Relaxed);
            self.tabs[index].generation += 1;
            self.tabs[index].busy = false;
            self.tabs[index].message = "任务已取消".into();
            cx.notify();
            return;
        }
        if action == "copy" {
            let source = matches!(tool, Tool::Markdown | Tool::Mermaid);
            let value = if source {
                self.tabs[index].draft.input.clone()
            } else {
                self.tabs[index].output_text(cx)
            };
            if value.is_empty() {
                return;
            }
            cx.write_to_clipboard(ClipboardItem::new_string(value));
            self.tabs[index].message = if source {
                "已复制源码"
            } else {
                "已复制结果"
            }
            .into();
            cx.notify();
            return;
        }
        if matches!(action, "save-source" | "save-secondary" | "save") {
            let tab = &self.tabs[index];
            let value = match action {
                "save-source" => tab.draft.input.clone(),
                "save-secondary" => tab.draft.secondary.clone(),
                _ => tab.output_text(cx),
            };
            if value.is_empty() {
                return;
            }
            let extension = match tool {
                Tool::Json | Tool::Jwt => "json",
                Tool::Markdown => "md",
                Tool::Mermaid => "mmd",
                Tool::Html => "html",
                Tool::Diff if action == "save" => "diff",
                Tool::Config if action == "save-source" => tab.draft.option("from"),
                Tool::Config => tab.draft.option("to"),
                _ => "txt",
            };
            let filename = format!(
                "{}.{}",
                if matches!(tool, Tool::Markdown | Tool::Mermaid) {
                    documents::source_filename(&Request::from_draft(
                        &self.tabs[index].draft,
                        action,
                    ))
                } else if action == "save-secondary" {
                    "revised".into()
                } else if action == "save-source" {
                    format!("{}-source", tool.id())
                } else if tool == Tool::Html {
                    "formatted".into()
                } else {
                    tool.id().into()
                },
                extension
            );
            self.save_file(index, FileAction::Save(value), &filename, window, cx);
            return;
        }
        if action == "swap" {
            let result = self.tabs[index].output_text(cx);
            if tool != Tool::Diff && result.is_empty() {
                return;
            }
            let draft = self.tabs[index].draft.clone();
            if tool == Tool::Config {
                self.set_option(index, "from", draft.option("to").into(), window, cx);
                self.set_option(index, "to", draft.option("from").into(), window, cx);
            }
            if tool == Tool::Base64 {
                let mode = draft.option("mode");
                self.set_option(
                    index,
                    "mode",
                    match mode {
                        "encode" => "decode",
                        _ => "encode",
                    }
                    .into(),
                    window,
                    cx,
                );
            }
            self.tabs[index].set_source(
                false,
                if tool == Tool::Diff {
                    draft.secondary.clone()
                } else {
                    result
                },
                window,
                cx,
            );
            if tool == Tool::Diff {
                self.tabs[index].set_source(true, draft.input, window, cx);
            }
            self.tabs[index].clear_result(window, cx);
            self.tool_input_changed(index, cx);
            self.schedule_save(window, cx);
            self.dispatch_action(index, tool.primary_action(), None, window, cx);
            return;
        }
        if matches!(action, "pdf" | "svg" | "png" | "jpeg") {
            let extension = if action == "jpeg" { "jpg" } else { action };
            let filename = format!(
                "{}.{}",
                documents::source_filename(&Request::from_draft(&self.tabs[index].draft, action)),
                extension
            );
            self.save_file(
                index,
                FileAction::Export(action.into()),
                &filename,
                window,
                cx,
            );
            return;
        }
        self.dispatch_action(index, action, None, window, cx);
    }
    fn save_file(
        &mut self,
        index: usize,
        action: FileAction,
        filename: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selection = dialogs::save_file(filename, cx);
        let id = self.tabs[index].draft.id.clone();
        let generation = self.tabs[index].generation;
        cx.spawn_in(window, async move |view, cx| {
            let selection = selection.await;
            let save = view.update_in(cx, |this, window, cx| {
                let Some(index) = this.index().filter(|&i| {
                    this.tabs[i].draft.id == id && this.tabs[i].generation == generation
                }) else {
                    return None;
                };
                let file = match selection {
                    Ok(Some(file)) => file,
                    Ok(None) => return None,
                    Err(error) => {
                        this.tabs[index].message = format!("文件对话框失败：{error:#}");
                        this.tabs[index].error = true;
                        cx.notify();
                        return None;
                    }
                };
                match action {
                    FileAction::Save(value) => Some((file, value)),
                    FileAction::Export(action) => {
                        this.dispatch_action(index, &action, Some(file), window, cx);
                        None
                    }
                }
            });
            if let Ok(Some((file, value))) = save {
                let (message, error) = cx
                    .background_spawn(async move {
                        match write_result(&file, value.as_bytes()) {
                            Ok(()) => (format!("已保存 {}", file.display()), false),
                            Err(error) => (format!("保存失败：{error}"), true),
                        }
                    })
                    .await;
                let _ = view.update(cx, |this, cx| {
                    if let Some(tab) = this
                        .tabs
                        .iter_mut()
                        .find(|tab| tab.draft.id == id && tab.generation == generation)
                    {
                        tab.message = message;
                        tab.error = error;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }
    pub(super) fn dispatch_action(
        &mut self,
        index: usize,
        action: &str,
        destination: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = &mut self.tabs[index];
        let tool = tab.draft.tool;
        tab.draft.comparison_cleared = false;
        tab.live = None;
        // A preview started for the current input must not invalidate an open save dialog.
        if tab.busy {
            tab.cancel.store(true, Ordering::Relaxed);
            tab.generation += 1;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        tab.cancel = cancel.clone();
        let generation = tab.generation;
        let id = tab.draft.id.clone();
        tab.busy = true;
        tab.error = false;
        tab.message = "处理中…".into();
        let request = Request::from_draft(&tab.draft, action);
        let (sender, receiver) = oneshot::channel();
        if tool == Tool::Mermaid || action == "pdf" {
            let directory = self.preview_directory.path().to_owned();
            let dark = self.workspace.dark;
            if self
                .document_worker
                .send(DocumentJob {
                    job: Job {
                        request,
                        cancel,
                        response: sender,
                    },
                    destination,
                    directory,
                    dark,
                })
                .is_err()
            {
                self.tabs[index].busy = false;
                self.tabs[index].message = "文档处理线程不可用".into();
                self.tabs[index].error = true;
            }
        } else if self
            .worker
            .send(Job {
                request,
                cancel,
                response: sender,
            })
            .is_err()
        {
            self.tabs[index].busy = false;
            self.tabs[index].message = "工具处理线程不可用".into();
            self.tabs[index].error = true;
        }
        let action = action.to_string();
        cx.spawn_in(window, async move |view, cx| {
            if let Ok(result) = receiver.await {
                let _ = view.update_in(cx, |this, window, cx| {
                    this.apply_result(&id, generation, &action, result, window, cx)
                });
            }
        })
        .detach();
        cx.notify();
    }
    pub(super) fn tool_input_changed(&mut self, index: usize, cx: &mut Context<Self>) {
        let tab = &mut self.tabs[index];
        tab.live = None;
        tab.cancel.store(true, Ordering::Relaxed);
        tab.generation += 1;
        tab.busy = false;
        tab.preview_ready = false;
        tab.left_marks.set(vec![], cx);
        tab.right_marks.set(vec![], cx);
        cx.notify();
    }
    fn apply_result(
        &mut self,
        id: &str,
        generation: u64,
        action: &str,
        result: anyhow::Result<Output>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .tabs
            .iter()
            .position(|t| t.draft.id == id && t.generation == generation)
        else {
            return;
        };
        self.tabs[index].busy = false;
        let document_export = matches!(self.tabs[index].draft.tool, Tool::Markdown | Tool::Mermaid)
            && matches!(action, "svg" | "png" | "jpeg" | "pdf");
        match result {
            Err(error) => {
                self.tabs[index].message = format!("{error:#}");
                self.tabs[index].error = true;
                if action == "preview" {
                    self.tabs[index].image = None;
                    self.tabs[index].preview_ready = false;
                }
                if !document_export {
                    self.tabs[index].set_output(String::new(), window, cx);
                }
            }
            Ok(output) => {
                self.tabs[index].error = false;
                self.tabs[index].message = if output.message.is_empty() {
                    "处理完成".into()
                } else {
                    output.message
                };
                if document_export {
                    cx.notify();
                    return;
                }
                self.tabs[index].set_output(output.text, window, cx);
                self.tabs[index].details = output.details;
                if action == "preview" {
                    self.tabs[index].image = output.image;
                    self.tabs[index].preview_ready =
                        !self.tabs[index].draft.input.trim().is_empty();
                }
                self.apply_highlights(index, cx);
                self.schedule_save(window, cx);
            }
        }
        cx.notify();
    }
    fn apply_highlights(&mut self, index: usize, cx: &mut Context<Self>) {
        let tab = &self.tabs[index];
        let mut left = vec![];
        let mut right = vec![];
        let mut red: Hsla = rgb(0xe26a79).into();
        red.a = 0.17;
        let mut green: Hsla = rgb(0x55b79b).into();
        green.a = 0.17;
        if tab.draft.tool == Tool::Diff && !tab.diff_uses_text_preview() {
            if let Some(rows) = tab.details["rows"].as_array() {
                for row in rows {
                    if row["type"] == "equal" {
                        continue;
                    }
                    for (side, state, color, dest) in [
                        ("left", tab.input.read(cx), red, &mut left),
                        ("right", tab.secondary.read(cx), green, &mut right),
                    ] {
                        if state.presentation().is_readonly() {
                            continue;
                        }
                        let text = state.text();
                        let byte =
                            |offset: usize| text.utf16_to_byte_idx(offset.min(text.len_utf16()));
                        let mark = |from, to, color| {
                            RangeDecoration::new(byte(from)..byte(to))
                                .with_style(RangeDecorationStyle::Fill)
                                .with_color(color)
                        };
                        if let Some(from) = row[side]["from"].as_u64() {
                            let length = row[side]["text"]
                                .as_str()
                                .unwrap_or("")
                                .encode_utf16()
                                .count();
                            dest.push(mark(from as usize, from as usize + length, color));
                            let parts = if side == "left" {
                                "leftParts"
                            } else {
                                "rightParts"
                            };
                            let mut offset = from as usize;
                            if let Some(parts) = row[parts].as_array() {
                                for part in parts {
                                    let length =
                                        part["value"].as_str().unwrap_or("").encode_utf16().count();
                                    if part["changed"] == true {
                                        let mut strong = color;
                                        strong.a = 0.32;
                                        dest.push(mark(offset, offset + length, strong));
                                    }
                                    offset += length;
                                }
                            }
                        }
                    }
                }
            }
        }
        tab.left_marks.set(left, cx);
        tab.right_marks.set(right, cx);
    }
}

fn write_result(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let directory = path.parent().filter(|path| !path.as_os_str().is_empty());
    let mut file = tempfile::NamedTempFile::new_in(directory.unwrap_or_else(|| Path::new(".")))?;
    file.write_all(bytes)?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

pub(super) fn mermaid_template(id: &str) -> String {
    let templates: Vec<Value> =
        serde_json::from_str(include_str!("../../../assets/mermaid-templates.json"))
            .expect("内置模板格式无效");
    templates
        .iter()
        .find(|t| t["id"].as_str() == Some(id))
        .and_then(|t| t["source"].as_str())
        .unwrap_or("")
        .into()
}
