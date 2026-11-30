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
    live: Option<Task<()>>,
    message: String,
    error: bool,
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

    fn clear_result(&mut self, window: &mut Window, cx: &mut App) {
        self.output.update(cx, |s, cx| s.set_value("", window, cx));
        self.details = Value::Null;
        self.image = None;
    }

    fn sync_draft(&mut self, cx: &App) -> bool {
        let input = self.input.read(cx).value().to_string();
        let secondary = self.secondary.read(cx).value().to_string();
        let options: BTreeMap<_, _> = self
            .controls
            .iter()
            .map(|control| (control.field().key.into(), control.value(cx)))
            .collect();
        let changed = self.draft.input != input
            || self.draft.secondary != secondary
            || options
                .iter()
                .any(|(key, value)| self.draft.options.get(key) != Some(value));
        self.draft.input = input;
        self.draft.secondary = secondary;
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
            live: None,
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
    fn changed(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|t| t.draft.id == id) else {
            return;
        };
        let previous_template = self.tabs[index].draft.option("template").to_owned();
        if !self.tabs[index].sync_draft(cx) {
            return;
        }
        let tool = self.tabs[index].draft.tool;
        if tool == Tool::Mermaid && previous_template != self.tabs[index].draft.option("template") {
            let source = mermaid_template(self.tabs[index].draft.option("template"));
            self.set_input(index, source, window, cx);
            self.tabs[index].zoom = 1.;
        }
        let tab = &mut self.tabs[index];
        tab.error = false;
        tab.message.clear();
        let has_input = tab.has_input();
        if tool != Tool::Markdown || !has_input {
            tab.clear_result(window, cx);
        }
        self.tool_input_changed(index, window, cx);
        if has_input {
            let id = id.to_string();
            let action = tool.primary_action();
            let timer =
                cx.background_executor()
                    .timer(Duration::from_millis(if tool == Tool::Mermaid {
                        280
                    } else {
                        180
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
            let mut draft = Draft::new(tool);
            if let Some(last) = self.workspace.tool_memory_mut(tool).last_closed.take() {
                draft = Draft {
                    id: draft.id,
                    ..last
                };
            }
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
        if !tab.has_input()
            || tab.busy
            || tab.live.is_some()
            || !tab.output.read(cx).value().is_empty()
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
            if Some(&tab.draft.id) == self.workspace.active_tab.as_ref() {
                active_draft = Some(tab.draft);
            } else {
                let tool = tab.draft.tool;
                self.workspace.tool_memory_mut(tool).last_closed = Some(tab.draft);
            }
        }
        if let Some(draft) = active_draft {
            let tool = draft.tool;
            self.workspace.tool_memory_mut(tool).last_closed = Some(draft);
        }
        if self.index().is_none() {
            self.workspace.active_tab = self.tabs.last().map(|t| t.draft.id.clone());
            self.restore_output(window, cx);
        }
        self.focus_current(window, cx);
        self.persist(cx);
        cx.notify();
    }
}
