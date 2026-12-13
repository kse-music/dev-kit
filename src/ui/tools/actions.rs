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

impl ToolActions<'_> {
    pub(super) fn drop_tool_file(
        &mut self,
        id: &str,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(tab) = self.tools.tabs.iter_mut().find(|tab| tab.draft.id == id) else {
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
                let Some(index) = this.tools.tabs.iter().position(|tab| tab.draft.id == id) else {
                    return;
                };
                let tab = &mut this.tools.tabs[index];
                tab.file_load = None;
                match result {
                    Ok(text) => {
                        tab.set_source(false, text, window, cx);
                        this.tool_actions().refresh_input(index, window, cx);
                        this.schedule_save(window, cx);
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
}

impl Tab {
    fn swap(&mut self, window: &mut Window, cx: &mut App) -> bool {
        let tool = self.draft.tool;
        let result = self.output_text(cx);
        if tool != Tool::Diff && result.is_empty() {
            return false;
        }
        let draft = self.draft.clone();
        if tool == Tool::Config {
            self.set_option("from", draft.option("to").into(), window, cx);
            self.set_option("to", draft.option("from").into(), window, cx);
        }
        if tool == Tool::Base64 {
            let mode = draft.option("mode");
            self.set_option(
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
        self.set_source(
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
            self.set_source(true, draft.input, window, cx);
        }
        if tool != Tool::Json {
            self.clear_result(window, cx);
        }
        self.input_changed(cx);
        true
    }

    fn set_option(&mut self, key: &str, value: String, window: &mut Window, cx: &mut App) {
        self.draft.options.insert(key.into(), value.clone());
        if let Some(control) = self.controls.iter().find(|c| c.field.key == key) {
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
}

impl ToolState {
    pub(super) fn clear_input(
        &mut self,
        secondary: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let Some(index) = self.index() else {
            return false;
        };
        let tab = &mut self.tabs[index];
        tab.sync_draft(cx);
        tab.set_source(secondary, String::new(), window, cx);
        tab.clear_result(window, cx);
        tab.draft.comparison_cleared = tab.draft.tool == Tool::Diff && tab.has_input();
        tab.error = None;
        if !secondary && tab.draft.tool == Tool::Mermaid {
            tab.set_option("template", String::new(), window, cx);
        }
        tab.input_changed(cx);
        true
    }
}

impl Workbench {
    pub(in crate::ui) fn run_action(
        &mut self,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.tools.index() else {
            return;
        };
        if action == "fullscreen" {
            self.tools.tabs[index].sync_draft(cx);
            if self.tools.toggle_preview(window) {
                self.focus.focus(window, cx);
            } else {
                self.focus_current(window, cx);
            }
            cx.notify();
            return;
        }
        if self.tool_actions().perform(index, action, window, cx) {
            self.schedule_save(window, cx);
        }
    }
}

impl ToolState {
    fn toggle_preview(&mut self, window: &mut Window) -> bool {
        self.preview_expanded = !self.preview_expanded;
        if self.preview_expanded != window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        self.preview_expanded
    }
}

impl ToolActions<'_> {
    /// Returns whether the action changed the draft.
    fn perform(
        &mut self,
        index: usize,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> bool {
        let tab = &mut self.tools.tabs[index];
        tab.sync_draft(cx);
        let tool = tab.draft.tool;
        if tab.json_result_stale && is_json_result_action(tool, action) {
            if tab.busy || tab.live.is_some() {
                self.dispatch(index, action, None, window, cx);
            }
            return false;
        }
        if action == "cancel" {
            tab.live = None;
            tab.cancel_job();
            cx.notify();
            return false;
        }
        if action == "copy" {
            let source = matches!(tool, Tool::Markdown | Tool::Mermaid);
            let value = if source {
                tab.draft.input.clone()
            } else {
                tab.output_text(cx)
            };
            if value.is_empty() {
                return false;
            }
            cx.write_to_clipboard(ClipboardItem::new_string(value));
            return false;
        }
        if matches!(action, "save-source" | "save-secondary" | "save") {
            let value = match action {
                "save-source" => tab.draft.input.clone(),
                "save-secondary" => tab.draft.secondary.clone(),
                _ => tab.output_text(cx),
            };
            if value.is_empty() {
                return false;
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
                    documents::source_filename(&Request::from_draft(&tab.draft, action))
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
            return false;
        }
        if action == "swap" {
            if !tab.swap(window, cx) {
                return false;
            }
            self.dispatch(index, tool.primary_action(), None, window, cx);
            return true;
        }
        if matches!(action, "pdf" | "svg" | "png" | "jpeg") {
            let extension = if action == "jpeg" { "jpg" } else { action };
            let filename = format!(
                "{}.{}",
                documents::source_filename(&Request::from_draft(&tab.draft, action)),
                extension
            );
            self.save_file(
                index,
                FileAction::Export(action.into()),
                &filename,
                window,
                cx,
            );
            return false;
        }
        self.dispatch(index, action, None, window, cx);
        false
    }

    fn save_file(
        &mut self,
        index: usize,
        action: FileAction,
        filename: &str,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let selection = dialogs::save_file(filename, cx);
        let id = self.tools.tabs[index].draft.id.clone();
        let generation = self.tools.tabs[index].generation;
        cx.spawn_in(window, async move |view, cx| {
            let selection = selection.await;
            let save = view.update_in(cx, |this, window, cx| {
                let index = this.tools.index().filter(|&i| {
                    this.tools.tabs[i].draft.id == id && this.tools.tabs[i].generation == generation
                })?;
                let file = match selection {
                    Ok(Some(file)) => file,
                    Ok(None) => return None,
                    Err(error) => {
                        this.tools.tabs[index].error = Some(format!("文件对话框失败：{error:#}"));
                        cx.notify();
                        return None;
                    }
                };
                match action {
                    FileAction::Save(value) => Some((file, value)),
                    FileAction::Export(action) => {
                        this.tool_actions()
                            .dispatch(index, &action, Some(file), window, cx);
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
                        .tools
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
    pub(super) fn dispatch(
        &mut self,
        index: usize,
        action: &str,
        destination: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let tab = &mut self.tools.tabs[index];
        let tool = tab.draft.tool;
        tab.draft.comparison_cleared = false;
        tab.live = None;
        // A preview started for the current input must not invalidate an open save dialog.
        if tab.busy {
            tab.cancel_job();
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
        let receiver = match self.tools.submit(request, cancel, destination, self.dark) {
            Ok(receiver) => receiver,
            Err(error) => {
                let tab = &mut self.tools.tabs[index];
                tab.busy = false;
                tab.error = Some(format!("{error:#}"));
                cx.notify();
                return;
            }
        };
        let action = action.to_string();
        cx.spawn_in(window, async move |view, cx| {
            let result = receiver
                .await
                .context("工具处理线程意外退出")
                .and_then(|result| result);
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(index) = this
                    .tools
                    .tabs
                    .iter()
                    .position(|tab| tab.draft.id == id && tab.generation == generation)
                else {
                    return;
                };
                let tab = &mut this.tools.tabs[index];
                let tool = tab.draft.tool;
                let updated = tab.apply_result(&action, result, this.workspace.dark, window, cx);
                if updated {
                    this.schedule_save(window, cx);
                    if is_json_result_action(tool, &action)
                        && this.workspace.module == Module::Tools
                        && this.tools.index() == Some(index)
                    {
                        this.run_action(&action, window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Tab {
    pub(super) fn input_changed(&mut self, cx: &mut App) {
        self.live = None;
        self.file_load = None;
        self.file_error = None;
        self.cancel_job();
        self.preview_ready = false;
        self.left_marks.set(vec![], cx);
        self.right_marks.set(vec![], cx);
    }

    fn apply_result(
        &mut self,
        action: &str,
        result: anyhow::Result<Output>,
        dark: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        self.busy = false;
        let document_export = matches!(self.draft.tool, Tool::Markdown | Tool::Mermaid)
            && matches!(action, "svg" | "png" | "jpeg" | "pdf");
        match result {
            Err(error) => {
                let mut message = format!("{error:#}");
                if action == "preview" {
                    self.image = None;
                    self.preview_ready = false;
                }
                if self.draft.tool == Tool::Json {
                    self.json_result_stale = true;
                    if self.has_output(cx) {
                        message.push(' ');
                        message.push_str(tr("右侧显示上次有效结果。"));
                    }
                } else if !document_export {
                    self.set_output(String::new(), Value::Null, window, cx);
                }
                self.error = Some(message);
                false
            }
            Ok(output) => {
                self.error = None;
                if document_export {
                    return false;
                }
                self.set_output(output.text, output.details, window, cx);
                if action == "preview" {
                    self.image = output.image;
                    self.preview_ready = !self.draft.input.trim().is_empty();
                }
                self.apply_highlights(dark, cx);
                true
            }
        }
    }

    fn apply_highlights(&mut self, dark: bool, cx: &mut App) {
        if self.draft.tool != Tool::Diff {
            return;
        }
        let rows = self.details["rows"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        self.diff_hunks = DiffHunk::collect(rows);
        for (side, (key, parts_key, editor, marks)) in [
            ("left", "leftParts", &self.input, &self.left_marks),
            ("right", "rightParts", &self.secondary, &self.right_marks),
        ]
        .into_iter()
        .enumerate()
        {
            let text = editor.read(cx).text();
            let length = text.len_utf16();
            let color = super::diff::word_change_color(side, dark);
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
