use super::*;
use anyhow::{Context as _, ensure};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
};

const MAX_DROPPED_FILE_BYTES: usize = 16 * 1024 * 1024;

enum FileAction {
    Save(String),
    Export(String),
}

fn is_json_result_action(tool: Tool, action: &str) -> bool {
    tool == Tool::Json && matches!(action, "copy" | "save" | "swap")
}

impl Workbench {
    pub(super) fn drop_tool_file(
        &mut self,
        id: &str,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.draft.id == id) else {
            return;
        };
        tab.file_load = None;
        tab.file_error = None;
        let [path] = paths.paths() else {
            tab.file_error = Some(tr("请一次拖入一个文件。").into());
            cx.notify();
            return;
        };
        let path = path.clone();
        let id = id.to_owned();
        tab.file_load = Some(cx.spawn_in(window, async move |view, cx| {
            let result = cx
                .background_spawn(async move { read_tool_file(&path) })
                .await;
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(index) = this.tabs.iter().position(|tab| tab.draft.id == id) else {
                    return;
                };
                let tab = &mut this.tabs[index];
                tab.file_load = None;
                match result {
                    Ok(text) => {
                        tab.set_source(false, text, window, cx);
                        this.refresh_tool_input(index, window, cx);
                    }
                    Err(error) => {
                        tab.file_error = Some(format!("{}：{error:#}", tr("读取文件失败")));
                        cx.notify();
                    }
                }
            });
        }));
        cx.notify();
    }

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
            .find(|c| c.field.key == key)
        {
            if let Some((_, label)) = control.field.choices.iter().find(|(v, _)| *v == value) {
                control.state.update(cx, |state, cx| {
                    state.set_selected_value(&SharedString::from(*label), window, cx)
                });
            } else if value.is_empty() && control.field.default.is_empty() {
                control
                    .state
                    .update(cx, |state, cx| state.set_selected_index(None, window, cx));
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
        tab.error = None;
        if !secondary && tab.draft.tool == Tool::Mermaid {
            self.set_option(index, "template", String::new(), window, cx);
        }
        self.tool_input_changed(index, cx);
        self.saves.timer = None;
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
        let tab = &self.tabs[index];
        if tab.json_result_stale && is_json_result_action(tool, action) {
            if tab.busy || tab.live.is_some() {
                self.dispatch_action(index, action, None, window, cx);
            }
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
            if tool != Tool::Json {
                self.tabs[index].clear_result(window, cx);
            }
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
                        this.tabs[index].error = Some(format!("文件对话框失败：{error:#}"));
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
                let result = cx
                    .background_spawn(async move { write_result(&file, value.as_bytes()) })
                    .await;
                let _ = view.update(cx, |this, cx| {
                    if let Some(tab) = this
                        .tabs
                        .iter_mut()
                        .find(|tab| tab.draft.id == id && tab.generation == generation)
                    {
                        tab.error = result.err().map(|error| format!("保存失败：{error:#}"));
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
        tab.error = None;
        // A result action during a live edit formats this exact draft before acting on it.
        let request_action = if is_json_result_action(tool, action) {
            tool.primary_action()
        } else {
            action
        };
        let request = Request::from_draft(&tab.draft, request_action);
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
                self.tabs[index].error = Some("文档处理线程不可用".into());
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
            self.tabs[index].error = Some("工具处理线程不可用".into());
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
        tab.file_load = None;
        tab.file_error = None;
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
                let tab = &mut self.tabs[index];
                let mut message = format!("{error:#}");
                if action == "preview" {
                    tab.image = None;
                    tab.preview_ready = false;
                }
                if tab.draft.tool == Tool::Json {
                    tab.json_result_stale = true;
                    if tab.has_output(cx) {
                        message.push(' ');
                        message.push_str(tr("右侧显示上次有效结果。"));
                    }
                } else if !document_export {
                    tab.set_output(String::new(), Value::Null, window, cx);
                }
                tab.error = Some(message);
            }
            Ok(output) => {
                self.tabs[index].error = None;
                if document_export {
                    cx.notify();
                    return;
                }
                self.tabs[index].set_output(output.text, output.details, window, cx);
                if action == "preview" {
                    self.tabs[index].image = output.image;
                    self.tabs[index].preview_ready =
                        !self.tabs[index].draft.input.trim().is_empty();
                }
                self.apply_highlights(index, cx);
                self.schedule_save(window, cx);
                if is_json_result_action(self.tabs[index].draft.tool, action)
                    && self.workspace.module == Module::Tools
                    && self.index() == Some(index)
                {
                    self.run_action(action, window, cx);
                }
            }
        }
        cx.notify();
    }
    fn apply_highlights(&mut self, index: usize, cx: &mut Context<Self>) {
        let tab = &mut self.tabs[index];
        if tab.draft.tool != Tool::Diff {
            return;
        }
        let rows = tab.details["rows"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        tab.diff_hunks = DiffHunk::collect(rows);
        for (side, (key, parts_key, editor, marks)) in [
            ("left", "leftParts", &tab.input, &tab.left_marks),
            ("right", "rightParts", &tab.secondary, &tab.right_marks),
        ]
        .into_iter()
        .enumerate()
        {
            let text = editor.read(cx).text();
            let length = text.len_utf16();
            let color = super::diff::word_change_color(side, self.workspace.dark);
            let mut decorations = Vec::new();
            for row in rows.iter().filter(|row| row["type"] == "changed") {
                let Some(start) = row[key]["from"].as_u64().map(|start| start as usize) else {
                    continue;
                };
                let Some(parts) = row[parts_key].as_array() else {
                    continue;
                };
                let mut offset = start;
                for part in parts {
                    if offset >= length {
                        break;
                    }
                    let end = offset + part["value"].as_str().unwrap_or("").encode_utf16().count();
                    if part["changed"] == true && end > offset {
                        decorations.push(
                            RangeDecoration::new(
                                text.utf16_to_byte_idx(offset)
                                    ..text.utf16_to_byte_idx(end.min(length)),
                            )
                            .with_style(RangeDecorationStyle::Fill)
                            .with_color(color),
                        );
                    }
                    offset = end;
                }
            }
            marks.set(decorations, cx);
        }
    }
}

fn read_tool_file(path: &Path) -> anyhow::Result<String> {
    let metadata = fs::metadata(path)?;
    ensure!(metadata.is_file(), "请拖入普通文件");
    ensure!(
        metadata.len() <= MAX_DROPPED_FILE_BYTES as u64,
        "文件超过 16 MiB"
    );
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_DROPPED_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_DROPPED_FILE_BYTES, "文件超过 16 MiB");
    let mut text = String::from_utf8(bytes).context("文件须为 UTF-8 编码")?;
    if text.starts_with('\u{feff}') {
        text.drain(..'\u{feff}'.len_utf8());
    }
    Ok(text)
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
