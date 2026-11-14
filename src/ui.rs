use devkit::{
    catalog::{Field, TOOLS, Tool},
    documents,
    engine::{Engine, Output, Request},
    workspace::{Draft, Module, Store, Workspace},
};
use futures::{FutureExt, channel::oneshot};
use gpui_kit::base::ResizeHandleState;
use gpui_kit::component::{
    Disableable, Icon, IndexPath, Sizable, Theme, ThemeMode,
    button::{Button, ButtonVariants},
    input::{
        Editor, EditorState, Input, InputEvent, InputState, RangeDecoration,
        RangeDecorationCollection, RangeDecorationStyle,
    },
    resizable::{h_resizable, resizable_panel, v_resizable},
    select::{Select, SelectEvent, SelectState},
    text::TextView,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

#[path = "ui/database.rs"]
mod database;
#[cfg(test)]
#[path = "ui/tests.rs"]
mod tests;

actions!(
    devkit,
    [OpenCommand, RunTool, CloseOverlay, OpenHidden, SwitchTheme]
);

type ChoiceState = SelectState<Vec<SharedString>>;
enum Control {
    Text(Field, Entity<InputState>),
    Choice(Field, Entity<ChoiceState>),
}
impl Control {
    fn field(&self) -> &Field {
        match self {
            Self::Text(f, _) | Self::Choice(f, _) => f,
        }
    }
    fn value(&self, cx: &App) -> String {
        match self {
            Self::Text(_, state) => state.read(cx).value().to_string(),
            Self::Choice(field, state) => {
                let selected = state
                    .read(cx)
                    .selected_value()
                    .map(|s| s.as_ref())
                    .unwrap_or("");
                field
                    .choices
                    .iter()
                    .find(|(_, label)| *label == selected)
                    .map(|(value, _)| (*value).into())
                    .unwrap_or_else(|| field.default.into())
            }
        }
    }
}
struct Tab {
    draft: Draft,
    input: Entity<EditorState>,
    secondary: Entity<EditorState>,
    output: Entity<EditorState>,
    controls: Vec<Control>,
    _subscriptions: Vec<Subscription>,
    left_marks: RangeDecorationCollection,
    right_marks: RangeDecorationCollection,
    generation: u64,
    cancel: Arc<AtomicBool>,
    busy: bool,
    message: String,
    error: bool,
    details: Value,
    image: Option<PathBuf>,
    preview_ready: bool,
    zoom: f32,
    reveal_secrets: bool,
}
struct Job {
    request: Request,
    cancel: Arc<AtomicBool>,
    response: oneshot::Sender<anyhow::Result<Output>>,
}
struct DocumentJob {
    job: Job,
    destination: Option<PathBuf>,
    directory: PathBuf,
    dark: bool,
}
enum FileAction {
    Import,
    Save(String),
    Export(String),
}

pub struct Workbench {
    workspace: Workspace,
    store: Store,
    tabs: Vec<Tab>,
    database: database::DatabaseState,
    database_close_prompt: bool,
    worker: mpsc::Sender<Job>,
    document_worker: mpsc::Sender<DocumentJob>,
    focus: FocusHandle,
    search: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
    command_open: bool,
    status: String,
    status_error: bool,
    autosave: Option<Task<()>>,
    live: Option<Task<()>>,
    preview_directory: tempfile::TempDir,
    preview_expanded: bool,
}
#[derive(Clone, Copy)]
struct Palette {
    background: Hsla,
    panel: Hsla,
    soft: Hsla,
    border: Hsla,
    divider: Hsla,
    text: Hsla,
    muted: Hsla,
    accent: Hsla,
    tint: Hsla,
}
impl Palette {
    fn new(dark: bool) -> Self {
        let color = |light, dark_color| rgb(if dark { dark_color } else { light }).into();
        Self {
            background: color(0xf5f7fa, 0x14191f),
            panel: color(0xffffff, 0x1b222b),
            soft: color(0xedf1f6, 0x222c37),
            border: color(0xdfe5ed, 0x303d4b),
            divider: color(0x8c9bad, 0x63758a),
            text: color(0x253447, 0xe0e8f3),
            muted: color(0x697b90, 0x98a9bd),
            accent: color(0x3e6bca, 0x86adf5),
            tint: color(0xe7eefc, 0x2a3d59),
        }
    }
}
impl Workbench {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> anyhow::Result<Self> {
        Self::with_store(Store::standard()?, window, cx)
    }
    pub(crate) fn with_store(
        store: Store,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<Self> {
        let (workspace, status, status_error) = match store.load() {
            Ok(w) => (w, String::new(), false),
            Err(e) => (
                Workspace::default(),
                format!("{e:#}；当前使用临时工作空间，原文件保留。"),
                true,
            ),
        };
        Theme::change(
            if workspace.dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            },
            Some(window),
            cx,
        );
        let (worker, receiver) = mpsc::channel::<Job>();
        let (document_worker, document_receiver) = mpsc::channel::<DocumentJob>();
        std::thread::Builder::new()
            .name("devkit-documents".into())
            .spawn(move || {
                let mut renderer = documents::Renderer::new();
                loop {
                    match document_receiver.recv_timeout(Duration::from_secs(30)) {
                        Ok(task) => {
                            let result = renderer.render(
                                &task.job.request,
                                task.destination.as_deref(),
                                &task.directory,
                                task.dark,
                                task.job.cancel,
                            );
                            let _ = task.job.response.send(result);
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => renderer.clear(),
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })?;
        std::thread::Builder::new()
            .name("devkit-tools".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                let mut engine = Engine::new();
                while let Ok(job) = receiver.recv() {
                    let result = engine.execute(&job.request, job.cancel);
                    let _ = job.response.send(result);
                }
            })?;
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索工具…"));
        let subscriptions = vec![cx.subscribe_in(
            &search,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let query = this.search.read(cx).value().to_lowercase();
                    let hidden = query == "考勤" || query == "attendance";
                    if let Some(&tool) = TOOLS
                        .iter()
                        .find(|&&tool| (tool != Tool::Attendance || hidden) && tool.matches(&query))
                    {
                        this.open_tool(tool, window, cx);
                    }
                }
                cx.notify();
            },
        )];
        let drafts = workspace.tabs.clone();
        let database = database::DatabaseState::new(workspace.database.clone(), window, cx);
        let mut this = Self {
            workspace,
            store,
            tabs: vec![],
            database,
            database_close_prompt: false,
            worker,
            document_worker,
            focus: cx.focus_handle(),
            search,
            _subscriptions: subscriptions,
            command_open: false,
            status,
            status_error,
            autosave: None,
            live: None,
            preview_directory: tempfile::Builder::new()
                .prefix("devkit-previews-")
                .tempdir()?,
            preview_expanded: false,
        };
        for draft in drafts {
            let tab = this.make_tab(draft, window, cx);
            this.tabs.push(tab);
        }
        let close_view = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            close_view
                .update(cx, |view, cx| view.guard_database_close(window, cx))
                .unwrap_or(true)
        });
        cx.defer_in(window, |this, window, cx| {
            this.focus_current(window, cx);
            this.restore_output(window, cx);
        });
        Ok(this)
    }
    fn make_control(
        &mut self,
        field: Field,
        value: &str,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        subscriptions: &mut Vec<Subscription>,
    ) -> Control {
        if field.choices.is_empty() {
            let state = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value.to_string())
                    .masked(field.secret)
            });
            let tab_id = id.to_string();
            subscriptions.push(cx.subscribe_in(
                &state,
                window,
                move |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.changed(&tab_id, window, cx)
                    }
                },
            ));
            Control::Text(field, state)
        } else {
            let items = field
                .choices
                .iter()
                .map(|(_, label)| SharedString::from(*label))
                .collect::<Vec<_>>();
            let selected = field
                .choices
                .iter()
                .position(|(key, _)| *key == value)
                .unwrap_or(0);
            let state = cx.new(|cx| {
                SelectState::new(items, Some(IndexPath::new(selected)), window, cx)
                    .searchable(field.choices.len() > 7)
            });
            let tab_id = id.to_string();
            subscriptions.push(cx.subscribe_in(
                &state,
                window,
                move |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    this.changed(&tab_id, window, cx)
                },
            ));
            Control::Choice(field, state)
        }
    }
    fn make_tab(&mut self, mut draft: Draft, window: &mut Window, cx: &mut Context<Self>) -> Tab {
        for field in draft.tool.fields() {
            draft
                .options
                .entry(field.key.into())
                .or_insert(field.default.into());
        }
        if draft.tool == Tool::Attendance && draft.option("date").is_empty() {
            draft.options.insert(
                "date".into(),
                chrono::Local::now().format("%Y-%m-%d").to_string(),
            );
        }
        if draft.tool == Tool::Mermaid && draft.input.is_empty() {
            draft.input = mermaid_template("flowchart");
        }
        let input = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(draft.tool.language())
                .default_value(draft.input.clone())
        });
        let secondary = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(draft.tool.language())
                .default_value(draft.secondary.clone())
        });
        let output = cx.new(|cx| EditorState::new(window, cx).language("json"));
        let left_marks = input.update(cx, |state, cx| {
            state.create_range_decorations_collection(vec![], cx)
        });
        let right_marks = secondary.update(cx, |state, cx| {
            state.create_range_decorations_collection(vec![], cx)
        });
        let mut subscriptions = vec![];
        for editor in [&input, &secondary] {
            let id = draft.id.clone();
            subscriptions.push(cx.subscribe_in(
                editor,
                window,
                move |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.changed(&id, window, cx)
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
            controls,
            _subscriptions: subscriptions,
            left_marks,
            right_marks,
            generation: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            busy: false,
            message: String::new(),
            error: false,
            details: Value::Null,
            image: None,
            preview_ready: false,
            zoom: 1.0,
            reveal_secrets: false,
        }
    }
    fn index(&self) -> Option<usize> {
        self.workspace
            .active_tab
            .as_ref()
            .and_then(|id| self.tabs.iter().position(|tab| &tab.draft.id == id))
    }
    fn sync_tab(&mut self, index: usize, cx: &App) -> bool {
        let tab = &mut self.tabs[index];
        let input = tab.input.read(cx).value().to_string();
        let secondary = tab.secondary.read(cx).value().to_string();
        let options: BTreeMap<_, _> = tab
            .controls
            .iter()
            .map(|control| (control.field().key.into(), control.value(cx)))
            .collect();
        let changed = tab.draft.input != input
            || tab.draft.secondary != secondary
            || options
                .iter()
                .any(|(key, value)| tab.draft.options.get(key) != Some(value));
        tab.draft.input = input;
        tab.draft.secondary = secondary;
        tab.draft.options.extend(options);
        changed
    }
    fn changed(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|t| t.draft.id == id) else {
            return;
        };
        let previous_input = self.tabs[index].draft.input.clone();
        let previous_options = self.tabs[index].draft.options.clone();
        let had_result = !self.tabs[index].output.read(cx).value().is_empty();
        if !self.sync_tab(index, cx) {
            return;
        }
        if self.tabs[index].draft.tool == Tool::Mermaid
            && previous_options.get("template") != self.tabs[index].draft.options.get("template")
        {
            let source = mermaid_template(self.tabs[index].draft.option("template"));
            self.set_input(index, source, window, cx);
            self.tabs[index].zoom = 1.;
        }
        self.tabs[index].cancel.store(true, Ordering::Relaxed);
        self.tabs[index].generation += 1;
        self.tabs[index].busy = false;
        self.tabs[index].error = false;
        self.tabs[index].message.clear();
        self.tabs[index].preview_ready = false;
        if matches!(self.tabs[index].draft.tool, Tool::Html | Tool::Mermaid) {
            self.tabs[index]
                .output
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.tabs[index].image = None;
        }
        self.tabs[index].left_marks.set(vec![], cx);
        self.tabs[index].right_marks.set(vec![], cx);
        self.schedule_save(window, cx);
        let tool = self.tabs[index].draft.tool;
        let input_changed = previous_input != self.tabs[index].draft.input
            || previous_options != self.tabs[index].draft.options;
        let automatic = (tool == Tool::Html
            && had_result
            && previous_options != self.tabs[index].draft.options)
            || matches!(
                tool,
                Tool::Json | Tool::Base64 | Tool::Jwt | Tool::Markdown | Tool::Mermaid
            ) && !(tool == Tool::Json && self.tabs[index].draft.option("mode") == "schema");
        if input_changed && automatic {
            let id = id.to_string();
            let timer =
                cx.background_executor()
                    .timer(Duration::from_millis(if tool == Tool::Mermaid {
                        280
                    } else {
                        180
                    }));
            self.live = Some(cx.spawn_in(window, async move |view, cx| {
                timer.await;
                let _ = view.update_in(cx, |this, window, cx| {
                    if this.workspace.module == Module::Tools
                        && this.workspace.active_tab.as_ref() == Some(&id)
                    {
                        let action = this
                            .tabs
                            .iter()
                            .find(|t| t.draft.id == id)
                            .unwrap()
                            .draft
                            .tool
                            .actions()[0]
                            .0;
                        this.run_action(action, window, cx);
                    }
                });
            }));
        }
        cx.notify();
    }
    fn schedule_save(&mut self, window: &Window, cx: &mut Context<Self>) {
        let timer = cx.background_executor().timer(Duration::from_millis(250));
        self.autosave = Some(cx.spawn_in(window, async move |view, cx| {
            timer.await;
            let _ = view.update_in(cx, |this, _, cx| this.persist(cx));
        }));
    }
    fn persist(&mut self, cx: &mut Context<Self>) {
        self.workspace.tabs = self.tabs.iter().map(|t| t.draft.clone()).collect();
        self.workspace.database = self.database.snapshot();
        if self.status_error && self.status.contains("原文件保留") {
            return;
        }
        if let Err(error) = self.store.save(&self.workspace) {
            self.status = format!("保存草稿失败：{error:#}");
            self.status_error = true;
            cx.notify();
        }
    }
    fn open_tool(&mut self, tool: Tool, window: &mut Window, cx: &mut Context<Self>) {
        self.command_open = false;
        self.workspace.module = Module::Tools;
        let current = self
            .index()
            .filter(|&index| self.tabs[index].draft.tool == tool);
        if let Some(tab) = current
            .map(|index| &self.tabs[index])
            .or_else(|| self.tabs.iter().find(|t| t.draft.tool == tool))
        {
            self.workspace.active_tab = Some(tab.draft.id.clone());
        } else {
            let draft = Draft::new(tool);
            self.workspace.active_tab = Some(draft.id.clone());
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
    fn restore_output(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.module != Module::Tools {
            return;
        }
        let Some(index) = self.index() else { return };
        let tab = &self.tabs[index];
        if tab.draft.input.is_empty() || tab.busy || !tab.output.read(cx).value().is_empty() {
            return;
        }
        let tool = tab.draft.tool;
        if tool == Tool::Json && tab.draft.option("mode") == "schema" {
            return;
        }
        if matches!(
            tool,
            Tool::Json
                | Tool::Config
                | Tool::Html
                | Tool::Base64
                | Tool::Jwt
                | Tool::Markdown
                | Tool::Mermaid
        ) {
            self.run_action(tool.actions()[0].0, window, cx);
        }
    }
    fn close_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.tabs.iter().position(|t| t.draft.id == id) {
            self.tabs[index].cancel.store(true, Ordering::Relaxed);
            self.tabs.remove(index);
        }
        if self.workspace.active_tab.as_deref() == Some(id) {
            self.workspace.active_tab = self.tabs.last().map(|t| t.draft.id.clone());
        }
        self.focus_current(window, cx);
        self.persist(cx);
        cx.notify();
    }
    fn open_command(&mut self, _: &OpenCommand, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.module != Module::Tools {
            return;
        }
        self.command_open = true;
        self.search.update(cx, |s, cx| s.set_value("", window, cx));
        self.search.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }
    fn close_overlay(&mut self, _: &CloseOverlay, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.module == Module::Database && self.cancel_database_cell() {
            self.database.focus(window, cx);
            cx.notify();
            return;
        }
        if self.preview_expanded {
            self.preview_expanded = false;
            if window.is_fullscreen() {
                window.toggle_fullscreen();
            }
        }
        self.command_open = false;
        self.database.close_form();
        self.focus_current(window, cx);
        cx.notify();
    }
    fn focus_current(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.module == Module::Database {
            self.database.focus(window, cx);
            return;
        }
        if self.workspace.module == Module::Tools {
            if let Some(index) = self.index() {
                self.tabs[index]
                    .input
                    .read(cx)
                    .focus_handle(cx)
                    .focus(window, cx);
                return;
            }
        }
        self.focus.focus(window, cx);
    }
    fn select_module(&mut self, module: Module, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.module = module;
        self.command_open = false;
        self.focus_current(window, cx);
        if module == Module::Tools {
            self.restore_output(window, cx);
        }
        self.persist(cx);
        cx.notify();
    }
    fn run_current(&mut self, _: &RunTool, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.module == Module::Database {
            self.run_database(window, cx);
            return;
        }
        if self.workspace.module != Module::Tools || self.command_open {
            return;
        }
        if let Some(index) = self.index() {
            if self.tabs[index].draft.tool == Tool::Json
                && self.tabs[index].draft.option("mode") == "schema"
            {
                self.run_action("validate", window, cx);
                return;
            }
            self.run_action(self.tabs[index].draft.tool.actions()[0].0, window, cx)
        }
    }
    fn hidden(&mut self, _: &OpenHidden, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.module == Module::Tools {
            self.open_tool(Tool::Attendance, window, cx)
        }
    }
    fn theme(&mut self, _: &SwitchTheme, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.dark = !self.workspace.dark;
        Theme::change(
            if self.workspace.dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            },
            Some(window),
            cx,
        );
        self.persist(cx);
        for tab in &mut self.tabs {
            if tab.draft.tool == Tool::Mermaid {
                tab.preview_ready = false;
                tab.image = None;
                tab.output.update(cx, |s, cx| s.set_value("", window, cx));
                tab.cancel.store(true, Ordering::Relaxed);
                tab.generation += 1;
                tab.busy = false;
            }
        }
        if self.index().is_some_and(|i| {
            self.tabs[i].draft.tool == Tool::Mermaid && !self.tabs[i].draft.input.trim().is_empty()
        }) {
            self.run_action("preview", window, cx);
        }
        cx.notify();
    }
    fn set_input(
        &mut self,
        index: usize,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tabs[index].draft.input = value.clone();
        self.tabs[index]
            .input
            .update(cx, |s, cx| s.set_value(value, window, cx));
    }
    fn set_secondary(
        &mut self,
        index: usize,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tabs[index].draft.secondary = value.clone();
        self.tabs[index]
            .secondary
            .update(cx, |s, cx| s.set_value(value, window, cx));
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
    fn run_action(&mut self, action: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.index() else { return };
        self.live = None;
        self.sync_tab(index, cx);
        let tool = self.tabs[index].draft.tool;
        if action == "reveal-keys" {
            self.tabs[index].reveal_secrets = !self.tabs[index].reveal_secrets;
            let reveal = self.tabs[index].reveal_secrets;
            for control in &self.tabs[index].controls {
                if let Control::Text(field, state) = control {
                    if field.secret {
                        state.update(cx, |s, cx| s.set_masked(!reveal, window, cx));
                    }
                }
            }
            cx.notify();
            return;
        }
        if tool == Tool::Json && matches!(action, "format" | "minify" | "schema" | "validate") {
            self.set_option(
                index,
                "mode",
                if matches!(action, "schema" | "validate") {
                    "schema"
                } else {
                    "format"
                }
                .into(),
                window,
                cx,
            );
        }
        if action == "save-source" {
            self.sync_tab(index, cx);
        }
        if action == "sample" {
            let samples: Value =
                serde_json::from_str(include_str!("../assets/tool-samples.json")).unwrap();
            let value = if tool == Tool::Config {
                &samples["config"][self.tabs[index].draft.option("from")]
            } else {
                &samples[tool.id()]
            };
            if let Some(source) = value.as_str() {
                self.set_input(index, source.into(), window, cx);
                self.changed_forced(index, window, cx);
                self.run_action(tool.actions()[0].0, window, cx);
            }
            return;
        }
        if tool == Tool::Mermaid && matches!(action, "format-source" | "reset-template") {
            let source = if action == "reset-template" {
                self.tabs[index].zoom = 1.;
                mermaid_template(self.tabs[index].draft.option("template"))
            } else {
                documents::format_mermaid_source(&self.tabs[index].draft.input)
            };
            self.set_input(index, source, window, cx);
            self.changed_forced(index, window, cx);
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
            self.tabs[index].cancel.store(true, Ordering::Relaxed);
            self.tabs[index].generation += 1;
            self.tabs[index].busy = false;
            self.tabs[index].message = "任务已取消".into();
            cx.notify();
            return;
        }
        if action == "clear" {
            self.set_input(index, String::new(), window, cx);
            self.set_secondary(index, String::new(), window, cx);
            self.tabs[index]
                .output
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.tabs[index].details = Value::Null;
            self.tabs[index].image = None;
            self.tabs[index].message.clear();
            self.tabs[index].error = false;
            self.changed_forced(index, window, cx);
            return;
        }
        if action == "copy" {
            let source = matches!(tool, Tool::Markdown | Tool::Mermaid);
            let value = if source {
                self.tabs[index].input.read(cx).value()
            } else if tool == Tool::Json {
                self.tabs[index].secondary.read(cx).value()
            } else {
                self.tabs[index].output.read(cx).value()
            };
            let value = if value.is_empty() {
                self.tabs[index].secondary.read(cx).value()
            } else {
                value
            };
            if value.is_empty() {
                return;
            }
            cx.write_to_clipboard(ClipboardItem::new_string(value.to_string()));
            self.tabs[index].message = if source {
                "已复制源码"
            } else {
                "已复制结果"
            }
            .into();
            cx.notify();
            return;
        }
        if action == "import" {
            self.file_dialog(index, FileAction::Import, None, window, cx);
            return;
        }
        if action == "save-source" || action == "save" {
            let value = if action == "save-source" {
                self.tabs[index].draft.input.clone()
            } else if tool == Tool::Json {
                self.tabs[index].secondary.read(cx).value().to_string()
            } else {
                self.tabs[index].output.read(cx).value().to_string()
            };
            if value.is_empty() {
                return;
            }
            let extension = match tool {
                Tool::Json | Tool::Jwt => "json",
                Tool::Markdown => "md",
                Tool::Mermaid => "mmd",
                Tool::Html => "html",
                Tool::Diff => "diff",
                Tool::Config => self.tabs[index].draft.option("to"),
                _ => "txt",
            };
            let filename = format!(
                "{}.{}",
                if matches!(tool, Tool::Markdown | Tool::Mermaid) {
                    documents::source_filename(&Request::from_draft(
                        &self.tabs[index].draft,
                        action,
                    ))
                } else if tool == Tool::Html {
                    "formatted".into()
                } else {
                    tool.id().into()
                },
                extension
            );
            self.file_dialog(index, FileAction::Save(value), Some(filename), window, cx);
            return;
        }
        if action == "swap" {
            if tool != Tool::Diff && self.tabs[index].output.read(cx).value().is_empty() {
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
            let result = self.tabs[index].output.read(cx).value().to_string();
            self.set_input(
                index,
                if tool == Tool::Diff {
                    draft.secondary.clone()
                } else {
                    result
                },
                window,
                cx,
            );
            if tool == Tool::Diff {
                self.set_secondary(index, draft.input.clone(), window, cx)
            }
            self.changed_forced(index, window, cx);
            if matches!(tool, Tool::Base64 | Tool::Config) {
                self.run_action(tool.actions()[0].0, window, cx);
            }
            return;
        }
        if tool == Tool::Attendance {
            let request = Request::from_draft(&self.tabs[index].draft, action);
            let endpoint = match devkit::engine::attendance_url(&request) {
                Ok(url) => url,
                Err(error) => {
                    self.tabs[index].message = error.to_string();
                    self.tabs[index].error = true;
                    cx.notify();
                    return;
                }
            };
            let label = tool
                .actions()
                .iter()
                .find(|(key, _)| *key == action)
                .map(|(_, label)| *label)
                .unwrap_or(action);
            let dialog = rfd::AsyncMessageDialog::new()
                .set_parent(window)
                .set_title("确认考勤操作")
                .set_description(format!(
                    "确认执行“{label}”？\n日期：{}\n接口：{}",
                    request.option("date"),
                    endpoint.origin().ascii_serialization()
                ))
                .set_buttons(rfd::MessageButtons::YesNo)
                .set_level(rfd::MessageLevel::Warning);
            let id = self.tabs[index].draft.id.clone();
            let generation = self.tabs[index].generation;
            let action = action.to_string();
            cx.spawn_in(window, async move |view, cx| {
                if dialog.show().await == rfd::MessageDialogResult::Yes {
                    let _ = view.update_in(cx, |this, window, cx| {
                        if let Some(current) = this.index().filter(|&i| {
                            this.tabs[i].draft.id == id && this.tabs[i].generation == generation
                        }) {
                            this.dispatch_action(current, &action, None, window, cx);
                        }
                    });
                }
            })
            .detach();
            return;
        }
        if matches!(action, "pdf" | "svg" | "png" | "jpeg") {
            let extension = if action == "jpeg" { "jpg" } else { action };
            let filename = format!(
                "{}.{}",
                documents::source_filename(&Request::from_draft(&self.tabs[index].draft, action)),
                extension
            );
            self.file_dialog(
                index,
                FileAction::Export(action.into()),
                Some(filename),
                window,
                cx,
            );
            return;
        }
        self.dispatch_action(index, action, None, window, cx);
    }
    fn file_dialog(
        &mut self,
        index: usize,
        action: FileAction,
        filename: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selection = if let Some(filename) = filename {
            let directory = directories::UserDirs::new()
                .map(|dirs| dirs.document_dir().unwrap_or(dirs.home_dir()).to_owned())
                .unwrap_or_else(|| PathBuf::from("."));
            let response = cx.prompt_for_new_path(&directory, Some(&filename));
            async move { response.await? }.boxed_local()
        } else {
            let response = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("导入文件".into()),
            });
            async move { Ok(response.await??.and_then(|paths| paths.into_iter().next())) }
                .boxed_local()
        };
        let id = self.tabs[index].draft.id.clone();
        let generation = self.tabs[index].generation;
        cx.spawn_in(window, async move |view, cx| {
            let selection = selection.await;
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(index) = this.index().filter(|&i| {
                    this.tabs[i].draft.id == id && this.tabs[i].generation == generation
                }) else {
                    return;
                };
                let file = match selection {
                    Ok(Some(file)) => file,
                    Ok(None) => return,
                    Err(error) => {
                        this.tabs[index].message = format!("文件对话框失败：{error:#}");
                        this.tabs[index].error = true;
                        cx.notify();
                        return;
                    }
                };
                let tool = this.tabs[index].draft.tool;
                match action {
                    FileAction::Import => match std::fs::read_to_string(&file) {
                        Ok(text) => {
                            let text = text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned();
                            this.set_input(index, text, window, cx);
                            this.tabs[index]
                                .output
                                .update(cx, |s, cx| s.set_value("", window, cx));
                            this.tabs[index].image = None;
                            this.tabs[index].details = Value::Null;
                            this.tabs[index].message.clear();
                            this.tabs[index].error = false;
                            if tool == Tool::Mermaid {
                                this.set_option(index, "template", "flowchart".into(), window, cx);
                            }
                            this.changed_forced(index, window, cx);
                            if matches!(tool, Tool::Markdown | Tool::Mermaid) {
                                this.tabs[index].zoom = 1.;
                                this.run_action("preview", window, cx);
                            }
                        }
                        Err(error) => {
                            this.tabs[index].message = format!("读取文件失败：{error}");
                            this.tabs[index].error = true;
                        }
                    },
                    FileAction::Save(value) => match std::fs::write(&file, value) {
                        Ok(()) => {
                            this.tabs[index].message = format!("已保存 {}", file.display());
                            this.tabs[index].error = false;
                        }
                        Err(error) => {
                            this.tabs[index].message = format!("保存失败：{error}");
                            this.tabs[index].error = true;
                        }
                    },
                    FileAction::Export(action) => {
                        this.dispatch_action(index, &action, Some(file), window, cx)
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn dispatch_action(
        &mut self,
        index: usize,
        action: &str,
        destination: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tool = self.tabs[index].draft.tool;
        self.tabs[index].cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.tabs[index].cancel = cancel.clone();
        self.tabs[index].generation += 1;
        let generation = self.tabs[index].generation;
        let id = self.tabs[index].draft.id.clone();
        self.tabs[index].busy = true;
        self.tabs[index].error = false;
        self.tabs[index].message = "处理中…".into();
        let request = Request::from_draft(&self.tabs[index].draft, action);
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
        } else if tool == Tool::Attendance {
            std::thread::spawn(move || {
                let result = Engine::new().execute(&request, cancel);
                let _ = sender.send(result);
            });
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
    fn changed_forced(&mut self, index: usize, window: &Window, cx: &mut Context<Self>) {
        self.tabs[index].cancel.store(true, Ordering::Relaxed);
        self.tabs[index].generation += 1;
        self.tabs[index].busy = false;
        self.tabs[index].preview_ready = false;
        self.tabs[index].left_marks.set(vec![], cx);
        self.tabs[index].right_marks.set(vec![], cx);
        self.sync_tab(index, cx);
        self.schedule_save(window, cx);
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
                    self.tabs[index]
                        .output
                        .update(cx, |s, cx| s.set_value("", window, cx));
                }
            }
            Ok(output) => {
                let tool = self.tabs[index].draft.tool;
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
                if output.replace_input {
                    self.set_input(index, output.text.clone(), window, cx)
                } else if tool == Tool::Json
                    || matches!(tool, Tool::Sm2 | Tool::Sm4) && action == "encrypt"
                {
                    self.set_secondary(index, output.text.clone(), window, cx)
                }
                for (key, value) in output.options {
                    self.set_option(index, &key, value, window, cx)
                }
                self.tabs[index]
                    .output
                    .update(cx, |s, cx| s.set_value(output.text, window, cx));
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
        let mark = |input: &str, from: usize, to: usize, color: Hsla| {
            RangeDecoration::new(utf16_byte(input, from)..utf16_byte(input, to))
                .with_style(RangeDecorationStyle::Fill)
                .with_color(color)
        };
        if tab.draft.tool == Tool::Diff {
            if let Some(rows) = tab.details["rows"].as_array() {
                for row in rows {
                    if row["type"] == "equal" {
                        continue;
                    }
                    for (side, text, color, dest) in [
                        ("left", tab.draft.input.as_str(), red, &mut left),
                        ("right", tab.draft.secondary.as_str(), green, &mut right),
                    ] {
                        if let Some(from) = row[side]["from"].as_u64() {
                            let length = row[side]["text"]
                                .as_str()
                                .unwrap_or("")
                                .encode_utf16()
                                .count();
                            dest.push(mark(text, from as usize, from as usize + length, color));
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
                                        dest.push(mark(text, offset, offset + length, strong));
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
fn utf16_byte(text: &str, offset: usize) -> usize {
    let mut count = 0;
    for (index, ch) in text.char_indices() {
        if count >= offset {
            return index;
        }
        count += ch.len_utf16();
    }
    text.len()
}
fn mermaid_template(id: &str) -> String {
    let templates: Vec<Value> =
        serde_json::from_str(include_str!("../assets/mermaid-templates.json"))
            .expect("内置模板格式无效");
    templates
        .iter()
        .find(|t| t["id"].as_str() == Some(id))
        .and_then(|t| t["source"].as_str())
        .unwrap_or("")
        .into()
}
impl Drop for Workbench {
    fn drop(&mut self) {
        for tab in &self.tabs {
            tab.cancel.store(true, Ordering::Relaxed)
        }
        self.workspace.tabs = self.tabs.iter().map(|t| t.draft.clone()).collect();
        self.workspace.database = self.database.snapshot();
        if !(self.status_error && self.status.contains("原文件保留")) {
            if let Err(error) = self.store.save(&self.workspace) {
                log::error!("保存工作空间失败：{error:#}");
            }
        }
    }
}

impl Workbench {
    fn badge(label: impl Into<SharedString>, palette: Palette) -> AnyElement {
        div()
            .px_1p5()
            .py_0p5()
            .rounded_sm()
            .bg(palette.soft)
            .text_color(palette.muted)
            .text_size(px(10.))
            .child(label.into())
            .into_any_element()
    }
    fn titlebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let content = div()
            .h(px(48.))
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .bg(p.panel)
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .size(px(25.))
                    .rounded_md()
                    .bg(p.accent)
                    .text_color(p.panel)
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_weight(FontWeight::MEDIUM)
                    .child("⌘"),
            )
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(15.))
                    .child("DevKit"),
            )
            .child(div().text_color(p.muted).child("/"))
            .child(
                div()
                    .text_color(p.muted)
                    .text_size(px(12.))
                    .child(self.workspace.module.name()),
            )
            .child(div().flex_1())
            .when(self.workspace.module == Module::Tools, |el| {
                el.child(
                    Button::new("tool-search")
                        .icon(Icon::new(assets::IconName::Search))
                        .label("搜索工具　Ctrl K")
                        .small()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_command(&OpenCommand, window, cx)
                        })),
                )
            })
            .child(
                Button::new("theme")
                    .icon(Icon::new(if self.workspace.dark {
                        assets::IconName::Sun
                    } else {
                        assets::IconName::Moon
                    }))
                    .small()
                    .on_click(
                        cx.listener(|this, _, window, cx| this.theme(&SwitchTheme, window, cx)),
                    ),
            )
            .into_any_element();
        gpui_kit::component::TitleBar::new()
            .h(px(48.))
            .bg(p.panel)
            .child(div().flex_1().min_w_0().child(content))
            .into_any_element()
    }
    fn rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let entries = [
            (Module::Tools, "工具", assets::IconName::Blocks),
            (Module::Database, "数据库", assets::IconName::Database),
            (Module::Http, "API", assets::IconName::Send),
            (Module::Elasticsearch, "ES", assets::IconName::SearchCode),
        ];
        div()
            .w(px(60.))
            .flex_none()
            .h_full()
            .bg(p.soft)
            .border_r_1()
            .border_color(p.border)
            .flex()
            .flex_col()
            .gap_2()
            .py_3()
            .px_1()
            .children(
                entries
                    .into_iter()
                    .enumerate()
                    .map(|(index, (module, label, icon))| {
                        let active = self.workspace.module == module;
                        div()
                            .id(("module", index))
                            .test_support()
                            .h(px(54.))
                            .w_full()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap_1()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(if active { p.tint } else { p.soft })
                            .text_color(if active { p.accent } else { p.muted })
                            .child(Icon::new(icon).size(px(19.)))
                            .child(div().text_size(px(10.)).child(label))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_module(module, window, cx);
                            }))
                            .into_any_element()
                    }),
            )
            .into_any_element()
    }
    fn explorer(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.workspace.module == Module::Database {
            return self.database_explorer(cx);
        }
        let p = Palette::new(self.workspace.dark);
        let body = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.background)
            .border_r_1()
            .border_color(p.border);
        if self.workspace.module != Module::Tools {
            let (label, empty) = match self.workspace.module {
                Module::Http => ("请求集合", "暂无请求集合"),
                Module::Elasticsearch => ("ES 集群", "暂无 ES 集群"),
                Module::Tools | Module::Database => unreachable!(),
            };
            return body
                .id(("module-explorer", self.workspace.module as usize))
                .test_support()
                .child(
                    div()
                        .p_3()
                        .border_b_1()
                        .border_color(p.border)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(label)
                        .child(Self::badge("规划", p)),
                )
                .child(
                    div()
                        .p_4()
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(empty),
                )
                .into_any_element();
        }
        let mut list = div()
            .id("tools-explorer")
            .test_support()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .pb_3();
        for group in ["数据处理", "密码与编码"] {
            list = list.child(
                div()
                    .px_2()
                    .pt_5()
                    .pb_2()
                    .text_size(px(10.))
                    .text_color(p.muted)
                    .child(group),
            );
            for (index, &tool) in TOOLS
                .iter()
                .enumerate()
                .filter(|(_, tool)| tool.group() == group)
            {
                let active = self.workspace.module == Module::Tools
                    && self
                        .index()
                        .is_some_and(|i| self.tabs[i].draft.tool == tool);
                list =
                    list.child(
                        div()
                            .id(("tool-nav", index))
                            .test_support()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py_1p5()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(if active { p.tint } else { p.background })
                            .text_color(if active { p.accent } else { p.text })
                            .child(Icon::new(tool_icon(tool)).size(px(14.)))
                            .child(div().text_size(px(12.)).child(tool.name()))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_tool(tool, window, cx)
                            })),
                    );
            }
        }
        body.child(list)
            .child(
                div()
                    .p_3()
                    .border_t_1()
                    .border_color(p.border)
                    .text_size(px(10.))
                    .text_color(p.muted)
                    .child("工具草稿自动保存在本机"),
            )
            .into_any_element()
    }
    fn tabbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let mut tabs = div()
            .id("workspace-tabs")
            .test_support()
            .flex()
            .flex_none()
            .min_h(px(37.))
            .overflow_x_scroll()
            .bg(p.background)
            .border_b_1()
            .border_color(p.border);
        for (index, tab) in self.tabs.iter().enumerate() {
            let same_tool = |other: &&Tab| other.draft.tool == tab.draft.tool;
            let label = if self.tabs.iter().filter(same_tool).count() > 1 {
                format!(
                    "{} · {}",
                    tab.draft.tool.name(),
                    self.tabs[..=index].iter().filter(same_tool).count()
                )
            } else {
                tab.draft.tool.name().to_string()
            };
            let active = self.workspace.module == Module::Tools
                && self.workspace.active_tab.as_ref() == Some(&tab.draft.id);
            let id = tab.draft.id.clone();
            let close_id = id.clone();
            let middle_close_id = id.clone();
            tabs = tabs.child(
                div()
                    .id(("tab", index))
                    .test_support()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .pl_3()
                    .pr_1()
                    .py_1()
                    .border_r_1()
                    .border_color(p.border)
                    .border_t_2()
                    .border_color(if active { p.accent } else { p.background })
                    .bg(if active { p.panel } else { p.background })
                    .text_color(if active { p.text } else { p.muted })
                    .cursor_pointer()
                    .child(Icon::new(tool_icon(tab.draft.tool)).size(px(13.)))
                    .child(div().text_size(px(11.)).child(label))
                    .when(tab.busy, |el| {
                        el.child(div().text_color(p.accent).child("…"))
                    })
                    .child(
                        Button::new(("close-tab", index))
                            .label("×")
                            .ghost()
                            .small()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_tab(&close_id, window, cx)
                            })),
                    )
                    .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if event.is_middle_click() {
                            cx.stop_propagation();
                            this.close_tab(&middle_close_id, window, cx);
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.workspace.module = Module::Tools;
                        this.workspace.active_tab = Some(id.clone());
                        this.focus_current(window, cx);
                        this.restore_output(window, cx);
                        this.persist(cx);
                        cx.notify();
                    })),
            );
        }
        tabs.into_any_element()
    }
    fn fields(&self, index: usize, _cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let tab = &self.tabs[index];
        div()
            .id("tool-options")
            .flex()
            .flex_wrap()
            .gap_3()
            .px_3()
            .py_2()
            .bg(p.background)
            .border_b_1()
            .border_color(p.border)
            .max_h(px(158.))
            .overflow_y_scroll()
            .children(
                tab.controls
                    .iter()
                    .enumerate()
                    .map(|(field_index, control)| {
                        let mut field = div()
                            .w(px(if control.field().choices.is_empty() {
                                205.
                            } else {
                                160.
                            }))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_color(p.muted)
                                    .text_size(px(10.))
                                    .child(control.field().label),
                            );
                        field = match control {
                            Control::Text(_, state) => field.child(Input::new(state).small()),
                            Control::Choice(_, state) => field.child(
                                Select::new(state)
                                    .small()
                                    .w_full()
                                    .accessibility_label(control.field().label),
                            ),
                        };
                        field.id(("option", field_index)).into_any_element()
                    }),
            )
            .into_any_element()
    }
    fn toolbar(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let tab = &self.tabs[index];
        let p = Palette::new(self.workspace.dark);
        let tool = tab.draft.tool;
        let mut bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .flex_none()
            .border_b_1()
            .border_color(p.border);
        for (action_index, &(action, label)) in tool.actions().iter().enumerate() {
            let button = Button::new(("tool-action", action_index))
                .label(if action == "fullscreen" && self.preview_expanded {
                    "退出全屏"
                } else {
                    label
                })
                .small()
                .disabled(
                    tab.busy && action != "disconnect"
                        || matches!(action, "svg" | "png" | "jpeg" | "pdf") && !tab.preview_ready,
                )
                .on_click(
                    cx.listener(move |this, _, window, cx| this.run_action(action, window, cx)),
                );
            bar = bar.child(if action_index == 0 {
                button.primary()
            } else {
                button
            });
        }
        if tab.busy {
            bar = bar.child(Button::new("cancel-job").label("取消").small().on_click(
                cx.listener(|this, _, window, cx| this.run_action("cancel", window, cx)),
            ));
        }
        if tab.controls.iter().any(|c| c.field().secret) {
            bar = bar.child(
                Button::new("reveal-keys")
                    .label(if tab.reveal_secrets {
                        "隐藏密钥"
                    } else {
                        "显示密钥"
                    })
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run_action("reveal-keys", window, cx)
                    })),
            );
        }
        bar = bar.child(div().flex_1());
        for (action_index, (action, label, icon)) in [
            ("import", "导入", assets::IconName::Upload),
            (
                "copy",
                if matches!(tool, Tool::Markdown | Tool::Mermaid) {
                    "复制源码"
                } else {
                    "复制"
                },
                assets::IconName::Copy,
            ),
            (
                if matches!(tool, Tool::Markdown | Tool::Mermaid) {
                    "save-source"
                } else {
                    "save"
                },
                if matches!(tool, Tool::Markdown | Tool::Mermaid) {
                    "保存源码"
                } else {
                    "保存结果"
                },
                assets::IconName::Download,
            ),
            ("clear", "清空", assets::IconName::Eraser),
        ]
        .into_iter()
        .enumerate()
        {
            bar = bar.child(
                Button::new(("common-action", action_index))
                    .label(label)
                    .icon(Icon::new(icon))
                    .small()
                    .ghost()
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.run_action(action, window, cx)),
                    ),
            );
        }
        bar.into_any_element()
    }
    fn editor_panel(
        label: impl Into<SharedString>,
        state: &Entity<EditorState>,
        readonly: bool,
        p: Palette,
    ) -> AnyElement {
        div()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(p.panel)
            .child(
                div()
                    .h(px(32.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px_3()
                    .border_b_1()
                    .border_color(p.border)
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child(label.into()),
            )
            .child(
                div().flex_1().min_h_0().child(
                    Editor::new(state)
                        .readonly(readonly)
                        .appearance(false)
                        .bordered(false)
                        .h(relative(1.)),
                ),
            )
            .into_any_element()
    }
    fn unified_diff(&self, index: usize) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let tab = &self.tabs[index];
        let mut elements = Vec::new();
        if let Some(rows) = tab.details["rows"].as_array() {
            for row in rows {
                let sides: Vec<(&str, Hsla, &str)> = if row["type"] == "equal" {
                    vec![("right", p.muted, " ")]
                } else {
                    let mut parts = vec![];
                    if row.get("left").is_some_and(|v| !v.is_null()) {
                        parts.push(("left", rgb(0xe3949e).into(), "−"));
                    }
                    if row.get("right").is_some_and(|v| !v.is_null()) {
                        parts.push(("right", rgb(0x67bb9c).into(), "+"));
                    }
                    parts
                };
                for (side, color, prefix) in sides {
                    elements.push(
                        div()
                            .flex()
                            .gap_3()
                            .px_3()
                            .py_1()
                            .border_b_1()
                            .border_color(p.border)
                            .child(
                                div().w(px(28.)).text_color(p.muted).child(
                                    row[side]["number"]
                                        .as_u64()
                                        .map(|n| n.to_string())
                                        .unwrap_or_default(),
                                ),
                            )
                            .child(div().w(px(12.)).text_color(color).child(prefix))
                            .child(
                                div()
                                    .flex_1()
                                    .text_color(color)
                                    .child(row[side]["text"].as_str().unwrap_or("").to_string()),
                            )
                            .into_any_element(),
                    );
                }
            }
        }
        div()
            .id("unified-diff")
            .size_full()
            .overflow_y_scroll()
            .font_family("Cascadia Code")
            .text_size(px(12.))
            .children(elements)
            .into_any_element()
    }
    fn editors(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let tab = &self.tabs[index];
        let p = Palette::new(self.workspace.dark);
        let tool = tab.draft.tool;
        if tool == Tool::Diff && tab.draft.option("view") == "unified" {
            return self.unified_diff(index);
        }
        let mut left = Self::editor_panel(tool.input_label(), &tab.input, false, p);
        let mut right = match tool {
            Tool::Markdown => div()
                .size_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(32.))
                        .px_3()
                        .py_1p5()
                        .border_b_1()
                        .border_color(p.border)
                        .text_size(px(11.))
                        .text_color(p.muted)
                        .child("实时预览"),
                )
                .child(
                    div()
                        .id("markdown-preview")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p_5()
                        .child(TextView::html(
                            "markdown-document",
                            tab.output.read(cx).value(),
                        )),
                )
                .into_any_element(),
            Tool::Mermaid => {
                let mut pane = div().size_full().flex().flex_col().child(
                    div()
                        .h(px(34.))
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .border_b_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(11.))
                                .text_color(p.muted)
                                .child("图表预览"),
                        )
                        .child(Button::new("zoom-out").label("−").small().ghost().on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(i) = this.index() {
                                    this.tabs[i].zoom =
                                        ((this.tabs[i].zoom * 10. - 1.).round() / 10.).max(0.5);
                                }
                                cx.notify();
                            }),
                        ))
                        .child(
                            Button::new("zoom-reset")
                                .label(format!("{:.0}%", tab.zoom * 100.))
                                .small()
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(i) = this.index() {
                                        this.tabs[i].zoom = 1.;
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(Button::new("zoom-in").label("+").small().ghost().on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(i) = this.index() {
                                    this.tabs[i].zoom =
                                        ((this.tabs[i].zoom * 10. + 1.).round() / 10.).min(2.);
                                }
                                cx.notify();
                            }),
                        )),
                );
                pane = pane.child(if let Some(path) = &tab.image {
                    let natural_width = tab.details["width"].as_f64().unwrap_or(640.) as f32;
                    let natural_height = tab.details["height"].as_f64().unwrap_or(480.) as f32;
                    let scale = (920. / natural_width).min(1.) * tab.zoom;
                    let width = natural_width * scale;
                    let height = natural_height * scale;
                    div()
                        .id("diagram-preview")
                        .flex_1()
                        .min_h_0()
                        .overflow_scroll()
                        .p_3()
                        .child(
                            div()
                                .w(px(width))
                                .min_w_full()
                                .min_h_full()
                                .flex()
                                .justify_center()
                                .items_center()
                                .child(
                                    img(Arc::<std::path::Path>::from(path.as_path()))
                                        .w(px(width))
                                        .h(px(height))
                                        .flex_none(),
                                ),
                        )
                        .into_any_element()
                } else {
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(p.muted)
                        .child("输入 Mermaid 源码后点击渲染")
                        .into_any_element()
                });
                pane.into_any_element()
            }
            Tool::Json | Tool::Diff | Tool::Sm2 | Tool::Sm3 | Tool::Sm4 => Self::editor_panel(
                tool.secondary_label(),
                &tab.secondary,
                !tool.secondary_editable(),
                p,
            ),
            _ => Self::editor_panel("处理结果", &tab.output, true, p),
        };
        if tool == Tool::Diff {
            let source = tab.input.clone();
            let target = tab.secondary.clone();
            left = div()
                .id("diff-left-scroll")
                .size_full()
                .child(left)
                .on_scroll(cx.listener(move |_, _, window, cx| {
                    let source = source.clone();
                    let target = target.clone();
                    cx.defer_in(window, move |_, _, cx| {
                        let offset = source.read(cx).scroll_offset();
                        target.update(cx, |state, cx| state.set_scroll_offset(offset, cx));
                    });
                }))
                .into_any_element();
            let source = tab.secondary.clone();
            let target = tab.input.clone();
            right = div()
                .id("diff-right-scroll")
                .size_full()
                .child(right)
                .on_scroll(cx.listener(move |_, _, window, cx| {
                    let source = source.clone();
                    let target = target.clone();
                    cx.defer_in(window, move |_, _, cx| {
                        let offset = source.read(cx).scroll_offset();
                        target.update(cx, |state, cx| state.set_scroll_offset(offset, cx));
                    });
                }))
                .into_any_element();
        }
        if tool == Tool::Mermaid && self.preview_expanded {
            return right;
        }
        let pair = h_resizable(("editors", index))
            .when(matches!(tool, Tool::Markdown | Tool::Mermaid), |pair| {
                pair.with_handle_appearance(Rc::new(move |handle, _, _| {
                    let engaged = handle.state() != ResizeHandleState::Idle;
                    Some(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .w(px(2.))
                            .ml(px(-0.5))
                            .h_full()
                            .bg(if engaged { p.accent } else { p.divider })
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(4.))
                                    .h(px(if engaged { 48. } else { 32. }))
                                    .ml(px(-1.))
                                    .rounded_full()
                                    .bg(if engaged { p.accent } else { p.muted }),
                            )
                            .into_any_element(),
                    )
                }))
            })
            .child(resizable_panel().child(left))
            .child(resizable_panel().child(right));
        if matches!(tool, Tool::Sm3 | Tool::Diff) {
            v_resizable(("result-layout", index))
                .child(resizable_panel().child(pair))
                .child(resizable_panel().size(px(180.)).child(Self::editor_panel(
                    "处理结果 / 差异文本",
                    &tab.output,
                    true,
                    p,
                )))
                .into_any_element()
        } else {
            pair.into_any_element()
        }
    }
    fn placeholder(&self) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let (title, description, create, execute, editor, result) = match self.workspace.module {
            Module::Http => (
                "API 工作台",
                "管理请求集合、环境变量、鉴权和响应。",
                "新建请求",
                "发送请求",
                "请求地址 / Params / Headers / Body / Auth",
                "响应体 / Headers / 耗时",
            ),
            Module::Elasticsearch => (
                "Elasticsearch 工作台",
                "管理集群和索引、编写 DSL 查询、浏览文档。",
                "新建集群",
                "执行查询",
                "DSL 查询编辑区",
                "文档列表 / JSON / Mapping",
            ),
            Module::Tools | Module::Database => unreachable!(),
        };
        div()
            .id(("module-workspace", self.workspace.module as usize))
            .test_support()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.panel)
            .child(
                div()
                    .px_5()
                    .py_5()
                    .border_b_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(title),
                            )
                            .child(Self::badge("规划模块", p)),
                    )
                    .child(
                        div()
                            .mt_2()
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .child(description),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(p.border)
                    .child(
                        Button::new("future-connect")
                            .label(create)
                            .small()
                            .disabled(true),
                    )
                    .child(
                        Button::new("future-run")
                            .label(execute)
                            .small()
                            .disabled(true),
                    )
                    .child(div().flex_1())
                    .child(Self::badge("尚未启用连接和执行", p)),
            )
            .child(
                v_resizable(("future-split", self.workspace.module as usize))
                    .child(
                        resizable_panel()
                            .child(div().size_full().p_5().text_color(p.muted).child(editor)),
                    )
                    .child(
                        resizable_panel().child(
                            div()
                                .size_full()
                                .p_5()
                                .border_t_1()
                                .border_color(p.border)
                                .text_color(p.muted)
                                .child(result),
                        ),
                    ),
            )
            .into_any_element()
    }
    fn center(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.workspace.module == Module::Database {
            return self.database_center(cx);
        }
        let p = Palette::new(self.workspace.dark);
        let mut center = div().size_full().min_w_0().flex().flex_col().bg(p.panel);
        if self.workspace.module != Module::Tools {
            return center.child(self.placeholder()).into_any_element();
        }
        center = center.child(self.tabbar(cx));
        let Some(index) = self.index() else {
            return center
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .items_center()
                        .justify_center()
                        .child(div().text_size(px(22.)).child("开始一个本地任务"))
                        .child(
                            div()
                                .text_color(p.muted)
                                .child("从左侧选择工具，或按 Ctrl K 搜索"),
                        ),
                )
                .into_any_element();
        };
        let tab = &self.tabs[index];
        center = center.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(p.border)
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tab.draft.tool.name()),
                )
                .child(div().flex_1())
                .child(Self::badge(
                    if tab.draft.tool.sensitive() {
                        "仅当前会话"
                    } else {
                        "本地草稿"
                    },
                    p,
                )),
        );
        center = center.child(self.toolbar(index, cx));
        if !tab.controls.is_empty() {
            center = center.child(self.fields(index, cx));
        }
        center = center
            .child(div().flex_1().min_h_0().child(self.editors(index, cx)))
            .child(
                div()
                    .min_h(px(28.))
                    .max_h(px(70.))
                    .id("task-status")
                    .overflow_y_scroll()
                    .flex_none()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(p.border)
                    .text_size(px(11.))
                    .text_color(if tab.error {
                        rgb(0xe58b98).into()
                    } else {
                        p.muted
                    })
                    .child(if tab.message.is_empty() {
                        if tab.draft.tool == Tool::Jwt {
                            "本地解析，不验证签名真实性".to_string()
                        } else {
                            "数据在本地处理".to_string()
                        }
                    } else {
                        tab.message.clone()
                    }),
            );
        center.into_any_element()
    }
    fn overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.workspace.dark);
        let query = self.search.read(cx).value().to_lowercase();
        let hidden = query == "考勤" || query == "attendance";
        let mut list = div()
            .id("command-results")
            .max_h(px(460.))
            .overflow_y_scroll()
            .p_2()
            .flex()
            .flex_col()
            .gap_1();
        for (index, &tool) in TOOLS
            .iter()
            .enumerate()
            .filter(|(_, tool)| (tool != &&Tool::Attendance || hidden) && tool.matches(&query))
        {
            list = list.child(
                Button::new(("command-tool", index))
                    .label(format!("{}　·　{}", tool.name(), tool.group()))
                    .icon(Icon::new(tool_icon(tool)))
                    .ghost()
                    .w_full()
                    .justify_start()
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_tool(tool, window, cx)),
                    ),
            );
        }
        div()
            .absolute()
            .inset_0()
            .bg(hsla(0., 0., 0., 0.45))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(65.))
            .child(
                div()
                    .w(px(600.))
                    .max_w_full()
                    .rounded_lg()
                    .bg(p.panel)
                    .border_1()
                    .border_color(p.border)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .p_3()
                            .flex()
                            .gap_2()
                            .items_center()
                            .border_b_1()
                            .border_color(p.border)
                            .child(div().flex_1().child(Input::new(&self.search)))
                            .child(Button::new("close-command").label("Esc").small().on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.close_overlay(&CloseOverlay, window, cx)
                                }),
                            )),
                    )
                    .child(list)
                    .child(
                        div()
                            .px_4()
                            .py_2()
                            .text_color(p.muted)
                            .text_size(px(10.))
                            .border_t_1()
                            .border_color(p.border)
                            .child("工具草稿自动保存在本机"),
                    ),
            )
            .into_any_element()
    }
}
fn tool_icon(tool: Tool) -> assets::IconName {
    match tool {
        Tool::Json => assets::IconName::Braces,
        Tool::Config => assets::IconName::Repeat,
        Tool::Html => assets::IconName::Code,
        Tool::Diff => assets::IconName::GitCompare,
        Tool::Markdown => assets::IconName::FileText,
        Tool::Mermaid => assets::IconName::Workflow,
        Tool::Base64 => assets::IconName::Binary,
        Tool::Sm2 | Tool::Sm3 | Tool::Sm4 => assets::IconName::KeyRound,
        Tool::Jwt => assets::IconName::KeyRound,
        Tool::Attendance => assets::IconName::Calendar,
    }
}
impl Render for Workbench {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(self.workspace.dark);
        if self.preview_expanded {
            if let Some(index) = self.index() {
                return div()
                    .id("fullscreen-preview")
                    .key_context("DevKit")
                    .track_focus(&self.focus)
                    .size_full()
                    .flex()
                    .flex_col()
                    .bg(p.panel)
                    .text_color(p.text)
                    .on_action(cx.listener(Self::close_overlay))
                    .on_action(cx.listener(Self::theme))
                    .child(self.toolbar(index, cx))
                    .child(div().flex_1().min_h_0().child(self.editors(index, cx)))
                    .into_any_element();
            }
        }
        div()
            .id("devkit-workbench")
            .key_context("DevKit")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .font_family("Microsoft YaHei UI")
            .text_size(px(13.))
            .text_color(p.text)
            .bg(p.background)
            .on_action(cx.listener(Self::open_command))
            .on_action(cx.listener(Self::run_current))
            .on_action(cx.listener(Self::close_overlay))
            .on_action(cx.listener(Self::hidden))
            .on_action(cx.listener(Self::theme))
            .child(self.titlebar(cx))
            .child(
                div().flex_1().min_h_0().flex().child(self.rail(cx)).child(
                    div().flex_1().min_w_0().child(
                        h_resizable(("workspace-layout", self.workspace.module as usize))
                            .child(resizable_panel().size(px(220.)).child(self.explorer(cx)))
                            .child(resizable_panel().child(self.center(cx))),
                    ),
                ),
            )
            .child(
                div()
                    .h(px(26.))
                    .flex_none()
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_4()
                    .bg(p.soft)
                    .border_t_1()
                    .border_color(p.border)
                    .text_size(px(10.))
                    .text_color(if self.status_error {
                        rgb(0xe58b98).into()
                    } else {
                        p.muted
                    })
                    .child(if self.status.is_empty() {
                        format!("● {}工作区", self.workspace.module.name())
                    } else {
                        self.status.clone()
                    })
                    .child(div().flex_1())
                    .child(match self.workspace.module {
                        Module::Tools => "本地优先",
                        Module::Database => "MySQL / MariaDB · PostgreSQL",
                        _ => "规划模块 · 功能尚未启用",
                    }),
            )
            .when(self.database.form_open() || self.command_open, |el| {
                el.child(if self.database.form_open() {
                    self.database_overlay(cx)
                } else {
                    self.overlay(cx)
                })
            })
            .into_any_element()
    }
}
