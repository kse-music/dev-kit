use super::tab_menu::{TabClose, tab_close_menu};
use super::*;
use gpui_kit::base::input::RopeExt;

mod actions;
mod diff;
mod json_result;
mod jwt;
mod start;
#[cfg(test)]
mod tests;
mod views;
use actions::mermaid_template;
use diff::{DiffHunk, DiffScroll};

const EDITOR_MAX_BYTES: usize = 1024 * 1024;
const EDITOR_MAX_LINE_BYTES: usize = 64 * 1024;
const EDITOR_MAX_LINES: usize = 25_000;
const PREVIEW_MAX_BYTES: usize = 256 * 1024;
const PREVIEW_MAX_LINES: usize = 4_000;

fn editor_preview(text: &str) -> &str {
    bounded_editor_text(text, PREVIEW_MAX_BYTES, PREVIEW_MAX_LINES)
}

fn editable_source(text: &str) -> &str {
    bounded_editor_text(text, EDITOR_MAX_BYTES, EDITOR_MAX_LINES)
}

fn visible_source(text: &str) -> &str {
    if editable_source(text).len() == text.len() {
        text
    } else {
        editor_preview(text)
    }
}

fn bounded_editor_text(text: &str, max_bytes: usize, max_lines: usize) -> &str {
    let text = &text[..text.floor_char_boundary(text.len().min(max_bytes))];
    let mut offset = 0;
    for (line_index, line) in text.split_inclusive('\n').enumerate() {
        let content = line.strip_suffix('\n').unwrap_or(line);
        if content.len() > EDITOR_MAX_LINE_BYTES {
            return &text[..text.floor_char_boundary(offset + EDITOR_MAX_LINE_BYTES)];
        }
        offset += line.len();
        if line_index + 1 == max_lines && content.len() < line.len() {
            return &text[..offset - 1];
        }
    }
    text
}

fn update_source_editor_mode(
    editor: &mut EditorState,
    tool: Tool,
    large: bool,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) {
    if tool == Tool::Diff {
        return;
    }
    // An empty language disables highlighting in GPUI. Disable wrapping as
    // well so a bulk edit does not synchronously measure every inserted line.
    let language = if large { "" } else { tool.language() };
    if editor.language_name() != language {
        editor.set_highlighter(language, cx);
        editor.set_folding(!large, window, cx);
        editor.set_soft_wrap(!large, window, cx);
    }
}

struct Control {
    field: Field,
    state: Entity<ChoiceState>,
}
impl Control {
    fn value(&self, cx: &App) -> String {
        let selected = self.state.read(cx).selected_value().map(|s| s.as_ref());
        self.field
            .choices
            .iter()
            .find(|(_, label)| Some(*label) == selected)
            .map(|(value, _)| (*value).into())
            .unwrap_or_else(|| self.field.default.into())
    }
}
pub(super) struct Tab {
    pub(super) draft: Draft,
    pub(super) input: Entity<EditorState>,
    secondary: Entity<EditorState>,
    pub(super) output: Entity<EditorState>,
    full_output: Option<String>,
    json_result_stale: bool,
    jwt_editors: Option<[Entity<EditorState>; 2]>,
    controls: Vec<Control>,
    _subscriptions: Vec<Subscription>,
    left_marks: RangeDecorationCollection,
    right_marks: RangeDecorationCollection,
    diff_hunks: Rc<[DiffHunk]>,
    diff_scroll: DiffScroll,
    pub(super) generation: u64,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) busy: bool,
    live: Option<Task<()>>,
    pub(super) file_load: Option<Task<()>>,
    file_error: Option<String>,
    error: Option<String>,
    details: Value,
    pub(super) image: Option<PathBuf>,
    pub(super) preview_ready: bool,
    zoom: f32,
}
impl Tab {
    fn has_input(&self) -> bool {
        !self.draft.input.is_empty()
            || (self.draft.tool == Tool::Diff && !self.draft.secondary.is_empty())
    }

    pub(super) fn clear_result(&mut self, window: &mut Window, cx: &mut App) {
        self.set_output(String::new(), Value::Null, window, cx);
        self.diff_hunks = Rc::default();
        self.diff_scroll.syncing = None;
        self.image = None;
    }

    fn set_output(&mut self, text: String, details: Value, window: &mut Window, cx: &mut App) {
        let preview = editor_preview(&text);
        let visible = if preview.len() == text.len() {
            self.full_output = None;
            text
        } else {
            let visible = preview.to_owned();
            self.full_output = Some(text);
            visible
        };
        self.output.update(cx, |state, cx| {
            if self.draft.tool == Tool::Json {
                json_result::update_preview(state, visible, window, cx);
            } else {
                state.set_value(visible, window, cx);
            }
        });
        self.json_result_stale = false;
        if let Some(editors) = &self.jwt_editors {
            for (editor, key) in editors.iter().zip(jwt::PARTS) {
                let text = details[key].as_str().unwrap_or_default();
                editor.update(cx, |state, cx| {
                    state.set_value(editor_preview(text).to_owned(), window, cx);
                });
            }
        }
        self.details = details;
    }

    fn output_text(&self, cx: &App) -> String {
        self.full_output
            .clone()
            .unwrap_or_else(|| self.output.read(cx).value().to_string())
    }

    fn has_output(&self, cx: &App) -> bool {
        self.full_output.is_some() || self.output.read(cx).text().len() != 0
    }

    fn set_source(&mut self, secondary: bool, text: String, window: &mut Window, cx: &mut App) {
        let tool = self.draft.tool;
        let (editor, draft) = if secondary {
            (&self.secondary, &mut self.draft.secondary)
        } else {
            (&self.input, &mut self.draft.input)
        };
        let preview = visible_source(&text);
        let large = editor_preview(preview).len() < preview.len();
        editor.update(cx, |state, cx| {
            if large {
                update_source_editor_mode(state, tool, true, window, cx);
            }
            state.set_value(preview.to_owned(), window, cx);
            if !large {
                update_source_editor_mode(state, tool, false, window, cx);
            }
            state.set_readonly(preview.len() < text.len(), cx);
        });
        *draft = text;
    }

    fn sync_draft(&mut self, cx: &App) -> bool {
        let mut changed = false;
        for (editor, draft) in [
            (&self.input, &mut self.draft.input),
            (&self.secondary, &mut self.draft.secondary),
        ] {
            let state = editor.read(cx);
            if !state.presentation().is_readonly() {
                let text = state.text();
                if text != draft.as_str() {
                    *draft = text.to_string();
                    changed = true;
                }
            }
        }
        let options: BTreeMap<_, _> = self
            .controls
            .iter()
            .map(|control| (control.field.key.into(), control.value(cx)))
            .collect();
        changed |= options
            .iter()
            .any(|(key, value)| self.draft.options.get(key) != Some(value));
        self.draft.options.extend(options);
        changed
    }
}
impl Workbench {
    fn make_control(
        &mut self,
        field: Field,
        value: &str,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        subscriptions: &mut Vec<Subscription>,
    ) -> Control {
        let items = field
            .choices
            .iter()
            .map(|(_, label)| SharedString::from(*label))
            .collect::<Vec<_>>();
        let selected = field
            .choices
            .iter()
            .position(|(key, _)| *key == value)
            .or_else(|| (!field.default.is_empty()).then_some(0))
            .map(IndexPath::new);
        let state = cx.new(|cx| {
            SelectState::new(items, selected, window, cx).searchable(field.choices.len() > 7)
        });
        let tab_id = id.to_string();
        let is_template = field.key == "template";
        subscriptions.push(cx.subscribe_in(
            &state,
            window,
            move |this, _, event: &SelectEvent<Vec<SharedString>>, window, cx| {
                let template_confirmed =
                    is_template && matches!(event, SelectEvent::Confirm(Some(_)));
                this.changed(&tab_id, template_confirmed, window, cx)
            },
        ));
        Control { field, state }
    }
    pub(super) fn make_tab(
        &mut self,
        mut draft: Draft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Tab {
        let is_diff = draft.tool == Tool::Diff;
        if draft.tool == Tool::Mermaid && draft.input.is_empty() {
            draft.options.remove("template");
        }
        for field in draft.tool.fields() {
            draft
                .options
                .entry(field.key.into())
                .or_insert(field.default.into());
        }
        let mut source_editor = |text: &str| {
            let preview = visible_source(text);
            let large = editor_preview(preview).len() < preview.len();
            cx.new(|cx| {
                let mut state = EditorState::new(window, cx)
                    .language(if large && !is_diff {
                        ""
                    } else {
                        draft.tool.language()
                    })
                    .soft_wrap(!(large || is_diff))
                    .folding(!(large || is_diff))
                    .scroll_beyond_last_line(Some(0))
                    .default_value(preview.to_owned());
                if is_diff {
                    state = state.scroll_bounce(false);
                }
                state.set_readonly(preview.len() < text.len(), cx);
                state
            })
        };
        let input = source_editor(&draft.input);
        let secondary = source_editor(&draft.secondary);
        let mut result_editor = || {
            cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("json")
                    .scroll_beyond_last_line(Some(0))
            })
        };
        let output = result_editor();
        let jwt_editors =
            (draft.tool == Tool::Jwt).then(|| std::array::from_fn(|_| result_editor()));
        let left_marks = input.update(cx, |state, cx| {
            state.create_range_decorations_collection(vec![], cx)
        });
        let right_marks = secondary.update(cx, |state, cx| {
            state.create_range_decorations_collection(vec![], cx)
        });
        let mut subscriptions = vec![];
        if let Some(editors) = &jwt_editors {
            for editor in editors {
                subscriptions.push(cx.observe(editor, |_, _, cx| cx.notify()));
            }
        }
        for (side, editor) in [&input, &secondary].into_iter().enumerate() {
            let id = draft.id.clone();
            let tool = draft.tool;
            if is_diff {
                let id = id.clone();
                subscriptions.push(cx.observe_in(editor, window, move |this, _, _, cx| {
                    this.sync_diff_scroll(&id, side, cx);
                }));
            }
            subscriptions.push(cx.subscribe_in(
                editor,
                window,
                move |this, editor, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        editor.update(cx, |state, cx| {
                            let text = state.text();
                            let large = text.len() > PREVIEW_MAX_BYTES
                                || text.lines_len() > PREVIEW_MAX_LINES;
                            update_source_editor_mode(state, tool, large, window, cx);
                        });
                        this.changed(&id, false, window, cx)
                    }
                },
            ));
        }
        let mut controls = vec![];
        for field in draft.tool.fields() {
            let value = draft.option(field.key).to_string();
            controls.push(self.make_control(
                field,
                &value,
                &draft.id,
                window,
                cx,
                &mut subscriptions,
            ));
        }
        Tab {
            draft,
            input,
            secondary,
            output,
            full_output: None,
            json_result_stale: false,
            jwt_editors,
            controls,
            _subscriptions: subscriptions,
            left_marks,
            right_marks,
            diff_hunks: Rc::default(),
            diff_scroll: DiffScroll::default(),
            generation: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            busy: false,
            live: None,
            file_load: None,
            file_error: None,
            error: None,
            details: Value::Null,
            image: None,
            preview_ready: false,
            zoom: 1.0,
        }
    }
    pub(super) fn index(&self) -> Option<usize> {
        self.active_tool_tab
            .as_ref()
            .and_then(|id| self.tabs.iter().position(|tab| &tab.draft.id == id))
    }

    pub(super) fn tool_draft_tabs(&self) -> BTreeMap<Tool, usize> {
        let mut tabs = BTreeMap::new();
        for (index, tab) in self.tabs.iter().enumerate() {
            tabs.entry(tab.draft.tool).or_insert(index);
        }
        if let Some(active) = self.index() {
            tabs.insert(self.tabs[active].draft.tool, active);
        }
        tabs
    }

    pub(super) fn remember_tool_drafts(&mut self) {
        for index in self.tool_draft_tabs().into_values() {
            self.workspace
                .remember_tool_draft(self.tabs[index].draft.clone());
        }
    }

    pub(super) fn new_tool_draft(&self, tool: Tool) -> Draft {
        let mut draft = Draft::new(tool);
        if let Some(last) = self.workspace.tool_draft(tool) {
            draft = Draft {
                id: draft.id,
                ..last.clone()
            };
        }
        draft
    }
    fn changed(
        &mut self,
        id: &str,
        template_confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.tabs.iter().position(|t| t.draft.id == id) else {
            return;
        };
        let tab = &mut self.tabs[index];
        let previous_template = template_confirmed.then(|| tab.draft.option("template").to_owned());
        let mut changed = tab.sync_draft(cx);
        if let Some(previous) = previous_template {
            let template = tab.draft.option("template");
            if previous != template || tab.draft.input.is_empty() {
                tab.set_source(false, mermaid_template(template), window, cx);
                tab.zoom = 1.;
                changed = true;
            }
        }
        if !changed {
            return;
        }
        self.refresh_tool_input(index, window, cx);
    }

    fn refresh_tool_input(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let tab = &mut self.tabs[index];
        let tool = tab.draft.tool;
        tab.draft.comparison_cleared = false;
        tab.error = None;
        let has_input = tab.has_input();
        if !has_input || !matches!(tool, Tool::Json | Tool::Markdown) {
            tab.clear_result(window, cx);
        } else if tool == Tool::Json {
            tab.json_result_stale = true;
        }
        self.tool_input_changed(index, cx);
        self.schedule_save(window, cx);
        if has_input {
            let id = self.tabs[index].draft.id.clone();
            let action = tool.primary_action();
            let timer = cx
                .background_executor()
                .timer(Duration::from_millis(match tool {
                    Tool::Json => 40,
                    Tool::Mermaid => 280,
                    _ => 180,
                }));
            self.tabs[index].live = Some(cx.spawn_in(window, async move |view, cx| {
                timer.await;
                let _ = view.update_in(cx, |this, window, cx| {
                    if let Some(index) = this.tabs.iter().position(|tab| tab.draft.id == id) {
                        this.dispatch_action(index, action, None, window, cx);
                    }
                });
            }));
        }
    }
    pub(super) fn open_tool(&mut self, tool: Tool, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.module = Module::Tools;
        let current = self
            .index()
            .filter(|&index| self.tabs[index].draft.tool == tool);
        if let Some(tab) = current
            .map(|index| &self.tabs[index])
            .or_else(|| self.tabs.iter().find(|t| t.draft.tool == tool))
        {
            self.active_tool_tab = Some(tab.draft.id.clone());
        } else {
            let draft = self.new_tool_draft(tool);
            self.active_tool_tab = Some(draft.id.clone());
            let tab = self.make_tab(draft, window, cx);
            self.tabs.push(tab);
        }
        if let Some(index) = self.index() {
            self.tabs[index]
                .input
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
        }
        self.persist(cx);
        self.restore_output(window, cx);
        cx.notify();
    }
    pub(super) fn restore_output(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.module != Module::Tools {
            return;
        }
        let Some(index) = self.index() else { return };
        let tab = &self.tabs[index];
        if !tab.has_input()
            || tab.draft.comparison_cleared
            || tab.busy
            || tab.live.is_some()
            || tab.has_output(cx)
        {
            return;
        }
        self.run_action(tab.draft.tool.primary_action(), window, cx);
    }
    fn close_tabs(
        &mut self,
        id: &str,
        close: TabClose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.tabs.iter().position(|tab| tab.draft.id == id) else {
            return;
        };
        let range = match close {
            TabClose::This => index..index + 1,
            TabClose::Right => index + 1..self.tabs.len(),
            TabClose::Others | TabClose::All => 0..self.tabs.len(),
        };
        let mut active_draft = None;
        for mut tab in self
            .tabs
            .extract_if(range, |tab| close != TabClose::Others || tab.draft.id != id)
        {
            tab.cancel.store(true, Ordering::Relaxed);
            tab.sync_draft(cx);
            if Some(&tab.draft.id) == self.active_tool_tab.as_ref() {
                active_draft = Some(tab.draft);
            } else {
                self.workspace.remember_tool_draft(tab.draft);
            }
        }
        if let Some(draft) = active_draft {
            self.workspace.remember_tool_draft(draft);
        }
        if self.index().is_none() {
            self.active_tool_tab = self.tabs.last().map(|t| t.draft.id.clone());
            self.restore_output(window, cx);
        }
        self.focus_current(window, cx);
        self.persist(cx);
        cx.notify();
    }
}
