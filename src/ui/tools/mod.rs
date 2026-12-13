use super::tab_menu::{TabClose, tab_close_menu};
use super::*;
use devkit::{
    catalog::{Field, TOOLS, Tool},
    documents,
    engine::{Engine, Output, Request},
    workspace::{Draft, ToolMemory},
};
use gpui_kit::base::input::RopeExt;
use std::sync::mpsc;

mod actions;
mod diff;
mod json_result;
mod jwt;
mod start;
mod state;
#[cfg(test)]
mod tests;
mod views;
use actions::mermaid_template;
use diff::{DiffHunk, DiffScroll};
pub(super) use state::ToolState;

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

pub(super) struct ToolView<'a> {
    tools: &'a ToolState,
    dark: bool,
    memory: &'a BTreeMap<Tool, ToolMemory>,
}

struct ToolActions<'a> {
    tools: &'a mut ToolState,
    dark: bool,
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
    generation: u64,
    cancel: Arc<AtomicBool>,
    pub(super) busy: bool,
    live: Option<Task<()>>,
    pub(super) file_load: Option<Task<()>>,
    file_error: Option<String>,
    error: Option<String>,
    details: Value,
    image: Option<PathBuf>,
    preview_ready: bool,
    zoom: f32,
}
impl Tab {
    fn cancel_job(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.generation += 1;
        self.busy = false;
    }

    fn has_input(&self) -> bool {
        !self.draft.input.is_empty()
            || (self.draft.tool == Tool::Diff && !self.draft.secondary.is_empty())
    }

    fn clear_result(&mut self, window: &mut Window, cx: &mut App) {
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
impl Control {
    fn new(
        field: Field,
        value: &str,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Workbench>,
        subscriptions: &mut Vec<Subscription>,
    ) -> Self {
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
                if this
                    .tool_actions()
                    .changed(&tab_id, template_confirmed, window, cx)
                {
                    this.schedule_save(window, cx);
                }
            },
        ));
        Control { field, state }
    }
}
impl Tab {
    pub(super) fn new(mut draft: Draft, window: &mut Window, cx: &mut Context<Workbench>) -> Self {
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
                    this.tools.sync_diff_scroll(
                        &id,
                        side,
                        this.workspace.module == Module::Tools,
                        cx,
                    );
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
                        if this.tool_actions().changed(&id, false, window, cx) {
                            this.schedule_save(window, cx);
                        }
                    }
                },
            ));
        }
        let mut controls = vec![];
        for field in draft.tool.fields() {
            let value = draft.option(field.key).to_string();
            controls.push(Control::new(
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
}

impl ToolActions<'_> {
    fn changed(
        &mut self,
        id: &str,
        template_confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> bool {
        let Some(index) = self.tools.tabs.iter().position(|t| t.draft.id == id) else {
            return false;
        };
        let tab = &mut self.tools.tabs[index];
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
            return false;
        }
        self.refresh_input(index, window, cx);
        true
    }

    fn refresh_input(&mut self, index: usize, window: &mut Window, cx: &mut Context<Workbench>) {
        let tab = &mut self.tools.tabs[index];
        let tool = tab.draft.tool;
        tab.draft.comparison_cleared = false;
        tab.error = None;
        let has_input = tab.has_input();
        if !has_input || !matches!(tool, Tool::Json | Tool::Markdown) {
            tab.clear_result(window, cx);
        } else if tool == Tool::Json {
            tab.json_result_stale = true;
        }
        tab.input_changed(cx);
        cx.notify();
        if has_input {
            let id = self.tools.tabs[index].draft.id.clone();
            let action = tool.primary_action();
            let timer = cx
                .background_executor()
                .timer(Duration::from_millis(match tool {
                    Tool::Json => 40,
                    Tool::Mermaid => 280,
                    _ => 180,
                }));
            self.tools.tabs[index].live = Some(cx.spawn_in(window, async move |view, cx| {
                timer.await;
                let _ = view.update_in(cx, |this, window, cx| {
                    if let Some(index) = this.tools.tabs.iter().position(|tab| tab.draft.id == id) {
                        this.tool_actions()
                            .dispatch(index, action, None, window, cx);
                    }
                });
            }));
        }
    }
}

impl Workbench {
    fn tool_actions(&mut self) -> ToolActions<'_> {
        ToolActions {
            tools: &mut self.tools,
            dark: self.workspace.dark,
        }
    }

    pub(super) fn tool_view(&self) -> ToolView<'_> {
        ToolView {
            tools: &self.tools,
            dark: self.workspace.dark,
            memory: &self.workspace.tool_memory,
        }
    }

    pub(super) fn run_active_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.tools.index() {
            self.run_action(
                self.tools.tabs[index].draft.tool.primary_action(),
                window,
                cx,
            );
        }
    }

    pub(super) fn open_tool(&mut self, tool: Tool, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.module = Module::Tools;
        self.tools.open(tool, &self.workspace, window, cx);
        self.tools.focus(window, cx);
        self.persist(cx);
        self.restore_output(window, cx);
        cx.notify();
    }
    pub(super) fn restore_output(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.module != Module::Tools {
            return;
        }
        let Some(index) = self.tools.index() else {
            return;
        };
        let tab = &self.tools.tabs[index];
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
        let Some(active_changed) = self.tools.close(id, close, &mut self.workspace, cx) else {
            return;
        };
        if active_changed {
            self.restore_output(window, cx);
        }
        self.focus_current(window, cx);
        self.persist(cx);
        cx.notify();
    }
}

fn tool_icon_style(tool: Tool) -> (assets::IconName, Hsla) {
    use assets::IconName;

    let (icon, light, dark) = match tool {
        Tool::Json => (IconName::Braces, 0x217548, 0x6bd99a),
        Tool::Jwt => (IconName::KeyRound, 0x945b0a, 0xf2bc63),
        Tool::Mermaid => (IconName::Workflow, 0xaa3573, 0xf293c4),
        Tool::Config => (IconName::Repeat, 0x08747a, 0x63d2d5),
        Tool::Base64 => (IconName::Binary, 0x7146b2, 0xbea3ff),
        Tool::Diff => (IconName::GitCompare, 0xb04428, 0xff9c81),
        Tool::Markdown => (IconName::FileText, 0x2868af, 0x8bbfff),
    };
    (
        icon,
        rgb(if display::is_dark() { dark } else { light }).into(),
    )
}

fn tool_icon(tool: Tool) -> Icon {
    let (icon, color) = tool_icon_style(tool);
    Icon::new(icon).text_color(color)
}
