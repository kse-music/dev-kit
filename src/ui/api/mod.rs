use super::*;
use anyhow::{Context as _, Result, ensure};
use devkit::api::{
    self, BodyKind, ContainerKind, Field as ApiField, SavedApi,
    assertions::{Assertion, Operator, Target, Verdict},
    exchange::{CollectionFormat, ImportReport},
    preview::PreviewKind,
    raw_header_text, request_address,
    transport::{Session, Step},
    updated_raw_headers,
};
use futures::StreamExt;
use gpui_kit::base::actions::{Cancel, Confirm, SelectDown, SelectUp};
use gpui_kit::component::select::SelectItem;
use std::{
    cell::{Cell, RefCell},
    io::Write,
    path::Path,
};

mod batch;
mod editor;
mod exchange;
mod execution;
mod history;
mod navigation;
mod resources;
mod save;
mod saved_output;
mod tree;
use batch::{BatchBody, BatchBodyBuffer, BatchResponse};
use execution::Execution;
use history::{HistoryDetail, HistoryMutation, HistoryState, HistoryWrites};
use tree::RequestTree;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tree_benchmark;
mod views;

pub(super) fn header_hint_bindings() -> [KeyBinding; 4] {
    let context = Some("ApiHeaderHints > Input");
    [
        KeyBinding::new("down", SelectDown, context),
        KeyBinding::new("up", SelectUp, context),
        KeyBinding::new("enter", Confirm { secondary: false }, context),
        KeyBinding::new("escape", Cancel, context),
    ]
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Requests,
    Environments,
    Import,
    Export,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ImportSource {
    File,
    Url,
}

#[derive(Default)]
struct ImportForm {
    format: Option<CollectionFormat>,
    source: Option<ImportSource>,
    file: Option<PathBuf>,
    replace: bool,
    picker: Option<Task<()>>,
    worker: Option<Task<()>>,
    cancel: Arc<AtomicBool>,
}

impl ImportForm {
    fn busy(&self) -> bool {
        self.picker.is_some() || self.worker.is_some()
    }
}

impl Drop for ImportForm {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct ExportForm {
    format: CollectionFormat,
    projects: Vec<String>,
    save: Option<Task<()>>,
}
#[derive(Clone, Copy)]
enum ResourceAction {
    Delete,
    Run,
    Curl,
    DeleteHistory,
    ClearHistory,
    ClearHistoryRange,
    DownloadResponse { history: bool },
    ResponseToBody,
    LeaveRequest,
}
enum RequestDestination {
    Open(String, Option<String>),
    Create(Box<api::Request>, Option<RestoredHistory>),
    Module(Module),
    Exit,
}
struct RestoredHistory {
    id: String,
    output: Arc<api::RequestOutput>,
}
#[derive(Clone)]
enum Change {
    Request(String, bool),
    Environment,
    General,
    ImportUrl,
}
enum AfterRequestSave {
    Stay,
    Continue,
    OpenCopy,
}
struct Row {
    value: ApiField,
    name: Entity<InputState>,
    input: Entity<InputState>,
    filename: Entity<InputState>,
    content_type: Entity<InputState>,
}
struct HeaderSuggestions {
    input: EntityId,
    selected: Option<usize>,
    scroll: ScrollHandle,
}
impl HeaderSuggestions {
    fn move_selection(&mut self, count: usize, down: bool) {
        let index = match (self.selected, down) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(index), true) => (index + 1).min(count - 1),
            (Some(index), false) => index.saturating_sub(1).min(count - 1),
        };
        self.selected = Some(index);
        self.scroll.scroll_to_item(index);
    }
}
impl Row {
    fn read(&self, cx: &App) -> ApiField {
        let mut f = self.value.clone();
        f.name = self.name.read(cx).value().into();
        f.value = self.input.read(cx).value().into();
        f.filename = self.filename.read(cx).value().into();
        f.content_type = self.content_type.read(cx).value().into();
        f
    }
}
struct AssertionRow {
    value: Assertion,
    target: Entity<ChoiceState>,
    operator: Entity<ChoiceState>,
    selector: Entity<InputState>,
    expected: Entity<InputState>,
}
impl AssertionRow {
    fn read(&self, cx: &App) -> Assertion {
        let mut a = self.value.clone();
        a.target = Target::ALL[self
            .target
            .read(cx)
            .selected_index(cx)
            .map(|i| i.row)
            .unwrap_or(0)];
        a.operator = Operator::ALL[self
            .operator
            .read(cx)
            .selected_index(cx)
            .map(|i| i.row)
            .unwrap_or(0)];
        a.selector = self.selector.read(cx).value().into();
        a.expected = self.expected.read(cx).value().into();
        a
    }
}
enum ApiEvent {
    Step(Step, Option<BatchBody>),
    Done(Option<anyhow::Error>),
}

#[derive(Default)]
struct BatchPlan {
    requests: Vec<(api::Request, bool)>,
    stop_on_failure: bool,
}

#[derive(Clone, Copy, Default)]
enum BatchEnd {
    #[default]
    Running,
    Completed,
    Stopped,
    Cancelled,
    Failed,
}
struct RequestEditor {
    id: String,
    name: Entity<InputState>,
    url: Entity<InputState>,
    method: Entity<ChoiceState>,
    body_kind: Entity<ChoiceState>,
    body: Entity<EditorState>,
    raw_headers: Entity<EditorState>,
    raw: bool,
    path_values: Vec<Entity<InputState>>,
    query: Vec<Row>,
    headers: Vec<Row>,
    form: Vec<Row>,
    assertions: Vec<AssertionRow>,
    _subscriptions: Vec<Subscription>,
}
fn body_language(kind: BodyKind) -> &'static str {
    match kind {
        BodyKind::Json => "json",
        BodyKind::Xml => "xml",
        BodyKind::Html => "html",
        _ => "text",
    }
}
struct ResponseDisplay {
    view: String,
    show_sent_headers: bool,
    headers_raw: bool,
    body: Entity<EditorState>,
    headers: Entity<EditorState>,
    image: Option<PathBuf>,
    limited: bool,
}
const RESPONSE_PREVIEW_BYTES: usize = 256 * 1024;
const HEX_PREVIEW_BYTES: usize = RESPONSE_PREVIEW_BYTES / 8;
impl ResponseDisplay {
    fn new(view: &str, window: &mut Window, cx: &mut App) -> Self {
        Self {
            view: view.into(),
            show_sent_headers: false,
            headers_raw: false,
            body: cx.new(|cx| EditorState::new(window, cx).language("json")),
            headers: cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("text")
                    .line_number(false)
            }),
            image: None,
            limited: false,
        }
    }
    fn visible_view(&self, response: Option<&api::Response>, batch: bool) -> &'static str {
        match self.view.as_str() {
            "raw" => "raw",
            "hex" if response.is_some() => "hex",
            "preview" if response.and_then(PreviewKind::detect).is_some() => "preview",
            "results" if batch => "results",
            _ => "pretty",
        }
    }
    fn pretty_text(&self, response: &api::Response, batch: bool, cx: &App) -> Option<String> {
        (!self.limited && self.visible_view(Some(response), batch) == "pretty")
            .then(|| self.body.read(cx).text().to_string())
    }
    fn refresh(
        &mut self,
        response: Option<&api::Response>,
        batch: bool,
        preview_directory: &std::path::Path,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<()> {
        let view = self.visible_view(response, batch);
        let preview = response.and_then(PreviewKind::detect);
        let headers = response
            .map(|r| {
                r.headers
                    .iter()
                    .map(|(k, v)| format!("{k}: {v}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        if self.headers.read(cx).value().as_ref() != headers {
            self.headers
                .update(cx, |s, cx| s.set_value(headers, window, cx));
        }
        let limit = if view == "hex" {
            HEX_PREVIEW_BYTES
        } else {
            RESPONSE_PREVIEW_BYTES
        };
        self.limited = view != "results" && response.is_some_and(|r| r.body.len() > limit);
        let mut text = response.map_or_else(String::new, |r| match view {
            "hex" => api::preview::hex(&r.body[..r.body.len().min(limit)]),
            "preview" | "results" => String::new(),
            _ if self.limited => r.text_prefix(HEX_PREVIEW_BYTES),
            "raw" => r.text(),
            _ => api::preview::pretty(r),
        });
        if text.len() > RESPONSE_PREVIEW_BYTES {
            text.truncate(text.floor_char_boundary(RESPONSE_PREVIEW_BYTES));
            self.limited = true;
        }
        let language = if view == "hex" {
            "text"
        } else if preview == Some(PreviewKind::Html) {
            "html"
        } else if response.is_some_and(|r| r.header("content-type").contains("xml")) {
            "xml"
        } else {
            "json"
        };
        self.body.update(cx, |s, cx| {
            s.set_highlighter(language, cx);
            s.set_value(text, window, cx);
        });
        self.image = None;
        if view == "preview"
            && !self.limited
            && preview == Some(PreviewKind::Image)
            && let Some(r) = response
        {
            let path = preview_directory.join(format!(
                "api-image-{}.{}",
                api::id(),
                match r.media_type().to_ascii_lowercase().as_str() {
                    "image/svg+xml" => "svg",
                    "image/jpeg" => "jpg",
                    "image/gif" => "gif",
                    "image/webp" => "webp",
                    _ => "png",
                }
            ));
            std::fs::write(&path, &r.body).context("写入预览失败")?;
            self.image = Some(path);
        }
        Ok(())
    }
}
struct EnvironmentEditor {
    id: String,
    name: Entity<InputState>,
    rows: Vec<Row>,
    _subscriptions: Vec<Subscription>,
}
impl EnvironmentEditor {
    fn new(env: &api::Environment, window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let mut subscriptions = Vec::new();
        Self {
            id: env.id.clone(),
            name: input(
                env.name.clone(),
                Change::Environment,
                &mut subscriptions,
                window,
                cx,
            ),
            rows: env
                .variables
                .iter()
                .map(|f| {
                    row(
                        "environment",
                        f.clone(),
                        Change::Environment,
                        &mut subscriptions,
                        window,
                        cx,
                    )
                })
                .collect(),
            _subscriptions: subscriptions,
        }
    }
}
enum ResourceOperation {
    Create(ContainerKind),
    Edit(String),
    Move(String),
    Rename(String),
    Copy(String),
    SaveAs(String),
    SaveHistoryAs(String),
}
struct ResourceEditor {
    operation: ResourceOperation,
    name: Option<Entity<InputState>>,
    description: Option<Entity<EditorState>>,
    parent: Option<Entity<ChoiceState>>,
    parents: Vec<Option<String>>,
}
#[derive(Clone)]
struct ApiDrag {
    id: String,
    name: String,
}
impl Render for ApiDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .p_2()
            .rounded_md()
            .bg(Palette::new(cx.global::<Theme>().mode.is_dark()).panel)
            .child(self.name.clone())
    }
}
#[derive(Clone)]
struct ResponseViewOption(&'static str);

impl ResponseViewOption {
    fn index(value: &str) -> Option<IndexPath> {
        api::Settings::RESPONSE_VIEWS
            .iter()
            .position(|&key| key == value)
            .map(IndexPath::new)
    }
}

impl SelectItem for ResponseViewOption {
    type Value = &'static str;

    fn value(&self) -> &Self::Value {
        &self.0
    }

    fn title(&self) -> SharedString {
        match self.0 {
            "pretty" => "Pretty",
            "raw" => "Raw",
            "preview" => tr("Preview（图片 / HTML）"),
            key => key,
        }
        .into()
    }
}

pub(super) struct ApiView<'a> {
    api: &'a ApiState,
    dark: bool,
    shortcuts: &'a Shortcuts,
    saving_request: bool,
}

pub(super) struct ApiActions<'a> {
    api: &'a mut ApiState,
    store: &'a Store,
    preview_directory: &'a std::path::Path,
    active: bool,
    saving_request: bool,
}

impl Workbench {
    pub(super) fn api_actions(&mut self) -> ApiActions<'_> {
        ApiActions {
            api: &mut self.api,
            store: &self.store,
            preview_directory: self.preview_directory.path(),
            active: self.workspace.module == Module::Http,
            saving_request: self.saves.saving_request(),
        }
    }

    pub(super) fn api_view(&self) -> ApiView<'_> {
        ApiView {
            api: &self.api,
            dark: self.workspace.dark,
            shortcuts: &self.workspace.shortcuts,
            saving_request: self.saves.saving_request(),
        }
    }
}

#[derive(Default)]
struct RequestOutputs {
    responses: BTreeMap<String, api::Response>,
    batch_responses: BTreeMap<String, BatchResponse>,
    batch_body_buffer: BatchBodyBuffer,
    loaded_batch_response: Option<String>,
    batch_response_load: Option<(String, Task<()>)>,
    verdicts: BTreeMap<String, Vec<Verdict>>,
    assertion_checks: BTreeMap<String, AssertionCheck>,
    saved_output_load: Option<(String, Task<()>)>,
    handled_saved_outputs: std::collections::BTreeSet<String>,
    deferred_assertions: std::collections::BTreeSet<String>,
    request_errors: BTreeMap<String, String>,
}

struct RequestBrowser {
    selected_container: Option<String>,
    collapsed: Vec<String>,
    search_collapsed: Vec<String>,
    request_tree: RefCell<Option<RequestTree>>,
    tree_scroll: UniformListScrollHandle,
    reveal_request: Cell<bool>,
    search: Entity<InputState>,
}

impl RequestBrowser {
    fn new(
        window: &mut Window,
        cx: &mut Context<Workbench>,
        subscriptions: &mut Vec<Subscription>,
    ) -> Self {
        Self {
            selected_container: None,
            collapsed: vec![],
            search_collapsed: vec![],
            request_tree: RefCell::default(),
            tree_scroll: UniformListScrollHandle::new(),
            reveal_request: Cell::new(false),
            search: {
                let search =
                    cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索请求名称或 URL")));
                subscriptions.push(cx.subscribe_in(
                    &search,
                    window,
                    |this, _, event, window, cx| {
                        if matches!(event, InputEvent::Change) {
                            this.api.browser.search_collapsed.clear();
                            if this.api.history.open {
                                this.api_actions().search_history(window, cx);
                            }
                            cx.notify();
                        }
                    },
                ));
                search
            },
        }
    }

    fn toggle_container(&mut self, id: &str, searching: bool) {
        self.selected_container = Some(id.to_owned());
        let collapsed = if searching {
            &mut self.search_collapsed
        } else {
            &mut self.collapsed
        };
        if collapsed.iter().any(|item| item == id) {
            collapsed.retain(|item| item != id);
        } else {
            collapsed.push(id.to_owned());
        }
    }
}

pub(super) struct ApiState {
    saved: SavedApi,
    edited: Option<api::Request>,
    destination: Option<RequestDestination>,
    editor: Option<RequestEditor>,
    header_suggestions: Option<HeaderSuggestions>,
    environment: Option<EnvironmentEditor>,
    resource: Option<ResourceEditor>,
    page: Page,
    history: HistoryState,
    file_saves: usize,
    action: Option<(ResourceAction, String)>,
    action_output: Entity<EditorState>,
    dialog_focus: FocusHandle,
    section: &'static str,
    response_display: ResponseDisplay,
    browser: RequestBrowser,
    import_url: Entity<InputState>,
    import: Option<ImportForm>,
    export: Option<ExportForm>,
    transfer_error: Option<String>,
    setting_methods: Entity<InputState>,
    setting_timeout: Entity<InputState>,
    setting_response_view: Entity<SelectState<Vec<ResponseViewOption>>>,
    outputs: RequestOutputs,
    execution: Execution,
    batch_plan: Option<BatchPlan>,
    message: String,
    error: bool,
    _subscriptions: Vec<Subscription>,
}

struct AssertionCheck {
    active: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for AssertionCheck {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Relaxed);
    }
}
fn input(
    value: impl Into<String>,
    change: Change,
    subscriptions: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> Entity<InputState> {
    let state = cx.new(|cx| InputState::new(window, cx).default_value(value.into()));
    subscriptions.push(cx.subscribe_in(
        &state,
        window,
        move |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.api_actions().changed(change.clone(), window, cx);
            }
        },
    ));
    state
}
fn editor(
    value: impl Into<String>,
    language: &str,
    change: Change,
    subscriptions: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> Entity<EditorState> {
    let state = cx.new(|cx| {
        EditorState::new(window, cx)
            .language(language)
            .line_number(language != "markdown")
            .default_value(value.into())
    });
    subscriptions.push(cx.subscribe_in(
        &state,
        window,
        move |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.api_actions().changed(change.clone(), window, cx);
            }
        },
    ));
    state
}
fn choice(
    labels: Vec<SharedString>,
    selected: usize,
    change: Change,
    subscriptions: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> Entity<ChoiceState> {
    let state = cx.new(|cx| SelectState::new(labels, Some(IndexPath::new(selected)), window, cx));
    subscriptions.push(cx.subscribe_in(
        &state,
        window,
        move |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
            this.api_actions().changed(change.clone(), window, cx)
        },
    ));
    state
}
fn row(
    kind: &str,
    mut value: ApiField,
    change: Change,
    subscriptions: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> Row {
    value.secret = value.sensitive();
    let name = input(
        value.name.clone(),
        change.clone(),
        subscriptions,
        window,
        cx,
    );
    let value_input = input(
        value.value.clone(),
        change.clone(),
        subscriptions,
        window,
        cx,
    );
    if kind == "headers" {
        for state in [&name, &value_input] {
            subscriptions.push(cx.subscribe_in(
                state,
                window,
                |this, input, event: &InputEvent, window, cx| {
                    let id = input.entity_id();
                    match event {
                        InputEvent::Focus | InputEvent::Change
                            if input.read(cx).focus_handle(cx).is_focused(window) =>
                        {
                            this.api.show_header_suggestions(id);
                        }
                        InputEvent::Blur
                            if this
                                .api
                                .header_suggestions
                                .as_ref()
                                .is_some_and(|suggestions| suggestions.input == id) =>
                        {
                            this.api.header_suggestions = None;
                        }
                        _ => return,
                    }
                    cx.notify();
                },
            ));
        }
    } else if value.sensitive() {
        value_input.update(cx, |state, cx| state.set_masked(true, window, cx));
    }
    let filename = input(
        value.filename.clone(),
        change.clone(),
        subscriptions,
        window,
        cx,
    );
    let content_type = input(
        value.content_type.clone(),
        change,
        subscriptions,
        window,
        cx,
    );
    Row {
        value,
        name,
        input: value_input,
        filename,
        content_type,
    }
}
fn assertion(
    value: Assertion,
    change: Change,
    subscriptions: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> AssertionRow {
    let target = choice(
        Target::ALL.iter().map(|t| tr(t.label()).into()).collect(),
        Target::ALL
            .iter()
            .position(|&t| t == value.target)
            .unwrap_or(0),
        change.clone(),
        subscriptions,
        window,
        cx,
    );
    let operator = choice(
        Operator::ALL.iter().map(|t| tr(t.label()).into()).collect(),
        Operator::ALL
            .iter()
            .position(|&t| t == value.operator)
            .unwrap_or(0),
        change.clone(),
        subscriptions,
        window,
        cx,
    );
    let selector = input(
        value.selector.clone(),
        change.clone(),
        subscriptions,
        window,
        cx,
    );
    let expected = input(value.expected.clone(), change, subscriptions, window, cx);
    AssertionRow {
        value,
        target,
        operator,
        selector,
        expected,
    }
}
impl ApiState {
    pub(super) fn new(saved: SavedApi, window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let mut subscriptions = Vec::new();
        let active_editor = saved
            .requests
            .iter()
            .find(|r| Some(&r.id) == saved.active_request.as_ref())
            .map(|r| RequestEditor::new(r, &saved.settings.methods, window, cx));
        let setting_response_view = cx.new(|cx| {
            SelectState::new(
                api::Settings::RESPONSE_VIEWS
                    .map(ResponseViewOption)
                    .to_vec(),
                ResponseViewOption::index(&saved.settings.response_view),
                window,
                cx,
            )
        });
        subscriptions.push(cx.subscribe_in(
            &setting_response_view,
            window,
            |this, _, event, window, cx| {
                let SelectEvent::Confirm(Some(value)) = event else {
                    return;
                };
                let mut settings = this.api.saved.settings.clone();
                settings.response_view = (*value).into();
                this.save_api_settings(settings, window, cx);
            },
        ));
        Self {
            outputs: RequestOutputs::new(&saved),
            response_display: ResponseDisplay::new(&saved.settings.response_view, window, cx),
            setting_methods: input(
                saved.settings.methods.join(", "),
                Change::General,
                &mut subscriptions,
                window,
                cx,
            ),
            setting_timeout: input(
                saved.settings.timeout_ms.to_string(),
                Change::General,
                &mut subscriptions,
                window,
                cx,
            ),
            setting_response_view,
            saved,
            edited: None,
            destination: None,
            editor: active_editor,
            header_suggestions: None,
            environment: None,
            resource: None,
            page: Page::Requests,
            history: HistoryState::default(),
            file_saves: 0,
            action: None,
            action_output: cx.new(|cx| EditorState::new(window, cx).language("text")),
            dialog_focus: cx.focus_handle(),
            section: "Body",
            browser: RequestBrowser::new(window, cx, &mut subscriptions),
            import_url: {
                let url = input("", Change::ImportUrl, &mut subscriptions, window, cx);
                url.update(cx, |input, cx| {
                    input.set_placeholder("https://example.com/openapi.json", window, cx)
                });
                url
            },
            import: None,
            export: None,
            transfer_error: None,
            execution: Execution::default(),
            batch_plan: None,
            message: String::new(),
            error: false,
            _subscriptions: subscriptions,
        }
    }
    fn modal_open(&self) -> bool {
        self.resource.is_some() || self.action.is_some() || self.page != Page::Requests
    }

    pub(super) fn cancel_history_loads(&mut self) {
        self.history.cancel_loads();
    }

    pub(super) fn history_writes(&self) -> &HistoryWrites {
        &self.history.writes
    }

    pub(super) fn take_history_writes_from(&mut self, previous: &mut Self) {
        self.history.writes = std::mem::take(&mut previous.history.writes);
    }

    pub(super) fn snapshot(&self) -> SavedApi {
        let mut saved = self.saved.clone();
        saved
            .open_tabs
            .retain(|id| saved.requests.iter().any(|r| &r.id == id));
        if !saved
            .requests
            .iter()
            .any(|r| Some(&r.id) == saved.active_request.as_ref())
        {
            saved.active_request = saved.open_tabs.last().cloned();
        }
        saved
    }
    fn move_tree_resource(&mut self, id: &str, destination: String) -> Result<()> {
        self.saved.move_resource(id, Some(destination.clone()))?;
        self.browser.request_tree.get_mut().take();
        self.execution.cancel();
        if let Some(edited) = self.edited.as_mut().filter(|request| request.id == id) {
            edited.parent = Some(destination);
        }
        Ok(())
    }
    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        if let Some(detail) = &self.history.detail {
            detail.address.read(cx).focus_handle(cx).focus(window, cx);
        } else if let Some(e) = &self.editor {
            e.url.read(cx).focus_handle(cx).focus(window, cx);
        }
    }
    fn request(&self) -> Option<&api::Request> {
        self.saved
            .active_request
            .as_deref()
            .and_then(|id| self.request_by_id(id))
    }
    fn request_by_id(&self, id: &str) -> Option<&api::Request> {
        self.edited
            .as_ref()
            .filter(|request| request.id == id)
            .or_else(|| self.saved.requests.iter().find(|r| r.id == id))
    }
    fn request_mut(&mut self, id: &str) -> Option<&mut api::Request> {
        if self.saved.active_request.as_deref() != Some(id) {
            return None;
        }
        let saved = self.saved.requests.iter().find(|r| r.id == id)?;
        Some(self.edited.get_or_insert_with(|| saved.clone()))
    }
    pub(super) fn request_changed(&self) -> bool {
        let Some(edited) = &self.edited else {
            return false;
        };
        let Some(saved) = self.saved.requests.iter().find(|r| r.id == edited.id) else {
            return false;
        };
        edited.changed_from(saved)
    }
    fn request_parent(&self) -> Option<String> {
        self.browser
            .selected_container
            .as_ref()
            .filter(|id| self.saved.containers.iter().any(|c| &c.id == *id))
            .cloned()
            .or_else(|| self.request().and_then(|r| r.parent.clone()))
            .or_else(|| {
                let projects: Vec<_> = self
                    .saved
                    .containers
                    .iter()
                    .filter(|c| c.kind == ContainerKind::Project)
                    .collect();
                (projects.len() == 1).then(|| projects[0].id.clone())
            })
    }
    fn project_parent(&self) -> Option<String> {
        self.project_for_container(&self.request_parent()?)
            .map(|project| project.id.clone())
    }
    fn project_for_container(&self, id: &str) -> Option<&api::Container> {
        let container = self.saved.containers.iter().find(|c| c.id == id)?;
        match container.kind {
            ContainerKind::Project => Some(container),
            ContainerKind::Service => {
                let parent = container.parent.as_deref()?;
                self.saved.containers.iter().find(|c| c.id == parent)
            }
        }
    }
    fn result(&mut self, result: Result<()>) {
        if let Err(error) = result {
            self.message = format!("{error:#}");
            self.error = true;
        }
    }
    fn transfer_result(&mut self, result: Result<()>) {
        self.transfer_error = result.err().map(|error| format!("{error:#}"));
    }
    pub(super) fn working(&self) -> bool {
        self.execution.busy
            || !self.outputs.assertion_checks.is_empty()
            || self.outputs.saved_output_load.is_some()
            || self.history.writes.active
            || self.file_saves != 0
            || self.history.list.loading()
            || self.history.detail_load.is_some()
            || self.outputs.batch_response_load.is_some()
            || self
                .import
                .as_ref()
                .is_some_and(|form| form.worker.is_some())
    }
    pub(super) fn draft_captured_by(&self, saved: &SavedApi) -> bool {
        !self.request_changed()
            || self
                .edited
                .as_ref()
                .is_some_and(|edited| saved.requests.iter().any(|request| request == edited))
    }
    fn history_entry(&self) -> Option<&api::History> {
        self.history.detail.as_ref().map(|detail| &detail.entry)
    }
    fn displayed_response(&self) -> &ResponseDisplay {
        self.history
            .detail
            .as_ref()
            .map_or(&self.response_display, |detail| &detail.response)
    }
    fn displayed_response_mut(&mut self) -> &mut ResponseDisplay {
        self.history
            .detail
            .as_mut()
            .map_or(&mut self.response_display, |detail| &mut detail.response)
    }
    fn pretty_response_text(&self, id: &str, response: &api::Response, cx: &App) -> Option<String> {
        if self.saved.active_request.as_deref() == Some(id) {
            self.response_display
                .pretty_text(response, self.execution.batch_run, cx)
        } else {
            None
        }
    }
}
fn write_api_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut temporary = tempfile::NamedTempFile::new_in(path.parent().context("保存目录无效")?)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn response_has_binary_body(response: &api::Response) -> bool {
    let mime = response.media_type().to_ascii_lowercase();
    mime.starts_with("image/") || mime.contains("octet-stream") || mime.contains("pdf")
}

impl ApiActions<'_> {
    pub(super) fn refresh_localization(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        self.api.browser.search.update(cx, |state, cx| {
            state.set_placeholder(tr("搜索请求名称或 URL"), window, cx)
        });
        if let Some(request) = self.api.request().cloned() {
            self.api.editor = Some(RequestEditor::new(
                &request,
                &self.api.saved.settings.methods,
                window,
                cx,
            ));
        }
    }
}

impl ApiState {
    fn show_header_suggestions(&mut self, input: EntityId) {
        self.header_suggestions = Some(HeaderSuggestions {
            input,
            selected: None,
            scroll: ScrollHandle::new(),
        });
    }
}

impl ApiActions<'_> {
    fn choose_header_suggestion(
        &mut self,
        input: &Entity<InputState>,
        value: &'static str,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        input.update(cx, |state, cx| state.replace_all(value, window, cx));
        let input = input.entity_id();
        // Hide the popup after the replacement's Change event refreshes the suggestions.
        cx.defer_in(window, move |this, _, cx| {
            if this
                .api
                .header_suggestions
                .as_ref()
                .is_some_and(|menu| menu.input == input)
            {
                this.api.header_suggestions = None;
                cx.notify();
            }
        });
    }
}

impl ApiState {
    fn apply_settings(
        &mut self,
        settings: api::Settings,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let previous = std::mem::replace(&mut self.saved.settings, settings);
        let settings = &self.saved.settings;
        if settings.methods != previous.methods
            && let Some(editor) = &self.editor
        {
            let mut methods: Vec<SharedString> =
                settings.methods.iter().cloned().map(Into::into).collect();
            if let Some(current) = editor
                .method
                .read(cx)
                .selected_value()
                .filter(|value| !methods.contains(value))
            {
                methods.push(current.clone());
            }
            editor
                .method
                .update(cx, |state, cx| state.set_items(methods, window, cx));
        }
        if settings.response_view != previous.response_view {
            self.response_display.view = settings.response_view.clone();
            true
        } else {
            false
        }
    }

    fn read_settings(&self, cx: &App) -> Result<api::Settings> {
        let methods: Vec<String> = self
            .setting_methods
            .read(cx)
            .value()
            .split(',')
            .map(|m| m.trim().to_uppercase())
            .filter(|m| !m.is_empty())
            .collect();
        ensure!(!methods.is_empty(), "至少保留一个 HTTP 方法");
        for method in &methods {
            reqwest::Method::from_bytes(method.as_bytes()).context("HTTP 方法名称无效")?;
        }
        let timeout = self
            .setting_timeout
            .read(cx)
            .value()
            .parse::<u64>()
            .context("超时应为毫秒数")?;
        ensure!(timeout > 0, "超时必须大于零");
        let mut settings = self.saved.settings.clone();
        settings.methods = methods;
        settings.timeout_ms = timeout;
        Ok(settings)
    }
}

impl Workbench {
    fn save_api_settings(
        &mut self,
        settings: api::Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let follow_changed = settings.follow_redirects != self.api.saved.settings.follow_redirects;
        let mut saved = self.api.snapshot();
        saved.settings = settings;
        let snapshot = self.workspace_snapshot_with_api(saved);
        self.save_workspace(
            snapshot,
            WorkspaceWrite::Modal,
            window,
            cx,
            move |this, result, window, cx| {
                let result = result.context("保存 API 设置失败").map(|saved| {
                    if this.api.apply_settings(saved.api.settings, window, cx) {
                        this.api_actions().refresh_output(window, cx);
                    }
                });
                if result.is_err() {
                    let previous =
                        ResponseViewOption::index(&this.api.saved.settings.response_view);
                    this.api.setting_response_view.update(cx, |state, cx| {
                        state.set_selected_index(previous, window, cx)
                    });
                }
                if follow_changed {
                    if result.is_ok() && !this.api.execution.busy {
                        this.api.message = tr(if this.api.saved.settings.follow_redirects {
                            "跟随重定向"
                        } else {
                            "不跟随重定向"
                        })
                        .into();
                        this.api.error = false;
                    }
                    this.api.result(result);
                } else {
                    this.api_settings_result(result, cx);
                }
            },
        );
    }

    fn api_settings_result(&mut self, result: Result<()>, cx: &mut Context<Self>) {
        self.settings.api_feedback = Some(match result {
            Ok(()) => ("API 设置已保存".into(), false),
            Err(error) => (format!("{error:#}"), true),
        });
        cx.notify();
    }

    fn api_set_follow_redirects(
        &mut self,
        follow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.api.saved.settings.follow_redirects == follow {
            return;
        }
        let mut settings = self.api.saved.settings.clone();
        settings.follow_redirects = follow;
        self.save_api_settings(settings, window, cx);
    }
}

impl ApiActions<'_> {
    pub(super) fn close_overlay(&mut self) {
        if self.saving_request {
            return;
        }
        self.api.batch_plan = None;
        if self.active {
            if self.api.modal_open() {
                self.api.message.clear();
                self.api.error = false;
            }
            self.api.resource = None;
            self.api.action = None;
            self.api.destination = None;
            self.api.environment = None;
            self.api.import = None;
            self.api.export = None;
            self.api.transfer_error = None;
            self.api.page = Page::Requests;
        }
    }
}

impl Workbench {
    pub(super) fn api_modal_open(&self) -> bool {
        self.workspace.module == Module::Http && self.api.modal_open()
    }
}

impl ApiActions<'_> {
    fn open_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Workbench>) {
        if self.request_saving(cx) {
            return;
        }
        self.api.history.detail_load = None;
        self.api.page = page;
        self.api.resource = None;
        self.api.action = None;
        self.api.destination = None;
        self.api.message.clear();
        self.api.error = false;
        self.api.import = (page == Page::Import).then(ImportForm::default);
        self.api.export = (page == Page::Export).then(ExportForm::default);
        self.api.transfer_error = None;
        if page == Page::Import {
            self.api
                .import_url
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        if page == Page::Environments && self.api.environment.is_none() {
            self.api.environment = self
                .api
                .saved
                .current_environment()
                .map(|env| EnvironmentEditor::new(env, window, cx));
        }
        self.api.dialog_focus.focus(window, cx);
        cx.notify();
    }
    fn select_response_view(
        &mut self,
        view: &str,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        self.api.displayed_response_mut().view = view.into();
        if self.api.history.detail.is_some() {
            let response = self.api.history_entry().map(|entry| entry.output.clone());
            let result = self.api.displayed_response_mut().refresh(
                response
                    .as_deref()
                    .and_then(|output| output.response.as_ref()),
                false,
                self.preview_directory,
                window,
                cx,
            );
            self.api.result(result);
        } else {
            self.refresh_output(window, cx);
        }
        cx.notify();
    }

    fn copy_response_body(&mut self, cx: &mut Context<Workbench>) {
        let response = if self.api.history.detail.is_some() {
            self.api
                .history_entry()
                .and_then(|entry| entry.output.response.as_ref())
        } else {
            self.api
                .saved
                .active_request
                .as_ref()
                .and_then(|id| self.api.outputs.responses.get(id))
        };
        if let Some(response) = response {
            let text = self
                .api
                .displayed_response()
                .pretty_text(
                    response,
                    self.api.history.detail.is_none() && self.api.execution.batch_run,
                    cx,
                )
                .unwrap_or_else(|| response.text());
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.api.message = "已复制响应正文".into();
            self.api.error = false;
            cx.notify();
        }
    }

    pub(super) fn refresh_output(&mut self, window: &mut Window, cx: &mut Context<Workbench>) {
        self.load_active_saved_output(window, cx);
        self.load_active_batch_response(window, cx);
        let response = self
            .api
            .saved
            .active_request
            .as_ref()
            .and_then(|id| self.api.outputs.responses.get(id));
        let result = self.api.response_display.refresh(
            response,
            self.api.execution.batch_run,
            self.preview_directory,
            window,
            cx,
        );
        self.api.result(result);
    }
}

impl Workbench {
    fn api_select_environment(&mut self, id: &str, cx: &mut Context<Self>) {
        if self
            .api
            .saved
            .current_environment()
            .is_some_and(|env| env.id != id)
        {
            let previous = self.api.saved.environment_variables().to_vec();
            self.api.saved.active_environment = Some(id.to_owned());
            self.api.execution.cancel();
            self.api_actions()
                .assertion_environment_changed(&previous, cx);
            self.persist(cx);
            cx.notify();
        }
    }
}

impl ApiActions<'_> {
    fn confirm_delete_environment(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(env) = self.api.saved.environments.iter().find(|env| env.id == id) else {
            return;
        };
        let answer = dialogs::confirm(
            tr("删除环境"),
            tr("确认删除环境“{name}”及其变量？").replace("{name}", &env.name),
            Some("取消"),
            "删除",
            window,
            cx,
        );
        let id = id.to_owned();
        cx.spawn_in(window, async move |view, cx| {
            if answer.await == Ok(true) {
                let _ = view.update_in(cx, |this, window, cx| {
                    let mut saved = this.api.snapshot();
                    saved.environments.retain(|env| env.id != id);
                    this.api_write_environments(saved, true, window, cx);
                });
            }
        })
        .detach();
    }
}

impl Workbench {
    fn api_write_environments(
        &mut self,
        mut saved: SavedApi,
        deleting: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        saved.active_environment = saved.current_environment().map(|env| env.id.clone());
        let snapshot = self.workspace_snapshot_with_api(saved);
        self.save_workspace(
            snapshot,
            WorkspaceWrite::Modal,
            window,
            cx,
            move |this, result, _, cx| {
                let label = if deleting {
                    tr("删除环境失败")
                } else {
                    tr("保存环境失败")
                };
                let saved = match result.context(label) {
                    Ok(saved) => saved.api,
                    Err(error) => {
                        this.api.result(Err(error));
                        return;
                    }
                };
                let previous = this.api.saved.environment_variables().to_vec();
                let changed = this.api.saved.current_environment() != saved.current_environment();
                this.api.saved.environments = saved.environments;
                this.api.saved.active_environment = saved.active_environment;
                if !deleting || changed {
                    this.api.execution.cancel();
                    this.api_actions()
                        .assertion_environment_changed(&previous, cx);
                }
                this.api.message = tr(if deleting {
                    "环境已删除"
                } else {
                    "环境已保存"
                })
                .into();
                this.api.error = false;
            },
        );
    }
}

impl ApiActions<'_> {
    fn new_environment(&mut self, window: &mut Window, cx: &mut Context<Workbench>) {
        let env = api::Environment {
            id: api::id(),
            name: tr("新建环境").into(),
            variables: vec![],
        };
        self.api.environment = Some(EnvironmentEditor::new(&env, window, cx));
        self.open_page(Page::Environments, window, cx);
    }
}

impl Workbench {
    fn api_save_environment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let result = (|| -> Result<()> {
            let e = self.api.environment.as_ref().context("没有待保存的环境")?;
            let env = api::Environment {
                id: e.id.clone(),
                name: e.name.read(cx).value().trim().into(),
                variables: e.rows.iter().map(|r| r.read(cx)).collect(),
            };
            ensure!(!env.name.is_empty(), "环境名称不能为空");
            let mut saved = self.api.snapshot();
            if let Some(existing) = saved.environments.iter_mut().find(|v| v.id == env.id) {
                *existing = env;
            } else {
                saved.environments.push(env);
            }
            self.api_write_environments(saved, false, window, cx);
            Ok(())
        })();
        self.api.result(result);
        cx.notify();
    }
    fn api_restore_history_entry(
        &mut self,
        entry: api::History,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut request = entry.request;
        request.id = api::id();
        request.parent = self.api.request_parent();
        if request.parent.is_none() {
            self.api_actions().resource_form(
                ResourceOperation::Create(ContainerKind::Project),
                window,
                cx,
            );
            return;
        }
        let history = RestoredHistory {
            id: entry.id,
            output: entry.output,
        };
        self.api_create_request(request, Some(history), window, cx);
    }
}
const HEADER_NAMES: &[&str] = &[
    "Accept",
    "Accept-Charset",
    "Accept-Encoding",
    "Accept-Language",
    "Accept-Ranges",
    "Allow",
    "Authorization",
    "Cache-Control",
    "Content-Encoding",
    "Content-Language",
    "Content-Type",
    "Cookie",
    "Expect",
    "If-Match",
    "If-Modified-Since",
    "If-None-Match",
    "Origin",
    "Range",
    "Referer",
    "Transfer-Encoding",
    "User-Agent",
    "X-API-Key",
];
fn header_values(name: &str) -> &'static [&'static str] {
    match name.to_ascii_lowercase().as_str() {
        "accept" | "content-type" => &[
            "application/json",
            "application/xml",
            "application/x-www-form-urlencoded",
            "multipart/form-data",
            "text/html",
            "text/plain",
            "application/octet-stream",
            "*/*",
        ],
        "accept-charset" => &["utf-8", "iso-8859-1", "*"],
        "accept-encoding" | "content-encoding" => &["gzip", "br", "deflate", "identity"],
        "accept-language" | "content-language" => &["zh-CN", "en-US", "en", "*"],
        "accept-ranges" => &["bytes", "none"],
        "allow" => &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"],
        "expect" => &["100-continue"],
        "cache-control" => &["no-cache", "no-store", "max-age=0", "public", "private"],
        "transfer-encoding" => &["chunked"],
        _ => &[],
    }
}
