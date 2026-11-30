use super::tab_menu::{TabClose, tab_close_menu};
use super::*;

mod actions;
#[cfg(test)]
mod tests;
mod views;
use actions::mermaid_template;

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
pub(super) struct Tab {
    pub(super) draft: Draft,
    pub(super) input: Entity<EditorState>,
    secondary: Entity<EditorState>,
    pub(super) output: Entity<EditorState>,
    controls: Vec<Control>,
    _subscriptions: Vec<Subscription>,
    left_marks: RangeDecorationCollection,
    right_marks: RangeDecorationCollection,
    pub(super) generation: u64,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) busy: bool,
    message: String,
    error: bool,
    details: Value,
    pub(super) image: Option<PathBuf>,
    pub(super) preview_ready: bool,
    zoom: f32,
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
        if field.choices.is_empty() {
            let state = cx.new(|cx| InputState::new(window, cx).default_value(value.to_string()));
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
    pub(super) fn make_tab(
        &mut self,
        mut draft: Draft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Tab {
        for field in draft.tool.fields() {
            draft
                .options
                .entry(field.key.into())
                .or_insert(field.default.into());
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
        }
    }
    pub(super) fn index(&self) -> Option<usize> {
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
    pub(super) fn open_tool(&mut self, tool: Tool, window: &mut Window, cx: &mut Context<Self>) {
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
    pub(super) fn restore_output(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        for tab in self
            .tabs
            .extract_if(range, |tab| close != TabClose::Others || tab.draft.id != id)
        {
            tab.cancel.store(true, Ordering::Relaxed);
        }
        if self.index().is_none() {
            self.workspace.active_tab = self.tabs.last().map(|t| t.draft.id.clone());
        }
        self.focus_current(window, cx);
        self.persist(cx);
        cx.notify();
    }
}
